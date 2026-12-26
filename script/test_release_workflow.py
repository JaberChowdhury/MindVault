#!/usr/bin/env python3
"""Contract tests for .github/workflows/release.yml (Windows+Linux only).

Tag releases must schedule Linux + Windows and nothing else: macOS,
Android and Flatpak are manual-dispatch opt-ins, publish completeness
is Linux+Windows, and signing activates only via secrets/vars.
Text-based on purpose (no PyYAML dependency in CI); when PyYAML is
available the file is also parsed as YAML.
"""
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
WF = (ROOT / ".github/workflows/release.yml").read_text()


class ReleaseWorkflowTest(unittest.TestCase):
    def test_yaml_parses_when_pyyaml_available(self):
        try:
            import yaml
        except ImportError:
            self.skipTest("PyYAML not installed")
        doc = yaml.safe_load(WF)
        self.assertEqual(
            sorted(doc["jobs"]), ["android", "build", "publish", "setup"])

    def test_opt_in_inputs_default_off(self):
        for name in ("include_macos", "include_android", "include_flatpak"):
            block = re.search(rf"{name}:\n(?:.*\n)*?\s+default: (\w+)", WF)
            self.assertIsNotNone(block, name)
            self.assertEqual(block.group(1), "false", name)

    def test_default_matrix_is_linux_and_windows_only(self):
        # The setup job's default (non-opt-in) matrix literal.
        self.assertIn('matrix="[${linux},${windows}]"', WF)
        self.assertIn(
            "INCLUDE_MACOS: ${{ github.event_name == 'workflow_dispatch'"
            " && inputs.include_macos }}", WF)
        # No static matrix entry can sneak macOS into a tag release.
        self.assertNotIn("- os: macos-latest", WF)

    def test_android_and_flatpak_are_dispatch_only(self):
        self.assertIn(
            "if: github.event_name == 'workflow_dispatch'"
            " && inputs.include_android", WF)
        self.assertIn("inputs.include_flatpak", WF)
        flatpak = re.search(r"Package Flatpak bundle.*\n\s+if: (.+)", WF)
        self.assertIn("workflow_dispatch", flatpak.group(1))

    def test_publish_completeness_is_linux_windows(self):
        loops = re.findall(r"for platform in ([^;]+); do", WF)
        self.assertTrue(loops)
        for loop in loops:
            self.assertEqual(loop.split(), ["linux-x86_64", "windows-x86_64"])

    def test_signing_is_config_only(self):
        for flag in ("HAS_AZURE_SIGNING", "HAS_SIGNTOOL_PFX",
                     "HAS_GPG_SIGNING"):
            self.assertIn(flag, WF)
        # Every signing step is gated on a presence flag.
        for name in re.findall(r"- name: (Sign [^\n]+)", WF):
            self.assertTrue(name, name)
        gated = re.findall(
            r"- name: Sign [^\n]+\n\s+if: ([^\n]+)", WF)
        self.assertGreaterEqual(len(gated), 4)
        for cond in gated:
            self.assertIn("HAS_", cond)

    def test_update_manifest_flow_unchanged(self):
        self.assertIn("script/update-manifest.py", WF)
        self.assertIn("Publish update.json manifest to main", WF)


if __name__ == "__main__":
    unittest.main()
