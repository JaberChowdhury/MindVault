#!/usr/bin/env python3
"""Unit tests for script/release-screenshots.py (stdlib unittest).

Run: python3 -m unittest script.test_release_screenshots
 or: python3 script/test_release_screenshots.py
No shot binary, no network, no gh: pair identity, seed determinism,
manifest shape, dry-run safety and the data.ts/README rewrites.
"""

import hashlib
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "release_screenshots",
    Path(__file__).with_name("release-screenshots.py"))
rs = importlib.util.module_from_spec(SPEC)
sys.modules["release_screenshots"] = rs
SPEC.loader.exec_module(rs)

REQUIRED_PAIRS = ["hero", "editor", "core-plugins", "mcp-log",
                  "pdf-export", "version-history", "terminal",
                  "todo-board", "todo-card"]


class PairList(unittest.TestCase):
    def test_required_website_pairs_present(self):
        for name in REQUIRED_PAIRS:
            self.assertIn(name, rs.PAIRS)

    def test_pair_envs_differ_only_in_theme(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            for name in rs.PAIRS:
                light, dark = rs.pair_envs(name, home)
                self.assertEqual(light["SHOT_THEME"], "MindVault Default Light")
                self.assertEqual(dark["SHOT_THEME"], "MindVault Default Dark")
                diff = {k for k in set(light) | set(dark)
                        if light.get(k) != dark.get(k)}
                self.assertEqual(diff, {"SHOT_THEME"}, name)
                self.assertEqual(light["SHOT_WIDTH"], "1600")
                self.assertEqual(light["SHOT_HEIGHT"], "1000")

    def test_planned_files_cover_pairs_singles_themes(self):
        files = rs.planned_files(None)
        for name in REQUIRED_PAIRS:
            self.assertIn(f"{name}-light.webp", files)
            self.assertIn(f"{name}-dark.webp", files)
            self.assertIn(f"{name}.webp", files)  # dark single
        self.assertIn("todo.webp", files)
        self.assertIn("theme-default-dark.webp", files)
        self.assertEqual(len(files), len(set(files)))


class SeedAndManifest(unittest.TestCase):
    def test_seed_is_deterministic_and_rich(self):
        with tempfile.TemporaryDirectory() as tmp:
            vault, home = rs.write_seed(Path(tmp))
            self.assertTrue((vault / "Welcome.md").is_file())
            self.assertIn("[[Projects/Alpha",
                          (vault / "Welcome.md").read_text())
            self.assertIn("dataview", (vault / "Queries.md").read_text())
            state = json.loads(
                (home / ".config/mindvault/state.json").read_text())
            self.assertEqual(state["vault_path"], str(vault))
            again, _ = rs.write_seed(Path(tmp) / "again")
            self.assertEqual(
                (vault / "Welcome.md").read_bytes(),
                (again / "Welcome.md").read_bytes())
        self.assertEqual(len(rs.seed_hash()), 64)

    def test_file_entry_hash_and_dimensions(self):
        with tempfile.TemporaryDirectory() as tmp:
            # Minimal valid PNG header (IHDR) is enough for dimensions.
            import struct
            png = Path(tmp) / "x.png"
            png.write_bytes(b"\x89PNG\r\n\x1a\n" + b"\0" * 8
                            + struct.pack(">II", 1600, 1000))
            entry = rs.file_entry(png, "MindVault Default Dark")
            self.assertEqual((entry["width"], entry["height"]), (1600, 1000))
            self.assertEqual(
                entry["sha256"],
                hashlib.sha256(png.read_bytes()).hexdigest())
            self.assertEqual(entry["theme"], "MindVault Default Dark")


class DryRunAndRewrites(unittest.TestCase):
    def test_dry_run_is_default_and_writes_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "out"
            proc = subprocess.run(
                [sys.executable,
                 str(Path(__file__).with_name("release-screenshots.py")),
                 "--out", str(out), "--tag", "website-assets-v99"],
                capture_output=True, text=True)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertIn("dry-run", proc.stdout)
            self.assertIn("hero-light.webp", proc.stdout)
            self.assertFalse(out.exists())

    def test_stable_tag_never_bumps(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "web/src").mkdir(parents=True)
            (root / "web/src/data.ts").write_text(
                "export const IMG = 'https://github.com/JaberChowdhury/"
                "MindVault/releases/download/website-assets-v2';\n")
            self.assertEqual(rs.current_tag(root), "website-assets-v2")
            self.assertEqual(rs.next_tag(root), "website-assets")  # stable, never bumps

    def test_rewrite_data_ts_and_readme(self):
        data = ("// (website-assets-v2), off git.\n"
                "export const IMG = 'https://github.com/JaberChowdhury/"
                "MindVault/releases/download/website-assets-v2';\n")
        new = rs.rewrite_data_ts(data, rs.DEFAULT_REPO, "website-assets")
        self.assertIn("download/website-assets'", new)
        self.assertNotIn("website-assets-v2", new)

        readme = (
            "# MindVault\n\n"
            "![MindVault editor with a populated vault](https://github.com/"
            "JaberChowdhury/MindVault/releases/download/website-assets-v2/"
            "editor.webp)\n\n"
            "## Screenshots\n\n"
            "| Graph | `.todo` board |\n|---|---|\n"
            "| ![Graph](https://github.com/JaberChowdhury/MindVault/"
            "releases/download/website-assets-v2/graph.webp) | x |\n\n"
            "More on the [website](https://example.invalid).\n")
        new = rs.rewrite_readme(readme, rs.DEFAULT_REPO,
                                "website-assets")
        self.assertIn("website-assets/hero-dark.webp", new)
        self.assertIn("website-assets/todo-board-dark.webp", new)
        self.assertIn("website-assets/pdf-export-dark.webp", new)
        # No stale tag, no uncaptured gallery assets, tail preserved.
        self.assertNotIn("website-assets-v2", new)
        self.assertNotIn("graph.webp", new)
        self.assertIn("More on the [website]", new)

    def test_update_manifest_writes_all_three(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "web/src").mkdir(parents=True)
            (root / "web/src/data.ts").write_text(
                "export const IMG = 'https://github.com/JaberChowdhury/"
                "MindVault/releases/download/website-assets-v2';\n")
            (root / "README.md").write_text(
                "![MindVault editor with a populated vault](https://"
                "github.com/JaberChowdhury/MindVault/releases/download/"
                "website-assets-v2/editor.webp)\n\n## Screenshots\n\n"
                "old table\n\nMore on the [website](x).\n")
            changed = rs.update_manifest(root, "website-assets",
                                         rs.DEFAULT_REPO, {"pairs": {}})
            self.assertEqual(len(changed), 3)
            shots = json.loads(
                (root / "web/src/data/screenshots.json").read_text())
            self.assertEqual(shots["tag"], "website-assets")
            self.assertIn("hero", shots["pairs"])
            self.assertIn("download/website-assets/",
                          (root / "README.md").read_text())


if __name__ == "__main__":
    unittest.main()
