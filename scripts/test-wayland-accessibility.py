"""Check Wayland MCP and Live under a private Weston instance and session bus."""
import os
from pathlib import Path
import re
import runpy
import shlex
import subprocess as sp
import sys
import tempfile
import time

HERE = Path(__file__).resolve()
GTK = HERE.with_name("test-linux-desktop.py")
shared = runpy.run_path(str(GTK))
TITLE, BUTTON = shared["TITLE"], shared["BUTTON"]
process = shared["process"]


def verify(nova, pid, client):
    rpc, call = shared["mcp_tools"](client)

    def wait_for(text):
        for _ in range(25):
            result = rpc("tools/call", name="ax_read", arguments={"window": TITLE})
            listing = result["content"][0]["text"]
            if text in listing:
                return listing
            time.sleep(.1)
        raise AssertionError(listing)

    listing = wait_for(BUTTON)
    assert f"pid={pid}," in listing, listing
    assert "Secret field" not in listing and "do-not-disclose" not in listing, listing
    window_id = re.search(r"window_id=(\d+)", listing)[1]
    assert 2**32 < int(window_id) < 2**53
    for tool, args in [("ax_click", dict(query="Launch")),
                       ("ax_focus", dict(query="Secret field")),
                       ("ax_set_value", dict(query="Secret field", value="ignored"))]:
        assert rpc("tools/call", name=tool, arguments=args)["isError"]

    args = [nova, "live", "--window", TITLE, "--local-only"]
    preview = sp.run(args + ["Click " + BUTTON], capture_output=True, text=True, timeout=15)
    output = preview.stdout + preview.stderr
    assert preview.returncode == 0 and "Preview" in output and BUTTON in output, output
    assert "Waiting" in call("ax_read", window=TITLE)[0]["text"]
    execute = args + ["--execute", "--expect", "Finished", "Click " + BUTTON]
    result = sp.run(["script", "-qefc", shlex.join(execute), "/dev/null"],
                    input="yes\n", text=True, stdout=sp.PIPE, timeout=15)
    assert result.returncode == 0 and "Verified exact status" in result.stdout, result.stdout

    listing = call("ax_read", window=TITLE)[0]["text"]
    assert "Finished" in listing and f"window_id={window_id}," in listing, listing
    token = dict(snapshot_id=re.search(r'snapshot_id="([^"]+)"', listing)[1],
                 node_id=re.search(r'\[(n\d+) mark=\d+\].+Launch test', listing)[1])
    assert "route=atspi" in call("ax_activate", **token)[0]["text"]
    assert rpc("tools/call", name="ax_activate", arguments=token)["isError"]
    wait_for("Activated")
    call("ax_set_value", query="Nova field", value="测试")
    listing = wait_for("Edited")
    assert "测试" not in listing, listing
    with process(sys.executable, str(GTK), "--fixture"):
        # Explicit titles must remain unambiguous even with a cached PID.
        wait_for("Ambiguous Wayland AT-SPI window")
    print("Wayland GTK4 AT-SPI, Live preview and supervised activation verified")


def session(nova):
    with process("weston", "--backend=headless-backend.so", "--no-config",
                 "--socket=nova-test", "--idle-time=0", "--log=weston.log") as weston:
        for _ in range(100):
            if Path("nova-test").is_socket():
                break
            if weston.poll() is not None:
                raise RuntimeError(Path("weston.log").read_text())
            time.sleep(.05)
        assert Path("nova-test").is_socket()
        with process(sys.executable, str(GTK), "--fixture") as gtk, process(nova, "mcp") as client:
            verify(nova, gtk.pid, client)


if __name__ == "__main__":
    if sys.argv[1] == "--session":
        session(sys.argv[2])
    else:
        # Neither connect to the user's display nor inherit an accessibility bus.
        with tempfile.TemporaryDirectory() as home:
            env = dict(PATH=os.environ["PATH"], HOME=home, XDG_RUNTIME_DIR=home,
                       LANG="C.UTF-8", GSK_RENDERER="cairo", GTK_A11Y="atspi",
                       GDK_BACKEND="wayland", XDG_SESSION_TYPE="wayland",
                       WAYLAND_DISPLAY="nova-test")
            sp.run(["dbus-run-session", "--", sys.executable, str(HERE), "--session",
                    str(Path(sys.argv[1]).resolve())], cwd=home, env=env, check=True, timeout=65)
