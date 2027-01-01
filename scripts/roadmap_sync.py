#!/usr/bin/env python3
"""Show the OpenSpec changes as issues and cards in a GitHub project.

OpenSpec is the only source: this tool writes to GitHub and never reads a
plan back. openspec/roadmap.toml says which change belongs to which release.

    roadmap_sync.py --check       only check the roadmap file, no network
    roadmap_sync.py               print what a sync would do, write nothing
    roadmap_sync.py --offline     the same, as for an empty GitHub, no network
    roadmap_sync.py --show ID     print the title and text made for one change
    roadmap_sync.py --apply       write to GitHub

It never deletes anything, never reopens an issue and changes an issue only
between its own two markers. See docs/project-roadmap.md.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import dataclasses
import datetime
import json
import os
import pathlib
import re
import subprocess
import sys
import time
import tomllib
import unicodedata

ROOT = pathlib.Path(__file__).resolve().parents[1]
BRANCH = "develop"
LATER = "later"
UNASSIGNED = "unassigned"
CHANGE_ID = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
RELEASE_NAME = re.compile(r"v\d+\.\d+\.\d+")
ARCHIVED_DIR = re.compile(r"(\d{4}-\d{2}-\d{2})-(.+)")
CHECKBOX = re.compile(r"\s*(?:[-*+]|\d+[.)])\s+\[([^\]]{0,3})\](?:\s|$)")
FENCE = re.compile(r"\s{0,3}(```|~~~)")
ACRONYMS = set("""api ccsds cheri cnsa cnsa2 cpu dpu ecc fips fp8 fpga fs ga10b gpu hal llm mig mte
    npu numa onnx op otel pac pqc smmu tee tsn""".split())
NAMES = {"aarch64": "AArch64", "codeql": "CodeQL", "openspec": "OpenSpec", "orin": "Orin"}
GOAL_LIMIT = 700
PAUSE = 1.0  # GitHub asks for a second between requests that create content

# People edit around the markers, so they count anywhere in a line.
BEGIN = re.compile(r"<!-- smallaios-roadmap:begin change=([a-z0-9-]+) -->")
END_TEXT = "<!-- smallaios-roadmap:end -->"
END = re.compile(re.escape(END_TEXT))
# What is left of a damaged block: pieces of a marker, and the line below it.
TRACE = re.compile(r"smallaios-roadmap:(?:begin|end)")
TRACE_ID = re.compile(r"smallaios-roadmap:begin\s+change=([a-z0-9-]+)")
SOURCE_ID = re.compile(r"Generated from \[openspec/changes/"
                       r"(?:archive/\d{4}-\d{2}-\d{2}-)?([a-z0-9-]+)\]")
# Written in the same request that closes the issue, see Sync.sync_issue.
ARCHIVED_LINE = re.compile(r"^\*\*Archived:\*\* \d", re.M)

# Anyone can write an issue in a public repository, also one with our marker.
TRUSTED = {"OWNER", "MEMBER", "COLLABORATOR"}

STATUS = [("Planned", "GRAY"), ("In progress", "YELLOW"),
          ("Needs board visit", "ORANGE"), ("Done", "GREEN")]
FIELDS = {
    "Release": "SINGLE_SELECT",
    "Status": "SINGLE_SELECT",
    "Tasks done": "NUMBER",
    "Tasks total": "NUMBER",
    "Start date": "DATE",
    "Target date": "DATE",
    "Needs board": "SINGLE_SELECT",
}


class Stop(Exception):
    """The run cannot go on; the message says what to do."""


# --- OpenSpec -------------------------------------------------------------


@dataclasses.dataclass
class Change:
    id: str
    directory: pathlib.Path
    archived: str = ""  # date of the archive, empty for an active change
    title: str = ""
    goal: tuple = ("Summary", "")  # the heading in the proposal, and its text
    created: str = ""
    groups: list = dataclasses.field(default_factory=list)  # (name, done, total)

    @property
    def done(self):
        return sum(group[1] for group in self.groups)

    @property
    def total(self):
        return sum(group[2] for group in self.groups)


def read_text(path):
    return path.read_text(encoding="utf-8") if path.is_file() else ""


def task_groups(text):
    """Count the checkboxes below each `##` heading, as the openspec CLI does:
    only a box with an x is done, every other box is open."""
    groups, name, fenced = [], "Tasks", False
    for line in text.splitlines():
        if FENCE.match(line):
            fenced = not fenced
        if fenced:
            continue
        if line.startswith("## "):
            name = line[3:].strip()
            continue
        box = CHECKBOX.match(line)
        if box:
            if not groups or groups[-1][0] != name:
                groups.append([name, 0, 0])
            groups[-1][1] += box.group(1).strip().lower() == "x"
            groups[-1][2] += 1
    return [tuple(group) for group in groups]


def proposal_goal(text):
    """Return (heading, first paragraph) of the summary, or else of the reason."""
    for heading in ("Summary", "Why"):
        section = re.search(rf"^## {heading}[ \t]*\n(.*?)(?=^## |\Z)", text, re.M | re.S)
        for paragraph in re.split(r"\n\s*\n", section.group(1)) if section else []:
            paragraph = paragraph.strip()
            if paragraph and not paragraph.startswith((">", "#", "<!--", "|", "```")):
                return heading, paragraph
    return "Summary", ""


def change_title(change_id, proposal):
    heading = re.search(r"^# (.+)", proposal, re.M)
    title = re.sub(r"^Proposal\b[:\s]*", "", heading.group(1)) if heading else ""
    if not title or change_id.startswith(title.strip("` ").lower()):
        words = re.sub(r"-v\d+$", "", change_id)
        words = re.sub(r"\bv(\d+)-(\d+)-(\d+)\b", r"v\1.\2.\3", words).split("-")
        title = " ".join(word.upper() if word in ACRONYMS else NAMES.get(word, word)
                         for word in words)
        title = title[:1].upper() + title[1:]
    return f"{plain(title, 120)} ({change_id})"


def read_changes(openspec):
    """Return {id: Change}. An active change wins over an archived one."""
    found = {}
    changes = openspec / "changes"
    archive = changes / "archive"
    places = []
    if archive.is_dir():
        for entry in sorted(archive.iterdir()):
            name = ARCHIVED_DIR.fullmatch(entry.name)
            if name and entry.is_dir():
                places.append((name.group(2), entry, name.group(1)))
    for entry in sorted(changes.iterdir()):
        if entry.is_dir() and entry.name != "archive":
            places.append((entry.name, entry, ""))
    for change_id, directory, archived in places:
        proposal = read_text(directory / "proposal.md")
        created = re.search(r"^created:\s*[\"']?(\d{4}-\d{2}-\d{2})",
                            read_text(directory / ".openspec.yaml"), re.M)
        found[change_id] = Change(
            id=change_id, directory=directory, archived=archived,
            title=change_title(change_id, proposal), goal=proposal_goal(proposal),
            created=created.group(1) if created else "",
            groups=task_groups(read_text(directory / "tasks.md")),
        )
    return found


# --- The roadmap file -----------------------------------------------------


@dataclasses.dataclass
class Roadmap:
    owner: str = ""
    title: str = ""
    repository: str = ""
    number: int = 0
    releases: dict = dataclasses.field(default_factory=dict)
    entries: dict = dataclasses.field(default_factory=dict)


def load_roadmap(path):
    """Return the roadmap and a list of problems with its form."""
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise Stop(f"{path.name}: {error}") from error
    problems = []

    def table(value, where, required, optional=()):
        """Check the keys and types of one table."""
        if not isinstance(value, dict):
            problems.append(f"{where}: must be a table")
            return {}
        kinds = {**dict(required), **dict(optional)}
        for key in value:
            if key not in kinds:
                problems.append(f"{where}: unknown key {key!r}")
        good = {}
        for key, kind in kinds.items():
            if key not in value:
                if key in dict(required):
                    problems.append(f"{where}: {key!r} is missing")
            elif type(value[key]) is not kind:
                problems.append(f"{where}: {key!r} must be a {kind.__name__}")
            else:
                good[key] = value[key]
        return good

    for key in data:
        if key not in ("project", "release", "changes"):
            problems.append(f"unknown key {key!r}")
    roadmap = Roadmap()
    project = table(data.get("project"), "[project]",
                    {"owner": str, "title": str, "repository": str}, {"number": int})
    for key, value in project.items():
        setattr(roadmap, key, value)
    if roadmap.owner and not re.fullmatch(r"[A-Za-z0-9-]+", roadmap.owner):
        problems.append("[project]: 'owner' is not an organization name")
    if roadmap.repository and not re.fullmatch(
            r"[A-Za-z0-9-]+/(?!\.{1,2}$)[A-Za-z0-9._-]+", roadmap.repository):
        problems.append("[project]: 'repository' must be OWNER/NAME")

    releases = data.get("release", [])
    if not isinstance(releases, list):
        problems.append("[[release]]: must be a list of tables")
        releases = []
    for value in releases:
        release = table(value, "[[release]]",
                        {"name": str, "date": datetime.date, "goal": str},
                        {"start": datetime.date})
        name = release.get("name", "")
        if name and not RELEASE_NAME.fullmatch(name):
            problems.append(f"release {name!r}: the name must look like v0.4.0")
        if name in roadmap.releases:
            problems.append(f"release {name!r}: listed twice")
        if {"start", "date"} <= release.keys() and release["start"] > release["date"]:
            problems.append(f"release {name!r}: starts after its date")
        if {"name", "date", "goal"} <= release.keys():
            roadmap.releases[name] = release

    changes = data.get("changes", {})
    if not isinstance(changes, dict):
        problems.append("[changes]: must be a table")
        changes = {}
    for change_id, value in changes.items():
        entry = table(value, change_id, {"release": str},
                      {"needs_board": bool, "blocked_by": list, "note": str})
        release = entry.get("release", "")
        if release and release not in (LATER, UNASSIGNED) and release not in roadmap.releases:
            problems.append(f"{change_id}: release {release!r} is not defined")
        if not all(isinstance(item, str) for item in entry.get("blocked_by", [])):
            problems.append(f"{change_id}: 'blocked_by' must hold change ids")
            entry["blocked_by"] = []
        roadmap.entries[change_id] = entry
    return roadmap, problems


def compare(roadmap, changes):
    """Return (problems, vanished): what is wrong between file and directories."""
    problems = []
    for change in changes.values():
        if change.archived:
            continue
        if not CHANGE_ID.fullmatch(change.id):
            problems.append(f"{change.id!r}: not a valid change id")
        elif change.id not in roadmap.entries:
            problems.append(f"{change.id}: active change without an entry in roadmap.toml; "
                            f'add {change.id} = {{ release = "{UNASSIGNED}" }}')
    for change_id, entry in roadmap.entries.items():
        for blocker in entry.get("blocked_by", []):
            if blocker not in changes or blocker == change_id:
                problems.append(f"{change_id}: blocked by {blocker!r}, which is no other change")
    vanished = [change_id for change_id in roadmap.entries if change_id not in changes]
    return problems, vanished


# --- Text for GitHub ------------------------------------------------------


def plain(text, limit):
    """Turn untrusted Markdown into one line without a mention, link or reference
    to an issue. GitHub shows titles as plain text, so this is enough for them.

    "closes #12" stays readable but does nothing. Deletions come first: a later
    step must not see something that a deletion put together.
    """
    text = re.sub(r"\s+", " ", text)
    text = "".join(c for c in text if unicodedata.category(c) not in ("Cc", "Cf", "Cs"))
    text = re.sub(r"!?\[([^\[\]]*)\]\([^()]*\)", r"\1", text)
    text = re.sub(r"[`*\\]", "", text)
    while "://" in text:  # a deletion can join the parts of a new one
        text = re.sub(r"\w*://", "", text)
    text = text.strip()
    if len(text) > limit:
        text = text[:limit].rsplit(" ", 1)[0].rstrip(" ,;:") + " ..."
    text = re.sub(r"www\.", "www ", text, flags=re.I)
    text = re.sub(r"\bGH-(?=\d)", "GH ", text, flags=re.I)
    text = re.sub(r"#(?=\d)", "no. ", text)
    return text.replace("@", "(at)")


def harmless(text, limit=GOAL_LIMIT):
    """The same for the text of an issue: also no HTML, no marker, no Markdown."""
    text = plain(text, limit)
    text = text.replace("smallaios-roadmap:", "smallaios-roadmap ")  # see TRACE
    text = text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    return re.sub(r"([\[\]|])", r"\\\1", text)


def block(change, entry, roadmap):
    """The generated part of an issue or draft card, from marker to marker."""
    path = change.directory.name
    if change.archived:
        path = f"archive/{path}"
    url = f"https://github.com/{roadmap.repository}/tree/{BRANCH}/openspec/changes/{path}"
    release = entry.get("release", UNASSIGNED)
    if release in roadmap.releases:
        plan = f"{release}, planned for {roadmap.releases[release]['date']}"
    else:
        plan = {LATER: "later, no release yet"}.get(release, "not decided")
    lines = [
        f"<!-- smallaios-roadmap:begin change={change.id} -->",
        f"_Generated from [openspec/changes/{path}]({url}). The next sync overwrites "
        "changes to this part; text below it is kept._",
        "",
        f"**{change.goal[0]}:** {harmless(change.goal[1]) or 'not written yet'}",
        "",
        f"**Release:** {plan}",
    ]
    if change.archived:
        lines += ["", f"**Archived:** {change.archived}"]
    if entry.get("needs_board"):
        lines += ["", "**Needs the board:** yes"]
    if entry.get("blocked_by"):
        lines += ["", "**Blocked by:** " + ", ".join(f"`{x}`" for x in entry["blocked_by"])]
    if entry.get("note"):
        lines += ["", f"**Note:** {harmless(entry['note'])}"]
    if change.total:
        lines += ["", f"**Tasks:** {change.done} of {change.total} done", "",
                  "| Group | Done | Total |", "|---|---|---|"]
        lines += [f"| {harmless(name, 120)} | {done} | {total} |"
                  for name, done, total in change.groups]
    else:
        lines += ["", "**Tasks:** not written yet"]
    return "\n".join(lines + [END_TEXT])


def marked(body):
    """Return (change ids, span) of our block; span is None if it is damaged.

    The ids of a damaged block come from whatever is left of it.
    """
    begins = list(BEGIN.finditer(body))
    ends = list(END.finditer(body))
    span = None
    if len(begins) == len(ends) == 1 and begins[0].end() < ends[0].start():
        span = begins[0].start(), ends[0].end()
    part = body[slice(*span)] if span else body
    ids = sorted({*TRACE_ID.findall(part), *SOURCE_ID.findall(part)})
    return ids, span if len(ids) == 1 else None


def replace_block(body, new):
    """Return the body with the new block, or None if nothing changes."""
    _, span = marked(body)
    if span is None:
        raise Stop("an issue lost its markers during the run; run again")
    old = body[span[0]:span[1]]
    # The web editor of GitHub saves CRLF line ends.
    if old.replace("\r\n", "\n") == new:
        return None
    return body[:span[0]] + new + body[span[1]:]


def fields_for(change, entry, roadmap):
    """The value of every project field; None means empty."""
    release = roadmap.releases.get(entry.get("release"))
    board = bool(entry.get("needs_board"))
    if change.archived:
        status = "Done"
    elif not change.done:
        status = "Planned"
    elif board and change.done < change.total:
        status = "Needs board visit"
    else:
        status = "In progress"
    start = target = None
    if release:
        target = str(release["date"])
        start = str(release.get("start", "")) or change.created
        start = start if start and start <= target else None
    name = {LATER: "Later", UNASSIGNED: None}.get(entry.get("release"), entry.get("release"))
    return {"Release": name, "Status": status, "Tasks done": change.done,
            "Tasks total": change.total, "Start date": start, "Target date": target,
            "Needs board": "Yes" if board else "No"}


# --- GitHub ---------------------------------------------------------------


def run_command(argv, stdin=""):
    """Run a program without a shell; return (exit code, output, errors)."""
    environment = {**os.environ, "GH_PROMPT_DISABLED": "1", "GH_NO_UPDATE_NOTIFIER": "1"}
    try:
        result = subprocess.run(argv, input=stdin, capture_output=True, text=True,
                                encoding="utf-8", check=False, timeout=120, cwd=ROOT,
                                env=environment)
    except FileNotFoundError as error:
        raise Stop(f"{argv[0]} is not installed") from error
    except subprocess.TimeoutExpired as error:
        raise Stop(f"{argv[0]} gave no answer within two minutes; run again") from error
    return result.returncode, result.stdout, result.stderr


SCOPE_HELP = "the login of gh lacks the project scope. Run: gh auth refresh -s project"

VIEWER = "query Viewer { viewer { login } }"
PROJECTS = """query Projects($owner: String!, $after: String) {
  organization(login: $owner) { projectsV2(first: 100, after: $after) {
    nodes { id number title closed public }
    pageInfo { hasNextPage endCursor } } } }"""
OWNER = "query Owner($owner: String!) { organization(login: $owner) { id } }"
REPOSITORY = """query Repository($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) { id ref(qualifiedName: "refs/heads/%s") {
    target { oid } } } }""" % BRANCH
ISSUES = """query Issues($owner: String!, $name: String!, $after: String) {
  repository(owner: $owner, name: $name) { issues(first: 100, after: $after) {
    nodes { id number body state authorAssociation author { login }
      milestone { number title } }
    pageInfo { hasNextPage endCursor } } } }"""
MILESTONES = """query Milestones($owner: String!, $name: String!, $after: String) {
  repository(owner: $owner, name: $name) { milestones(first: 100, after: $after) {
    nodes { number title dueOn } pageInfo { hasNextPage endCursor } } } }"""
FIELD_PARTS = """... on ProjectV2FieldCommon { id databaseId name dataType isIssueField }
    ... on ProjectV2SingleSelectField { options { id name color description } }"""
PROJECT_FIELDS = """query Fields($id: ID!, $after: String) {
  node(id: $id) { ... on ProjectV2 { fields(first: 100, after: $after) {
    nodes { %s }
    pageInfo { hasNextPage endCursor } } } } }""" % FIELD_PARTS
VIEWS = """query Views($id: ID!, $after: String) {
  node(id: $id) { ... on ProjectV2 { views(first: 100, after: $after) {
    nodes { name } pageInfo { hasNextPage endCursor } } } } }"""
ITEMS = """query Items($id: ID!, $after: String) {
  node(id: $id) { ... on ProjectV2 {
    items(first: 50, after: $after, archivedStates: [ARCHIVED, NOT_ARCHIVED]) {
    nodes { id isArchived
      content { ... on Issue { id } ... on DraftIssue { id body } }
      fieldValues(first: 50) { nodes {
        ... on ProjectV2ItemFieldSingleSelectValue { name
          field { ... on ProjectV2FieldCommon { name } } }
        ... on ProjectV2ItemFieldNumberValue { number
          field { ... on ProjectV2FieldCommon { name } } }
        ... on ProjectV2ItemFieldDateValue { date
          field { ... on ProjectV2FieldCommon { name } } } } } }
    pageInfo { hasNextPage endCursor } } } } }"""
BODY = """query Body($id: ID!) { node(id: $id) {
  ... on Issue { body } ... on DraftIssue { body } } }"""
COMMENTS = """query Comments($id: ID!) { node(id: $id) {
  ... on Issue { comments(last: 100) { nodes { body } } } } }"""

CREATE_PROJECT = """mutation CreateProject($input: CreateProjectV2Input!) {
  createProjectV2(input: $input) { projectV2 { id number title closed public } } }"""
CREATE_FIELD = """mutation CreateField($input: CreateProjectV2FieldInput!) {
  createProjectV2Field(input: $input) { projectV2Field { %s } } }""" % FIELD_PARTS
UPDATE_FIELD = """mutation UpdateField($input: UpdateProjectV2FieldInput!) {
  updateProjectV2Field(input: $input) { projectV2Field { %s } } }""" % FIELD_PARTS
ADD_ITEM = """mutation AddItem($input: AddProjectV2ItemByIdInput!) {
  addProjectV2ItemById(input: $input) { item { id } } }"""
ADD_DRAFT = """mutation AddDraft($input: AddProjectV2DraftIssueInput!) {
  addProjectV2DraftIssue(input: $input) { projectItem { id } } }"""
UPDATE_DRAFT = """mutation UpdateDraft($input: UpdateProjectV2DraftIssueInput!) {
  updateProjectV2DraftIssue(input: $input) { draftIssue { id } } }"""
CONVERT_DRAFT = """mutation ConvertDraft($input: ConvertProjectV2DraftIssueItemToIssueInput!) {
  convertProjectV2DraftIssueItemToIssue(input: $input) { item { id
    content { ... on Issue { id number } } } } }"""
SET_VALUE = """mutation SetValue($input: UpdateProjectV2ItemFieldValueInput!) {
  updateProjectV2ItemFieldValue(input: $input) { projectV2Item { id } } }"""
CLEAR_VALUE = """mutation ClearValue($input: ClearProjectV2ItemFieldValueInput!) {
  clearProjectV2ItemFieldValue(input: $input) { projectV2Item { id } } }"""


class GitHub:
    """All requests. Reading and writing are separate methods, and writing
    works only when the run was started with --apply."""

    def __init__(self, run=run_command, apply=False, pause=PAUSE):
        self.run, self.apply, self.pause = run, apply, pause
        self.writes = 0

    def _api(self, method, path, payload=None, headers=()):
        argv = ["gh", "api", "--hostname", "github.com", "--method", method]
        for header in headers:
            argv += ["--header", header]
        argv.append(path)
        if payload is not None:
            argv += ["--input", "-"]
        code, output, errors = self.run(argv, "" if payload is None else json.dumps(payload))
        if code:
            text = printable(f"{errors} {output}")
            if "INSUFFICIENT_SCOPES" in text or "required scopes" in text:
                raise Stop(SCOPE_HELP)
            raise Stop(f"GitHub refused {method} {path}: {text[:600]}")
        return output

    def scopes(self):
        """The scopes of the login, or None for a kind of token that has none."""
        code, head, errors = self.run(
            ["gh", "api", "--hostname", "github.com", "--include", "--silent", "user"], "")
        if code:
            raise Stop(f"gh: {printable(errors)[:300]}")
        found = re.search(r"^x-oauth-scopes:(.*)$", head, re.I | re.M)
        return {scope.strip() for scope in found.group(1).split(",")} if found else None

    def query(self, text, **variables):
        if not text.startswith("query "):
            raise ValueError("not a reading request")
        return json.loads(self._api("POST", "graphql",
                                    {"query": text, "variables": variables}))["data"]

    def pages(self, text, *path, **variables):
        """Return all nodes of a list, over all pages."""
        nodes, after = [], None
        while True:
            data = self.query(text, after=after, **variables)
            for key in path:
                data = data.get(key) if data else None
            if data is None:
                raise Stop(f"GitHub does not show {path[0]} {sorted(variables.values())}; "
                           "check the name and the rights of the login")
            nodes += data["nodes"]
            if not data["pageInfo"]["hasNextPage"]:
                return nodes
            after = data["pageInfo"]["endCursor"]

    def write(self, method, path, payload, headers=()):
        if not self.apply:
            raise ValueError("a dry run must not write")
        if self.writes:
            time.sleep(self.pause)
        self.writes += 1
        output = self._api(method, path, payload, headers)
        return json.loads(output) if output.strip() else {}

    def mutate(self, text, **values):
        return self.write("POST", "graphql", {"query": text, "variables": {"input": values}})["data"]


class NoGitHub:
    """An empty GitHub, for a preview without network."""

    apply = False
    writes = 0


# --- The sync -------------------------------------------------------------


def printable(text):
    """Keep text from GitHub from sending control characters to the terminal."""
    return "".join(c if c.isprintable() else " " for c in str(text)).strip()


class Sync:
    def __init__(self, github, roadmap, changes, offline=False, out=print):
        self.github, self.roadmap, self.changes = github, roadmap, changes
        self.offline, self.out = offline, out
        self.owner, self.name = roadmap.repository.split("/")
        self.actions, self.reports = 0, []
        self.project, self.fields, self.views = None, {}, set()
        self.issues, self.cards, self.drafts, self.milestones = {}, {}, {}, {}
        self.skip, self.repository_id = set(), None
        self.lost = False  # a damaged block may belong to any change

    def do(self, text, write):
        """Every write passes here. A dry run prints it and goes on."""
        self.actions += 1
        self.out(("" if self.github.apply else "would ") + printable(text))
        return write() if self.github.apply else None

    def report(self, text):
        self.reports.append(printable(text))

    # Reading

    def read(self):
        if self.offline:
            return
        login = self.github.query(VIEWER)["viewer"]["login"]
        repository = self.github.query(REPOSITORY, owner=self.owner, name=self.name)["repository"]
        if not repository:
            raise Stop(f"GitHub does not show the repository {self.roadmap.repository}")
        self.repository_id = repository["id"]
        if self.github.apply:
            self.require_branch_state(repository)
        self.find_project()
        where = {"owner": self.owner, "name": self.name}
        self.milestones = {node["title"]: node for node in self.github.pages(
            MILESTONES, "repository", "milestones", **where)}
        if self.project:
            self.read_project()
        self.find_issues(self.github.pages(ISSUES, "repository", "issues", **where), login)

    def require_branch_state(self, repository):
        """Publish only what is merged: openspec/ as on the head of develop."""
        head = repository["ref"]["target"]["oid"] if repository["ref"] else ""
        if not re.fullmatch(r"[0-9a-f]{40,64}", head):
            raise Stop(f"the repository has no branch {BRANCH}")
        code, _, _ = self.github.run(["git", "diff", "--quiet", head, "--", "openspec"], "")
        if code > 1:
            raise Stop(f"this checkout does not have the head of {BRANCH}; run: git fetch origin")
        status, new, _ = self.github.run(
            ["git", "ls-files", "--others", "--exclude-standard", "--", "openspec"], "")
        if code or status or new.strip():
            raise Stop(f"openspec/ differs from {BRANCH} on GitHub. A sync publishes only merged "
                       f"plans; run it from an up-to-date, clean checkout of {BRANCH}")

    def find_project(self):
        projects = self.github.pages(PROJECTS, "organization", "projectsV2",
                                     owner=self.roadmap.owner)
        if self.roadmap.number:
            found = [p for p in projects if p["number"] == self.roadmap.number]
            if not found:
                raise Stop(f"project {self.roadmap.number} of {self.roadmap.owner} is not "
                           "visible to this login; no second one is created")
        else:
            found = [p for p in projects if p["title"] == self.roadmap.title]
        if len(found) > 1:
            raise Stop(f"{len(found)} projects are named {self.roadmap.title!r}; "
                       "put the number of the right one into roadmap.toml")
        if found and found[0]["closed"]:
            raise Stop(f"project {found[0]['number']} is closed; reopen it on GitHub first")
        self.project = found[0] if found else None

    def damaged(self, where, ids):
        text = f"{where}: the generated block is damaged; repair its two marker lines. "
        if self.changes.keys() & set(ids):
            self.report(f"{text}Skipped: {', '.join(ids)}")
        else:
            self.report(f"{text}It does not say which change it belongs to, so this run "
                        "creates no issue and no draft card")
            self.lost = True
        self.skip.update(ids)

    def trusted(self, node, login):
        """Written by somebody with a role or by this login, or synced before:
        the author may have left since. A card alone is not enough, a project
        can add every new issue by itself; only a sync fills in the numbers."""
        card = self.cards.get(node["id"])
        return (node["authorAssociation"] in TRUSTED
                or (node["author"] or {}).get("login") == login
                or card is not None and card["values"].get("Tasks total") is not None)

    def find_issues(self, nodes, login):
        seen = {}
        for node in nodes:
            body = node["body"] or ""
            ids, span = marked(body)
            if not ids and not TRACE.search(body):
                continue
            number = node["number"]
            if not self.trusted(node, login):
                self.report(f"issue {number}: has our marker ({', '.join(ids) or 'damaged'}) but "
                            "its author has no role in the repository; ignored")
                continue
            for change_id in ids:
                seen.setdefault(change_id, []).append(node)
            if span is None:
                self.damaged(f"issue {number}", ids)
        for change_id, found in seen.items():
            if len(found) > 1:
                numbers = ", ".join(str(node["number"]) for node in found)
                self.report(f"{change_id}: more than one issue has its marker ({numbers}); "
                            "delete the generated block, with both markers, from all but one. "
                            "Skipped")
                self.skip.add(change_id)
            self.issues[change_id] = found[0]

    def read_project(self):
        node = self.project["id"]
        self.fields = {f["name"]: f for f in self.github.pages(
            PROJECT_FIELDS, "node", "fields", id=node)}
        self.views = {v["name"] for v in self.github.pages(VIEWS, "node", "views", id=node)}
        for item in self.github.pages(ITEMS, "node", "items", id=node):
            content = item["content"] or {}
            values = {}
            for value in item["fieldValues"]["nodes"]:
                if value and value.get("field"):
                    values[value["field"]["name"]] = next(
                        value[key] for key in ("name", "number", "date") if key in value)
            card = {"id": item["id"], "archived": item["isArchived"], "values": values,
                    "content": content.get("id"), "body": content.get("body")}
            if card["body"] is None:
                self.cards[card["content"]] = card
                continue
            ids, span = marked(card["body"])
            if span is None and (ids or TRACE.search(card["body"])):
                self.damaged(f"draft card {item['id']}", ids)
            for change_id in ids:
                if change_id in self.drafts:
                    self.report(f"{change_id}: more than one draft card has its marker; skipped")
                    self.skip.add(change_id)
                self.drafts[change_id] = card

    # Writing

    def ensure_project(self):
        if self.project:
            return
        title = self.roadmap.title

        def create():
            owner = self.github.query(OWNER, owner=self.roadmap.owner)["organization"]["id"]
            project = self.github.mutate(CREATE_PROJECT, ownerId=owner, title=title)[
                "createProjectV2"]["projectV2"]
            if project["public"]:
                raise Stop(f"GitHub made project {project['number']} public; make it private "
                           "in its settings, then run again")
            return project
        self.project = self.do(f"create the private project {title!r} in {self.roadmap.owner}",
                               create)
        if self.project:
            self.read_project()
        else:  # what GitHub puts into a new project
            self.fields = {"Status": {"name": "Status", "dataType": "SINGLE_SELECT", "options": [
                {"id": name, "name": name, "color": "GRAY", "description": ""}
                for name in ("Todo", "In Progress", "Done")]}}

    def ensure_fields(self):
        wanted = {
            "Status": STATUS,
            "Release": [(name, "BLUE") for name in self.roadmap.releases] + [("Later", "GRAY")],
            "Needs board": [("Yes", "ORANGE"), ("No", "GRAY")],
        }
        for name, kind in FIELDS.items():
            new = [{"name": option, "color": color, "description": ""}
                   for option, color in wanted.get(name, [])]
            field = self.fields.get(name)
            if field is None:
                values = {"dataType": kind, "name": name}
                if new:
                    values["singleSelectOptions"] = new
                made = self.do(f"create the field {name!r}", lambda values=values: self.github.mutate(
                    CREATE_FIELD, projectId=self.project["id"], **values)[
                        "createProjectV2Field"]["projectV2Field"])
                self.fields[name] = made or {"name": name, "options": new}
                continue
            if field["dataType"] != kind or field.get("isIssueField"):
                raise Stop(f"the project has a field {name!r} of another kind; rename it there")
            if kind != "SINGLE_SELECT":
                continue
            # GitHub replaces the whole list. Keep every option and its id,
            # otherwise cards lose their value.
            options = [dict(option) for option in field["options"]]
            have = {option["name"].casefold() for option in options}
            renamed = False
            if name == "Status" and "planned" not in have:
                for option in options:
                    if option["name"].casefold() == "todo":
                        option["name"], renamed = "Planned", True
                        have.add("planned")
            missing = [option for option in new if option["name"].casefold() not in have]
            if not missing and not renamed:
                continue
            text = ", ".join(option["name"] for option in missing)
            what = " and ".join(["rename 'Todo' to 'Planned'"] * renamed + [f"add {text}"] * bool(text))
            keep = [{key: option[key] for key in ("id", "name", "color", "description")}
                    for option in options] + missing
            made = self.do(f"in the field {name!r}: {what}",
                           lambda field=field, keep=keep: self.github.mutate(
                               UPDATE_FIELD, fieldId=field["id"], singleSelectOptions=keep)[
                                   "updateProjectV2Field"]["projectV2Field"])
            self.fields[name] = made or {**field, "options": keep}

    def ensure_milestone(self, name):
        """Return the number of the milestone of a release, None in a dry run."""
        release = self.roadmap.releases[name]
        # Noon, so that the day is the same in every time zone GitHub may use.
        due = f"{release['date']}T12:00:00Z"
        path = f"repos/{self.roadmap.repository}/milestones"
        known = self.milestones.get(name)
        if known is None:
            made = self.do(f"create the milestone {name}, due {release['date']}",
                           lambda: self.github.write("POST", path, {
                               "title": name, "due_on": due,
                               "description": harmless(release["goal"])}))
            known = self.milestones[name] = {"number": (made or {}).get("number"), "dueOn": due}
        elif (known["dueOn"] or "")[:10] != str(release["date"]):
            self.do(f"move the milestone {name} to {release['date']}",
                    lambda: self.github.write("PATCH", f"{path}/{known['number']}", {"due_on": due}))
            known["dueOn"] = due
        return known["number"]

    def update_body(self, change, node_id, body, new, what, write):
        if replace_block(body, new) is None:
            return

        def update():
            # Somebody may have written below the block since the first read.
            current = self.github.query(BODY, id=node_id)["node"]["body"]
            fresh = replace_block(current, new)
            if fresh is not None:
                write(fresh)
        self.do(f"{change.id}: update the block in {what}", update)

    def sync_change(self, change, entry):
        new = block(change, entry, self.roadmap)
        release = entry.get("release", UNASSIGNED)
        issue, draft = self.issues.get(change.id), self.drafts.get(change.id)
        card = None
        if issue:
            if draft:
                self.report(f"{change.id}: has an issue and also a draft card; "
                            "delete the draft by hand")
            card = self.cards.get(issue["id"])
            if not self.sync_issue(change, release, issue, new):
                return
        elif draft:
            card = draft
            if draft["archived"]:
                self.report(f"{change.id}: its card is archived in the project; left alone")
                return
            self.update_body(change, draft["content"], draft["body"], new, "the draft card",
                             lambda body: self.github.mutate(
                                 UPDATE_DRAFT, draftIssueId=draft["content"], body=body))
            if release in self.roadmap.releases and not change.archived:
                made = self.do(f"{change.id}: convert the draft card to an issue",
                               lambda: self.github.mutate(
                                   CONVERT_DRAFT, itemId=draft["id"], repositoryId=self.repository_id)[
                                       "convertProjectV2DraftIssueItemToIssue"]["item"])
                self.set_milestone(change, release, {
                    "number": made["content"]["number"] if made else None, "milestone": None})
        elif change.archived or release == UNASSIGNED or self.lost:
            return
        elif release == LATER:
            made = self.do(f"{change.id}: create a draft card", lambda: self.github.mutate(
                ADD_DRAFT, projectId=self.project["id"], title=change.title, body=new + "\n")[
                    "addProjectV2DraftIssue"]["projectItem"])
            card = {"id": made["id"] if made else None, "archived": False, "values": {}}
        else:
            milestone = self.ensure_milestone(release)
            made = self.do(f"{change.id}: create an issue in {release}", lambda: self.github.write(
                "POST", f"repos/{self.roadmap.repository}/issues",
                {"title": change.title, "body": new + "\n", "milestone": milestone}))
            issue = {"id": made["node_id"] if made else None}
        if card is None:
            made = self.do(f"{change.id}: add the issue to the project", lambda: self.github.mutate(
                ADD_ITEM, projectId=self.project["id"], contentId=issue["id"])[
                    "addProjectV2ItemById"]["item"])
            card = {"id": made["id"] if made else None, "archived": False, "values": {}}
        if card["archived"]:
            self.report(f"{change.id}: its card is archived in the project; left alone")
            return
        self.set_values(change, card, fields_for(change, entry, self.roadmap))

    def sync_issue(self, change, release, issue, new):
        """Update an issue. Return False if its card must be left alone too."""
        number = issue["number"]
        path = f"repos/{self.roadmap.repository}/issues/{number}"
        # A block with the archive date means that the sync closed this issue
        # for the archive, or found it closed then. Whoever opens it later wins.
        _, span = marked(issue["body"])
        settled = ARCHIVED_LINE.search(issue["body"][slice(*span)])

        def update():
            self.update_body(change, issue["id"], issue["body"], new, f"issue {number}",
                             lambda body: self.github.write("PATCH", path, {"body": body}))
        if issue["state"] == "CLOSED":
            if not change.archived:
                self.report(f"{change.id}: issue {number} is closed but the change is active; "
                            "reopen the issue or archive the change")
            elif not settled:
                update()
            return bool(change.archived)
        if change.archived and settled:
            self.report(f"{change.id}: is archived, but somebody reopened issue {number}; left alone")
            return False
        self.set_milestone(change, release, issue)
        if change.archived:
            self.close_issue(change, issue, new, path)
        else:
            update()
        return True

    def close_issue(self, change, issue, new, path):
        text = (f"The OpenSpec change `{change.id}` was archived on {change.archived}. "
                "Closed by the roadmap sync.")

        def comment():
            # An earlier run may have broken off after the comment.
            comments = self.github.query(COMMENTS, id=issue["id"])["node"]["comments"]["nodes"]
            if text not in (node["body"].strip() for node in comments):
                self.github.write("POST", f"{path}/comments", {"body": text})

        def close():
            # One request, so that the archive date is never in an issue that
            # the sync has still to close.
            current = self.github.query(BODY, id=issue["id"])["node"]["body"]
            self.github.write("PATCH", path, {"body": replace_block(current, new) or current,
                                              "state": "closed", "state_reason": "completed"})
        self.do(f"{change.id}: comment on issue {issue['number']}", comment)
        self.do(f"{change.id}: update the block in issue {issue['number']} and close it", close)

    def set_milestone(self, change, release, issue):
        current = (issue["milestone"] or {}).get("title")
        wanted = release if release in self.roadmap.releases else None
        if wanted:
            number = self.ensure_milestone(wanted)
        if current == wanted:
            return
        if current and current not in self.roadmap.releases:
            self.report(f"{change.id}: issue {issue['number']} is in the milestone {current!r}, "
                        "which roadmap.toml does not know; left alone")
            return
        self.do(f"{change.id}: set the milestone to {wanted or 'none'}", lambda: self.github.write(
            "PATCH", f"repos/{self.roadmap.repository}/issues/{issue['number']}",
            {"milestone": number if wanted else None}))

    def set_values(self, change, card, wanted):
        different = {}
        for name, value in wanted.items():
            have = card["values"].get(name)
            if isinstance(value, str) and isinstance(have, str):
                same = have.casefold() == value.casefold()
            else:
                same = have == value
            if not same:
                different[name] = value
        if not different:
            return
        text = ", ".join(f"{name}={'empty' if value is None else value}"
                         for name, value in different.items())

        def write():
            for name, value in different.items():
                field = self.fields[name]
                place = {"projectId": self.project["id"], "itemId": card["id"],
                         "fieldId": field["id"]}
                if value is None:
                    self.github.mutate(CLEAR_VALUE, **place)
                    continue
                if FIELDS[name] == "SINGLE_SELECT":
                    value = {"singleSelectOptionId": next(
                        option["id"] for option in field["options"]
                        if option["name"].casefold() == value.casefold())}
                else:
                    value = {FIELDS[name].lower(): value}
                self.github.mutate(SET_VALUE, **place, value=value)
        self.do(f"{change.id}: set {text}", write)

    def ensure_views(self):
        def number(name):
            return self.fields[name].get("databaseId")
        shown = [number(name) for name in FIELDS]
        views = [
            {"name": "Timeline", "layout": "roadmap"},
            {"name": "By release", "layout": "table", "visible_fields": shown,
             "group_by": [number("Release")]},
            {"name": "By status", "layout": "board", "visible_fields": shown,
             "vertical_group_by": [number("Status")]},
        ]
        for view in views:
            if view["name"] not in self.views:
                self.do(f"create the view {view['name']!r}", lambda view=view: self.github.write(
                    "POST", f"orgs/{self.roadmap.owner}/projectsV2/{self.project['number']}/views",
                    view, headers=["X-GitHub-Api-Version: 2026-03-10"]))

    def run(self):
        try:
            self.sync()
        finally:  # also when the run stops: the reports may explain why
            for text in self.reports:
                self.out(f"ATTENTION: {text}")

    def sync(self):
        self.read()
        self.ensure_project()
        self.ensure_fields()
        waiting = []
        for change_id in sorted(self.changes):
            change = self.changes[change_id]
            entry = self.roadmap.entries.get(change_id, {})
            if change_id in self.skip:
                continue
            if (not change.archived and entry.get("release") == UNASSIGNED
                    and change_id not in self.issues and change_id not in self.drafts):
                waiting.append(change_id)
            self.sync_change(change, entry)
        for change_id in sorted((self.issues.keys() | self.drafts.keys()) - self.changes.keys()):
            self.report(f"{change_id}: has an issue or card, but the change is neither active nor "
                        "archived; nothing was closed")
        self.ensure_views()
        if waiting:
            self.out(f"{len(waiting)} changes are {UNASSIGNED} and get no issue or card")


def require_scope(github):
    scopes = github.scopes()
    enough = {"project"} if github.apply else {"project", "read:project"}
    if scopes is not None and not scopes & enough:
        raise Stop(SCOPE_HELP)


def main(argv=None, run=run_command, pause=PAUSE):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="check the roadmap file, no network")
    mode.add_argument("--offline", action="store_true", help="dry run against an empty GitHub")
    mode.add_argument("--show", metavar="ID", help="print the title and text for one change")
    mode.add_argument("--apply", action="store_true", help="write to GitHub")
    parser.add_argument("--openspec", type=pathlib.Path, default=ROOT / "openspec",
                        help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    github = None
    try:
        roadmap, problems = load_roadmap(args.openspec / "roadmap.toml")
        changes = read_changes(args.openspec)
        more, vanished = compare(roadmap, changes)
        problems += more
        vanished = [f"{x}: in roadmap.toml, but neither active nor archived" for x in vanished]
        if args.check:
            problems += vanished
        for problem in problems:
            print(f"FAIL: {printable(problem)}", file=sys.stderr)
        if problems:
            return 1
        active = sum(not change.archived for change in changes.values())
        if args.show:
            if args.show not in changes:
                raise Stop(f"no change is named {args.show!r}")
            change = changes[args.show]
            print(change.title, block(change, roadmap.entries.get(change.id, {}), roadmap),
                  sep="\n\n")
            return 0
        print(f"OK: all {active} active changes are in roadmap.toml")
        if args.check:
            return 0
        if args.offline:
            github = NoGitHub()
        else:
            github = GitHub(run, args.apply, pause)
            require_scope(github)
        sync = Sync(github, roadmap, changes, args.offline)
        sync.reports += vanished
        sync.run()
        if args.apply:
            print(f"{sync.actions} actions done")
        else:
            print(f"Dry run: {sync.actions} actions, nothing was written")
        return 0
    except Stop as error:
        print(f"STOP: {error}", file=sys.stderr)
        if github and github.writes:
            print(f"{github.writes} writes were sent before. Run again to continue.",
                  file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
