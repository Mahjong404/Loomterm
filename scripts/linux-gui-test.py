#!/usr/bin/env python3
"""Checks an X11 window and PTY, leaving user settings alone."""

import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time

from PIL import Image, ImageStat


def output(args, *, env=None):
    try:
        return subprocess.check_output(
            args, text=True, stderr=subprocess.DEVNULL, timeout=5, env=env
        )
    except subprocess.CalledProcessError as error:
        detail = (error.output or "").strip()
        raise RuntimeError(
            f"linux-gui-test: command failed ({error.returncode}): {args}; {detail}"
        ) from error


def app_window(process_id):
    tree = output(["xwininfo", "-root", "-tree"])
    for window_id in re.findall(r"^\s+(0x[0-9a-f]+) ", tree, re.M):
        prop = output(["xprop", "-id", window_id, "_NET_WM_PID"])
        found = re.search(r"= (\d+)", prop)
        if not found:
            continue
        candidate = int(found.group(1))
        for _ in range(16):
            if candidate == process_id:
                if "IsViewable" in output(["xwininfo", "-id", window_id]):
                    return window_id
                break
            try:
                status = Path("/proc", str(candidate), "status").read_text()
                candidate = int(re.search(r"^PPid:\s+(\d+)", status, re.M).group(1))
            except (FileNotFoundError, AttributeError):
                break
    return None


def painted(window_id, base):
    dump = base / "window.xwd"
    subprocess.run(["xwd", "-silent", "-screen", "-id", window_id, "-out", str(dump)],
                   check=True, timeout=5)
    raw = dump.read_bytes()
    header = struct.unpack(">25I", raw[:100])
    if header[11] != 32:
        raise RuntimeError("linux-gui-test: expected a 32-bit X11 capture")
    frame = Image.frombytes(
        "RGB", (header[4], header[5]), raw[header[0] + header[19] * 12 :],
        "raw", "BGRX" if header[7] == 0 else "XRGB", header[12], 1,
    )
    frame.save(base / "window.png")
    return sum(ImageStat.Stat(frame).stddev) > 10


def main():
    if len(sys.argv) < 2 or os.getuid() == 0:
        raise RuntimeError("linux-gui-test: pass a program and run as a regular user")
    if not os.environ.get("DISPLAY"):
        raise RuntimeError("linux-gui-test: requires X11; use xvfb-run for CI")
    for tool in ("xwininfo", "xprop", "xwd", "xdotool"):
        if not shutil.which(tool):
            raise RuntimeError(f"linux-gui-test: missing {tool}")
    parent = os.environ.get("LINUX_TEST_OUTPUT")
    if parent:
        Path(parent).mkdir(parents=True, exist_ok=True)
    base = Path(tempfile.mkdtemp(prefix="loomterm-gui-", dir=parent))
    proof = base / "shell-environment.txt"
    runtime = base / "runtime"
    runtime.mkdir(mode=0o700)
    env = os.environ.copy()
    env.pop("WAYLAND_DISPLAY", None)
    env.pop("LOOMTERM_ROOT", None)
    env.update(
        XDG_CONFIG_HOME=str(base / "config"), XDG_DATA_HOME=str(base / "data"),
        XDG_CACHE_HOME=str(base / "cache"), XDG_RUNTIME_DIR=str(runtime),
        RUST_LOG=env.get("RUST_LOG", "loomterm=debug,gpui_wgpu=info"),
    )
    data_root = str(base / "data" / "Loomterm-v1")
    cli = env["LOOMTERM_TEST_CLI"]
    log_path = base / "app.log"
    with log_path.open("w") as log:
        process = subprocess.Popen(sys.argv[1:], env=env, stdout=log,
                                   stderr=subprocess.STDOUT, start_new_session=True)
        try:
            deadline = time.monotonic() + 20
            window_id = None
            while time.monotonic() < deadline and process.poll() is None:
                window_id = app_window(process.pid)
                if window_id and painted(window_id, base):
                    break
                time.sleep(0.25)
            else:
                result = process.poll()
                if result is None:
                    raise RuntimeError(
                        "linux-gui-test: application stayed alive without a painted window"
                    )
                raise RuntimeError(
                    f"linux-gui-test: application exited {result} before a painted window"
                )
            geometry = output(["xwininfo", "-id", window_id])
            width = int(re.search(r"Width: (\d+)", geometry).group(1))
            height = int(re.search(r"Height: (\d+)", geometry).group(1))
            # The initial Workspace is empty in a fresh profile. Click its centered
            # New terminal button before waiting for the configured shell's proof.
            xdotool_x = min(width - 10, width // 2 + 130)
            xdotool_y = max(80, height // 2)
            subprocess.run(
                ["xdotool", "windowfocus", window_id, "mousemove", "--sync", "--window",
                 window_id, str(xdotool_x), str(xdotool_y), "click", "1"],
                check=True, timeout=5,
            )
            # The current desktop starts the user's default shell through the
            # Provider. Type a short POSIX command into that real PTY instead
            # of relying on the removed v0.0.1 settings.json shell override.
            command = (
                f'printf \'%s\\n\' "${{LD_LIBRARY_PATH-unset}}" > '
                f"{shlex.quote(str(proof))}"
            )
            subprocess.run(
                ["xdotool", "type", "--clearmodifiers", "--delay", "1", command],
                check=True, timeout=5,
            )
            subprocess.run(["xdotool", "key", "Return"], check=True, timeout=5)
            shell_deadline = time.monotonic() + 20
            while time.monotonic() < shell_deadline and not proof.exists() and process.poll() is None:
                time.sleep(0.25)
            if not proof.exists():
                raise RuntimeError(
                    f"linux-gui-test: first-terminal button did not start the configured shell, "
                    f"application exit status {process.poll()}"
                )
            if not painted(window_id, base):
                raise RuntimeError("linux-gui-test: terminal window did not paint its frame")
            if proof.read_text().strip() != env.get("LD_LIBRARY_PATH", "unset"):
                raise RuntimeError("linux-gui-test: library path leaked into the shell")
            print(output(["xprop", "-id", window_id, "WM_CLASS", "_NET_WM_NAME"]).strip())
            before = json.loads(output(
                [cli, "--json", "--data-root", data_root, "list"], env=env
            ))
            if len(before.get("terminals", [])) != 1:
                raise RuntimeError("linux-gui-test: expected one service-owned PTY")
            terminal_id = before["terminals"][0]
            subprocess.run(["xdotool", "windowfocus", window_id, "key", "ctrl+shift+q"],
                           check=True, timeout=5)
            result = process.wait(timeout=10)
            if result:
                raise RuntimeError(f"linux-gui-test: application exited {result}")
            after = json.loads(output(
                [cli, "--json", "--data-root", data_root, "list"], env=env
            ))
            if len(after.get("terminals", [])) != 1 or after["terminals"][0] != terminal_id:
                raise RuntimeError("linux-gui-test: terminal changed on GUI detach")
            print(f"PASSED: X11 window, painted frame, PTY, child environment and detach; {base}")
        except BaseException:
            print(log_path.read_text(), file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                process.wait(timeout=10)
            subprocess.run([cli, "--json", "--data-root", data_root, "service", "stop", "--terminate"],
                           capture_output=True, timeout=15, check=False, env=env)


if __name__ == "__main__":
    main()
