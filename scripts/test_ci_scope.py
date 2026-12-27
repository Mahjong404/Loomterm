import unittest

from ci_scope import classify


class ScopeTests(unittest.TestCase):
    def test_ready(self):
        doc = ["docs/en_us/design.md", "README.zh.md", "AGENTS.md"]
        for path in ["crates/loom-core/src/lib.rs", "apps/loomterm-cli/Cargo.toml",
                     "crates/daemon/build.rs", "crates/runtime/src/lib.rs"]:
            files = [path, *doc]
            self.assertEqual(classify("pull_request", "stage/r1", files), (True, "headless", False))
            self.assertEqual(classify("pull_request", "main", files), (True, "full", True))
            for full in ["src/lib.rs", "Cargo.lock", "build.rs", "README.md/script", "crates/loom-ui/a"]:
                self.assertEqual(classify("pull_request", "stage/r1", [*files, full]),
                                 (True, "full", False))
            self.assertEqual(classify("pull_request", "stage/r1", [*files, "src/a", "packaging/a"]),
                             (True, "full", True))
        for branch in ("stage/r1", "main"):
            self.assertEqual(classify("pull_request", branch, doc), (False, "headless", False))
            self.assertFalse(classify("pull_request", branch, ["src/lib.rs"], ready=False)[0])
        self.assertFalse(classify("push", "main", ["Cargo.toml"])[0])

    def test_dispatch(self):
        for scope in ("auto", "headless", "full"):
            self.assertEqual(classify("workflow_dispatch", "main", scope=scope), (True, "full", True))
            self.assertEqual(classify("workflow_dispatch", "stage/r1", scope=scope, package=True),
                             (True, "full", True))
            result = classify("workflow_dispatch", "stage/r1", scope=scope)
            self.assertEqual(result, (True, "headless" if scope == "headless" else "full", False))

    def test_platform_packaging_changes_request_full_package_ci(self):
        for path in (
            "scripts/linux-deb.sh",
            "scripts/linux-package-test.sh",
            "scripts/mac-app.sh",
            "scripts/windows-installer.ps1",
            "apps/loomterm-desktop/build.rs",
            "crates/loom-updater/examples/seal-package.rs",
            ".github/workflows/linux-packages.yml",
        ):
            self.assertEqual(classify("pull_request", "stage/r6", [path]), (True, "full", True))


if __name__ == "__main__":
    unittest.main()
