#!/usr/bin/env python3
"""Fixture-repo tests for script/changelog.py (stdlib unittest).

Run: python3 -m unittest script.test_changelog  (from repo root)
 or: python3 script/test_changelog.py
"""

import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "changelog", Path(__file__).with_name("changelog.py")
)
changelog = importlib.util.module_from_spec(SPEC)
sys.modules["changelog"] = changelog
SPEC.loader.exec_module(changelog)


def git(repo: Path, *args: str, author: str = "MD <md@example.com>") -> str:
    name, email = author.rsplit(" <", 1)
    env = {
        "GIT_AUTHOR_NAME": name,
        "GIT_AUTHOR_EMAIL": email.rstrip(">"),
        "GIT_COMMITTER_NAME": name,
        "GIT_COMMITTER_EMAIL": email.rstrip(">"),
        "PATH": "/usr/bin:/bin:/usr/local/bin",
        "HOME": str(repo),
    }
    result = subprocess.run(
        ["git", *args], cwd=repo, env=env, capture_output=True, text=True
    )
    assert result.returncode == 0, result.stderr
    return result.stdout


class FixtureRepo(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self.tmp.name)
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "config", "user.name", "MD")
        git(self.repo, "config", "user.email", "md@example.com")
        self.commit("feat: first release")
        git(self.repo, "tag", "v0.0.1")
        self.commit("fix(icon): dock icon appears")
        self.commit("feat(cli): mindvault open launches the GUI", "Ada <ada@example.com>")
        self.commit("perf(graph): faster layout")
        self.commit("docs: update readme")
        self.commit("refactor!: drop old config format")
        self.commit("chore(release): bump deps")
        self.commit("random non-conventional subject")
        self.commit("fix: crash on ²\n\nBREAKING CHANGE: state file v2")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def commit(self, message: str, author: str = "MD <md@example.com>") -> None:
        counter = self.repo / "counter.txt"
        counter.write_text(counter.read_text() + "x" if counter.exists() else "x")
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", message, author=author)

    def notes(self) -> changelog.Notes:
        return changelog.Notes(
            version="v0.0.2",
            from_ref="v0.0.1",
            to_ref="v0.0.2",
            commits=changelog.collect("v0.0.1", "HEAD", cwd=self.repo),
            repo_url="https://github.com/JaberChowdhury/MindVault",
            date="2026-12-23",
        )


class GeneratorTests(FixtureRepo):
    def test_previous_tag_skips_tag_at_head(self) -> None:
        self.assertEqual(changelog.previous_tag("HEAD", cwd=self.repo), "v0.0.1")
        git(self.repo, "tag", "v0.0.2")
        self.assertEqual(changelog.previous_tag("HEAD", cwd=self.repo), "v0.0.1")

    def test_collect_excludes_tagged_commit_and_merges(self) -> None:
        subjects = [c.subject for c in self.notes().commits]
        self.assertNotIn("feat: first release", subjects)
        self.assertEqual(len(subjects), 8)

    def test_categories_breaking_contributors_compare(self) -> None:
        rendered = self.notes().render()
        for expected in [
            "## What's new in v0.0.2",
            "All changes since v0.0.1 (8 commits).",
            "### 💥 Breaking changes",
            "- drop old config format",
            "- crash on ²",
            "### ✨ Features",
            "- **cli:** mindvault open launches the GUI",
            "### 🐛 Bug fixes",
            "- **icon:** dock icon appears",
            "### ⚡ Performance",
            "### 📚 Documentation",
            "### 🧹 Chores",
            "### 🔧 Other changes",
            "- random non-conventional subject",
            "### Contributors",
            "Ada, MD",
            "**Full changelog:** https://github.com/JaberChowdhury/MindVault"
            "/compare/v0.0.1...v0.0.2",
        ]:
            self.assertIn(expected, rendered)
        # Breaking section comes before Features.
        self.assertLess(
            rendered.index("Breaking changes"), rendered.index("✨ Features")
        )

    def test_empty_range(self) -> None:
        notes = changelog.Notes(
            version="v0.0.2",
            from_ref="v0.0.1",
            to_ref="v0.0.2",
            commits=changelog.collect("HEAD", "HEAD", cwd=self.repo),
        )
        self.assertIn("No changes since the previous release.", notes.render())

    def test_changelog_section_and_update_file(self) -> None:
        path = self.repo / "CHANGELOG.md"
        path.write_text(
            "# Changelog\n\n## [Unreleased]\n\n### Added\n\n- hand note\n\n"
            "## [0.0.1] - 2026-12-22\n\n### Added\n\n- first\n"
        )
        section = self.notes().render_changelog_section()
        self.assertTrue(section.startswith("## [0.0.2] - 2026-12-23"))
        self.assertIn("### Bug fixes", section)
        self.assertNotIn("🐛", section)
        changelog.update_changelog_file(path, section, "0.0.2")
        text = path.read_text()
        # Unreleased stays first, new section next, old release kept.
        self.assertLess(text.index("[Unreleased]"), text.index("[0.0.2]"))
        self.assertLess(text.index("[0.0.2]"), text.index("[0.0.1]"))
        self.assertIn("- hand note", text)
        # Re-running replaces instead of duplicating.
        changelog.update_changelog_file(path, section, "0.0.2")
        self.assertEqual(path.read_text().count("## [0.0.2]"), 1)

    def test_update_unreleased_replaces_section(self) -> None:
        path = self.repo / "CHANGELOG.md"
        path.write_text("# Changelog\n\n## [Unreleased]\n\n- stale\n\n## [0.0.1]\n")
        notes = self.notes()
        notes.version = "Unreleased"
        changelog.update_changelog_file(
            path, notes.render_changelog_section(), "Unreleased"
        )
        text = path.read_text()
        self.assertNotIn("stale", text)
        self.assertEqual(text.count("## [Unreleased]"), 1)
        self.assertLess(text.index("[Unreleased]"), text.index("[0.0.1]"))


if __name__ == "__main__":
    unittest.main()
