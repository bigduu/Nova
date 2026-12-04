#!/usr/bin/env python3
"""Keep implementation plans and dated audits out of newly tracked prose."""

import argparse
import os
from pathlib import PurePosixPath
import re
import subprocess
import sys


PROSE_SUFFIXES = frozenset({
    ".adoc", ".asciidoc", ".doc", ".docx", ".markdown", ".md", ".mdown",
    ".mdwn", ".mdx", ".mkd", ".mkdn", ".odt", ".org", ".pdf", ".rst",
    ".rtf", ".text", ".txt", ".wiki",
})
PROSE_NAMES = frozenset({
    "adr", "audit", "design", "plan", "proposal", "readme", "report",
    "rfc", "roadmap", "todo",
})
DOCUMENT_DIRECTORIES = frozenset({
    "audits", "design", "doc", "docs", "documentation", "plans", "reports",
})
LEGAL_NAMES = frozenset({
    "COPYING", "COPYRIGHT", "LICENCE", "LICENSE", "LICENSE-APACHE", "LICENSE-MIT",
    "NOTICE", "THIRD_PARTY_NOTICES",
})
ROOT_CONTROLS = frozenset({
    "CHANGELOG.md", "CODE_OF_CONDUCT.md", "CONTRIBUTING.md", "README",
    "README.md", "README.zh-CN.md", "SECURITY.md", "SUPPORT.md",
    ".github/CODE_OF_CONDUCT.md", ".github/CONTRIBUTING.md",
    ".github/pull_request_template.md", ".github/SECURITY.md", ".github/SUPPORT.md",
})
GITHUB_TEMPLATE = re.compile(r"\.github/(?:ISSUE_TEMPLATE|PULL_REQUEST_TEMPLATE)/[^/]+\.md")
# Release CI copies the plugin README and skills into the install bundle.
# The grounding Skill is also compiled into Nova.
OWNED_DOCUMENTS = (
    "chrome/README.md",
    "npm/README.md",
    "packaging/plugin/README.md",
)
OWNED_PATTERNS = (
    re.compile(r"packaging/plugin/skills/[^/]+/SKILL\.md"),
    re.compile(r"packaging/plugin/skills/[^/]+/references/.+\.md"),
)


def git(*args):
    return subprocess.check_output(["git", *args])


def is_prose(path):
    suffix = path.suffix.lower()
    return suffix in PROSE_SUFFIXES or (
        not suffix
        and (path.parts[0].lower() in DOCUMENT_DIRECTORIES or path.name.lower() in PROSE_NAMES)
    )


def is_owned_document(filename, path):
    legal_name = path.stem.upper() if path.suffix.lower() in {".md", ".txt"} else path.name.upper()
    return (
        path.name in {"AGENTS.md", "CLAUDE.md"}
        or legal_name in LEGAL_NAMES
        or filename in ROOT_CONTROLS
        or filename in OWNED_DOCUMENTS
        or GITHUB_TEMPLATE.fullmatch(filename) is not None
        or any(pattern.fullmatch(filename) for pattern in OWNED_PATTERNS)
    )


def rejected_additions(base, candidate):
    # Disabling rename detection checks each new destination, including copies.
    added = git(
        "diff", "--no-renames", "--no-ext-diff", "--name-only", "--diff-filter=A",
        "-z", base, candidate, "--",
    )
    rejected = []
    for entry in added.split(b"\0"):
        if entry:
            filename = os.fsdecode(entry)
            path = PurePosixPath(filename)
            if is_prose(path) and not is_owned_document(filename, path):
                rejected.append(filename)
    return rejected


def commit(ref):
    return git("rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}").decode().strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("candidate")
    parser.add_argument("--pr-head", help="Require an actual merge of BASE and this PR head.")
    args = parser.parse_args()
    try:
        base, candidate = commit(args.base), commit(args.candidate)
        if args.pr_head:
            parents = git("show", "-s", "--format=%P", candidate).decode().split()
            if parents != [base, commit(args.pr_head)]:
                parser.error("The checkout does not match the pull request's base and head.")
        rejected = rejected_additions(base, candidate)
    except subprocess.CalledProcessError as error:
        parser.error(f"Cannot inspect the candidate Git tree (Git exit {error.returncode}).")

    if rejected:
        print("Source documentation admission rejected newly tracked prose:", file=sys.stderr)
        for filename in rejected:
            print(f"  {filename!r}", file=sys.stderr)
        print(
            "Put implemented behavior in code and executable tests. File one Issue in its "
            "owning repository for each independently testable capability still to implement.",
            file=sys.stderr,
        )
        return 1
    print("Source documentation admission passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
