"""Run with a Release bin directory and its matching loomterm_daemon libtest executable."""
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import secrets
import statistics
import subprocess as sp
import sys
import tempfile
import time

user = c.WinDLL("user32", use_last_error=True)
callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
user.EnumWindows.argtypes = [callback, w.LPARAM]
user.GetWindowThreadProcessId.argtypes = [w.HWND, c.POINTER(w.DWORD)]
user.GetWindowTextW.argtypes = [w.HWND, w.LPWSTR, c.c_int]
user.IsWindowVisible.argtypes = [w.HWND]
user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]


def wait(check, seconds=20):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.05)
    raise TimeoutError(check.__name__)


def owned_window(pid, title):
    found = []
    @callback
    def visit(hwnd, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if owner.value == pid and user.IsWindowVisible(hwnd):
            name = c.create_unicode_buffer(512)
            user.GetWindowTextW(hwnd, name, len(name))
            if title in name.value:
                found.append(hwnd)
        return True
    user.EnumWindows(visit, 0)
    return next(iter(found), None)


def smoke(bins, host, root):
    state = root / "state"
    measure = "--measure" in sys.argv[3:]
    env = dict(os.environ, LOOMTERM_TEST_SUPERVISED_DAEMON_ROOT=str(root),
               LOOMTERM_ROOT=str(root / "product"), RUST_BACKTRACE="1")
    if measure:
        env["RUST_LOG"] = "info,elyterminal::term::paint=trace"
    options = dict(cwd=root, env=env, creationflags=sp.CREATE_NO_WINDOW)
    daemon = bins / "loomterm-daemon.exe"
    windows = []
    title = "Loomterm remote " + secrets.token_hex(4)

    def rpc(*args, optional=False):
        p = sp.run([daemon, "--state-dir", state, *args], capture_output=True,
                   text=True, encoding="utf-8", timeout=12, **options)
        if p.returncode and optional:
            return None
        if p.returncode:
            raise RuntimeError(p.stderr)
        return json.loads(p.stdout)

    def attach():
        start = time.perf_counter()
        log = root / f"gui-{len(windows)}.log"
        with log.open("wb") as output:
            p = sp.Popen([bins / "loomterm.exe", "--remote", "--state-dir", state],
                         stdout=output, stderr=sp.STDOUT, **options)
        windows.append(p)
        def visible():
            if p.poll() is not None:
                raise RuntimeError(f"GUI exited {p.returncode}: {log.read_text(errors='replace')[-6000:]}")
            return owned_window(p.pid, title)
        hwnd = wait(visible)
        print(f"GUI {p.pid}: visible owned window with Terminal title in {(time.perf_counter()-start)*1000:.1f} ms", flush=True)
        return p, hwnd

    def normal_close(p, hwnd):
        if not user.PostMessageW(hwnd, 0x0010, 0, 0):
            raise c.WinError(c.get_last_error())
        assert p.wait(timeout=20) == 0

    def profile(label, hwnd, log, processes):
        # Only message the owned test window; keyboard focus may belong to another application.
        import psutil
        measured = [psutil.Process(process.pid) for process in processes]
        before = [process.cpu_times() for process in measured]
        time.sleep(1)
        cpu = sum(sum(process.cpu_times()[:2]) - sum(old[:2]) for process, old in zip(measured, before))
        private = sum(process.memory_info().private for process in measured)
        print(f"{label} private MiB {private / 1048576:.1f}, idle CPU {cpu:.4f} s/1 s, "
              f"threads {sum(p.num_threads() for p in measured)}, handles {sum(p.num_handles() for p in measured)}",
              flush=True)
        samples = []
        with log.open("rb") as painted:
            painted.seek(0, 2)
            for _ in range(5):
                marker = secrets.token_hex(6)
                for ch in f"cls & echo {marker}":
                    if not user.PostMessageW(hwnd, 0x0102, ord(ch), 1):
                        raise c.WinError(c.get_last_error())
                entered = time.perf_counter()
                if not user.PostMessageW(hwnd, 0x0100, 13, 0x001C0001):
                    raise c.WinError(c.get_last_error())
                user.PostMessageW(hwnd, 0x0101, 13, 0xC01C0001)
                expected = f'row 0 Some("{marker}")'.encode()
                observed = b""
                while expected not in observed:
                    if time.perf_counter() - entered > 5:
                        raise TimeoutError(f"{label} submitted input to first-row paint; last trace: {observed[-850:]!r}")
                    observed = (observed + painted.read())[-65536:]
                    if expected not in observed:
                        time.sleep(0.002)
                samples.append((time.perf_counter() - entered) * 1000)
        print(f"{label} Enter dispatch to first-row paint trace, five samples ms {samples}; "
              f"median {statistics.median(samples):.2f}, max {max(samples):.2f}", flush=True)

    server = sp.Popen([host, "--exact", "server::supervised_tests::supervised_daemon_child", "--nocapture"], **options)
    try:
        ready = wait(lambda: rpc("status", optional=True))
        assert ready["instance"]["pid"] == server.pid
        shell = Path(os.environ["SystemRoot"]) / "System32" / "cmd.exe"
        status = rpc("new", "--cwd", str(root), "--", str(shell), "/d", "/q", "/k", f"title {title}")["status"]
        terminal = status["terminal"]
        secret = secrets.token_hex(12)
        rpc("send", terminal, f"set LOOMTERM_SMOKE_SECRET={secret}\r")
        p, hwnd = attach()
        if measure:
            profile("Remote", hwnd, root / "gui-0.log", [server, p])
        normal_close(p, hwnd)
        p, _ = attach()
        p.kill()
        p.wait(timeout=10)

        p, hwnd = attach()
        rpc("send", terminal, "echo RECONNECTED-%LOOMTERM_SMOKE_SECRET%\r")

        def same_shell():
            reply = rpc("inspect", terminal)
            assert ready["instance"] == reply["instance"] and status["pid"] == reply["status"]["pid"]
            return "RECONNECTED-" + secret in (reply["status"].get("screen") or "")
        wait(same_shell)
        normal_close(p, hwnd)
        rpc("stop")
        assert server.wait(timeout=15) == 0
        if measure:
            log = root / "embedded.log"
            with log.open("wb") as output:
                embedded = sp.Popen([bins / "loomterm.exe", "-d", root, "-e", shell, "/d", "/q", "/k",
                                     f"title {title}"], stdout=output, stderr=sp.STDOUT, **options)
            windows.append(embedded)
            hwnd = wait(lambda: owned_window(embedded.pid, title))
            profile("Embedded", hwnd, log, [embedded])
            normal_close(embedded, hwnd)
        print("Normal and forced GUI exits preserved the shell variable across reattach.", flush=True)
    finally:
        for p in windows:
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=10)
        if server.poll() is None:
            try:
                rpc("stop", optional=True)
                server.wait(timeout=15)
            finally:
                if server.poll() is None:
                    server.kill()
                    server.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="ltr-") as directory:
        smoke(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(strict=True), Path(directory))
