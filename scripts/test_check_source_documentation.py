"""Run the source admission command on real Git diffs."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


CHECKER = Path(__file__).with_name("check_source_documentation.py").resolve()
OWNED_FIXTURES = (
    "packaging/plugin/README.md",
    "packaging/plugin/skills/nova-grounding/SKILL.md",
    "npm/README.md",
)


class SourceDocumentationTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        self.git("init", "-q")
        self.git("config", "core.autocrlf", "false")
        self.add("README.md", "Project entry point\n")
        self.add("docs/legacy-plan.md", "Existing prose\n")
        self.base = self.save()

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-c", "core.hooksPath=/dev/null", "-c", "user.name=Source Gate Fixture",
             "-c", "user.email=source-gate@example.invalid", *args],
            cwd=self.repo, text=True,
        ).strip()

    def add(self, relative_path, content="Fixture content\n"):
        path = self.repo / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")

    def save(self):
        self.git("add", "--all")
        self.git("commit", "-qm", "Source gate fixture")
        return self.git("rev-parse", "HEAD")

    def check(self, base=None, candidate="HEAD", pr_head=None):
        args = [sys.executable, "-B", str(CHECKER), base or self.base, candidate]
        if pr_head is not None:
            args += ["--pr-head", pr_head]
        return subprocess.run(args, cwd=self.repo, text=True, capture_output=True, check=False)

    def test_new_plan_audit_and_prose_outside_docs_are_rejected(self):
        files = ("docs/design/implementation-plan.md", "docs/AUDIT.MD",
                 "notes.mdwn", "docs/ROADMAP", "planning/README.md")
        for name in files:
            self.add(name)
        self.save()
        result = self.check()
        self.assertEqual(result.returncode, 1, result.stderr)
        for name in files:
            self.assertIn(repr(name), result.stderr)
        self.assertIn("File one Issue", result.stderr)

    def test_owning_inputs_contributor_controls_assets_and_legal_are_admitted(self):
        for name in (*OWNED_FIXTURES, ".github/ISSUE_TEMPLATE/bug.md",
                     "docs/evidence/schema.json", "assets/demo.png", "vendor/lib/LICENSE.txt",
                     "feature/AGENTS.md"):
            self.add(name)
        self.save()
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_renamed_or_copied_prose_uses_the_destination(self):
        (self.repo / "docs/legacy-plan.md").rename(self.repo / "docs/new-plan.md")
        self.add("copy.md", (self.repo / "README.md").read_text(encoding="utf-8"))
        self.save()
        result = self.check()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("'docs/new-plan.md'", result.stderr)
        self.assertIn("'copy.md'", result.stderr)

    def test_amending_existing_text_and_retiring_prose_are_allowed(self):
        self.add("README.md", "Updated entry point\n")
        (self.repo / "docs/legacy-plan.md").unlink()
        self.save()
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_exact_merge_and_event_head_are_bound(self):
        self.add("src/check.rs")
        pr_head = self.save()
        self.git("checkout", "-q", "--detach", self.base)
        self.git("merge", "-q", "--no-ff", "--no-edit", pr_head)
        result = self.check(pr_head=pr_head)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.check(pr_head=self.base)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match", result.stderr)

    @unittest.skipUnless(os.name == "posix", "requires a Git path containing a newline")
    def test_git_paths_are_parsed_and_logged_without_splitting_on_newlines(self):
        name = "docs/plan\nfollow-up.md"
        self.add(name)
        self.save()
        result = self.check()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(repr(name), result.stderr)


if __name__ == "__main__":
    unittest.main()
