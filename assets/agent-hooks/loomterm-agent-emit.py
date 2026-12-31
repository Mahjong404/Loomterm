#!/usr/bin/env python3
"""Translate synchronous Claude Code and Codex hooks into Agent facts."""
import json
import os
import subprocess
import sys
import time


EVENTS = {
    "UserPromptSubmit": "working",
    "PermissionRequest": "blocked",
    "PreToolUse": "working",
    "Stop": "done",
    "StopFailure": "error",
}


def emit(item):
    event = item.get("hook_event_name")
    if not isinstance(event, str) or event not in EVENTS:
        return
    # The provider identifies the terminal and session from the transport.
    # A monotonic sequence is comparable across local hook processes.
    seq = time.monotonic_ns()
    args = [
        os.environ.get("LOOMTERM", "loomterm"),
        "agent", "emit", "--state", EVENTS[event],
        "--seq", str(seq), "--reason", event,
    ]
    # A turn ID orders separate tasks. Claude Code versions without a turn
    # field submit session-scoped facts instead.
    turn = item.get("turn_id")
    has_task_id = isinstance(turn, str) and bool(turn) and len(turn.encode()) <= 128 and all(
        c.isalnum() or c in "-_" for c in turn
    )
    if has_task_id:
        args.extend(["--task-id", turn])
    try:
        result = subprocess.run(
            args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, timeout=1.5, check=False,
        ).returncode
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        result = type(error).__name__
    if os.environ.get("LOOMTERM_HOOK_DEBUG") == "1":
        print(json.dumps(dict(event=event, state=EVENTS[event], seq=seq,
                              has_task_id=has_task_id, result=result)), file=sys.stderr)


if __name__ == "__main__":
    try:
        item = json.load(sys.stdin)
        if isinstance(item, dict):
            emit(item)
    except (ValueError, OSError, RecursionError):
        # Observability must never block a tool or change a permission decision.
        pass
