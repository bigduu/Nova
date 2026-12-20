"""Bounded AT-SPI bridge run by Nova in a disposable interpreter.

Only accessible names and control states are requested. Never read entry
contents, even when a toolkit fails to mark a password entry as protected.
"""
import hashlib
import json
import sys
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

request = json.load(sys.stdin)
Atspi.set_timeout(100, 100)
state = Atspi.StateType
role = Atspi.Role


def children(node, limit):
    count = node.get_child_count()
    if count < 0 or count > limit:
        raise ValueError("unbounded child list")
    for index in range(count):
        child = node.get_child_at_index(index)
        if child:
            yield child


def object_id(node, pid):
    # D-Bus unique owner + object path identifies a live object across
    # interpreter launches, independently of its title or registration order.
    owner, path = node.app.bus_name, node.path
    if not owner or not path:
        raise ValueError("missing AT-SPI object identity")
    key = f"{pid}:{owner}:{path}".encode()
    # Keep IDs outside X11's u32 range and exactly representable in JSON.
    return (1 << 48) | int.from_bytes(hashlib.blake2b(key, digest_size=6).digest(), "big")


def wayland_windows():
    for app in children(Atspi.get_desktop(0), 1024):
        pid = app.get_process_id()
        if not 0 < pid <= 2147483647 or pid != request.get("pid", pid):
            continue
        for window in children(app, 256):
            if window.get_role() not in (role.FRAME, role.DIALOG, role.WINDOW, role.ALERT):
                continue
            states = window.get_state_set()
            if (not states.contains(state.VISIBLE) or not states.contains(state.SHOWING)
                    or states.contains(state.ICONIFIED) or states.contains(state.DEFUNCT)):
                continue
            title = window.get_name()
            size = window.get_extents(Atspi.CoordType.WINDOW)
            if not title or size.width <= 0 or size.height <= 0:
                continue
            active = states.contains(state.ACTIVE) or states.contains(state.FOCUSED)
            yield window, dict(id=object_id(window, pid), pid=pid, title=title,
                               app_name=app.get_name() or "", active=active,
                               width=size.width, height=size.height)


def selected():
    if "id" in request:
        candidates = [w for w, data in wayland_windows() if data["id"] == request["id"]]
        if len(candidates) != 1:
            sys.exit(3)
        return candidates[0]
    apps = children(Atspi.get_desktop(0), 1024)
    candidates = [w for app in apps if app.get_process_id() == request["pid"]
                  for w in children(app, 256) if w.get_name() == request["title"]]
    if len(candidates) != 1:
        sys.exit(3)
    return candidates[0]


def snapshot(window):
    title = window.get_name()
    size = window.get_extents(Atspi.CoordType.WINDOW)
    if size.width <= 0 or size.height <= 0:
        sys.exit(3)
    if "id" in request and (
            (request["title"] and title != request["title"])
            or (request.get("bounds") is not None
                and request["bounds"] != [0, 0, size.width, size.height])):
        sys.exit(3)
    rows = []
    controls = []
    remaining = request["chars"]
    pending = [(window, 0)]
    visits = 0
    partial = None
    while pending:
        node, depth = pending.pop()
        visits += 1
        if visits > 1024 or depth > 50:
            partial = "provider"
            break
        kind = node.get_role()
        if kind == role.PASSWORD_TEXT:
            continue
        states = node.get_state_set()
        if not states.contains(state.VISIBLE) or not states.contains(state.SHOWING):
            continue
        editable = states.contains(state.EDITABLE)
        button = kind in (role.PUSH_BUTTON, role.TOGGLE_BUTTON)
        if button or editable or kind in (role.LABEL, role.STATIC, role.HEADING):
            name = node.get_name() or ""
            if (name or editable) and (button or editable or request["content"]):
                if len(rows) >= request["nodes"]:
                    partial = "nodes"
                    break
                if len(name) > remaining:
                    partial = "chars"
                    break
                remaining -= len(name)
                r = node.get_extents(Atspi.CoordType.WINDOW)
                controls.append(node)
                rows.append(dict(role="Button" if button else "Edit" if editable else "Text",
                                 name=name, depth=depth, enabled=states.contains(state.SENSITIVE),
                                 focused=states.contains(state.FOCUSED),
                                 rect=[r.x, r.y, r.width, r.height]))
                if button and "id" in request:
                    rows[-1]["id"] = object_id(node, request["pid"])
        # Do not descend into editable widgets or duplicate a button's label.
        if not (button or editable):
            pending.extend((child, depth + 1) for child in reversed(list(children(node, 1024))))
    action = request.get("action")
    if "id" in request:
        window.clear_cache()
        current = window.get_extents(Atspi.CoordType.WINDOW)
        if (object_id(window, request["pid"]) != request["id"]
                or window.get_name() != title
                or (current.width, current.height) != (size.width, size.height)
                or not window.get_state_set().contains(state.SHOWING)):
            sys.exit(3)
    if action:
        # A mark is never replayed by its old index. Reject ambiguous,
        # truncated, moved and disabled controls before any provider call.
        if partial or (request["title"] and window.get_name() != request["title"]):
            sys.exit(3)
        query = action["name"].strip().casefold()
        matches = []
        for row, node in zip(rows, controls):
            if row["role"] == "Text":
                continue
            if "rect" in action:
                if (row["name"], row["role"], row["rect"], row.get("id")) != (
                        action["name"], "Button", action["rect"], action.get("id")):
                    continue
            elif action.get("exact"):
                if not query or row["role"] != "Button" or row["name"] != action["name"]:
                    continue
            elif not query or query not in row["name"].casefold():
                continue
            matches.append((row, node))
        if len(matches) != 1 or not matches[0][0]["enabled"]:
            sys.exit(3)
        row, node = matches[0]
        node.clear_cache()
        kind = node.get_role()
        if kind == role.PASSWORD_TEXT or node.get_name() != row["name"]:
            sys.exit(3)
        states = node.get_state_set()
        if not all(states.contains(s) for s in (state.VISIBLE, state.SHOWING, state.SENSITIVE)):
            sys.exit(3)
        if ((row["role"] == "Button" and kind not in (role.PUSH_BUTTON, role.TOGGLE_BUTTON))
                or (row["role"] == "Edit" and not states.contains(state.EDITABLE))):
            sys.exit(3)
        r = node.get_extents(Atspi.CoordType.WINDOW)
        if [r.x, r.y, r.width, r.height] != row["rect"]:
            sys.exit(3)
        op = action["operation"]
        if op == "click" and row["role"] == "Button":
            indices = [i for i in range(node.get_n_actions())
                       if node.get_action_name(i).lower() in ("click", "press", "activate")]
            success = len(indices) == 1 and node.do_action(indices[0])
        elif op == "focus":
            success = node.grab_focus()
        elif op == "set" and row["role"] == "Edit":
            success = node.set_text_contents(action["value"])
        else:
            success = False
        if not success:
            sys.exit(4)
        return {}
    return dict(size=[size.width, size.height], rows=rows, partial=partial)


if request.get("list_windows"):
    print(json.dumps([data for _, data in wayland_windows()]))
else:
    print(json.dumps(snapshot(selected())))
