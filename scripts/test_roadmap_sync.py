#!/usr/bin/env python3
"""Tests for the roadmap sync. GitHub is a fake; no test uses the network."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import contextlib
import copy
import io
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import roadmap_sync as sync  # noqa: E402

SCRIPT = pathlib.Path(__file__).resolve().parent / "roadmap_sync.py"
HEAD = "a" * 40
ROADMAP = """
[project]
owner = "Org"
title = "Demo Roadmap"
repository = "Org/repo"
{project}
[[release]]
name = "v0.4.0"
date = 2027-03-31
goal = "First."
[[release]]
name = "v0.5.0"
start = 2027-04-01
date = 2027-06-30
goal = "Second."
[changes]
{changes}
"""
TASKS = """# Tasks
## 1. First | group
- [x] 1.1 a
- [ ] 1.2 b
```
- [ ] not a task
```
## 2. Second
- [~] 2.1 c
"""


class FakeGitHub:
    """Keeps a project, issues and milestones, and answers the calls of `gh`."""

    def __init__(self):
        self.scopes = "gist, project, repo"
        self.project = None
        self.projects_shown = True
        self.fields, self.items, self.views = [], [], []
        self.issues, self.milestones, self.comments = [], [], []
        self.writes, self.calls = [], []
        self.fail_at = None  # number of the write that is refused
        self.lose_at = None  # number of the write that works, but whose answer is lost
        self.git_diff, self.git_new = 0, ""
        self.before_body = None
        self.ids = 0

    def new_id(self, kind):
        self.ids += 1
        return f"{kind}_{self.ids}"

    def add_issue(self, body, state="OPEN", role="MEMBER", login="member"):
        issue = {"id": self.new_id("I"), "number": len(self.issues) + 1, "title": "t",
                 "body": body, "state": state, "milestone": None,
                 "authorAssociation": role, "author": {"login": login}}
        self.issues.append(issue)
        return issue

    def options(self, options):
        return [{**o, "id": o.get("id") or self.new_id("O")} for o in options]

    def make_project(self, title):
        self.project = {"id": "P", "number": 7, "title": title, "closed": False, "public": False}
        self.fields = [
            {"id": "FT", "databaseId": 1, "name": "Title", "dataType": "TITLE"},
            {"id": "FS", "databaseId": 2, "name": "Status", "dataType": "SINGLE_SELECT",
             "options": self.options([{"name": n, "color": "GRAY", "description": ""}
                                      for n in ("Todo", "In Progress", "Done")])}]
        self.views = [{"name": "View 1"}]
        return self.project

    def __call__(self, argv, stdin=""):
        self.calls.append(argv)
        assert isinstance(argv, list) and all(isinstance(x, str) for x in argv)
        if argv[0] == "git":
            return (self.git_diff, "", "") if argv[1] == "diff" else (0, self.git_new, "")
        assert argv[:4] == ["gh", "api", "--hostname", "github.com"], argv
        if "--include" in argv:
            head = "HTTP/2.0 200 OK\r\n"
            if self.scopes is not None:
                head += f"X-Oauth-Scopes: {self.scopes}\r\n"
            return 0, head, ""
        method = argv[argv.index("--method") + 1]
        path = argv[-3] if argv[-2:] == ["--input", "-"] else argv[-1]
        payload = json.loads(stdin) if stdin else None
        write = path != "graphql" or payload["query"].startswith("mutation")
        if write:
            if self.fail_at == len(self.writes):
                return 1, "", "HTTP 502"
            self.writes.append((method, path, payload))
        code = int(write and self.lose_at == len(self.writes) - 1)
        if path == "graphql":
            name = re.match(r"(?:query|mutation) (\w+)", payload["query"]).group(1)
            variables = payload["variables"]
            values = variables.get("input", variables)
            return code, json.dumps({"data": getattr(self, "gql_" + name)(values)}), ""
        return code, json.dumps(self.rest(method, path, payload)), ""

    # GraphQL

    @staticmethod
    def page(nodes, values, size=2):
        """Pages of two, so that every list needs more than one request."""
        start = int(values.get("after") or 0)
        return {"nodes": nodes[start:start + size],
                "pageInfo": {"hasNextPage": start + size < len(nodes),
                             "endCursor": str(start + size)}}

    def gql_Viewer(self, _):
        return {"viewer": {"login": "runner"}}

    def gql_Owner(self, _):
        return {"organization": {"id": "ORG"}}

    def gql_Repository(self, _):
        return {"repository": {"id": "R", "ref": {"target": {"oid": HEAD}}}}

    def gql_Projects(self, values):
        found = [self.project] if self.project and self.projects_shown else []
        return {"organization": {"projectsV2": self.page(found, values)}}

    def gql_Issues(self, values):
        return {"repository": {"issues": self.page(self.issues, values)}}

    def gql_Milestones(self, values):
        return {"repository": {"milestones": self.page(self.milestones, values)}}

    def gql_Fields(self, values):
        return {"node": {"fields": self.page(self.fields, values)}}

    def gql_Views(self, values):
        return {"node": {"views": self.page(self.views, values)}}

    def gql_Items(self, values):
        nodes = []
        for item in self.items:
            shown = [{}]  # a value of a kind that the query does not ask for
            for name, value in item["values"].items():
                field = self.field(name)
                if field["dataType"] == "SINGLE_SELECT":
                    value = {"name": next(o["name"] for o in field["options"] if o["id"] == value)}
                else:
                    value = {field["dataType"].lower(): value}
                shown.append({**value, "field": {"name": name}})
            draft = item["content"].startswith("D")
            nodes.append({"id": item["id"], "isArchived": item["archived"],
                          "content": {"id": item["content"], **({"body": item["body"]} if draft else {})},
                          "fieldValues": {"nodes": shown}})
        return {"node": {"items": self.page(nodes, values)}}

    def gql_Body(self, values):
        if self.before_body:
            self.before_body()
        for issue in self.issues:
            if issue["id"] == values["id"]:
                return {"node": {"body": issue["body"]}}
        return {"node": {"body": next(i["body"] for i in self.items if i["content"] == values["id"])}}

    def gql_Comments(self, values):
        number = next(i["number"] for i in self.issues if i["id"] == values["id"])
        return {"node": {"comments": {"nodes": [
            {"body": body} for issue, body in self.comments if issue == number]}}}

    def field(self, name):
        return next(f for f in self.fields if f["name"] == name)

    def gql_CreateProject(self, values):
        return {"createProjectV2": {"projectV2": self.make_project(values["title"])}}

    def gql_CreateField(self, values):
        field = {"id": self.new_id("F"), "databaseId": 100 + len(self.fields),
                 "name": values["name"], "dataType": values["dataType"]}
        if "singleSelectOptions" in values:
            field["options"] = self.options(values["singleSelectOptions"])
        self.fields.append(field)
        return {"createProjectV2Field": {"projectV2Field": field}}

    def gql_UpdateField(self, values):
        field = next(f for f in self.fields if f["id"] == values["fieldId"])
        field["options"] = self.options(values["singleSelectOptions"])
        return {"updateProjectV2Field": {"projectV2Field": field}}

    def add_item(self, content, body=None):
        item = {"id": self.new_id("PVTI"), "content": content, "body": body,
                "archived": False, "values": {}}
        self.items.append(item)
        return item

    def gql_AddItem(self, values):
        return {"addProjectV2ItemById": {"item": self.add_item(values["contentId"])}}

    def gql_AddDraft(self, values):
        item = self.add_item(self.new_id("D"), values["body"])
        return {"addProjectV2DraftIssue": {"projectItem": item}}

    def gql_UpdateDraft(self, values):
        next(i for i in self.items if i["content"] == values["draftIssueId"])["body"] = values["body"]
        return {"updateProjectV2DraftIssue": {"draftIssue": {"id": values["draftIssueId"]}}}

    def gql_ConvertDraft(self, values):
        item = next(i for i in self.items if i["id"] == values["itemId"])
        issue = self.add_issue(item["body"])
        item["content"] = issue["id"]
        return {"convertProjectV2DraftIssueItemToIssue": {"item": {
            "id": item["id"], "content": {"id": issue["id"], "number": issue["number"]}}}}

    def item_value(self, values):
        item = next(i for i in self.items if i["id"] == values["itemId"])
        return item["values"], next(f for f in self.fields if f["id"] == values["fieldId"])

    def gql_SetValue(self, values):
        have, field = self.item_value(values)
        key, value = next(iter(values["value"].items()))
        expected = {"SINGLE_SELECT": "singleSelectOptionId"}.get(
            field["dataType"], field["dataType"].lower())
        assert key == expected, (key, expected)
        have[field["name"]] = value
        return {"updateProjectV2ItemFieldValue": {"projectV2Item": {"id": values["itemId"]}}}

    def gql_ClearValue(self, values):
        have, field = self.item_value(values)
        del have[field["name"]]
        return {"clearProjectV2ItemFieldValue": {"projectV2Item": {"id": values["itemId"]}}}

    # REST

    def rest(self, method, path, payload):
        if path == "orgs/Org/projectsV2/7/views":
            self.views.append(payload)
            return {}
        if path == "repos/Org/repo/milestones" and method == "POST":
            made = {"number": len(self.milestones) + 1, "title": payload["title"],
                    "dueOn": payload["due_on"]}
            self.milestones.append(made)
            return made
        if path == "repos/Org/repo/issues" and method == "POST":
            issue = self.add_issue(payload["body"], login="runner")
            issue["title"] = payload["title"]
            self.patch(issue, {"milestone": payload["milestone"]})
            return {"node_id": issue["id"], "number": issue["number"]}
        kind, number, *rest = path.removeprefix("repos/Org/repo/").split("/")
        if kind == "milestones" and method == "PATCH":
            self.milestones[int(number) - 1]["dueOn"] = payload["due_on"]
            return {}
        issue = self.issues[int(number) - 1]
        if rest == ["comments"] and method == "POST":
            self.comments.append((issue["number"], payload["body"]))
            return {}
        assert kind == "issues" and method == "PATCH" and not rest, (method, path)
        self.patch(issue, payload)
        return {}

    def patch(self, issue, payload):
        if "milestone" in payload:
            number = payload["milestone"]
            issue["milestone"] = number and self.milestones[number - 1]
        if "body" in payload:
            issue["body"] = payload["body"]
        if "state" in payload:
            assert payload["state_reason"] == "completed"
            issue["state"] = payload["state"].upper()


class TestCase(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="roadmap-sync-test-")
        self.addCleanup(temporary.cleanup)
        self.openspec = pathlib.Path(temporary.name) / "openspec"
        self.add_change("alpha-v1")
        self.add_change("beta-v1")
        self.add_change("gamma-v1")
        self.entries = {"alpha-v1": 'release = "v0.4.0"', "beta-v1": 'release = "later"',
                        "gamma-v1": 'release = "unassigned"'}
        self.project = ""
        self.hub = FakeGitHub()

    def add_change(self, name, proposal="## Why\n\nA reason.\n", tasks=TASKS):
        directory = self.openspec / "changes" / name
        directory.mkdir(parents=True)
        (directory / "proposal.md").write_text(proposal, encoding="utf-8")
        (directory / "tasks.md").write_text(tasks, encoding="utf-8")
        (directory / ".openspec.yaml").write_text("created: 2027-01-02\n", encoding="utf-8")
        return directory

    def archive(self, name):
        target = self.openspec / "changes/archive" / f"2027-02-03-{name}"
        target.parent.mkdir(exist_ok=True)
        (self.openspec / "changes" / name).rename(target)

    def run_tool(self, *args, code=0):
        entries = "\n".join(f"{k} = {{ {v} }}" for k, v in self.entries.items())
        (self.openspec / "roadmap.toml").write_text(
            ROADMAP.format(project=self.project, changes=entries), encoding="utf-8")
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            result = sync.main([*args, "--openspec", str(self.openspec)], self.hub, pause=0)
        self.assertEqual(result, code, output.getvalue())
        return output.getvalue()

    def apply(self, code=0):
        """Sync and return (output, writes of this run)."""
        before = len(self.hub.writes)
        output = self.run_tool("--apply", code=code)
        return output, self.hub.writes[before:]

    def card(self, change_id):
        """The field values of a card, by name."""
        for item in self.hub.items:
            body = item["body"] or next(
                i["body"] for i in self.hub.issues if i["id"] == item["content"])
            if f"change={change_id} " in body:
                values = {}
                for name, value in item["values"].items():
                    options = self.hub.field(name).get("options", [])
                    values[name] = next((o["name"] for o in options if o["id"] == value), value)
                return values
        return None


class SyncTests(TestCase):
    def test_dry_run_prints_and_writes_nothing(self):
        output = self.run_tool()
        for text in ("would create the private project 'Demo Roadmap' in Org",
                     "rename 'Todo' to 'Planned'",
                     "would create the milestone v0.4.0, due 2027-03-31",
                     "would alpha-v1: create an issue in v0.4.0",
                     "would beta-v1: create a draft card",
                     "would create the view 'Timeline'",
                     "1 changes are unassigned", "nothing was written"):
            self.assertIn(text, output)
        self.assertNotIn("gamma-v1: create", output)
        self.assertEqual(self.hub.writes, [])

    def test_dry_run_and_apply_print_the_same_actions(self):
        dry = [line.removeprefix("would ") for line in self.run_tool().splitlines()[:-1]]
        self.assertEqual(dry, self.apply()[0].splitlines()[:-1])

    def test_offline_makes_no_call(self):
        self.assertIn("would alpha-v1: create an issue", self.run_tool("--offline"))
        self.assertEqual(self.hub.calls, [])

    def test_first_sync(self):
        self.apply()
        (issue,) = self.hub.issues
        self.assertEqual(issue["title"], "Alpha (alpha-v1)")
        self.assertEqual(issue["milestone"]["title"], "v0.4.0")
        self.assertEqual(self.card("alpha-v1"), {
            "Release": "v0.4.0", "Status": "In Progress", "Tasks done": 1, "Tasks total": 3,
            "Start date": "2027-01-02", "Target date": "2027-03-31", "Needs board": "No"})
        self.assertEqual(self.card("beta-v1"), {
            "Release": "Later", "Status": "In Progress", "Tasks done": 1, "Tasks total": 3,
            "Needs board": "No"})
        self.assertIsNone(self.card("gamma-v1"))
        self.assertEqual([m["title"] for m in self.hub.milestones], ["v0.4.0"])
        self.assertEqual([v["name"] for v in self.hub.views],
                         ["View 1", "Timeline", "By release", "By status"])

    def test_second_sync_writes_nothing(self):
        self.apply()
        self.assertEqual(self.apply()[1], [])

    def test_interrupted_sync_ends_like_an_uninterrupted_one(self):
        self.apply()
        whole = len(self.hub.writes)
        for stop in range(whole):
            self.hub = FakeGitHub()
            self.hub.fail_at = stop
            self.assertIn("HTTP 502", self.apply(code=2)[0])
            self.hub.fail_at = None
            self.apply()
            self.assertEqual((len(self.hub.issues), len(self.hub.items), len(self.hub.fields),
                              len(self.hub.writes)), (1, 2, 8, whole), stop)
            self.assertEqual(self.apply()[1], [])

    def test_interrupted_later_sync_ends_like_an_uninterrupted_one(self):
        """Archive an issue and a draft, convert a draft and move a milestone."""
        self.add_change("delta-v1")
        self.entries.update({"alpha-v1": 'release = "v0.4.0"', "beta-v1": 'release = "later"',
                             "gamma-v1": 'release = "later"', "delta-v1": 'release = "v0.4.0"'})
        self.apply()
        before = copy.deepcopy(vars(self.hub))
        self.archive("alpha-v1")
        self.archive("gamma-v1")
        self.entries["beta-v1"] = 'release = "v0.5.0"'
        self.entries["delta-v1"] = 'release = "v0.5.0"'

        def again(**fault):
            self.hub = FakeGitHub()
            vars(self.hub).update(copy.deepcopy(before))
            self.hub.milestones[0]["dueOn"] = "2027-03-01T08:00:00Z"
            vars(self.hub).update(fault)
            self.apply(code=2 if fault else 0)
            self.hub.fail_at = self.hub.lose_at = None
            self.apply()
            self.assertEqual(self.apply()[1], [])
            return copy.deepcopy((self.hub.issues, self.hub.items, self.hub.milestones,
                                  self.hub.comments))
        whole = again()
        self.assertEqual(len(whole[3]), 1)
        first, last = len(before["writes"]), len(self.hub.writes)
        self.assertGreater(last - first, 10)
        for stop in range(first, last):
            for fault in ("fail_at", "lose_at"):
                with self.subTest(stop=stop - first, fault=fault):
                    self.assertEqual(again(**{fault: stop}), whole)

    def test_reports_are_printed_when_the_run_stops(self):
        for _ in range(2):
            self.hub.add_issue(TrustTests.MARK)
        self.run_tool("--apply")
        self.hub.views = []
        self.hub.fail_at = len(self.hub.writes)
        output, _ = self.apply(code=2)
        self.assertIn("STOP", output)
        self.assertIn("ATTENTION: alpha-v1: more than one issue", output)

    def test_ticked_task_updates_number_and_block(self):
        self.apply()
        path = self.openspec / "changes/alpha-v1/tasks.md"
        path.write_text(TASKS.replace("[ ] 1.2", "[X] 1.2"), encoding="utf-8")
        self.assertEqual(len(self.apply()[1]), 2)
        self.assertEqual(self.card("alpha-v1")["Tasks done"], 2)
        self.assertIn("**Tasks:** 2 of 3 done", self.hub.issues[0]["body"])

    def test_text_and_title_of_people_are_kept(self):
        self.apply()
        issue = self.hub.issues[0]
        issue["title"] = "Better name"
        issue["body"] = ("Above\r\n" + issue["body"].replace("\n", "\r\n") + "Below\r\n")
        self.assertEqual(self.apply()[1], [])
        self.entries["alpha-v1"] += ', note = "New note"'
        # Somebody writes more between the first read and the update.
        def late():
            issue["body"] += "Late\r\n"
            self.hub.before_body = None
        self.hub.before_body = late
        self.apply()
        self.assertTrue(issue["body"].startswith("Above\r\n<!--"))
        self.assertTrue(issue["body"].endswith("-->\r\nBelow\r\nLate\r\n"), issue["body"])
        self.assertIn("**Note:** New note", issue["body"])
        self.assertEqual(issue["title"], "Better name")

    def test_later_change_with_a_release_keeps_its_card(self):
        self.apply()
        card = self.hub.items[1]["id"]
        self.entries["beta-v1"] = 'release = "v0.5.0"'
        self.apply()
        self.assertEqual(len(self.hub.items), 2)
        self.assertEqual(self.hub.items[1]["id"], card)
        self.assertEqual(self.hub.issues[1]["milestone"]["title"], "v0.5.0")
        self.assertEqual(self.card("beta-v1")["Start date"], "2027-04-01")
        self.assertEqual(self.apply()[1], [])

    def test_issue_moved_to_later_stays_an_issue(self):
        self.apply()
        self.entries["alpha-v1"] = 'release = "later"'
        self.apply()
        self.assertEqual((len(self.hub.issues), len(self.hub.items)), (1, 2))
        self.assertIsNone(self.hub.issues[0]["milestone"])
        self.assertEqual(self.card("alpha-v1")["Release"], "Later")
        self.assertNotIn("Target date", self.card("alpha-v1"))

    def test_milestone_of_a_person_is_kept(self):
        self.apply()
        self.hub.issues[0]["milestone"] = {"number": 9, "title": "Mine"}
        output, writes = self.apply()
        self.assertIn("is in the milestone 'Mine'", output)
        self.assertEqual(writes, [])

    def test_new_release_date_moves_the_milestone(self):
        self.apply()
        self.hub.milestones[0]["dueOn"] = "2027-03-01T08:00:00Z"
        self.assertEqual(len(self.apply()[1]), 1)
        self.assertEqual(self.hub.milestones[0]["dueOn"][:10], "2027-03-31")

    def test_board_visit_status(self):
        self.entries["alpha-v1"] += ", needs_board = true"
        self.apply()
        self.assertEqual(self.card("alpha-v1")["Status"], "Needs board visit")
        self.assertEqual(self.card("alpha-v1")["Needs board"], "Yes")

    def test_options_of_people_and_their_ids_are_kept(self):
        self.hub.make_project("Demo Roadmap")
        status = self.hub.field("Status")
        status["options"].append({"id": "mine", "name": "On hold", "color": "RED",
                                  "description": "x"})
        before = {o["id"] for o in status["options"]}
        self.apply()
        names = {o["id"]: o["name"] for o in self.hub.field("Status")["options"]}
        self.assertLessEqual(before, names.keys())
        self.assertEqual(names["mine"], "On hold")
        self.assertEqual(sorted(names.values()),
                         ["Done", "In Progress", "Needs board visit", "On hold", "Planned"])


class ClosingTests(TestCase):
    def test_archived_change_is_closed_once(self):
        self.apply()
        self.archive("alpha-v1")
        self.archive("beta-v1")
        self.apply()
        issue = self.hub.issues[0]
        self.assertEqual(issue["state"], "CLOSED")
        self.assertIn("changes/archive/2027-02-03-alpha-v1", issue["body"])
        self.assertEqual([number for number, _ in self.hub.comments], [1])
        self.assertEqual(self.card("alpha-v1")["Status"], "Done")
        self.assertEqual(self.card("beta-v1")["Status"], "Done")
        self.assertEqual(self.apply()[1], [])

    def test_archived_change_without_an_issue_gets_none(self):
        self.archive("alpha-v1")
        self.apply()
        self.assertEqual(self.hub.issues, [])

    def test_archived_and_reopened_is_left_alone(self):
        for closed_by_a_person in (False, True):
            with self.subTest(closed_by_a_person=closed_by_a_person):
                self.hub = FakeGitHub()
                self.apply()
                if closed_by_a_person:
                    self.hub.issues[0]["state"] = "CLOSED"
                self.archive("alpha-v1")
                self.apply()
                self.assertEqual(len(self.hub.comments), not closed_by_a_person)
                self.assertEqual(self.card("alpha-v1")["Status"], "Done")
                self.assertEqual(self.apply()[1], [])
                self.hub.issues[0]["state"] = "OPEN"
                output, writes = self.apply()
                self.assertIn("somebody reopened issue 1", output)
                self.assertEqual(writes, [])
                (self.openspec / "changes/archive/2027-02-03-alpha-v1").rename(
                    self.openspec / "changes/alpha-v1")

    def test_issue_reopened_before_the_archive_is_closed(self):
        self.apply()
        self.hub.issues[0]["state"] = "CLOSED"
        self.assertIn("reopen the issue or archive", self.apply()[0])
        self.hub.issues[0]["state"] = "OPEN"
        self.apply()
        self.archive("alpha-v1")
        self.assertNotIn("ATTENTION", self.apply()[0])
        self.assertEqual(self.hub.issues[0]["state"], "CLOSED")
        self.assertEqual(self.card("alpha-v1")["Status"], "Done")

    def test_issue_closed_by_a_person_is_left_alone(self):
        self.apply()
        self.hub.issues[0]["state"] = "CLOSED"
        self.entries["alpha-v1"] = 'release = "v0.5.0"'
        output, writes = self.apply()
        self.assertIn("issue 1 is closed but the change is active", output)
        # Nothing but the new option would be possible, and it exists already.
        self.assertEqual(writes, [])

    def test_vanished_change_closes_nothing(self):
        self.apply()
        (self.openspec / "changes/alpha-v1").rename(self.openspec / "gone")
        output, writes = self.apply()
        self.assertIn("nothing was closed", output)
        self.assertEqual(writes, [])

    def test_archived_card_is_left_alone(self):
        self.apply()
        for item in self.hub.items:
            item["archived"] = True
            item["values"] = {}
        output, writes = self.apply()
        self.assertEqual(output.count("card is archived"), 2)
        self.assertEqual(writes, [])


class TrustTests(TestCase):
    MARK = "<!-- smallaios-roadmap:begin change=alpha-v1 -->\nx\n<!-- smallaios-roadmap:end -->\n"

    def test_marker_of_a_stranger_is_ignored(self):
        for role in ("NONE", "CONTRIBUTOR", "FIRST_TIME_CONTRIBUTOR"):
            self.hub = FakeGitHub()
            stranger = self.hub.add_issue(self.MARK, role=role, login="stranger")
            output, _ = self.apply()
            self.assertIn("issue 1: has our marker (alpha-v1) but its author", output)
            self.assertEqual(stranger["body"], self.MARK)
            self.assertEqual(len(self.hub.issues), 2)

    def test_own_issue_counts_without_a_role(self):
        self.hub.add_issue(self.MARK, role="NONE", login="runner")
        self.apply()
        self.assertEqual(len(self.hub.issues), 1)
        self.assertIn("A reason.", self.hub.issues[0]["body"])

    def test_issue_without_a_marker_is_never_touched(self):
        issue = self.hub.add_issue("Alpha (alpha-v1)")
        before = dict(issue)
        self.apply()
        self.assertEqual(issue, before)
        self.assertEqual(len(self.hub.issues), 2)

    def test_two_issues_or_a_damaged_block_skip_the_change(self):
        damaged = [self.MARK.replace("end -->", "end"), self.MARK + self.MARK]
        for bodies in ([self.MARK, self.MARK], *([body] for body in damaged)):
            self.hub = FakeGitHub()
            for body in bodies:
                self.hub.add_issue(body)
            output, _ = self.apply()
            self.assertIn("ATTENTION", output)
            self.assertEqual([issue["body"] for issue in self.hub.issues], bodies)
            self.assertIsNone(next((i for i in self.hub.items if i["body"] is None), None))


    def test_text_in_front_of_a_marker_is_kept(self):
        self.apply()
        for place in (self.hub.issues[0], self.hub.items[1]):
            place["body"] = "Note: " + place["body"]
        self.assertEqual(self.apply()[1], [])
        for name in ("alpha-v1", "beta-v1"):
            self.entries[name] += ', note = "New"'
        self.assertEqual(len(self.apply()[1]), 2)
        for place in (self.hub.issues[0], self.hub.items[1]):
            self.assertTrue(place["body"].startswith("Note: <!-- smallaios-roadmap:begin"))
            self.assertIn("**Note:** New", place["body"])

    def test_damaged_block_is_not_replaced_by_a_second_issue_or_card(self):
        def cut(first, last):
            return lambda body: "".join(body.splitlines(True)[first:last])
        edits = {
            "begin line deleted": cut(1, None),
            "both marker lines deleted": cut(1, -1),
            "begin line broken": lambda body: body.replace("v1 -->", "v1 ->", 1),
            "other id in the marker": lambda body: re.sub(r"change=\S+", "change=other-v1", body),
        }
        for name, edit in edits.items():
            for issue in (True, False):
                with self.subTest(name, issue=issue):
                    self.hub = FakeGitHub()
                    self.apply()
                    place = self.hub.issues[0] if issue else self.hub.items[1]
                    place["body"] = edit(place["body"])
                    output, writes = self.apply()
                    self.assertIn("the generated block is damaged", output)
                    self.assertIn("Skipped: ", output)
                    self.assertEqual(writes, [])

    def test_block_without_any_id_stops_all_creating(self):
        for issue in (True, False):
            with self.subTest(issue=issue):
                self.hub = FakeGitHub()
                self.apply()
                place = self.hub.issues[0] if issue else self.hub.items[1]
                place["body"] = "".join(place["body"].splitlines(True)[2:])
                self.entries["gamma-v1"] = 'release = "v0.4.0"'
                output, writes = self.apply()
                self.assertIn("creates no issue and no draft card", output)
                self.assertEqual(writes, [])
                self.entries["gamma-v1"] = 'release = "unassigned"'

    def test_deleting_the_whole_block_gives_the_issue_up(self):
        """This is how a person resolves two issues for one change."""
        self.hub.add_issue(self.MARK)
        self.hub.add_issue("Mine\n" + self.MARK)
        self.assertIn("delete the generated block", self.apply()[0])
        self.hub.issues[1]["body"] = "Mine\n"
        self.assertNotIn("ATTENTION", self.apply()[0])
        self.assertEqual(self.hub.issues[1]["body"], "Mine\n")
        self.assertEqual(len(self.hub.issues), 2)

    def test_synced_issue_counts_when_its_author_lost_the_role(self):
        self.apply()
        self.hub.issues[0].update(authorAssociation="NONE", author=None)
        output, writes = self.apply()
        self.assertNotIn("ATTENTION", output)
        self.assertEqual(writes, [])

    def test_card_that_no_sync_filled_in_gives_a_stranger_no_trust(self):
        self.hub.make_project("Demo Roadmap")
        stranger = self.hub.add_issue(self.MARK, role="NONE", login="stranger")
        self.hub.add_item(stranger["id"])
        self.assertIn("its author has no role", self.apply()[0])
        self.assertEqual(stranger["body"], self.MARK)


class StopTests(TestCase):
    def assert_stops(self, message, *args):
        self.assertIn(message, self.run_tool(*args, code=2))
        self.assertEqual(self.hub.writes, [])

    def test_missing_scope(self):
        self.hub.scopes = "repo, read:org"
        self.assert_stops("gh auth refresh -s project")
        self.hub.scopes = "repo, read:project"
        self.assert_stops("gh auth refresh -s project", "--apply")
        self.run_tool()

    def test_token_without_scope_list_is_tried(self):
        self.hub.scopes = None
        self.run_tool()

    def test_scope_error_from_graphql(self):
        def refuse(argv, stdin=""):
            if "--include" in argv:
                return 0, "HTTP/2.0 200 OK\n", ""
            return 1, '{"errors":[{"type":"INSUFFICIENT_SCOPES"}]}', "gh: no"
        self.hub.__class__ = type("Refusing", (FakeGitHub,), {
            "__call__": lambda _self, argv, stdin="": refuse(argv, stdin)})
        self.assert_stops("gh auth refresh -s project")

    def test_apply_needs_the_state_of_develop(self):
        self.hub.git_diff = 1
        self.assert_stops("differs from develop", "--apply")
        self.run_tool()
        self.hub.git_diff = 128
        self.assert_stops("git fetch origin", "--apply")
        self.hub.git_diff, self.hub.git_new = 0, "openspec/changes/new/proposal.md\n"
        self.assert_stops("differs from develop", "--apply")

    def test_invisible_project_is_not_created_again(self):
        self.hub.make_project("Demo Roadmap")
        self.hub.projects_shown = False
        self.project = "number = 7"
        self.assert_stops("not visible to this login", "--apply")

    def test_closed_project(self):
        self.hub.make_project("Demo Roadmap")["closed"] = True
        self.assert_stops("is closed", "--apply")

    def test_field_of_another_kind(self):
        self.hub.make_project("Demo Roadmap")
        self.hub.fields.append({"id": "X", "name": "Release", "dataType": "TEXT"})
        self.assertIn("another kind", self.run_tool(code=2))

    def test_dry_run_cannot_write(self):
        with self.assertRaises(ValueError):
            sync.GitHub(self.hub).write("POST", "x", {})
        with self.assertRaises(ValueError):
            sync.GitHub(self.hub).query(sync.CREATE_PROJECT)


class CheckTests(TestCase):
    def assert_fails(self, message):
        self.assertIn(message, self.run_tool("--check", code=1))
        self.assertEqual(self.hub.calls, [])

    def test_good_file(self):
        self.assertIn("all 3 active changes", self.run_tool("--check"))
        self.archive("alpha-v1")
        self.assertIn("all 2 active changes", self.run_tool("--check"))

    def test_problems(self):
        for name, entry, message in (
                ("alpha-v1", None, "alpha-v1: active change without an entry"),
                ("gone-v1", 'release = "later"', "neither active nor archived"),
                ("alpha-v1", 'release = "v9.9.9"', "release 'v9.9.9' is not defined"),
                ("alpha-v1", 'release = "later", x = 1', "unknown key 'x'"),
                ("alpha-v1", "note = 'x'", "'release' is missing"),
                ("alpha-v1", 'release = "later", needs_board = "yes"', "must be a bool"),
                ("alpha-v1", 'release = "later", blocked_by = [1]', "must hold change ids"),
                ("alpha-v1", 'release = "later", blocked_by = ["nope"]', "blocked by 'nope'"),
                ("alpha-v1", 'release = "later", blocked_by = ["alpha-v1"]', "no other change")):
            with self.subTest(message):
                entries = dict(self.entries)
                self.entries[name] = entry
                if entry is None:
                    del self.entries[name]
                self.assert_fails(message)
                self.entries = entries

    def test_broken_file_stops(self):
        self.project = "= ="
        self.assertIn("STOP: roadmap.toml", self.run_tool("--check", code=2))

    def test_wrong_release_and_project(self):
        self.project = 'extra = 1\n[[release]]\nname = "soon"\ndate = "x"'
        output = self.run_tool("--check", code=1)
        for message in ("unknown key 'extra'", "must look like v0.4.0",
                        "'date' must be a date", "'goal' is missing"):
            self.assertIn(message, output)

    def test_problem_blocks_a_sync(self):
        del self.entries["alpha-v1"]
        self.run_tool("--apply", code=1)
        self.assertEqual(self.hub.calls, [])


class TextTests(TestCase):
    def test_hostile_proposal(self):
        text = ("## Why\n\ncloses #1, fixes Org/repo#2, GH-3, #`4`, @some`one and a`@team/x` "
                "<!-- smallaios-roadmap:end -->\n<!-- smallaios-roadmap:begin change=beta-v1 --> "
                "[click](javascript:x) ![p](https://e.example/p.png) hthttps://tps://github.com/o/r/issues/5 "
                "<img src=x> https:x:////github.com/o/r/issues/6 www.e.example \u202e\u200b [ref]: x | y\n")
        (self.openspec / "changes/alpha-v1/proposal.md").write_text(text, encoding="utf-8")
        (self.openspec / "changes/alpha-v1/tasks.md").write_text(
            "## @team #7 <!-- smallaios-roadmap:end --> | x\n- [ ] a\n", encoding="utf-8")
        self.apply()
        body = self.hub.issues[0]["body"]
        ids, span = sync.marked(body)
        self.assertEqual(ids, ["alpha-v1"])
        self.assertEqual(body[span[1]:], "\n")
        inner = "\n".join(body.splitlines()[2:-1])
        for bad in ("@", "<", "://", "www.", "GH-3", "](", "\u202e", "\u200b"):
            self.assertNotIn(bad, inner)
        self.assertNotRegex(inner, r"#\d")
        self.assertNotRegex(inner, sync.TRACE)
        self.assertIn("closes no. 1", inner)
        self.assertIn("(at)team no. 7", inner)
        self.assertIn(r"\| x | 0 | 1 |", inner)

    def test_goal(self):
        for proposal, goal in (
                ("## Why\n\n> status\n\nReason\nmore.\n\nNext.", ("Why", "Reason\nmore.")),
                ("## Why\n\nReason\n## Summary\n\nShort\n", ("Summary", "Short")),
                ("", ("Summary", ""))):
            self.assertEqual(sync.proposal_goal(proposal), goal)

    def test_titles(self):
        for change_id, heading, title in (
                ("fpga-manager-v1", "# fpga-manager-v1", "FPGA manager (fpga-manager-v1)"),
                ("fpga-manager-v1", "# Proposal", "FPGA manager (fpga-manager-v1)"),
                ("gpu-cnsa2-on-orin-ga10b-v2", "", "GPU CNSA2 on Orin GA10B (gpu-cnsa2-on-orin-ga10b-v2)"),
                ("release-v0-3-0-readiness-v1", "", "Release v0.3.0 readiness (release-v0-3-0-readiness-v1)"),
                ("x-v1", "# Arc & [x] <T>", "Arc & [x] <T> (x-v1)"),
                ("x-v1", "# Closes #3, https:x:////e.example", "Closes no. 3, e.example (x-v1)"),
                ("x-v1", "# Proposal: Ask @me", "Ask (at)me (x-v1)")):
            self.assertEqual(sync.change_title(change_id, heading), title)

    def test_long_goal_is_cut_at_a_word(self):
        text = sync.harmless("word " * 500)
        self.assertLess(len(text), sync.GOAL_LIMIT + 5)
        self.assertTrue(text.endswith("word ..."))

    def test_checkboxes_like_the_openspec_cli(self):
        text = "- [ x] a\n* [X] b\n- [-] c\n- [] d\n- [link](x) e\n1. text\n"
        self.assertEqual(sync.task_groups(text), [("Tasks", 2, 4)])

    def test_show(self):
        output = self.run_tool("--show", "alpha-v1")
        self.assertIn("| 1. First \\| group | 1 | 2 |", output)
        self.assertEqual(self.hub.calls, [])


class CommandTests(TestCase):
    def test_real_process_gets_arguments_and_standard_input(self):
        """Run the script with a `gh` program in a PATH that holds nothing else."""
        self.run_tool("--check")
        programs = self.openspec.parent / "bin"
        programs.mkdir()
        gh = programs / "gh"
        gh.write_text(f"#!{sys.executable} -I\n" + """
import json, pathlib, sys
if "--include" in sys.argv:
    print("X-Oauth-Scopes: project")
else:
    log = pathlib.Path(__file__).with_name("log")
    log.write_text(json.dumps([sys.argv[1:], json.load(sys.stdin)]))
    sys.exit("refused\\x1b[2J")
""", encoding="utf-8")
        gh.chmod(0o755)
        result = subprocess.run(
            [sys.executable, "-I", str(SCRIPT), "--openspec", str(self.openspec)],
            capture_output=True, text=True, check=False,
            env={**os.environ, "PATH": str(programs)})
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("STOP: GitHub refused POST graphql: refused", result.stderr)
        self.assertNotIn("\x1b", result.stderr)
        argv, payload = json.loads((programs / "log").read_text(encoding="utf-8"))
        self.assertEqual(argv, ["api", "--hostname", "github.com", "--method", "POST",
                                "graphql", "--input", "-"])
        self.assertEqual(payload["query"], sync.VIEWER)


if __name__ == "__main__":
    unittest.main()
