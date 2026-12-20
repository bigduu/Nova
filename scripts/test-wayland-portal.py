"""Run /usr/bin/python3 scripts/test-wayland-portal.py <nova> on Linux.

Use a private D-Bus, a real PipeWire video source and a recording portal.
Xvfb provides a working DISPLAY to catch accidental XWayland fallbacks.
Besides Nova's Wayland runtime, install python3-dbus, python3-pil, dbus-daemon,
xvfb, xauth, pipewire-bin, wireplumber, gstreamer1.0-tools and gstreamer1.0-plugins-base.
"""
import base64
from contextlib import contextmanager
from io import BytesIO
import json
import os
from pathlib import Path
import socket
import subprocess as sp
import sys
import tempfile
from threading import Thread
import time

import dbus
from dbus.mainloop.glib import DBusGMainLoop
from dbus.service import BusName, FallbackObject, method
from gi.repository import GLib
from PIL import Image

ROOT = "/org/freedesktop/portal/desktop"
REMOTE = "org.freedesktop.portal.RemoteDesktop"
CAST = "org.freedesktop.portal.ScreenCast"
SESSION = "org.freedesktop.portal.Session"


class ScreenCast(FallbackObject):
    def __init__(self):
        self.bus = dbus.SessionBus()
        self.owner = BusName("org.freedesktop.portal.Desktop", self.bus, do_not_queue=True)
        super().__init__(self.bus, ROOT)
        self.events = []
        self.devices = 0  # cancelled; None means RemoteDesktop is unavailable
        self.starts = 0

    def signal(self, path, interface, name, signature, *args):
        msg = dbus.lowlevel.SignalMessage(path, interface, name)
        msg.set_destination(self.sender)
        msg.append(*args, signature=signature)
        self.bus.send_message(msg)

    def revoke(self):
        self.signal(self.session, SESSION, "Closed", "a{sv}", {})
        # Closed must release the stream even while the MCP connection sits idle.
        for _ in range(60):
            if not self.bus.name_has_owner(self.sender):
                return
            time.sleep(.05)
        raise RuntimeError("Portal client stayed connected after revocation")

    def respond(self, options, code=0, **result):
        path = f"{ROOT}/request/{self.client}/{options['handle_token']}"
        GLib.idle_add(self.signal, path, "org.freedesktop.portal.Request", "Response",
                      "ua{sv}", code, result)
        return path

    @method(CAST, "a{sv}", "o", sender_keyword="sender")
    def CreateSession(self, options, sender=None):
        self.sender = sender
        self.client = sender[1:].replace(".", "_")
        self.session = f"{ROOT}/session/{self.client}/{options['session_handle_token']}"
        return self.respond(options, session_handle=self.session)

    @method(CAST, "oa{sv}", "o")
    def SelectSources(self, session, options):
        assert session == self.session and options["types"] == 1 and not options.get("multiple")
        return self.respond(options)

    @method(CAST, "osa{sv}", "o")
    def Start(self, session, parent, options):
        assert self.devices is None
        self.starts += 1
        return self.respond(options, streams=self.streams())

    def streams(self):
        props = {"source_type": dbus.UInt32(1)}
        if self.devices:
            props["size"] = dbus.Struct((160, 120), signature="ii")
        return dbus.Array([(self.node, props)], signature="(ua{sv})")

    @method(CAST, "oa{sv}", "h")
    def OpenPipeWireRemote(self, session, options):
        assert session == self.session and self.devices != 0
        with socket.socket(socket.AF_UNIX) as sock:
            sock.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], "pipewire-0"))
            return dbus.types.UnixFd(sock.fileno())

    @method(SESSION, "", "")
    def Close(self):
        pass


class Portal(ScreenCast):
    @method(REMOTE, "a{sv}", "o", sender_keyword="sender")
    def CreateSession(self, options, sender=None):
        if self.devices is None:
            raise dbus.exceptions.UnknownMethodException("No RemoteDesktop backend")
        return super().CreateSession(options, sender)

    @method(REMOTE, "oa{sv}", "o")
    def SelectDevices(self, session, options):
        assert session == self.session and options["types"] == 3
        return self.respond(options)

    @method(REMOTE, "osa{sv}", "o")
    def Start(self, session, parent, options):
        self.starts += 1
        if not self.devices:
            return self.respond(options, 1)
        return self.respond(options, devices=dbus.UInt32(self.devices), streams=self.streams())

    @method(REMOTE, "oa{sv}udd", "")
    def NotifyPointerMotionAbsolute(self, session, options, stream, x, y):
        assert session == self.session and stream == self.node
        self.events.append(("move", x, y))

    @method(REMOTE, "oa{sv}iu", "")
    def NotifyPointerButton(self, session, options, button, state):
        self.events.append(("button", button, state))

    @method(REMOTE, "oa{sv}ui", "")
    def NotifyPointerAxisDiscrete(self, session, options, axis, steps):
        self.events.append(("scroll", axis, steps))

    @method(REMOTE, "oa{sv}iu", "")
    def NotifyKeyboardKeysym(self, session, options, key, state):
        self.events.append(("key", key, state))


@contextmanager
def process(*args, stderr=None):
    with sp.Popen(args, stdin=sp.PIPE, stdout=sp.PIPE, stderr=stderr, text=True) as proc:
        try:
            yield proc
        finally:
            proc.terminate()


@contextmanager
def mcp(nova):
    with process(nova, "mcp") as client:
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
                for line in client.stdout:
                    response = json.loads(line)
                    if response.get("id") == serial:
                        return response["result"]
                raise RuntimeError("Nova exited before responding")

        def call(tool, error=False, **args):
            result = rpc("tools/call", name=tool, arguments=args)
            assert bool(result.get("isError")) == error, (tool, str(result)[:500])
            return result["content"]

        rpc("initialize", protocolVersion="2024-11-05", capabilities={},
            clientInfo={"name": "wayland-test", "version": "1"})
        rpc("notifications/initialized")
        yield call


def verify(nova, portal):
    with mcp(nova) as call:
        call("screenshot", marks=False, grid=False, error=True)
        assert portal.starts == 1 and not portal.events
    for devices in (None, 1, 2, 3):
        portal.devices = devices
        portal.events.clear()
        portal.starts = 0
        with video_source(devices is None), mcp(nova) as call:
            portal.node = source_node()
            check_grant(call, portal)
            assert portal.starts == 1
    print("Wayland portal denial, read-only, partial grants, PipeWire pixels, scaled input and revocation verified")


def check_grant(call, portal):
    def check_image(tool, size, **args):
        result = call(tool, marks=False, grid=False, **args)
        grant = {None: "read-only", 1: "keyboard only", 2: "pointer only", 3: "pointer and keyboard"}
        note = next(c["text"] for c in result if c["type"] == "text")
        assert grant[portal.devices] in note, note
        data = next(c["data"] for c in result if c["type"] == "image")
        image = Image.open(BytesIO(base64.b64decode(data)))
        assert image.size == size, image.size
        r, g, b = image.convert("RGB").getpixel((10, 10))
        if portal.devices is None:
            assert min(r,g,b) > 245
        else:
            assert r > 245 and g < 10 and b < 10, (r, g, b)

    call("key_combo", key="ctrl+a", error=True)
    call("screenshot", window="Private window", error=True)
    call("cursor_position", error=True)
    assert portal.starts == 0 and not portal.events
    check_image("screenshot", (320, 240))
    if portal.devices is None:
        ocr = call("ocr", languages=["en-US"])[0]["text"]
        assert "NOVA TEST" in ocr.upper(), ocr
    if portal.devices in (None, 1):
        call("left_click", x=160, y=120, error=True)
        call("type_text", text="a", error=portal.devices is None)
        check_image("screenshot", (320, 240))
        expected = [] if portal.devices is None else [("key", 97, 1), ("key", 97, 0)]
        assert portal.events == expected, portal.events
        return
    call("left_click", x=160, y=120, background=True, error=True)
    call("left_click", x=320, y=120, error=True)
    call("left_click", x=160, y=120)
    click = [("move", 80, 60), ("button", 272, 1), ("button", 272, 0)]
    if portal.devices == 2:
        call("key_combo", key="ctrl+a", error=True)
        check_image("screenshot", (320, 240))
        assert portal.events == click, portal.events
        return
    check_image("zoom_region", (160, 120), x=100, y=40, width=160, height=120)
    call("scroll", x=80, y=60, lines=2)
    call("key_combo", key="ctrl+a")
    call("type_text", text="中")
    portal.revoke()
    call("left_click", x=20, y=40, error=True)
    assert portal.events == click + [
        ("move", 90, 50), ("scroll", 0, -2),
        ("key", 0xffe3, 1), ("key", 97, 1), ("key", 97, 0), ("key", 0xffe3, 0),
        ("key", 0x1004e2d, 1), ("key", 0x1004e2d, 0),
    ], portal.events


def video_source(read_only):
    return process(
        "gst-launch-1.0", "-q", "videotestsrc", "pattern=white" if read_only else "pattern=red", "is-live=true", "!",
        "video/x-raw,width=320,height=240,framerate=10/1", "!",
        "textoverlay", "text=NOVA TEST", "font-desc=DejaVu Sans Bold 30",
        "valignment=center", "auto-resize=false", "color=4278190080", "draw-outline=false",
        "draw-shadow=false", "!", "videoconvert", "!", "video/x-raw,format=RGB", "!",
        "pipewiresink", "mode=provide",
        "stream-properties=props,media.class=Video/Source,node.name=nova-test",
        stderr=sp.DEVNULL,  # pipewiresink logs a link error on intentional revocation
    )


def source_node():
    for _ in range(60):
        for entry in json.loads(sp.check_output(["pw-dump"], timeout=3)):
            if entry.get("info", {}).get("props", {}).get("node.name") == "nova-test":
                return entry["id"]
        time.sleep(.05)
    raise RuntimeError("Missing test video node")


def run(nova):
    DBusGMainLoop(set_as_default=True)
    portal = Portal()
    with process("pipewire"):
        for _ in range(60):
            if Path("pipewire-0").is_socket():
                break
            time.sleep(.05)
        with process("wireplumber"):
            loop = GLib.MainLoop()
            Thread(target=loop.run, daemon=True).start()
            try:
                verify(nova, portal)
            finally:
                loop.quit()


if __name__ == "__main__":
    if os.environ.get("NOVA_ISOLATED_WAYLAND") == "1":
        run(sys.argv[1])
    else:
        with tempfile.TemporaryDirectory() as home:
            env = dict(HOME=home, PATH=os.environ["PATH"], XDG_RUNTIME_DIR=home, LANG="C.UTF-8",
                       XDG_SESSION_TYPE="wayland", WAYLAND_DISPLAY="wayland-fixture",
                       NOVA_ISOLATED_WAYLAND="1", PIPEWIRE_DEBUG="0", WIREPLUMBER_DEBUG="0")
            sp.run(["dbus-run-session", "--", "xvfb-run", "-a", sys.executable,
                    str(Path(__file__).resolve()), str(Path(sys.argv[1]).resolve())],
                   cwd=home, env=env, check=True, timeout=45)
