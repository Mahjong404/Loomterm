"""Select a CI scope, then enforce the dependency boundary on each native host."""

import json
import os
import re
import subprocess
import sys

HEADLESS = tuple(f"crates/{name}/" for name in (
    "daemon", "runtime", "loom-core", "loom-api", "loom-platform",
    "loom-protocol", "loom-provider", "loom-client", "loom-runtime", "loom-updater",
)) + tuple(f"apps/loomterm-{name}/" for name in ("cli", "service", "handoff", "updater"))
PACKAGING = ("packaging/", "assets/icons/", "scripts/windows-zip.ps1", "scripts/windows-installer.ps1",
             "scripts/windows-install-check.ps1", "scripts/windows-user-path.ps1",
             "scripts/test_windows_package.ps1", "scripts/mac-app.sh",
             "scripts/linux-build.sh", "scripts/linux-common.sh", "scripts/linux-tar.sh",
             "scripts/linux-deb.sh", "scripts/linux-rpm.sh", "scripts/linux-appimage.sh",
             "scripts/linux-packages.sh", "scripts/linux-package-test.sh", "scripts/linux-gui-test.py",
             "scripts/release-licenses.py", "apps/loomterm-desktop/build.rs",
             "apps/loomterm-desktop/resources.rc", "crates/loom-updater/examples/seal-package.rs",
             ".github/workflows/ci.yml", ".github/workflows/linux-packages.yml")
DOC = re.compile(
    r"AGENTS\.md|README(?:\.[^/]+)?\.md|docs/.+\.md|\.gitignore"
    r"|\.github/pull_request_template\.md|\.github/ISSUE_TEMPLATE/.+",
    re.DOTALL,
)
GUI = re.compile(r"^(ely-gpui|gpui|ash |d3d12 |metal |wgpu|windows[-_]capture)", re.MULTILINE)
NO_RUNTIME = {"loom-core", "loom-api", "loom-platform", "loom-protocol", "loomterm-cli",
              "loom-client", "loomterm-handoff", "loom-updater", "loomterm-updater"}


def classify(event, branch, files=(), ready=True, scope="auto", package=False):
    if event == "workflow_dispatch":
        if scope not in ("auto", "headless", "full"):
            raise ValueError(scope)
        package = package or branch == "main"
        return True, "full" if package or scope == "auto" else scope, package
    code = [path for path in files if not DOC.fullmatch(path)]
    if event != "pull_request" or not ready or not code:
        return False, "headless", False
    if branch == "main":
        return True, "full", True
    if any(path.startswith(PACKAGING) for path in code):
        return True, "full", True
    if all(path.startswith(HEADLESS) for path in code):
        return True, "headless", False
    return True, "full", False


def changes():
    env = os.environ
    event = env["GITHUB_EVENT_NAME"]
    files = []
    if event != "workflow_dispatch":
        base = env["BASE"]
        subprocess.run(["git", "diff", "--check", base, "HEAD"], check=True)
        diff = subprocess.check_output(
            ["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD"]
        )
        files = [os.fsdecode(path) for path in diff.split(b"\0") if path]
    build, scope, package = classify(
        event, env["TARGET_BRANCH"], files, env["READY_PR"] == "true",
        env.get("SCOPE") or "auto", env.get("PACKAGE") == "true",
    )
    output = f"build={build}\nscope={scope}\npackage={package}".lower()
    print(output)
    with open(env["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        print(output, file=out)


def check(scope):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
    ))
    desktop = {"loomterm", "loomterm-desktop", "loom-ui"}
    names = sorted(pkg["name"] for pkg in metadata["packages"]
                   if pkg["id"] in metadata["workspace_members"] and pkg["name"] not in desktop)
    if not {"loomterm-runtime", "loomterm-daemon"}.issubset(names):
        sys.exit("Missing headless workspace members")
    args = []
    for name in names:
        tree = subprocess.check_output([
            "cargo", "tree", "--locked", "-p", name, "--edges", "normal,build", "--prefix", "none",
        ]).decode("utf-8")
        if GUI.search(tree) or (name in NO_RUNTIME and re.search(r"^loom(?:(?:term)?-runtime|-provider) ", tree, re.M)):
            sys.exit(f"INV-01 dependency violation in {name}\n{tree}")
        print(f"INV-01 {name} OK", flush=True)
        args.extend(["-p", name])
    if scope == "headless":
        subprocess.run(["cargo", "clippy", "--locked", *args, "--all-targets", "--", "-D", "warnings"],
                       check=True)
        subprocess.run(["cargo", "test", "--locked", *args, "--", "--test-threads=1"], check=True)
    elif scope != "full":
        sys.exit("Invalid scope")


if __name__ == "__main__":
    if sys.argv[1:] == ["changes"]:
        changes()
    else:
        check(*sys.argv[1:])
