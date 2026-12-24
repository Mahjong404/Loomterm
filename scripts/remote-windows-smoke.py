"""Run with a Release bin directory and either --production or its Daemon libtest executable."""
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
    product = root / "product"
    use_default = "--default" in sys.argv[3:]
    test_control = "--control" in sys.argv[3:]
    if test_control:
        assert use_default and host is None
        settings = product / "config" / "Loomterm" / "settings.json"
        settings.parent.mkdir(parents=True)
        settings.write_text('{"control":true}', encoding="utf-8")
    state = product / "data" / "Loomterm" / "daemon" if use_default else root / "state"
    measure = "--measure" in sys.argv[3:]
    multipane = "--multipane" in sys.argv[3:]
    entry = [] if use_default else [
        "--workspace" if "--workspace" in sys.argv[3:] else "--remote"
    ]
    if not use_default:
        entry.extend(["--state-dir", state])
    env = dict(os.environ, LOOMTERM_ROOT=str(product), RUST_BACKTRACE="1")
    if host is not None:
        env["LOOMTERM_TEST_SUPERVISED_DAEMON_ROOT"] = str(root)
    if measure or multipane:
        env["RUST_LOG"] = "info,loomterm::term::paint=trace"
    options = dict(cwd=root, env=env, creationflags=sp.CREATE_NO_WINDOW)
    daemon = bins / "loomterm-daemon.exe"
    windows = []
    title = "Loomterm remote " + secrets.token_hex(4)

    def rpc(*args, optional=False):
        with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
            p = sp.run([daemon, "--state-dir", state, *args], stdin=sp.DEVNULL,
                       stdout=stdout, stderr=stderr, timeout=15, **options)
            if p.returncode and optional:
                return None
            if p.returncode:
                stderr.seek(0)
                raise RuntimeError(stderr.read().decode("utf-8", errors="replace"))
            stdout.seek(0)
            return json.load(stdout)

    def attach():
        start = time.perf_counter()
        log = root / f"gui-{len(windows)}.log"
        with log.open("wb") as output:
            p = sp.Popen([bins / "loomterm.exe", *entry],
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

    def control(*args, expected=0):
        result = sp.run([bins / "loomterm.exe", "ctl", *args], stdin=sp.DEVNULL,
                        capture_output=True, timeout=15, **options)
        assert result.returncode == expected, (args, result.stdout, result.stderr)
        return result.stdout.decode("utf-8")

    def check_control(pid, terminal, pane_count):
        rows = [row.split("\t", 3) for row in control("sessions").splitlines()]
        assert len(rows) == pane_count and any(row[0] == pid for row in rows), rows
        token = secrets.token_hex(6)
        # Join the marker in cmd so its echo on the command line cannot satisfy the assertion.
        control("send", pid, f"set CTL_TOKEN={token}")
        rpc("send", terminal, "echo CONTROL-%CTL_TOKEN%")
        control("key", pid, "enter")
        assert wait(lambda: f"CONTROL-{token}" in control("read", pid, "20"))
        assert f"CONTROL-{token}" in control("read", pid)
        print("Legacy ctl sessions, read, send, and key reached the Daemon Runtime.", flush=True)

    def add_panes(shell):
        for number in range(1, 6):
            snapshot = rpc("rpc", "workspace", '{"offset":0}')
            page = snapshot["page"]
            # Alternate axes to keep each pane above the renderer's minimum size.
            at = page["panes"][(number - 1) // 2]["id"]
            edit = {"instance": snapshot["instance"]["id"], "revision": page["revision"],
                    "edit": {"operation": "split", "tab": page["tab"]["id"], "pane": at,
                             "axis": "horizontal" if number % 2 else "vertical",
                             "launch": {"cwd": str(root), "program": [
                                 str(shell), "/d", "/q", "/k", f"title {title} & prompt $G"]}}}
            rpc("rpc", "workspace_edit", json.dumps(edit))
        page = rpc("rpc", "workspace", '{"offset":0}')["page"]
        assert len(page["panes"]) == 6
        return [pane["terminal"] for pane in page["panes"]]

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

    server = None
    production = None
    try:
        if host is None:
            import psutil
            ready = rpc("start")
            assert ready["phase"] == "ready"
            production = psutil.Process(ready["instance"]["pid"])
            print(f"Production Daemon {production.pid}", flush=True)
        else:
            server = sp.Popen([host, "--exact", "server::supervised_tests::supervised_daemon_child", "--nocapture"], **options)
            ready = wait(lambda: rpc("status", optional=True))
            assert ready["instance"]["pid"] == server.pid
        shell = Path(os.environ["SystemRoot"]) / "System32" / "cmd.exe"
        status = rpc("new", "--cwd", str(root), "--", str(shell), "/d", "/q", "/k", f"title {title}")["status"]
        terminal = status["terminal"]
        secret = secrets.token_hex(12)
        rpc("send", terminal, f"set LOOMTERM_SMOKE_SECRET={secret}\r")
        panes = add_panes(shell) if multipane else []
        p, hwnd = attach()
        if test_control:
            check_control(str(status["pid"]), terminal, len(panes) or 1)
        if multipane:
            gui_log = root / "gui-0.log"
            def visible_geometries():
                import re
                return len(set(re.findall(rb"paint Bounds \{ origin: Point \{[^}]+", gui_log.read_bytes()))) >= 6
            wait(visible_geometries)
            markers = []
            for pane in panes:
                marker = secrets.token_hex(3)
                rpc("send", pane, f"cls & echo {marker}\r")
                markers.append(marker.encode())
            def all_views_painted():
                log = gui_log.read_bytes()
                lines = (line for line in log.splitlines() if b'row ' in line)
                painted = b"\n".join(lines)
                return all(marker in painted for marker in markers)
            try:
                wait(all_views_painted)
            except TimeoutError as error:
                log = gui_log.read_bytes()
                missing = [marker for marker in markers if marker not in log]
                page = rpc("rpc", "workspace", '{"offset":0}')["page"]
                visible = [rpc("inspect", pane["terminal"])["status"]["screen"] for pane in page["panes"]]
                raise RuntimeError(f"Missing render markers {missing!r}, terminal screens {visible!r}, "
                                   f"last GUI trace {log[-2500:]!r}") from error
            print("Six visible panes rendered in the same production Workspace.", flush=True)
        if measure:
            profile("Remote", hwnd, root / "gui-0.log", [production or server, p])
        normal_close(p, hwnd)
        p, _ = attach()
        p.kill()
        p.wait(timeout=10)

        p, hwnd = attach()
        rpc("send", terminal, "echo RECONNECTED-%LOOMTERM_SMOKE_SECRET% & cd\r")

        def same_shell():
            reply = rpc("inspect", terminal)
            assert ready["instance"] == reply["instance"] and status["pid"] == reply["status"]["pid"]
            screen = reply["status"].get("screen") or ""
            return "RECONNECTED-" + secret in screen and str(root).casefold() in screen.casefold()
        wait(same_shell)
        normal_close(p, hwnd)
        if test_control:
            settings.write_text('{"control":false}', encoding="utf-8")
            control("sessions", expected=1)
        rpc("stop")
        if production is not None:
            production.wait(timeout=15)
        else:
            assert server.wait(timeout=15) == 0
        if measure:
            log = root / "embedded.log"
            with log.open("wb") as output:
                embedded = sp.Popen([bins / "loomterm.exe", "--embedded", "-d", root, "-e", shell, "/d", "/q", "/k",
                                     f"title {title}"], stdout=output, stderr=sp.STDOUT, **options)
            windows.append(embedded)
            hwnd = wait(lambda: owned_window(embedded.pid, title))
            profile("Embedded", hwnd, log, [embedded])
            normal_close(embedded, hwnd)
        print("Normal and forced GUI exits preserved the shell variable and working directory across reattach.", flush=True)
    finally:
        for p in windows:
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=10)
        if production is not None and production.is_running():
            rpc("stop", optional=True)
            production.wait(timeout=15)
        if server is not None and server.poll() is None:
            try:
                rpc("stop", optional=True)
                server.wait(timeout=15)
            finally:
                if server.poll() is None:
                    server.kill()
                    server.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="ltr-") as directory:
        host = None if sys.argv[2] == "--production" else Path(sys.argv[2]).resolve(strict=True)
        smoke(Path(sys.argv[1]).resolve(strict=True), host, Path(directory))
