"""Opt-in Windows x64 headless Release baseline. Requires Python 3.10+ and psutil.

After scripts/loomterm-msvc.ps1 -Action Metadata, build with
cargo build --locked --release --target x86_64-pc-windows-msvc -p loomterm-daemon --features loomterm-runtime/test-conpty
and pass the resulting loomterm-daemon.exe path. Use the bundled ConPTY beside it.
All CLI measurements include process creation, RPC, output and JSON decoding.
"""

import base64
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import psutil


def sample(name, count, operation):
    values = []
    for index in range(count):
        start = time.perf_counter_ns()
        operation(index)
        values.append((time.perf_counter_ns() - start) / 1e6)
    values.sort()
    print(name, count, "ms P50/P95/P99",
          *(round(values[math.ceil(count * q / 100) - 1], 3) for q in (50, 95, 99)))


def snapshot(label, processes):
    print(label, len(processes), "private B", sum(p.memory_info().private for p in processes),
          "threads", sum(p.num_threads() for p in processes),
          "handles", sum(p.num_handles() for p in processes))


def cpu_ms(process):
    cpu = process.cpu_times()
    return (cpu.user + cpu.system) * 1000


def image():
    # 4 MiB uncompressed RGBA, split into Kitty APC chunks.
    data = base64.b64encode(b"\x20\x40\x80\xff" * 1024**2)
    for offset in range(0, len(data), 4096):
        yield b"\x1b_G"
        if not offset:
            yield b"a=T,i=17,p=1,s=1024,v=1024,c=2,r=2,C=1,q=2,"
        yield b"m=1;" if offset + 4096 < len(data) else b"m=0;"
        yield data[offset:offset + 4096]
        yield b"\x1b\\"


def measure(exe, root):
    env = dict(os.environ, LOOMTERM_ROOT=str(root))
    state = root / "state"

    def cli(*args):
        proc = subprocess.run([exe, "--state-dir", state, "--idle-seconds", "120", *args],
                              cwd=root, env=env, timeout=30, capture_output=True)
        if proc.returncode:
            raise RuntimeError(args, proc.stderr.decode(errors="replace"))
        return json.loads(proc.stdout)

    def rpc(method, **params):
        return cli("rpc", method, json.dumps(params))

    def expect(term, marker):
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            screen = cli("inspect", term)["status"]["screen"]
            if marker in screen:
                return
            time.sleep(0.01)
        raise TimeoutError(marker, screen[-200:])

    terms, shells = [], []

    def grow(count):
        while len(terms) < count:
            # Respect the 64-Tab ceiling. Add one duplicate Pane per Tab.
            if len(terms) < 50:
                status = cli("new", "--cwd", root, "--", os.environ["COMSPEC"], "/d", "/q",
                             "/k", "prompt $G & set mark=READY& echo STARTED")["status"]
            else:
                offset = len(terms) - 50
                view = rpc("workspace", offset=0)
                page = view["page"]
                key = view["instance"]["id"]
                if offset:
                    page = rpc("workspace", offset=offset, instance=key,
                               revision=page["revision"])["page"]
                change = rpc("workspace_edit", instance=view["instance"]["id"],
                             revision=page["revision"],
                             edit=dict(operation="duplicate", axis="horizontal",
                                       tab=page["tab"]["id"], pane=page["panes"][0]["id"]))
                panes = rpc("workspace", offset=offset, instance=key,
                            revision=change["revision"])["page"]["panes"]
                term = next(p["terminal"] for p in panes if p["id"] == change["pane"])
                status = cli("inspect", term)["status"]
            terms.append(status["terminal"])
            shells.append(psutil.Process(status["pid"]))
            expect(terms[-1], "STARTED")
        consoles = consoles_alive(daemon)
        if len(consoles) != count:
            raise RuntimeError("unexpected ConPTY count", len(consoles), count)
        snapshot(f"{count} daemon", [daemon])
        snapshot(f"{count} OpenConsole", consoles)
        return consoles

    def input_ack(i):
        cli("send", first, f"echo %mark%{i:04}\r")
        expect(first, f"READY{i:04}")

    def resize(i):
        size = dict(columns=120 if i % 2 == 0 else 80, rows=24, cell_width=8, cell_height=16)
        rpc("resize", terminal=first, size=size)

    def header():
        return rpc("surface", terminal=first)["update"]["header"]

    def load_image(_):
        cli("send", first, "type image.bin\r")
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            entries = header().get("images", [])
            if entries and entries[0]["image"]["version"] != versions[-1]:
                assert entries[0]["image"]["width"] == 1024
                versions.append(entries[0]["image"]["version"])
                return
            time.sleep(0.02)
        raise TimeoutError("new Kitty placement")

    def list_all(_):
        after = 0
        ids = []
        while len(ids) < len(terms):
            page = rpc("list", after=after, limit=4)
            assert page["next"] > after
            after = page["next"]
            ids.extend(item["terminal"] for item in page["terminals"])
        assert ids == terms

    (root / "rows.txt").write_bytes((b"R" * 72 + b"\r\n") * 10000 + b"DRAINED\r\n")
    (root / "image.bin").write_bytes(b"".join(image()))
    versions = [None]
    daemon = psutil.Process(cli("start")["instance"]["pid"])
    try:
        snapshot("empty daemon", [daemon])
        consoles = grow(1)
        first = terms[0]
        idle = [daemon, consoles[0]]
        time.sleep(1)
        for _ in range(5):
            before = list(map(cpu_ms, idle))
            time.sleep(1)
            print("idle CPU ms/s daemon/OpenConsole",
                  *(round(cpu_ms(p) - old, 3) for p, old in zip(idle, before)))
        sample("CLI status", 100, lambda _: cli("status"))
        consoles = grow(10)
        start = time.perf_counter()
        for term in terms[1:]:
            cli("send", term, "type rows.txt\r")
        input_ack(9999)
        for term in terms[1:]:
            expect(term, "DRAINED")
        print("nine hidden drains and foreground ack ms", (time.perf_counter() - start) * 1000)
        sample("send to inspected ack", 50, input_ack)
        cli("send", first, "type rows.txt\r")
        expect(first, "DRAINED")
        print("history lines", header()["history_size"])
        sample("history resize RPC", 50, resize)
        time.sleep(1)
        sample("Kitty to Surface", 10, load_image)
        snapshot("after image daemon", [daemon])
        snapshot("after image OpenConsole", consoles)
        consoles = grow(100)
        sample("list 100 (25 CLI pages)", 20, list_all)
        sample("close request", len(terms), lambda i: cli("close", terms[i]))
        _, alive = psutil.wait_procs(shells + consoles, timeout=30)
        assert not alive, alive
        time.sleep(3)
        snapshot("after close daemon", [daemon])
        snapshot("after close OpenConsole", consoles_alive(daemon))
        print("daemon peak private B", daemon.memory_info().peak_pagefile)
    finally:
        cli("stop")
        daemon.wait(timeout=30)
    print("daemon exited")


def consoles_alive(daemon):
    return [p for p in daemon.children(recursive=True) if p.name().lower() == "openconsole.exe"]


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="loom-baseline-") as directory:
        measure(Path(sys.argv[1]).resolve(strict=True), Path(directory))
