"""Run inside xvfb-run -a dbus-run-session on a disposable Linux desktop."""
import json
import os
from pathlib import Path
import re
import shlex
import subprocess as sp
import sys
import tempfile
import time
from contextlib import contextmanager

TITLE = "Nova Linux fixture"
BUTTON = "Launch test"


def fixture():
    import gi
    gi.require_version("Gtk", "4.0")
    from gi.repository import Gtk, GLib

    window = Gtk.Window(title=TITLE)
    window.set_default_size(520, 250)
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    button = Gtk.Button(label=BUTTON)
    status = Gtk.Label(label="Waiting")
    entry = Gtk.Entry()
    password = Gtk.PasswordEntry()
    password.set_text("do-not-disclose")
    entry.update_property([Gtk.AccessibleProperty.LABEL], ["Nova field"])
    password.update_property([Gtk.AccessibleProperty.LABEL], ["Secret field"])

    def clicked(_):
        status.set_label("Finished" if status.get_label() == "Waiting" else "Activated")

    button.connect("clicked", clicked)
    for widget in (button, status, entry, password):
        box.append(widget)
    if os.environ.get("GDK_BACKEND") == "wayland":
        box.append(Gtk.Button(label="Launch another"))
        entry.connect("changed", lambda e: status.set_label("Edited") if e.get_text() == "测试" else None)
    window.set_child(box)
    window.present()
    GLib.MainLoop().run()


@contextmanager
def process(*args):
    child = sp.Popen(args, stdin=sp.PIPE, stdout=sp.PIPE, text=True)
    try:
        yield child
    finally:
        child.terminate()
        child.wait(timeout=5)


def wait_for_window(name):
    return sp.check_output(["xdotool", "search", "--sync", "--onlyvisible", "--name", name],
                           text=True, timeout=15).splitlines()[-1]


def desktop(nova):
    assert "X11 display" in sp.check_output([nova, "--selftest"], text=True, timeout=5)
    # A Wayland session may also have DISPLAY, pointing to XWayland.
    refused = sp.run([nova, "--selftest"], env=dict(os.environ, XDG_SESSION_TYPE="wayland"),
                     text=True, capture_output=True, timeout=5)
    assert refused.returncode != 0 and "Wayland" in refused.stderr
    with process(nova, "settings") as first:
        window = wait_for_window("Nova .* Model Center")
        sp.run([nova, "settings"], check=True, timeout=8)
        assert first.poll() is None and wait_for_window("Nova .* Model Center") == window
        sp.run(["xdotool", "windowactivate", "--sync", window, "key", "alt+F4"], check=True)
        assert first.wait(8) == 0
    with process(nova, "overlay"):
        orb = wait_for_window("^Nova Live$")
        def width():
            return int(re.search(r"WIDTH=(\d+)", sp.check_output(
                ["xdotool", "getwindowgeometry", "--shell", orb], text=True))[1])
        time.sleep(.3)
        assert width() < 80
        sp.run(["xdotool", "mousemove", "--window", orb, "18", "18", "click", "1"], check=True)
        time.sleep(.5)
        assert width() > 250


def mcp_tools(client):
    serial = 0

    def rpc(method, **params):
        nonlocal serial
        serial += 1
        message = dict(jsonrpc="2.0", method=method, params=params)
        if not method.startswith("notifications/"):
            message["id"] = serial
        client.stdin.write(json.dumps(message) + "\n")
        client.stdin.flush()
        if "id" in message:
            while True:
                result = json.loads(client.stdout.readline())
                if result.get("id") == serial:
                    return result["result"]

    def call(tool, **args):
        result = rpc("tools/call", name=tool, arguments=args)
        assert not result.get("isError"), result
        return result["content"]

    rpc("initialize", protocolVersion="2024-11-05", capabilities={},
        clientInfo={"name": "linux-test", "version": "1"})
    rpc("notifications/initialized")
    return rpc, call


def verify(nova, client):
    rpc, call = mcp_tools(client)
    window = wait_for_window(TITLE)
    sp.run(["xdotool", "windowactivate", "--sync", window], check=True)
    time.sleep(.6)
    listing = call("ax_read", window=TITLE)[0]["text"]
    assert BUTTON in listing and "do-not-disclose" not in listing, listing
    assert any(c["type"] == "image" for c in call("screenshot", window=TITLE))
    # Real supervised Live execution against our own mapped test button.
    args = [nova, "live", "--local-only", "--window", TITLE, "--execute",
            "--expect", "Finished", "Click " + BUTTON]
    result = sp.run(["script", "-qefc", shlex.join(args), "/dev/null"],
                    input="yes\n", text=True, stdout=sp.PIPE, timeout=15)
    assert result.returncode == 0 and "Verified exact status" in result.stdout, result.stdout
    listing = call("ax_read", window=TITLE)[0]["text"]
    assert "Finished" in listing
    token = dict(snapshot_id=re.search(r'snapshot_id="([^"]+)"', listing)[1],
                 node_id=re.search(r'\[(n\d+) mark=\d+\].+Launch test', listing)[1])
    assert "route=atspi" in call("ax_activate", **token)[0]["text"]
    assert rpc("tools/call", name="ax_activate", arguments=token)["isError"]
    time.sleep(.5)
    assert "Activated" in call("ax_read", window=TITLE)[0]["text"]
    print("GTK settings, floating panel, X11 capture, AT-SPI activation and Live verified")


if __name__ == "__main__":
    if sys.argv[1:] == ["--fixture"]:
        fixture()
    else:
        # Never inject events into an ordinary desktop or share its service bus.
        assert os.environ.get("NOVA_ISOLATED_XVFB") == "1" and "DISPLAY" in os.environ
        nova = str(Path(sys.argv[1]).resolve())
        this = str(Path(__file__).resolve())
        with tempfile.TemporaryDirectory() as home:
            os.environ.update(HOME=home, GSK_RENDERER="cairo", GDK_BACKEND="x11",
                              XDG_SESSION_TYPE="x11", XDG_RUNTIME_DIR=home, LANG="C.UTF-8")
            os.chdir(home)
            with process("openbox"):
                desktop(nova)
                with process(sys.executable, this, "--fixture"), process(nova, "mcp") as mcp:
                    verify(nova, mcp)
