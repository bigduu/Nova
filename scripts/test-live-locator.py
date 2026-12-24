"""Approve only labelled, native actions in our own random-title AppKit fixture."""
import json
import os
import pty
import re
import select
import subprocess
import sys
import tempfile
import time
import uuid


def event(app, expected):
    if not select.select([app.stdout], [], [], 5)[0] or app.stdout.readline().strip() != expected:
        raise RuntimeError(f"Missing fixture event {expected!r}")


def run(binary, fixture, env, case, change):
    title = "Nova-Live-" + str(uuid.uuid4())
    sequence = case == "sequence"
    goal = "click Start Demo" + (" then click Finish Demo" if sequence else "")
    command = [binary, "live", "--window", title, "--local-only", "--execute",
               "--max-steps", "2" if sequence else "1", "--expect", "Demo — Complete", goal]
    with subprocess.Popen([fixture, title, "sequence" if sequence else "locator"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as app:
        master, slave = pty.openpty()
        try:
            event(app, b"READY")
            time.sleep(.25)
            with subprocess.Popen(command, env=env, stdin=slave, stdout=slave, stderr=slave) as nova:
                try:
                    log = bytearray()
                    start = time.monotonic()
                    proposals = 0
                    while nova.poll() is None or select.select([master], [], [], 0)[0]:
                        if time.monotonic() - start > 20:
                            raise TimeoutError(log)
                        if not select.select([master], [], [], .02)[0]:
                            continue
                        log.extend(os.read(master, 4096))
                        if log.count(b"Type yes to perform") <= proposals:
                            continue
                        name = "Finish Demo" if proposals else "Start Demo"
                        proposals += 1
                        if (app.poll() is not None or proposals > 1 + sequence
                                or b"Local button plan" not in log or b"Bamboo model" in log
                                or f'Step {proposals} (native action, no screenshot)'.encode() not in log
                                or f'"{title}"'.encode() not in log
                                or f'Accessibility button "{name}"'.encode() not in log):
                            raise RuntimeError(f"Refusing unexpected action {log}")
                        if change:
                            app.stdin.write(bytes([change]))
                            event(app, b"CHANGED")
                        os.write(master, b"\n" if case == "cancel" else b"yes\n")
                    expected = case in ("sequence", "move")
                    if (proposals != 1 + sequence or (nova.returncode == 0) != expected
                            or (b"Verified exact status" in log) != expected):
                        raise RuntimeError(log.decode(errors="replace"))
                finally:
                    if nova.poll() is None:
                        nova.kill()
            time.sleep(.15)
        finally:
            app.terminate()
            os.close(master)
            os.close(slave)
        events = app.communicate(timeout=5)[0].splitlines()
        wanted = ([b"START_RECEIVED"] if sequence else []) + ([b"CLICK_RECEIVED"] if expected else [])
        if events != wanted:
            raise RuntimeError(f"{case} received {events} instead of {wanted}")
        print(case, events or "no dispatch", flush=True)



def mcp(binary, fixture, env, change):
    title = "Nova-Live-" + str(uuid.uuid4())
    with (subprocess.Popen([fixture, title, "locator" if change else "sequence"],
                           stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as app,
          subprocess.Popen([binary], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                           text=True) as server):
        def send(number, method, params):
            msg = dict(jsonrpc="2.0", method=method, params=params)
            if number:
                msg["id"] = number
            print(json.dumps(msg), file=server.stdin, flush=True)
            while number:
                if not select.select([server.stdout], [], [], 12)[0]:
                    raise TimeoutError(method)
                result = json.loads(server.stdout.readline())
                if result.get("id") == number:
                    return result["result"]

        def call(number, name, **args):
            r = send(number, "tools/call", dict(name=name, arguments=args))
            return r["content"][0]["text"]

        try:
            event(app, b"READY")
            send(1, "initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                       clientInfo=dict(name="nova-locator", version="1")))
            send(None, "notifications/initialized", {})
            if "invalid_target" not in call(2, "ax_read", target="window"):
                raise RuntimeError("Window name is required")
            for step, name in enumerate(["Start Demo", "Finish Demo"]):
                number = 3 + step * 3
                s = call(number, "ax_read", window=title, target="window")
                nodes = re.findall(r'^\[(n\d+)\].*role="AXButton" name="' + name
                                   + r'".*actionable=true', s, re.M)
                if (f"pid={app.pid}," not in s or title not in s or len(nodes) != 1
                        or "coverage=complete truncated=false" not in s
                        or any(x in s for x in (" mark=", " bounds=", "AXMenuBar"))):
                    raise RuntimeError(s)
                args = dict(snapshot_id=re.search(r'snapshot_id="([^"]+)"', s)[1], node_id=nodes[0])
                if change:
                    app.stdin.write(bytes([change]))
                    event(app, b"CHANGED")
                result = call(number + 1, "ax_activate", **args)
                if ("route=ax performed AXPress" in result) == bool(change):
                    raise RuntimeError(result)
                if "stale snapshot" not in call(number + 2, "ax_activate", **args):
                    raise RuntimeError("Attempted token was not consumed")
                if change:
                    break
                event(app, b"CLICK_RECEIVED" if step else b"START_RECEIVED")
            if not change and "Demo — Complete" not in call(9, "ax_read", window=title, target="window"):
                raise RuntimeError("Completion missing")
            time.sleep(.15)
        finally:
            app.terminate()
            server.terminate()
        if app.communicate(timeout=5)[0]:
            raise RuntimeError("Unexpected extra input")
        print("MCP", "replacement blocked" if change else "sequence verified", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        environment = dict(os.environ, NOVA_CAPTURE_BIN=os.path.abspath(sys.argv[1]),
                           NOVA_CAPTURE_SOCK=tmp + "/cap.sock", NOVA_DAEMON_IDLE_EXIT_SECS="15")
        for change in (0, 2):
            mcp(sys.argv[1], sys.argv[2], environment, change)
        for scenario, signal in [("sequence", 0), ("move", 1), ("replace", 2),
                                 ("duplicate", 3), ("context", 4), ("disabled", 5), ("cancel", 0)]:
            run(sys.argv[1], sys.argv[2], environment, scenario, signal)
