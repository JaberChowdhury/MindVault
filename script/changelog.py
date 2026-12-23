#!/usr/bin/env python3
"""Auto-generate MindVault release notes from git history.

Reads the commits between the previous release tag and a target ref
(default: the newest ``v*`` tag reachable from HEAD's parent, else the
root commit, up to HEAD) and renders categorised markdown:

    ## What's new in v0.0.2

    ### ✨ Features
    - **modal:** unify modal shell … (`7a576c3`)

    ### 🐛 Bug fixes
    …

    ### Contributors
    @name, …

    **Full changelog:** https://github.com/…/compare/v0.0.1...v0.0.2

Categories come from Conventional Commits prefixes (feat/fix/perf/
docs/refactor/chore/build/ci/test/style/revert); anything else lands
in "Other changes". ``!`` after the type/scope or a
``BREAKING CHANGE:`` footer marks a breaking change, listed first.
Merge commits are skipped (their children carry the real subjects).

Usage:
    script/changelog.py [--from REF] [--to REF] [--version v0.0.2]
                        [--repo-url URL] [--date YYYY-MM-DD]
    script/changelog.py --update-changelog 0.0.2 [--date …]
        # insert/replace the ## [0.0.2] section in CHANGELOG.md
    script/changelog.py --update-unreleased
        # refresh the ## [Unreleased] section in CHANGELOG.md

The release workflow runs the first form and uses the output as the
GitHub Release body; see docs/release.md.
"""

from __future__ import annotations

import argparse
import datetime
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

# Conventional-commit type -> (heading, keep-a-changelog-ish order).
CATEGORIES: list[tuple[str, str]] = [
    ("feat", "✨ Features"),
    ("fix", "🐛 Bug fixes"),
    ("perf", "⚡ Performance"),
    ("refactor", "♻️ Refactors"),
    ("docs", "📚 Documentation"),
    ("test", "🧪 Tests"),
    ("build", "📦 Build & packaging"),
    ("ci", "🤖 CI"),
    ("chore", "🧹 Chores"),
    ("style", "🎨 Style"),
    ("revert", "⏪ Reverts"),
]
CATEGORY_HEADING = dict(CATEGORIES)
OTHER_HEADING = "🔧 Other changes"
BREAKING_HEADING = "💥 Breaking changes"

CONVENTIONAL = re.compile(
    r"^(?P<type>[a-z]+)(?:\((?P<scope>[^)]*)\))?(?P<bang>!)?:\s*(?P<subject>.+)$"
)
# Trailers that never belong in user-facing notes.
SKIP_TYPES = {"merge"}


@dataclass
class Commit:
    sha: str
    author: str
    subject: str
    body: str = ""

    @property
    def short(self) -> str:
        return self.sha[:7]

    @property
    def breaking(self) -> bool:
        match = CONVENTIONAL.match(self.subject)
        if match and match.group("bang"):
            return True
        return bool(re.search(r"^BREAKING[ -]CHANGE:", self.body, re.MULTILINE))

    @property
    def category(self) -> str:
        match = CONVENTIONAL.match(self.subject)
        if match and match.group("type") in CATEGORY_HEADING:
            return CATEGORY_HEADING[match.group("type")]
        return OTHER_HEADING

    @property
    def bullet(self) -> str:
        match = CONVENTIONAL.match(self.subject)
        if match and match.group("type") in CATEGORY_HEADING:
            scope = (match.group("scope") or "").strip()
            subject = match.group("subject").strip()
            prefix = f"**{scope}:** " if scope else ""
            return f"- {prefix}{subject} (`{self.short}`)"
        return f"- {self.subject.strip()} (`{self.short}`)"


@dataclass
class Notes:
    version: str
    from_ref: str | None
    to_ref: str
    commits: list[Commit] = field(default_factory=list)
    repo_url: str | None = None
    date: str | None = None

    @property
    def contributors(self) -> list[str]:
        seen: list[str] = []
        for commit in self.commits:
            if commit.author and commit.author not in seen:
                seen.append(commit.author)
        return sorted(seen, key=str.casefold)

    def sections(self) -> list[tuple[str, list[Commit]]]:
        breaking = [c for c in self.commits if c.breaking]
        grouped: dict[str, list[Commit]] = {}
        for commit in self.commits:
            grouped.setdefault(commit.category, []).append(commit)
        ordered: list[tuple[str, list[Commit]]] = []
        if breaking:
            ordered.append((BREAKING_HEADING, breaking))
        for _, heading in CATEGORIES:
            if heading in grouped:
                ordered.append((heading, grouped[heading]))
        if OTHER_HEADING in grouped:
            ordered.append((OTHER_HEADING, grouped[OTHER_HEADING]))
        return ordered

    def render(self, heading_level: int = 2) -> str:
        hashes = "#" * heading_level
        title = self.version if self.version.startswith("v") else f"v{self.version}"
        if self.version.lower() == "unreleased":
            title = "Unreleased"
        lines = [f"{hashes} What's new in {title}", ""]
        if self.from_ref:
            lines += [
                f"All changes since {self.from_ref} "
                f"({len(self.commits)} commits).",
                "",
            ]
        if not self.commits:
            lines += ["No changes since the previous release.", ""]
        for heading, commits in self.sections():
            lines.append(f"{hashes}# {heading}")
            lines.append("")
            lines.extend(commit.bullet for commit in commits)
            lines.append("")
        if self.contributors:
            lines.append(f"{hashes}# Contributors")
            lines.append("")
            lines.append(", ".join(self.contributors))
            lines.append("")
        if self.repo_url and self.from_ref:
            base = self.repo_url.rstrip("/")
            lines.append(
                f"**Full changelog:** {base}/compare/{self.from_ref}...{self.to_ref}"
            )
            lines.append("")
        return "\n".join(lines).rstrip() + "\n"

    def render_changelog_section(self) -> str:
        """Keep-a-Changelog section for CHANGELOG.md (no compare link;
        the in-app About parser reads `## [x] - date` + `###` + `-`)."""
        if self.version.lower() == "unreleased":
            head = "## [Unreleased]"
        else:
            version = self.version.lstrip("v")
            head = f"## [{version}]" + (f" - {self.date}" if self.date else "")
        lines = [head, ""]
        if not self.commits:
            lines += ["No changes since the previous release.", ""]
        for heading, commits in self.sections():
            # Strip the emoji for the in-app changelog headings.
            plain = re.sub(r"^\S+\s+", "", heading)
            lines.append(f"### {plain}")
            lines.append("")
            lines.extend(commit.bullet for commit in commits)
            lines.append("")
        return "\n".join(lines).rstrip() + "\n"


def git(*args: str, cwd: Path | None = None) -> str:
    result = subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        raise SystemExit(f"git {' '.join(args)} failed: {result.stderr.strip()}")
    return result.stdout


def previous_tag(to_ref: str, cwd: Path | None = None) -> str | None:
    """Newest v* tag reachable from `to_ref`, excluding a tag that
    points exactly at it (the release being cut)."""
    tags = git(
        "tag", "--merged", to_ref, "--list", "v*", "--sort=-v:refname", cwd=cwd
    ).split()
    head = git("rev-parse", f"{to_ref}^{{commit}}", cwd=cwd).strip()
    for tag in tags:
        if git("rev-parse", f"{tag}^{{commit}}", cwd=cwd).strip() != head:
            return tag
    return None


def collect(from_ref: str | None, to_ref: str, cwd: Path | None = None) -> list[Commit]:
    rev_range = f"{from_ref}..{to_ref}" if from_ref else to_ref
    # %x1f field sep, %x1e record sep; body last so it may contain
    # anything except the record separator.
    raw = git(
        "log",
        "--no-merges",
        "--reverse",
        "--format=%H%x1f%an%x1f%s%x1f%b%x1e",
        rev_range,
        cwd=cwd,
    )
    commits = []
    for record in raw.split("\x1e"):
        record = record.strip("\n")
        if not record.strip():
            continue
        parts = record.split("\x1f", 3)
        if len(parts) < 3:
            continue
        sha, author, subject = (part.strip() for part in parts[:3])
        body = parts[3] if len(parts) > 3 else ""
        match = CONVENTIONAL.match(subject)
        if match and match.group("type") in SKIP_TYPES:
            continue
        commits.append(Commit(sha=sha, author=author, subject=subject, body=body))
    return commits


def repo_url_from_remote(cwd: Path | None = None) -> str | None:
    result = subprocess.run(
        ["git", "remote", "get-url", "origin"],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return None
    url = result.stdout.strip()
    ssh = re.match(r"git@([^:]+):(.+?)(?:\.git)?$", url)
    if ssh:
        return f"https://{ssh.group(1)}/{ssh.group(2)}"
    return url.removesuffix(".git") or None


def update_changelog_file(path: Path, section: str, version: str) -> None:
    """Insert `section` under the header, replacing any existing
    section for the same version. `[Unreleased]` always stays first
    unless it is the section being written."""
    text = path.read_text() if path.exists() else "# Changelog\n"
    label = "Unreleased" if version.lower() == "unreleased" else version.lstrip("v")
    # Drop an existing section for this version.
    pattern = re.compile(
        rf"^## \[{re.escape(label)}\].*?(?=^## \[|\Z)",
        re.MULTILINE | re.DOTALL,
    )
    text = pattern.sub("", text)
    if label == "Unreleased":
        anchor = re.search(r"^## \[", text, re.MULTILINE)
        insert_at = anchor.start() if anchor else len(text)
    else:
        unreleased = re.search(
            r"^## \[Unreleased\].*?(?=^## \[|\Z)", text, re.MULTILINE | re.DOTALL
        )
        insert_at = unreleased.end() if unreleased else (
            re.search(r"^## \[", text, re.MULTILINE).start()  # type: ignore[union-attr]
            if re.search(r"^## \[", text, re.MULTILINE)
            else len(text)
        )
    new_text = (
        text[:insert_at].rstrip() + "\n\n" + section.rstrip() + "\n\n" + text[insert_at:].lstrip("\n")
    )
    path.write_text(new_text.rstrip() + "\n")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--from", dest="from_ref", help="previous release ref/tag")
    parser.add_argument("--to", dest="to_ref", default="HEAD", help="target ref")
    parser.add_argument("--version", help="release version for the heading")
    parser.add_argument("--repo-url", help="base URL for the compare link")
    parser.add_argument("--date", help="release date YYYY-MM-DD (default: today)")
    parser.add_argument(
        "--update-changelog",
        metavar="VERSION",
        help="write the generated section into CHANGELOG.md",
    )
    parser.add_argument(
        "--update-unreleased",
        action="store_true",
        help="refresh the [Unreleased] section in CHANGELOG.md",
    )
    parser.add_argument("--changelog", default="CHANGELOG.md", help="changelog path")
    args = parser.parse_args(argv)

    from_ref = args.from_ref or previous_tag(args.to_ref)
    version = args.version or args.update_changelog or (
        "Unreleased" if args.update_unreleased else args.to_ref
    )
    notes = Notes(
        version=version,
        from_ref=from_ref,
        to_ref=args.to_ref if args.to_ref != "HEAD" else version,
        commits=collect(from_ref, args.to_ref),
        repo_url=args.repo_url or repo_url_from_remote(),
        date=args.date or datetime.date.today().isoformat(),
    )
    if args.update_changelog or args.update_unreleased:
        update_changelog_file(
            Path(args.changelog), notes.render_changelog_section(), version
        )
        print(
            f"{args.changelog}: [{version.lstrip('v')}] section written "
            f"({len(notes.commits)} commits since {from_ref or 'the beginning'})",
            file=sys.stderr,
        )
    else:
        sys.stdout.write(notes.render())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
