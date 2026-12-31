import contextlib
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import unittest
from unittest.mock import patch


class HookTest(unittest.TestCase):
    def test_private_and_fail_open(self):
        item = json.dumps(dict(hook_event_name="Stop", prompt="SECRET",
                               tool_input="SECRET", turn_id="SECRET"))
        for result, expected in [(FileNotFoundError("SECRET"), "FileNotFoundError"),
                                 (subprocess.TimeoutExpired("SECRET", 1), "TimeoutExpired"),
                                 (None, 7)]:
            for debug in ("0", "1"):
                out, err = io.StringIO(), io.StringIO()
                with (patch.dict(os.environ, LOOMTERM_HOOK_DEBUG=debug),
                      patch("sys.stdin", io.StringIO(item)),
                      contextlib.redirect_stdout(out), contextlib.redirect_stderr(err),
                      patch("subprocess.run", side_effect=result) as run):
                    run.return_value.returncode = 7
                    runpy.run_path(str(Path(__file__).with_name("loomterm-agent-emit.py")),
                                   run_name="__main__")
                self.assertEqual(out.getvalue(), "")
                if debug == "0":
                    self.assertEqual(err.getvalue(), "")
                else:
                    log = json.loads(err.getvalue())
                    self.assertIsInstance(log.pop("seq"), int)
                    self.assertEqual(log, dict(event="Stop", state="done",
                                               has_task_id=True, result=expected))


if __name__ == "__main__":
    unittest.main()
