"""Verify the embedded comparison's private control endpoint and native window."""
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import time

exe=Path(sys.argv[1]).resolve(strict=True)
root=Path(sys.argv[2]).resolve()
root.mkdir()
config=root/"config"/"Loomterm"
config.mkdir(parents=True)
(config/"settings.json").write_text(json.dumps({"control":True,"check_updates":True}),encoding="utf-8")
env=os.environ.copy()
env.update(LOOMTERM_ROOT=str(root), RUST_LOG="info,loomterm::term::paint=trace",
           RUST_BACKTRACE="1", OS="Windows_NT", TEMP=str(root), TMP=str(root))
marker="LOOMTERM_INITIALIZATION_SMOKE"
cmd=Path(os.environ["SystemRoot"])/"System32"/"cmd.exe"
options=dict(cwd=root,env=env,creationflags=sp.CREATE_NO_WINDOW)
user=c.WinDLL("user32",use_last_error=True)
callback=c.WINFUNCTYPE(w.BOOL,w.HWND,w.LPARAM)
user.EnumWindows.argtypes=[callback,w.LPARAM]
user.GetWindowThreadProcessId.argtypes=[w.HWND,c.POINTER(w.DWORD)]
user.IsWindowVisible.argtypes=[w.HWND]
user.PostMessageW.argtypes=[w.HWND,w.UINT,w.WPARAM,w.LPARAM]

def windows(pid):
    found=[]
    @callback
    def visit(hwnd,_):
        owner=w.DWORD()
        user.GetWindowThreadProcessId(hwnd,c.byref(owner))
        if owner.value==pid and user.IsWindowVisible(hwnd): found.append(hwnd)
        return True
    user.EnumWindows(visit,0)
    return found

def invoke(*args):
    return sp.run([exe,"ctl",*args],capture_output=True,text=True,encoding="utf-8",
                  errors="replace",timeout=6,**options)

with (root/"native.log").open("wb") as log:
    p=sp.Popen([exe,"--embedded","-d",root,"-e",cmd,"/d","/q","/k",f"echo {marker}"],
               stdout=log,stderr=sp.STDOUT,**options)
    try:
        until=time.monotonic()+24
        while time.monotonic()<until and p.poll() is None:
            if (config/"control").is_file() and windows(p.pid):
                sessions=invoke("sessions")
                rows=sessions.stdout.splitlines()
                if sessions.returncode==0 and len(rows)==1 and rows[0].split("\t",1)[0].isdigit():
                    session=rows[0].split("\t",1)[0]
                    result=invoke("read",session,"20")
                    if result.returncode==0 and marker in result.stdout:
                        break
            time.sleep(.2)
        else:
            raise RuntimeError("An owned visible window and its Shell output were not observed")
        print("Owned visible window, private control endpoint and ConPTY grid marker",flush=True)
        after=invoke("send",session,"exit")
        if after.returncode!=0:
            raise RuntimeError(after.stderr)
        while p.poll() is None and time.monotonic()<until:
            for hwnd in windows(p.pid):
                # WM_CLOSE targets only this test process's visible window.
                user.PostMessageW(hwnd,0x0010,0,0)
            try:
                p.wait(timeout=.5)
            except sp.TimeoutExpired:
                pass
        if p.poll() != 0:
            raise RuntimeError(f"Normal shutdown not observed: {p.poll()}")
    finally:
        if p.poll() is None:
            p.terminate()
            p.wait(timeout=8)
log=(root/"native.log").read_text(encoding="utf-8",errors="replace")
for evidence in ["terminal: paint", "pty", "shell integration"]:
    if evidence not in log: raise AssertionError(evidence)
assert "checking for a release newer" not in log
assert "defterm: listens" not in log
assert (root/"data"/"Loomterm"/"shell-integration-v1"/"bash"/"loomterm.bash").is_file()
print("Native paint trace, isolated shell integration and normal shutdown verified")
