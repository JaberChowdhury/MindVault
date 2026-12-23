import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location(
    "update_manifest", pathlib.Path(__file__).with_name("update-manifest.py"))
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)


class ManifestTest(unittest.TestCase):
    def test_build(self):
        m = mod.build("v0.0.3", "JaberChowdhury/MindVault", " notes ",
                      [("SHA256SUMS", 10),
                       ("mindvault-v0.0.3-linux-x86_64.tar.gz", 42)])
        self.assertEqual(m["schema"], 1)
        self.assertEqual(m["version"], "0.0.3")
        self.assertFalse(m["prerelease"])
        self.assertEqual(m["notes"], "notes")
        self.assertEqual(
            m["assets"][1]["url"],
            "https://github.com/JaberChowdhury/MindVault/releases/"
            "download/v0.0.3/mindvault-v0.0.3-linux-x86_64.tar.gz")

    def test_prerelease(self):
        self.assertTrue(mod.build("v1.0.0-rc.1", "a/b", "", [])["prerelease"])


if __name__ == "__main__":
    unittest.main()
