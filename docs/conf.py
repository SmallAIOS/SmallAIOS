# SmallAIOS Documentation Configuration
# Sphinx-needs + PlantUML for DO-178C traceability
# SPDX-License-Identifier: Apache-2.0

import logging
import os
import re
import shlex
import shutil

from sphinx.errors import ExtensionError

project = "SmallAIOS"
copyright = "2026, SmallAIOS Contributors"
author = "SmallAIOS Contributors"
# The version of the workspace, so that `just release` also sets it here.
with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "Cargo.toml"),
          encoding="utf-8") as _manifest:
    release = re.search(r'^version = "([^"]+)"', _manifest.read(), re.MULTILINE).group(1)

extensions = [
    "sphinx_needs",
    "sphinxcontrib.plantuml",
    "sphinx.ext.autodoc",
    "sphinx.ext.intersphinx",
    "sphinx.ext.todo",
    "myst_parser",
]

# MyST-Parser configuration
myst_enable_extensions = [
    "colon_fence",
    "deflist",
    "substitution",
]
suppress_warnings = ["myst.header"]

# Sphinx-needs configuration for DO-178C traceability
needs_types = [
    {
        "directive": "req",
        "title": "Requirement",
        "prefix": "REQ_",
        "color": "#BFD8D2",
        "style": "node",
    },
    {
        "directive": "spec",
        "title": "Specification",
        "prefix": "SPEC_",
        "color": "#FEDCD2",
        "style": "node",
    },
    {
        "directive": "impl",
        "title": "Implementation",
        "prefix": "IMPL_",
        "color": "#DF744A",
        "style": "node",
    },
    {
        "directive": "test",
        "title": "Test Case",
        "prefix": "TEST_",
        "color": "#DCB239",
        "style": "node",
    },
    {
        "directive": "design",
        "title": "Design Decision",
        "prefix": "DES_",
        "color": "#9CAFB7",
        "style": "node",
    },
    {
        "directive": "nist_control",
        "title": "NIST SP 800-53 Control",
        "prefix": "NIST_",
        "color": "#C3E6CB",
        "style": "node",
    },
]

needs_extra_options = ["safety_level", "coverage", "verification_method", "impl_status"]

needs_extra_links = [
    {"option": "satisfies", "incoming": "satisfied_by", "outgoing": "satisfies", "copy": False},
    {"option": "implements", "incoming": "implemented_by", "outgoing": "implements", "copy": False},
    {"option": "verifies", "incoming": "verified_by", "outgoing": "verifies", "copy": False},
    {"option": "traces_to", "incoming": "traced_from", "outgoing": "traces_to", "copy": False},
]

# PlantUML configuration — diagrams are drawn by a local PlantUML, never by a
# public server. Needs Java and graphviz. Either install a `plantuml` program,
# or name the jar that tools/ci/fetch-plantuml.sh downloads and checks:
#   PLANTUML_JAR=/path/to/plantuml.jar sphinx-build -b html docs/ docs/_build/html
_plantuml_jar = os.environ.get("PLANTUML_JAR")
if _plantuml_jar:
    plantuml = ["java", "-Djava.awt.headless=true", "-jar", os.path.abspath(_plantuml_jar)]
else:
    plantuml = "plantuml"
plantuml_output_format = "svg"

# HTML output — Furo theme with dark mode
html_theme = "furo"
html_title = "SmallAIOS"
html_static_path = ["_static", "../assets/brand"]
html_favicon = "../assets/brand/mark-light.svg"
html_css_files = ["css/glass-theme.css"]

html_theme_options = {
    # Furo swaps these with its own light/dark switch; html_logo has only one.
    "light_logo": "logo-light.svg",
    "dark_logo": "logo-dark.svg",
    "sidebar_hide_name": True,
    "dark_css_variables": {
        "color-brand-primary": "#64ffda",
        "color-brand-content": "#64ffda",
        "color-background-primary": "#1a1a2e",
        "color-background-secondary": "#16213e",
        "color-foreground-primary": "#e0e0e0",
        "color-foreground-secondary": "#b0b0c0",
    },
    "light_css_variables": {
        "color-brand-primary": "#00897b",
        "color-brand-content": "#00897b",
    },
}

# Build options
exclude_patterns = [
    "_build",
    "Thumbs.db",
    ".DS_Store",
    # architecture.rst is the page with the diagrams. Two files with the same
    # name make one page, and Sphinx then picks either of them.
    "architecture.md",
]
templates_path = ["_templates"]


# The PlantUML extension only warns when it cannot draw a diagram and leaves
# the picture out of the page. Here a missing picture fails the build. Other
# warnings stay warnings.
class _DiagramProblems(logging.Handler):
    def __init__(self):
        super().__init__(logging.WARNING)
        self.messages = []

    def emit(self, record):
        message = record.getMessage()
        # Without Pillow the picture is there, only not scaled.
        if not message.startswith("plantuml: unsupported scaling attributes"):
            self.messages.append(message)


_diagram_problems = _DiagramProblems()


def _check_plantuml_present(app):
    _diagram_problems.messages.clear()
    if app.builder.format != "html":
        return
    command = app.config.plantuml
    program = shlex.split(command)[0] if isinstance(command, str) else command[0]
    if shutil.which(program) is None:
        raise ExtensionError(
            f"cannot draw the diagrams: program {program!r} not found (see docs/conf.py)"
        )
    if _plantuml_jar and not os.path.isfile(_plantuml_jar):
        raise ExtensionError(f"cannot draw the diagrams: no file {_plantuml_jar!r} (PLANTUML_JAR)")


def _check_diagrams_drawn(app, exception):
    if exception is None and _diagram_problems.messages:
        raise ExtensionError(
            "diagrams are missing from the site:\n" + "\n".join(_diagram_problems.messages)
        )


# Wide diagrams are hard to read inside the text column, so each one gets a link
# to its own file, which the browser shows in full size.
def _link_full_size(app, pagename, templatename, context, doctree):
    if "body" in context:
        context["body"] = re.sub(
            r'(<object data="([^"]*plantuml-[^"]*\.svg)".*?</object>)',
            r'\1<p><a href="\2">Open this picture in full size</a></p>',
            context["body"],
            flags=re.DOTALL,
        )


def setup(app):
    # Sphinx puts the loggers of its extensions under the name "sphinx.".
    logger = logging.getLogger("sphinx.sphinxcontrib.plantuml")
    if _diagram_problems not in logger.handlers:
        logger.addHandler(_diagram_problems)
    app.connect("builder-inited", _check_plantuml_present)
    app.connect("html-page-context", _link_full_size)
    app.connect("build-finished", _check_diagrams_drawn)
