"""Private worker for one authorized monitor. Its lifetime is the portal session's."""
import json
import os
import select
import sys
import time
import uuid
from contextlib import suppress


def reply(**fields):
    print(json.dumps(fields), flush=True)


try:
    import gi
    gi.require_version("Gst", "1.0")
    gi.require_version("GstVideo", "1.0")
    from gi.repository import Gio, GLib, Gst, GstVideo
    Gst.init(None)
except (ImportError, ValueError) as exc:
    reply(ok=False, error=f"Wayland requires Python GObject and GStreamer video bindings: {exc}")
    sys.exit(1)

DEST = "org.freedesktop.portal.Desktop"
ROOT = "/org/freedesktop/portal/desktop"
REMOTE = "org.freedesktop.portal.RemoteDesktop"
CAST = "org.freedesktop.portal.ScreenCast"
REQUEST = "org.freedesktop.portal.Request"
SESSION = "org.freedesktop.portal.Session"
V = GLib.Variant
KEYBOARD, POINTER = 1, 2
DEVICES = KEYBOARD | POINTER
MONITOR = 1


class Portal:
    def __init__(self):
        self.bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        self.context = GLib.MainContext.default()
        self.stdin = select.poll()
        self.stdin.register(0, select.POLLIN)
        self.session = self.pipeline = self.fd = self.dimensions = None
        self.closed = False
        self.deadline = 0

    def check(self, wait_ms=0):
        # Keep dispatching Closed even between commands and while awaiting consent.
        events = self.stdin.poll(wait_ms)
        if events and events[0][1] & (select.POLLHUP | select.POLLERR):
            raise BrokenPipeError
        while self.context.iteration(False):
            pass
        if self.closed or self.bus.is_closed():
            raise RuntimeError("Wayland desktop sharing was stopped")
        if self.pipeline:
            msg = self.pipeline.get_bus().pop_filtered(Gst.MessageType.ERROR | Gst.MessageType.EOS)
            if msg:
                if msg.type == Gst.MessageType.ERROR:
                    raise RuntimeError(f"PipeWire capture failed: {msg.parse_error()[0].message}")
                raise RuntimeError("PipeWire screen stream ended")
        return bool(events)

    def call(self, interface, method, params, path=ROOT, timeout=2000):
        return self.bus.call_sync(DEST, path, interface, method, params, None,
                                  Gio.DBusCallFlags.NONE, timeout, None)

    def close_path(self, interface, path):
        with suppress(GLib.Error):
            self.call(interface, "Close", None, path, 500)

    def request(self, interface, method, signature, args=(), **options):
        # Install the match before sending. A portal may emit Response before
        # returning its request path, especially for non-interactive requests.
        token = "nova" + uuid.uuid4().hex
        options["handle_token"] = V("s", token)
        path = None
        responses = {}

        def responded(bus, sender, obj, iface, signal, params):
            responses[obj] = params.unpack()

        subscription = self.bus.signal_subscribe(
            DEST, REQUEST, "Response", None, None, Gio.DBusSignalFlags.NONE, responded)
        try:
            params = V(signature, (*args, options))
            path, = self.call(interface, method, params).unpack()
            while path not in responses:
                if time.monotonic() >= self.deadline:
                    raise TimeoutError("Timed out waiting for Wayland desktop sharing approval")
                self.check(15)
            code, data = responses[path]
            if code:
                reason = "cancelled" if code == 1 else "denied or unavailable"
                raise RuntimeError(f"Wayland {method} {reason}")
            return data
        finally:
            self.bus.signal_unsubscribe(subscription)
            if path and path not in responses:
                self.close_path(REQUEST, path)

    def start(self):
        # Detect missing plugins before asking the user for desktop access.
        self.pipeline = Gst.parse_launch(
            "pipewiresrc name=desktop ! videoconvert ! video/x-raw,format=RGB ! "
            "appsink name=frames max-buffers=1 drop=true sync=false")
        self.deadline = time.monotonic() + 60
        interface = REMOTE
        token = V("s", "nova" + uuid.uuid4().hex)
        try:
            session = self.request(REMOTE, "CreateSession", "(a{sv})", session_handle_token=token)
        except GLib.Error as exc:
            # Only the absence of RemoteDesktop justifies ScreenCast-only
            # fallback. Never open a second dialog after a refusal or timeout.
            if Gio.DBusError.get_remote_error(exc) not in (
                "org.freedesktop.DBus.Error.UnknownMethod",
                "org.freedesktop.DBus.Error.UnknownInterface",
            ):
                raise
            interface = CAST
            session = self.request(CAST, "CreateSession", "(a{sv})", session_handle_token=token)
        self.session = session["session_handle"]

        def closed(*args):
            self.closed = True

        self.bus.signal_subscribe(DEST, SESSION, "Closed", self.session, None,
                                  Gio.DBusSignalFlags.NONE, closed)
        if interface == REMOTE:
            self.request(REMOTE, "SelectDevices", "(oa{sv})", (self.session,),
                         types=V("u", DEVICES))
        self.request(CAST, "SelectSources", "(oa{sv})", (self.session,),
                     types=V("u", MONITOR), multiple=V("b", False))
        grant = self.request(interface, "Start", "(osa{sv})", (self.session, ""))
        streams = grant.get("streams", [])
        if len(streams) != 1:
            raise RuntimeError("Share exactly one Wayland monitor")
        self.devices = grant.get("devices", 0) if interface == REMOTE else 0
        if self.devices & ~DEVICES:
            raise RuntimeError("Portal returned unexpected device permissions")
        self.node, props = streams[0]
        if props.get("source_type", MONITOR) != MONITOR:
            raise RuntimeError("Wayland desktop control requires a monitor stream")
        self.logical = props.get("size")
        if not self.logical or min(self.logical) <= 0:
            # Pixels alone cannot safely locate a pointer on a scaled display.
            self.devices &= ~POINTER
            self.logical = None

        result, fds = self.bus.call_with_unix_fd_list_sync(
            DEST, ROOT, CAST, "OpenPipeWireRemote", V("(oa{sv})", (self.session, {})),
            GLib.VariantType.new("(h)"), Gio.DBusCallFlags.NONE, 2000, None, None)
        self.fd = fds.get(result.unpack()[0])
        source = self.pipeline.get_by_name("desktop")
        source.set_property("fd", self.fd)
        if "pipewire-serial" in props and source.find_property("target-object"):
            source.set_property("target-object", str(props["pipewire-serial"]))
        else:
            source.set_property("path", str(self.node))
        self.sink = self.pipeline.get_by_name("frames")
        if self.pipeline.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE:
            raise RuntimeError("Could not start PipeWire screen capture")

    def capture(self):
        if self.session is None:
            self.start()
        deadline = time.monotonic() + 5
        while True:
            self.check()
            sample = self.sink.emit("try-pull-sample", 40 * Gst.MSECOND)
            # Static desktops may stop producing frames until the next change.
            if sample is None:
                sample = self.sink.get_property("last-sample")
            if sample:
                break
            if time.monotonic() >= deadline:
                raise TimeoutError("Timed out waiting for a PipeWire screen frame")
        info = GstVideo.VideoInfo.new_from_caps(sample.get_caps())
        w, h = info.width, info.height
        if w <= 0 or h <= 0 or w * h > 64 * 1024 * 1024:
            raise RuntimeError("Invalid or oversized PipeWire screen frame")
        self.check_dimensions(w, h)
        buf = sample.get_buffer()
        layout = GstVideo.buffer_get_video_meta(buf) or info
        offset, stride = layout.offset[0], layout.stride[0]
        row = w * 3
        if stride < row or offset + (h - 1) * stride + row > buf.get_size():
            raise RuntimeError("Invalid RGB frame layout")
        ok, mapping = buf.map(Gst.MapFlags.READ)
        if not ok:
            raise RuntimeError("Could not map PipeWire screen frame")
        try:
            data = memoryview(mapping.data)[offset:]
            if stride != row:
                data = b"".join(data[i * stride:i * stride + row] for i in range(h))
            self.check()
            self.width, self.height = self.logical or (w, h)
            reply(ok=True, width=w, height=h, logical_width=self.width, logical_height=self.height,
                  keyboard=bool(self.devices & KEYBOARD), pointer=bool(self.devices & POINTER))
            remaining = data[:row * h]
            while remaining:
                written = sys.stdout.buffer.write(remaining)
                if not written:
                    raise BrokenPipeError
                remaining = remaining[written:]
            sys.stdout.buffer.flush()
            self.dimensions = w, h
        finally:
            buf.unmap(mapping)

    def check_dimensions(self, width, height):
        if self.dimensions and self.dimensions != (width, height):
            raise RuntimeError("Wayland monitor dimensions changed, start a new session")

    def notify(self, method, signature, *args):
        self.check()
        remaining = int(1000 * (self.deadline - time.monotonic()))
        if remaining <= 0:
            raise TimeoutError("Wayland input timed out")
        params = V(f"(oa{{sv}}{signature})", (self.session, {}, *args))
        self.call(REMOTE, method, params, timeout=min(2000, remaining))

    def input(self, command):
        if self.dimensions is None:
            raise RuntimeError("Capture the shared Wayland monitor before sending input")
        caps = self.sink.get_static_pad("sink").get_current_caps()
        if not caps:
            raise RuntimeError("PipeWire screen stream unavailable")
        info = GstVideo.VideoInfo.new_from_caps(caps)
        self.check_dimensions(info.width, info.height)
        # Bound the entire operation, including multi-key sequences, within
        # the caller's ten-second read timeout. Never retry a failed event.
        self.deadline = time.monotonic() + 8
        op = command["op"]
        if op in ("move", "click", "scroll"):
            if not self.devices & POINTER:
                raise RuntimeError("Pointer control unavailable for this Wayland share")
            x, y = command["x"], command["y"]
            if not (0 <= x < self.width and 0 <= y < self.height):
                raise ValueError("Pointer position outside shared monitor")
            if op == "click" and (command["button"] not in (272, 273)
                                  or command["count"] not in (1, 2)):
                raise ValueError("Unsupported pointer button or click count")
            if op == "scroll" and not 1 <= abs(command["lines"]) <= 100:
                raise ValueError("Expected 1 to 100 scroll lines")
            self.notify("NotifyPointerMotionAbsolute", "udd", self.node, x, y)
            if op == "click":
                for _ in range(command["count"]):
                    for state in (1, 0):
                        self.notify("NotifyPointerButton", "iu", command["button"], state)
            elif op == "scroll":
                self.notify("NotifyPointerAxisDiscrete", "ui", 0, -command["lines"])
        elif op in ("keys", "type"):
            if not self.devices & KEYBOARD:
                raise RuntimeError("Keyboard control unavailable for this Wayland share")
            keys = command["keysyms"]
            if not keys or any(not 0 < key <= 0x7fffffff for key in keys):
                raise ValueError("Invalid XKB key symbol")
            chords = [keys] if op == "keys" else ([key] for key in keys)
            for chord in chords:
                for key in chord:
                    self.notify("NotifyKeyboardKeysym", "iu", key, 1)
                for key in reversed(chord):
                    self.notify("NotifyKeyboardKeysym", "iu", key, 0)
        else:
            raise ValueError("Unknown Wayland operation")
        reply(ok=True)

    def close(self):
        if self.session and not self.closed:
            self.close_path(SESSION, self.session)
        if self.pipeline:
            self.pipeline.set_state(Gst.State.NULL)
        if self.fd is not None:
            os.close(self.fd)


def main():
    portal = Portal()
    try:
        while True:
            if not portal.check(100):
                continue
            line = sys.stdin.buffer.readline()
            if not line:
                return
            command = json.loads(line)
            if command["op"] == "close":
                reply(ok=True)
                return
            if command["op"] == "capture":
                portal.capture()
            else:
                portal.input(command)
    finally:
        portal.close()


try:
    main()
except BrokenPipeError:
    pass
except Exception as exc:
    reply(ok=False, error=f"Wayland portal: {exc}")
    sys.exit(1)
