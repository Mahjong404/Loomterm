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
    if event not in EVENTS:
        return
    # The provider identifies the terminal and session from the transport.
    # A monotonic sequence is comparable across local hook processes.
    args = [
        os.environ.get("LOOMTERM", "loomterm"),
        "agent", "emit", "--state", EVENTS[event],
        "--seq", str(time.monotonic_ns()), "--reason", event,
    ]
    # A turn ID orders separate tasks. Claude Code versions without a turn
    # field submit session-scoped facts instead.
    turn = item.get("turn_id")
    if isinstance(turn, str) and turn and len(turn.encode()) <= 128 and all(
        c.isalnum() or c in "-_" for c in turn
    ):
        args.extend(["--task-id", turn])
    subprocess.run(
        args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL, timeout=1.5, check=False,
    )


if __name__ == "__main__":
    try:
        item = json.load(sys.stdin)
        if isinstance(item, dict):
            emit(item)
    except (ValueError, OSError, subprocess.TimeoutExpired):
        # Observability must never block a tool or change a permission decision.
        pass
