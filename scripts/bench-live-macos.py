"""Time local execution or model previews against the disposable test-live-macos.sh window."""
import os
import pty
import re
import select
import statistics
import subprocess
import sys
import tempfile
import time
import uuid


def trial(binary, fixture, env, measure, mode='local'):
    title = "Nova-Live-" + str(uuid.uuid4())
    with subprocess.Popen([fixture, title, mode], stdout=subprocess.PIPE) as app:
        try:
            if not select.select([app.stdout], [], [], 5)[0] or app.stdout.readline() != b"READY\n":
                raise RuntimeError("Fixture failed to start")
            time.sleep(0.3)
            return measure(binary, title, env, app)
        finally:
            app.terminate()


def measure(binary, title, env, app):
    # Include process startup, window selection, approval checks, dispatch and
    # exact status readback. Exclude fixture construction and human think time.
    command = [binary, "live", "--window", title, "--port", "1", "--execute",
               "--max-steps", "1", "--expect", "Demo — Complete", "click Start Demo"]
    master, slave = pty.openpty()
    output = bytearray()
    prompt = None
    start = time.monotonic()
    try:
        with subprocess.Popen(command, env=env, stdin=slave, stdout=slave, stderr=slave) as nova:
            try:
                while nova.poll() is None or select.select([master], [], [], 0)[0]:
                    if time.monotonic() - start > 25:
                        raise TimeoutError("Timed out waiting for the test press")
                    if not select.select([master], [], [], 0.02)[0]:
                        continue
                    output.extend(os.read(master, 4096))
                    if prompt is None and b"Type yes to perform" in output:
                        if (app.poll() is not None or b"Local button plan" not in output
                                or b'Accessibility button "Start Demo" (0 queued)' not in output
                                or b"Step 1 " not in output or b"Bamboo model" in output):
                            raise RuntimeError("Unexpected proposal, refusing input")
                        prompt = time.monotonic() - start
                        os.write(master, b"yes\n")
                elapsed = time.monotonic() - start
                if nova.returncode or prompt is None or b"Verified exact status" not in output:
                    raise RuntimeError(output.decode(errors="replace"))
            finally:
                if nova.poll() is None:
                    nova.kill()
    finally:
        os.close(master)
        os.close(slave)
    app.terminate()
    events, _ = app.communicate(timeout=5)
    if events.splitlines() != [b"CLICK_RECEIVED"]:
        raise RuntimeError("Expected exactly one press in the test app")
    return prompt, elapsed


def report_previews(samples):
    for name, times in samples.items():
        if times:
            print(f"{name} median {statistics.median(times)*1000:.0f} ms"
                  f"  under 2 s {sum(t < 2 for t in times)}/{len(times)}", flush=True)


def local_previews(binary, title, env, app):
    command = [binary, "live", "--window", title, "--port", "1", "--local-only"]
    cases = {
        "match": ["--match", "安排会议"],
        "ocr": ["--ocr", "Create Meeting"],
        "ocr-match": ["--ocr", "--match", "安排会议"],
    }
    samples = {name: [] for name in cases}
    for run in range(5):
        for name, args in cases.items():
            if app.poll() is not None:
                raise RuntimeError("Test app exited")
            start = time.monotonic()
            result = subprocess.run(command + args, env=env, capture_output=True, text=True, timeout=20)
            elapsed = time.monotonic() - start
            log = result.stderr
            expected = ('Button sequence ["Create Meeting"]' if name == "match"
                        else 'Local OCR text "Create Meeting"')
            if (result.returncode or expected not in log or "Preview only." not in log
                    or "Bamboo" in log or ("MiniLM local similarity" in log) != ("--match" in args)):
                report_previews(samples)
                raise RuntimeError(f"Unexpected {name} preview\n{log}")
            samples[name].append(elapsed)
            print(f"{name} {run + 1}  preview {elapsed*1000:.0f} ms", flush=True)
    report_previews(samples)


def previews(binary, title, env, app):
    # Both cases should reach the same control with exactly one inference.
    command = [binary, "live", "--window", title, "--port", env.get("BAMBOO_PORT", "9562")]
    cases = {
        "text": ["请帮我开始演示"],
        "vision": ["--vision", "Click the large button in the lower center of the window. "
                   "Locate it by position in the screenshot."],
    }
    samples = {name: [] for name in cases}
    for run in range(5):
        for name, args in cases.items():
            if app.poll() is not None:
                raise RuntimeError("Test app exited")
            start = time.monotonic()
            result = subprocess.run(command + args, env=env, capture_output=True, text=True, timeout=105)
            elapsed = time.monotonic() - start
            log = result.stderr
            times = re.findall(r"Bamboo model round trip (\d+) ms", log)
            if name == "text":
                correct = 'Button sequence ["Start Demo"]' in log
            else:
                # The fixture button's center is (260, 109) from the bottom.
                hit = re.search(r"Step 1 \(520×(\d+) px, \d+ ms\) Click \{ x: 260, y: (\d+) \}", log)
                correct = hit and int(hit[1]) - int(hit[2]) == 109
            if (result.returncode or not correct or "Preview only." not in log
                    or len(times) != 1 or log.count("window image to Bamboo") != int(name == "vision")):
                report_previews(samples)
                if "mouse takeover" in log:
                    raise SystemExit(f"Interrupted during {name} preview {run + 1} by mouse movement")
                raise RuntimeError(f"Unexpected {name} preview\n{log}")
            samples[name].append(elapsed)
            print(f"{name} {run + 1}  preview {elapsed*1000:.0f} ms  model {times[0]} ms", flush=True)
    report_previews(samples)


def main(binary, fixture, mode="bench"):
    results = []
    with tempfile.TemporaryDirectory(dir="/tmp") as directory:
        env = dict(os.environ, NOVA_CAPTURE_BIN=os.path.abspath(binary),
                   NOVA_CAPTURE_SOCK=directory + "/cap.sock", NOVA_DAEMON_IDLE_EXIT_SECS="15")
        if mode == "bench-local":
            return trial(binary, fixture, env, local_previews, mode="match")
        if mode == "bench-model":
            return trial(binary, fixture, env, previews)
        if mode != "bench":
            raise ValueError("Expected bench, bench-local or bench-model")
        for run in range(10):
            prompt, total = trial(binary, fixture, env, measure)
            print(f"Run {run + 1}  prompt {prompt*1000:.0f} ms  total {total*1000:.0f} ms", flush=True)
            results.append(total)
    print(f"Cold {results[0]*1000:.0f} ms  warm median {statistics.median(results[1:])*1000:.0f} ms"
          f"  under 2 s {sum(t < 2 for t in results)}/{len(results)}")


if __name__ == "__main__":
    main(*sys.argv[1:])
