"""Windows x64 Debug acceptance test for a disposable, signed Loomterm installation.

Run from the repository root with Python 3.10+ and cryptography 43+.
python -B scripts/r5-update.py target/msvc/x86_64-pc-windows-msvc/debug
The build directory is read only. A private COM class is activated without
writing registration or handing off user work. The test key never leaves RAM.
"""

import argparse
from contextlib import contextmanager
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess as sp
import tempfile
import time
from uuid import UUID

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

FILES = ("loomterm-desktop.exe", "loomterm-service.exe", "loomterm-handoff.exe",
         "loomterm-updater.exe", "conpty.dll", "OpenConsole.exe", "OpenConsoleProxy.dll",
         "bin/loomterm.exe", "bin/ltm.exe")
MANIFEST = "loom-install.json"
SIGNATURE = "loom-install.sig"
PUBLIC = "loom-release.pub"
PENDING = ".loom-update.pending"


def require(ok, *details):
    if not ok:
        raise RuntimeError(*details)


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def hashes(root):
    return {name: digest(root / name) for name in FILES}


def manifest(root, version):
    doc = dict(version=version, files=hashes(root))
    text = json.dumps(doc, separators=(",", ":")).encode()
    (root / MANIFEST).write_bytes(text)
    return text


def data_snapshot(roots):
    return [{str(p.relative_to(root)): digest(p) for p in root.rglob("*") if p.is_file()}
            for root in roots]


@contextmanager
def hold_without_delete_sharing(path):
    """The non-product Python process holds a read-only file without delete sharing."""
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    create = kernel.CreateFileW
    create.argtypes = [ct.c_wchar_p, ct.c_uint32, ct.c_uint32, ct.c_void_p,
                       ct.c_uint32, ct.c_uint32, ct.c_void_p]
    create.restype = ct.c_void_p
    handle = create(str(path), 0x80000000, 1, None, 3, 0, None)
    if handle == ct.c_void_p(-1).value:
        raise ct.WinError(ct.get_last_error())
    try:
        yield
    finally:
        kernel.CloseHandle(ct.c_void_p(handle))


def activate_private_relay(root, relay):
    # Same seed and version/variant bits as loom_platform::handoff::private_class_id.
    raw = bytearray(hashlib.sha256(str(root).encode()).digest()[:16])
    raw[6] = raw[6] & 15 | 80
    raw[8] = raw[8] & 63 | 128
    clsid = ct.create_string_buffer(UUID(bytes=bytes(raw)).bytes_le)
    iid = ct.create_string_buffer(UUID("00000000-0000-0000-c000-000000000046").bytes_le)
    ole = ct.WinDLL("ole32")
    require(ole.CoInitializeEx(None, 0) >= 0, "initialize COM")
    try:
        end = time.monotonic() + 10
        while relay.poll() is None and time.monotonic() < end:
            interface = ct.c_void_p()
            hr = ole.CoCreateInstance(clsid, None, 4, iid, ct.byref(interface))
            if hr >= 0:
                # Release the IUnknown reference obtained from this local server.
                vtable = ct.cast(interface, ct.POINTER(ct.POINTER(ct.c_void_p)))[0]
                release = ct.WINFUNCTYPE(ct.c_ulong, ct.c_void_p)(vtable[2])
                release(interface)
                return
            time.sleep(0.1)
        raise RuntimeError("private COM activation unavailable", relay.poll())
    finally:
        ole.CoUninitialize()


class Installation:
    def __init__(self, folder, sandbox):
        self.sandbox = sandbox
        self.install = sandbox / "installed"
        self.package = sandbox / "package"
        self.roots = [sandbox / name for name in ("idle", "working")]
        self.key = Ed25519PrivateKey.generate()
        self.events = []
        for root in self.roots:
            root.mkdir()
            (root / "preserve.txt").write_bytes(os.urandom(64))
        for directory in (self.install, self.package):
            (directory / "bin").mkdir(parents=True)
            for name in FILES:
                source = "loomterm-cli.exe" if name.startswith("bin/") else name
                shutil.copyfile(folder / source, directory / name)
                if directory == self.package:
                    with (directory / name).open("ab") as stream:
                        stream.write(b"\nR5 packaged 0.0.2\n")
        self.pub = self.key.public_key().public_bytes_raw()
        (self.install / PUBLIC).write_bytes(self.pub)
        self.old = manifest(self.install, "0.0.1")
        self.new = self.sign()
        require(all(json.loads(self.old)["files"][n] != json.loads(self.new)["files"][n]
                    for n in FILES), "all nine images must change")

    def sign(self, version="0.0.2"):
        data = manifest(self.package, version)
        (self.package / SIGNATURE).write_bytes(self.key.sign(data))
        return data

    def verify(self, expected, snapshot=None):
        require(not (self.install / PENDING).exists(), "pending transaction")
        require((self.install / PUBLIC).read_bytes() == self.pub, "public key changed")
        require((self.install / MANIFEST).read_bytes() == expected, "wrong manifest")
        require(hashes(self.install) == json.loads(expected)["files"], "mixed installation")
        if snapshot is not None:
            require(data_snapshot(self.roots) == snapshot, "environment data changed")

    def start(self, name, *args, root=None, interrupt=False):
        root = root or self.roots[0]
        env = dict(os.environ, LOOMTERM_ROOT=str(root), TEMP=str(self.sandbox), TMP=str(self.sandbox))
        env.pop("LOOM_TEST_INTERRUPT_AFTER", None)
        if interrupt:
            env["LOOM_TEST_INTERRUPT_AFTER"] = str(interrupt)
        return sp.Popen([self.install / name, *args], cwd=root, env=env, stdin=sp.DEVNULL,
                        stdout=sp.PIPE, stderr=sp.PIPE, creationflags=sp.CREATE_NO_WINDOW)

    def cli(self, root, *args, allow_error=False):
        child = self.start("bin/loomterm.exe", "--json", *args, root=root)
        out, err = child.communicate(timeout=25)
        require(allow_error or child.returncode == 0, args, out[-1024:], err[-1024:])
        return json.loads(out)

    def update(self, case, status, detail=None, *, drain=False, recover=False, interrupt=False):
        args = ["recover"] if recover else ["apply", self.package]
        if drain:
            args.append("--drain")
        start = time.monotonic()
        child = self.start("loomterm-updater.exe", *args, interrupt=interrupt)
        # A detached executor inherits both pipes. EOF includes its result even
        # when the original updater has already exited to allow self-replacement.
        out, err = child.communicate(timeout=120)
        if interrupt:
            require((self.install / PENDING).is_file(), "missing recovery journal", out, err)
            result = {"status": "interrupted"}
        else:
            require(out.strip(), "executor returned no JSON", case, err[-2048:])
            result = json.loads(out)
        print(case, result, flush=True)
        require(result["status"] == status, case, result, err[-1024:])
        if detail is not None:
            require(result.get("detail") == detail, case, result)
        self.events.append(dict(case=case, ms=round(1000 * (time.monotonic() - start)), result=result))
        return result

    def cross_environment(self):
        hosts = []
        active = self.roots[1]
        try:
            for root in self.roots:
                command = self.start("loomterm-service.exe", "--launcher-identity", root=root)
                identity, err = command.communicate(timeout=10)
                require(command.returncode == 0 and json.loads(identity)["pid"] == os.getpid(),
                        "launcher identity", err)
                (root / ".owner.json").write_bytes(identity)
                host = self.start("loomterm-service.exe", "--data-root", root, root=root)
                hosts.append((root, host))
                end = time.monotonic() + 15
                while self.cli(root, "service", "status", allow_error=True).get("state") != "ready":
                    require(host.poll() is None and time.monotonic() < end, "startup", host.poll())
                    time.sleep(0.05)
            work = self.cli(active, "new", "--", "cmd.exe", "/d", "/q", "/k")
            target = work["terminal_id"]
            before = [self.cli(root, "service", "status") for root in self.roots]
            expected = {s["env_id"]: s["active"] for s in before}
            require(sorted(expected.values()) == [0, 1], before)
            busy = self.update("cross_environment", "busy")
            require(busy["processes"], "no image evidence")
            require({h["env_id"]: h["active"] for h in busy["hosts"]} == expected, busy)
            for root, status in zip(self.roots, before):
                now = self.cli(root, "service", "status")
                require(now["state"] == "ready" and now["instance_id"] == status["instance_id"],
                        "default update drained an environment", now)
            self.verify(self.old)
            self.update("explicit_drain", "busy", drain=True)
            waiting = self.cli(active, "service", "status")
            require(waiting["drain"] == "wait" and waiting["surviving_ids"] == [target], waiting)
            self.cli(active, "send", target, "--enter", "exit")
            for root, host in hosts:
                out, err = host.communicate(timeout=20)
                require(host.returncode == 0, "drain failed", out, err)
            self.verify(self.old)
        finally:
            for root, host in hosts:
                if host.poll() is None:
                    self.cli(root, "service", "stop", "--terminate", allow_error=True)
                    host.communicate(timeout=20)

    def relay(self, blocked):
        start = time.monotonic()
        relay = self.start("loomterm-handoff.exe", "-Embedding")
        try:
            if not blocked:
                activate_private_relay(self.roots[0], relay)
        finally:
            _, err = relay.communicate(timeout=38)
        seconds = time.monotonic() - start
        if blocked:
            require(relay.returncode != 0 and seconds < 10, "private COM gate was open", err)
        else:
            require(relay.returncode == 0, "private COM activation", err)
        self.events.append(dict(case="private_com", blocked=blocked, seconds=round(seconds, 3)))

    def exercise(self):
        self.cross_environment()
        snapshot = data_snapshot(self.roots)
        # Deny only FILE_ADD_FILE on this disposable directory. Leave the
        # inherited ACL, all children and system-wide permissions untouched.
        require(self.install.resolve().parent == self.sandbox.resolve()
                and self.sandbox.name.startswith("a14-"), "unexpected ACL fixture")
        acl = [Path(os.environ["SystemRoot"]) / "System32/icacls.exe", self.install]
        sp.run([*acl, "/deny", "*S-1-1-0:(WD)"], check=True, stdout=sp.DEVNULL)
        try:
            self.update("unwritable_directory", "error", "directory_not_writable")
        finally:
            sp.run([*acl, "/remove:d", "*S-1-1-0"], check=True, stdout=sp.DEVNULL)
        self.verify(self.old, snapshot)
        with hold_without_delete_sharing(self.install / "conpty.dll"):
            self.update("non_product_lock", "error", "file_in_use")
        self.verify(self.old, snapshot)
        path = self.install / "OpenConsoleProxy.dll"
        path.chmod(stat.S_IREAD)
        try:
            self.update("read_only_target", "error", "access_denied")
        finally:
            path.chmod(stat.S_IWRITE)
        self.verify(self.old, snapshot)
        candidate = self.package / "loomterm-service.exe"
        good = candidate.read_bytes()
        candidate.unlink()
        self.update("missing_service", "error", "invalid_package")
        self.verify(self.old, snapshot)
        candidate.write_bytes(good + b"tampered")
        self.update("checksum_failure", "error", "invalid_package")
        self.verify(self.old, snapshot)
        candidate.write_bytes(good)
        (self.package / SIGNATURE).write_bytes(bytes(64))
        self.update("bad_signature", "error", "invalid_package")
        self.verify(self.old, snapshot)
        self.sign("0.0.1")
        self.update("non_increasing_version", "error", "invalid_package")
        self.verify(self.old, snapshot)
        self.sign()
        self.update("after_four_replacements", "interrupted", interrupt=4)
        mixed = hashes(self.install)
        changed = [n for n in FILES if mixed[n] != json.loads(self.old)["files"][n]]
        require(len(changed) == 4, "expected a four-file interruption", changed)
        self.events[-1]["changed"] = changed
        for name in ("bin/loomterm.exe", "bin/ltm.exe"):
            cli = self.start(name, "version")
            out, err = cli.communicate(timeout=15)
            require(cli.returncode != 0, "new CLI admitted during replacement", out, err)
        self.relay(blocked=True)
        self.update("restart_recovery", "recovered", recover=True)
        self.verify(self.old, snapshot)
        self.relay(blocked=False)
        self.update("after_updater_replacement", "interrupted", interrupt=len(FILES))
        require(hashes(self.install) == json.loads(self.new)["files"], "self update interrupted early")
        self.update("recover_via_new_updater", "recovered", recover=True)
        self.verify(self.old, snapshot)
        # If the new updater itself cannot start, the external executor
        # retained across the interruption must be sufficient for recovery.
        updater = self.package / "loomterm-updater.exe"
        healthy = updater.read_bytes()
        updater.write_bytes(b"broken updater")
        self.sign()
        self.update("unbootable_updater", "interrupted", interrupt=len(FILES))
        helper = self.install.with_name("installed.loom-executor.exe")
        child = self.start(helper, "recover", self.install)
        out, err = child.communicate(timeout=120)
        require(json.loads(out)["status"] == "recovered", out, err)
        self.events.append(dict(case="standalone_recovery", result=json.loads(out)))
        self.verify(self.old, snapshot)
        updater.write_bytes(healthy)
        # A correctly signed batch can still fail at process launch.
        candidate.write_bytes(b"bad image")
        self.sign()
        self.update("health_failure", "rolled_back")
        self.verify(self.old, snapshot)
        self.relay(blocked=False)
        self.verify(self.old, snapshot)
        candidate.write_bytes(good)
        require(self.sign() == self.new, "package restoration")
        self.update("complete_self_update", "updated")
        self.verify(self.new, snapshot)
        self.relay(blocked=False)
        self.verify(self.new, snapshot)
        return dict(old=json.loads(self.old), new=json.loads(self.new), events=self.events,
                    environment_hashes=snapshot, unchanged=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    args = parser.parse_args()
    require(os.name == "nt" and args.build.name.lower() == "debug", "Windows Debug build required")
    require(Path("Cargo.toml").is_file() and Path("scripts/loomterm-msvc.ps1").is_file(),
            "run at repository root")
    run = Path("target/runs/r5-validation").resolve()
    run.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="a14-", dir=run) as temp:
        audit = Installation(args.build.resolve(strict=True), Path(temp)).exercise()
    audit["sandbox_removed"] = not Path(temp).exists()
    (run / "a14.json").write_text(json.dumps(audit, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
