"""Bounded AT-SPI bridge run by Nova in a disposable interpreter.

Only accessible names and control states are requested. Never read entry
contents, even when a toolkit fails to mark a password entry as protected.
"""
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


def selected():
    apps = children(Atspi.get_desktop(0), 1024)
    candidates = [w for app in apps if app.get_process_id() == request["pid"]
                  for w in children(app, 256) if w.get_name() == request["title"]]
    if len(candidates) != 1:
        sys.exit(3)
    return candidates[0]


def snapshot(window):
    # GTK 4 may not provide desktop-relative coordinates. Use the same
    # client frame as X11, rejecting off-window points in the caller.
    size = window.get_extents(Atspi.CoordType.WINDOW)
    if size.width <= 0 or size.height <= 0:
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
        # Do not descend into editable widgets or duplicate a button's label.
        if not (button or editable):
            pending.extend((child, depth + 1) for child in reversed(list(children(node, 1024))))
    action = request.get("action")
    if action:
        # A mark is never replayed by its old index. Reject ambiguous,
        # truncated, moved and disabled controls before any provider call.
        if partial or window.get_name() != request["title"]:
            sys.exit(3)
        query = action["name"].strip().casefold()
        matches = []
        for row, node in zip(rows, controls):
            if row["role"] == "Text":
                continue
            if "rect" in action:
                if (row["name"], row["role"], row["rect"]) != (
                        action["name"], "Button", action["rect"]):
                    continue
            elif not query or query not in row["name"].casefold():
                continue
            matches.append((row, node))
        if len(matches) != 1 or not matches[0][0]["enabled"]:
            sys.exit(3)
        row, node = matches[0]
        if node.get_name() != row["name"] or node.get_role() == role.PASSWORD_TEXT:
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


print(json.dumps(snapshot(selected())))
