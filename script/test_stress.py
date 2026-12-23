#!/usr/bin/env python3
"""Unit tests for script/stress.py harness logic (Wave 15).

Stdlib only: python3 -m unittest script.test_stress  (from repo root)
or python3 script/test_stress.py. Covers the parts that must never
silently lie: idle-RSS parsing, profile inference/order, and the
comparison publishability gate.
"""
import importlib.util
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "stress", Path(__file__).with_name("stress.py"))
stress = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(stress)


class IdleParse(unittest.TestCase):
    def test_full_line(self):
        out = stress.parse_idle_stdout(
            "rss start 227.3 MiB peak 228.0 MiB end 211.8 MiB  "
            "slope +2.7 KiB/min over 15 fitted samples  PLATEAU\n"
            "idle cpu 0.00% of one core over 5s parked\n")
        self.assertEqual(out["cpu_pct"], 0.0)
        self.assertEqual(out["rss_start_mib"], 227.3)
        self.assertEqual(out["rss_end_mib"], 211.8)
        self.assertEqual(out["rss_verdict"], "PLATEAU")

    def test_growing_and_units(self):
        out = stress.parse_idle_stdout(
            "rss start 512.0 KiB peak 1.5 GiB end 900.0 MiB  "
            "slope -1.0 KiB/min over 9 fitted samples  "
            "GROWING (no plateau)\nidle cpu n/a (no /proc/self/stat)\n")
        self.assertIsNone(out["cpu_pct"])
        self.assertEqual(out["rss_start_mib"], 0.5)
        self.assertEqual(out["rss_peak_mib"], 1536.0)
        self.assertEqual(out["rss_verdict"], "GROWING")

    def test_missing(self):
        self.assertEqual(stress.parse_idle_stdout("")["cpu_pct"], None)
        self.assertNotIn("rss_end_mib", stress.parse_idle_stdout(""))


class Profile(unittest.TestCase):
    def test_infer(self):
        self.assertEqual(
            stress.infer_profile(Path("/t/release/mindvault")), "release")
        self.assertEqual(
            stress.infer_profile(Path("/t/debug/examples/shot")), "debug")
        self.assertIn("unknown",
                      stress.infer_profile(Path("/opt/bin/mindvault")))
        self.assertEqual(stress.infer_profile(None), "missing")

    def test_release_searched_first(self):
        # Regression: debug used to win unconditionally, so a release
        # footprint run could silently measure debug binaries.
        import os, tempfile
        with tempfile.TemporaryDirectory() as td:
            for prof in ("debug", "release"):
                d = Path(td) / prof
                d.mkdir()
                (d / "mindvault").write_text("x")
                (d / "mindvault").chmod(0o755)
            old = os.environ.get("CARGO_TARGET_DIR")
            os.environ["CARGO_TARGET_DIR"] = td
            os.environ.pop("MV_STRESS_BIN_DIR", None)
            try:
                self.assertEqual(
                    stress.find_bin("mindvault", None, "release").parent.name,
                    "release")
                self.assertEqual(
                    stress.find_bin("mindvault", None).parent.name, "debug")
            finally:
                if old is None:
                    os.environ.pop("CARGO_TARGET_DIR", None)
                else:
                    os.environ["CARGO_TARGET_DIR"] = old


def record(**kw):
    base = dict(schema=1, app="MindVault", host_label="laptop",
                profile="release", renderer="hardware",
                vault=dict(notes=10036, hash="abc123"),
                metrics=dict(cold_start_s=0.1, install_bytes=50 * 1048576),
                method="m")
    base.update(kw)
    return base


class Compare(unittest.TestCase):
    def test_publishable(self):
        ob = record(app="Obsidian", version="1.x")
        md, problems = stress.compare_records(record(), ob)
        self.assertEqual(problems, [])
        self.assertIn("50.0 MiB", md)
        self.assertNotIn("NOT PUBLISHABLE", md)

    def test_mismatched_vault_refused(self):
        ob = record(app="Obsidian", vault=dict(notes=10036, hash="zzz"))
        md, problems = stress.compare_records(record(), ob)
        self.assertTrue(any("vault hashes differ" in p for p in problems))
        self.assertIn("NOT PUBLISHABLE", md)

    def test_debug_vs_obsidian_refused(self):
        md, problems = stress.compare_records(
            record(profile="debug"), record(app="Obsidian"))
        self.assertTrue(any("not release" in p for p in problems))

    def test_different_host_refused(self):
        _, problems = stress.compare_records(
            record(), record(app="Obsidian", host_label="VM"))
        self.assertTrue(any("host labels differ" in p for p in problems))

    def test_template_shape(self):
        t = stress.obsidian_template()
        self.assertEqual(set(t["metrics"]), set(stress.COMPARE_METRICS))


if __name__ == "__main__":
    unittest.main()
