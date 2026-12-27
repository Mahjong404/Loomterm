"""Opt-in Windows x64 exercise of Release Service, CLI and bundled ConPTY.

Run after scripts/loomterm-msvc.ps1 -Action Metadata and
cargo build --locked --release --target x86_64-pc-windows-msvc -p loomterm-cli -p loomterm-service
python -B scripts/r5-baseline.py target/msvc/x86_64-pc-windows-msvc/release
Requires Python 3.10+ and psutil. Run the complementary ignored test
r5_dual_connection separately for parser injection, Resize and slow media.
"""

import argparse
import concurrent.futures
import ctypes
import json
import math
import msvcrt
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import threading
import time

import psutil

RUN = Path(__file__).resolve().parents[1] / "target" / "runs" / "r5-validation"
CLOCK = time.perf_counter


def check(ok, *data):
    if not ok:
        raise RuntimeError(*data)


def distribution(values):
    values = sorted(values)
    return {"n": len(values), **{
        f"p{q}": round(values[math.ceil(q / 100 * len(values)) - 1], 3) for q in (50, 95, 99)}}


def cpu_ms(process):
    times = process.cpu_times()
    return 1000 * (times.user + times.system)


def resources(processes):
    private = handles = count = 0
    for process in processes:
        try:
            with process.oneshot():
                size = process.memory_info().private
                total = process.num_handles()
            count += 1
            private += size
            handles += total
        except psutil.NoSuchProcess:
            continue
    return dict(count=count, private_bytes=private, handles=handles)


def peaks(rows):
    return {k: max(row[k] for row in rows) for k in rows[0]}


class Monitor:
    """Process-tree membership is fixed after launch. Sample CLI separately."""

    def __init__(self, service):
        self.service = service
        self.groups = {"service": [service], "shell": [], "openconsole": []}
        self.clis = {}
        self.samples = []
        self.single = []
        self.end = threading.Event()
        self.failure = None
        self.start = CLOCK()
        self.thread = threading.Thread(target=self.run)

    def track(self, child):
        try:
            self.clis[child.pid] = psutil.Process(child.pid)
        except psutil.NoSuchProcess:
            pass

    def collect(self):
        groups = self.groups.copy()
        live = list(self.clis.values())
        groups["cli"] = live
        for process in live:
            self.single.append(resources([process]))
        row = {name: resources(group) for name, group in groups.items()}
        row["seconds"] = round(CLOCK() - self.start, 2)
        self.samples.append(row)
        return row

    def run(self):
        try:
            while not self.end.wait(0.15):
                self.collect()
        except Exception as exc:
            self.failure = exc

    def enroll(self, n):
        children = self.service.children(recursive=True)
        for group, exe in (("openconsole", "openconsole.exe"), ("shell", "cmd.exe")):
            matches = [p for p in children if p.name().lower() == exe]
            check(len(matches) == n, group, len(matches), n)
            self.groups[group] = matches

    def stop(self):
        self.end.set()
        self.thread.join()
        if self.failure:
            raise self.failure

    def summary(self):
        return {"peak": {key: peaks([s[key] for s in self.samples])
                         for key in [*self.groups, "cli"]},
                "single_cli_peak": peaks(self.single),
                "samples": self.samples}


def run_case(folder, root, n, count, seconds):
    env = dict(os.environ, LOOMTERM_ROOT=str(root), R5_ACK="COMPLETED_")
    service = folder / "loomterm-service.exe"
    cli = [folder / "loomterm-cli.exe", "--json"]
    opts = dict(cwd=root, env=env, stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                creationflags=subprocess.CREATE_NO_WINDOW)
    owner = subprocess.check_output([service, "--launcher-identity"], env=env, cwd=root)
    check(json.loads(owner)["pid"] == os.getpid(), "launcher identity")
    (root / ".owner.json").write_bytes(owner)
    rows = (b"R" * 72 + b"\r\n") * 10000
    (root / "rows.txt").write_bytes(rows)
    instance = subprocess.Popen([service, "--data-root", root], **opts)
    monitor = Monitor(psutil.Process(instance.pid))
    monitor.thread.start()
    terms, metrics = [], {}
    report = {"terminals": n}
    watches = []

    def start(*args):
        child = subprocess.Popen([*cli, *args], **opts)
        monitor.track(child)
        return child

    def finish(child, timeout=20):
        try:
            data, err = child.communicate(timeout=timeout)
            check(child.returncode == 0, child.args[:4], data[-512:], err[-512:])
            return data
        finally:
            monitor.clis.pop(child.pid, None)

    def call(*args):
        return json.loads(finish(start(*args)))

    def timed(name, fn, *args):
        begin = CLOCK()
        value = fn(*args)
        metrics.setdefault(name, []).append((CLOCK() - begin) * 1000)
        return value

    def ready():
        end = CLOCK() + 15
        while CLOCK() < end and instance.poll() is None:
            child = start("service", "status")
            data, _ = child.communicate(timeout=10)
            monitor.clis.pop(child.pid, None)
            if child.returncode == 0 and json.loads(data)["state"] == "ready":
                return
            time.sleep(0.05)
        raise RuntimeError("service startup", instance.poll())

    def wait_for(term, token):
        end = CLOCK() + 20
        while CLOCK() < end:
            tail = call("read", term)["tail"]
            if token in tail:
                return
            time.sleep(0.01)
        raise TimeoutError(term, token, tail[-150:])

    def echo(term, index, flood):
        suffix = f"{index:05}"
        command = ("type rows.txt & " if flood else "") + f"echo %R5_ACK%{suffix}"
        check(call("send", term, "--enter", command)["committed_bytes"] > 0, term)
        wait_for(term, "COMPLETED_" + suffix)

    def watch():
        # Start at a known cursor so the 100-ID snapshot cannot fill stdout.
        # Observe a four-second poll renewal with no application events.
        cursor = call("list")["cursor"]
        child = start("watch", "--cursor", cursor, "--timeout", "6s")
        watches.append(child)
        time.sleep(0.4)
        process = psutil.Process(child.pid)
        pair = [process, monitor.service]
        before = list(map(cpu_ms, pair))
        start_time = CLOCK()
        time.sleep(5)
        elapsed = CLOCK() - start_time
        after = list(map(cpu_ms, pair))
        data = finish(child)
        watches.remove(child)
        check(not data, "unexpected idle Watch events", data[:200])
        return dict(seconds=elapsed, cli_cpu_ms_s=(after[0]-before[0])/elapsed,
                    service_cpu_ms_s=(after[1]-before[1])/elapsed)

    def stop_wait():
        reply = call("service", "stop", "--wait")
        check(reply["drain"] == "wait" and reply["active"] == n, reply)

    def cancel():
        check(call("service", "stop", "--cancel")["state"] == "ready", "cancel")

    def slow_watch():
        # Replay more than the 4 KiB anonymous stdout pipe, then leave it
        # unread. Stop responses still have to cross independent connections.
        cursor = call("list")["cursor"]
        for _ in range(40):
            stop_wait()
            cancel()
        child = start("watch", "--cursor", cursor, "--timeout", "2s")
        watches.append(child)
        time.sleep(0.5)
        pending = ctypes.c_ulong()
        pipe = ctypes.c_void_p(msvcrt.get_osfhandle(child.stdout.fileno()))
        check(ctypes.windll.kernel32.PeekNamedPipe(
            pipe, None, 0, None, ctypes.byref(pending), None), "PeekNamedPipe")
        check(pending.value >= 3900, "Watch pipe not full", pending.value)
        for i in range(20):
            timed("slow_watch_input_to_read", echo, terms[0], i, False)
            timed("slow_watch_stop_wait", stop_wait)
            cancel()
        time.sleep(2)
        check(child.poll() is None, "slow Watch exited before drain")
        data = finish(child)
        watches.remove(child)
        events = [json.loads(line) for line in data.splitlines()]
        check(events and all(e["kind"] == "drain" for e in events), "Watch events")
        return dict(buffered=pending.value, bytes=len(data), events=len(events))

    def soak():
        # New receipts stay live. Reserve space for all 100 exit commands
        # even if all foreground and hidden writes fit in the last minute.
        begin = CLOCK()
        waves = 0
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            while True:
                offset = 1 + waves * 4
                jobs = [pool.submit(echo, terms[1 + (offset+j) % (n-1)],
                                    1000 + waves * 4 + j, True)
                        for j in range(min(4, n-1))]
                timed("mixed_input_to_read", echo, terms[0], 100 + waves, n == 1)
                for job in jobs:
                    job.result()
                waves += 1
                if CLOCK() - begin >= seconds:
                    break
                next_wave = begin + min(seconds, waves * 12)
                while CLOCK() < next_wave:
                    timed("soak_status", call, "service", "status")
                    time.sleep(min(1, max(0, next_wave - CLOCK())))
        return dict(seconds=CLOCK() - begin, waves=waves,
                    output_bytes=len(rows) * waves * max(1, min(4, n-1)))

    def workload():
        ready()
        report["empty"] = monitor.collect()
        for _ in range(n):
            reply = call("new", "--background", "--", os.environ["COMSPEC"],
                         "/d", "/q", "/k", "echo R5_READY")
            terms.append(reply["terminal_id"])
        wait_for(terms[-1], "R5_READY")
        monitor.enroll(n)
        report["loaded"] = monitor.collect()
        report["idle_watch"] = watch()
        for _ in range(count):
            timed("cli_version", call, "version")
            check(timed("status", call, "service", "status")["active"] == n, "work count")
            page = timed("list", call, "list", "--limit", "100")
            check(set(page["terminals"]) == set(terms) and page["next_cursor"] is None,
                  "incomplete single-page list")
        report["slow_watch"] = slow_watch()
        report["soak"] = soak()
        report["before_exit"] = monitor.collect()
        begin = CLOCK()
        for term in terms:
            timed("exit_input", call, "send", term, "--enter", "exit 0")
        deadline = begin + 40
        while call("service", "status")["active"]:
            check(CLOCK() < deadline, "terminal drain")
            time.sleep(0.05)
        report["all_shells_drained_ms"] = (CLOCK() - begin) * 1000
        _, alive = psutil.wait_procs(monitor.groups["shell"] + monitor.groups["openconsole"],
                                     timeout=15)
        check(not alive, "surviving children", alive)
        time.sleep(3)
        report["settled"] = monitor.collect()
        begin = CLOCK()
        check(call("service", "stop", "--wait")["state"] == "draining", "stop")
        check(instance.wait(timeout=20) == 0, "service failed", instance.returncode)
        report["service_stop_to_exit_ms"] = (CLOCK() - begin) * 1000
        report["post_exit"] = monitor.collect()
        report["ms"] = {name: distribution(times) for name, times in metrics.items()}
        return report

    try:
        workload()
    finally:
        try:
            for child in watches:
                child.communicate(timeout=12)
        finally:
            monitor.stop()
            if instance.poll() is None:
                # This freshly created root is dedicated to the benchmark.
                call("service", "stop", "--terminate")
                instance.wait(timeout=30)
    report.update(monitor.summary())
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--sizes", type=int, choices=[1, 10, 100], nargs="+", default=[1, 10, 100])
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--seconds", type=int, help="Override soak duration for every size")
    args = parser.parse_args()
    folder = args.folder.resolve(strict=True)
    check(folder.name in ("release", "debug") and args.samples > 0, "build profile or samples")
    RUN.mkdir(parents=True, exist_ok=True)
    name = f"r5-{folder.name}-{time.strftime('%Y%m%d-%H%M%S')}.json"
    result = {"mode": folder.name, "os": platform.platform(), "cpu": platform.processor(),
              "logical_cpus": psutil.cpu_count(), "ram_bytes": psutil.virtual_memory().total,
              "shell": os.environ["COMSPEC"], "grid": "100x28, 8x16, 384 scrollback, headless",
              "sampling": "150 ms, observed private bytes and handles. CLI includes spawn + JSON",
              "cases": []}
    for n in args.sizes:
        print("Starting", n, name, flush=True)
        with tempfile.TemporaryDirectory(prefix="baseline-", dir=RUN) as temp:
            case = run_case(folder, Path(temp), n, args.samples,
                            args.seconds if args.seconds is not None else 300 if n == 100 else 36)
            result["cases"].append(case)
            (RUN / name).write_text(json.dumps(result, indent=2), encoding="utf-8")
            print(json.dumps({k: v for k, v in case.items() if k != "samples"}), flush=True)


if __name__ == "__main__":
    main()
