"""macOS integration test for a single Bamboo encoder. Uses only synthetic inputs."""
import concurrent.futures
import hashlib
import http.server
import json
import os
from pathlib import Path
import secrets
import select
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid


MODEL = "minilm-l12-v2-e8f8c211-zh-en-106185-int8-384-v1"
LEGACY_MODEL = "minilm-l12-v2-e8f8c211-int8-384-v1"


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=4)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def run(folder, nova, demo, bamboo, jiandu, *, measure=None):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = str(sock.getsockname()[1])
    host = folder / "host"
    client = folder / "client"
    client.mkdir()
    pack = host / ".bamboo/models/minilm-zh-en-v1"
    pack.mkdir(parents=True)
    for name in ("model.onnx", "tokenizer.json"):
        (pack / name).symlink_to((Path.home() / ".bamboo/models/minilm-zh-en-v1" / name).resolve(strict=True))
    key = secrets.token_hex(32)
    env = dict(PATH=os.environ["PATH"], HOME=str(host), BAMBOO_MINILM_KEY=key, RUST_LOG="info")
    capture = client / "capture"
    capture.write_text("""#!/bin/sh
test -z "${BAMBOO_MINILM_KEY+x}" || exit 2
touch "$HOME/capture-checked"
exec "$NOVA_TEST_BINARY" "$@"
""")
    capture.chmod(0o700)
    clients = dict(env, HOME=str(client), BAMBOO_MINILM_PORT=port, NOVA_CAPTURE_BIN=str(capture),
                   NOVA_TEST_BINARY=str(nova),
                   NOVA_CAPTURE_SOCK=str(folder / "demo.sock"), NOVA_DAEMON_IDLE_EXIT_SECS="5")
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    url = f"http://127.0.0.1:{port}/api/v1/local/minilm"

    def post(text, truncate=False, model=MODEL, **headers):
        data = {"model": model, "input": [text], "truncate": truncate}
        headers.setdefault("x-bamboo-minilm", key)
        req = urllib.request.Request(url, json.dumps(data).encode(), headers)
        try:
            with opener.open(req, timeout=10) as response:
                result = json.load(response)
                assert result["model"] == MODEL and len(result["vectors"][0]) == 384
                return response.status
        except urllib.error.HTTPError as err:
            return err.code

    def preview(ocr=False, error=None, local=False):
        start = time.monotonic()
        cmd = [nova, "live", "--window", title, "--match"]
        if ocr:
            cmd.extend(["--shared", "--port", port])
        if local:
            cmd.append("--local-only")
        result = subprocess.run(cmd + (["--ocr"] if ocr else []) + ["安排会议"],
                                env=clients, cwd=client, capture_output=True, text=True, timeout=20)
        if error:
            assert result.returncode and error in result.stderr, result.stderr
        else:
            target = 'Local OCR text "Create Meeting"' if ocr else 'Button sequence ["Create Meeting"]'
            assert result.returncode == 0 and target in result.stderr, result.stderr
        return round(1000 * (time.monotonic() - start))

    replace = {"action": "replace", "semantic": True, "sources": [
        {"id": "dinner", "steps": [{"text": "Supper is served at home."}]},
        {"id": "trip", "steps": [{"text": "The train leaves the railway station at noon."}]}]}

    def recall(offline=False):
        start = time.monotonic()
        query = {"action": "query", "query": "train" if offline else "火车什么时候离开车站？",
                 "limit": 1, "chars": 300, "distinct_sources": True}
        result = subprocess.run([jiandu, "passages"], cwd=client, env=clients, check=True,
                                input=json.dumps(replace) + "\n" + json.dumps(query) + "\n",
                                text=True, capture_output=True, timeout=20)
        meta, hits = result.stdout.splitlines()
        assert json.loads(meta) == {"ok": True, "semantic": not offline, "vectors": 0 if offline else 2}, meta
        assert '"trip"' in hits, hits
        return round(1000 * (time.monotonic() - start))

    def resident_mib(pid):
        return round(int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)])) / 1024)

    def expose_client_pack():
        path = client / ".bamboo/models/minilm-zh-en-v1"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.symlink_to(Path.home() / ".bamboo/models/minilm-zh-en-v1", target_is_directory=True)

    def compare_rss(shared):
        # Keep the same server and the same two-entry Jiandu index resident
        # in both modes. Nova exits after preview, so sample while it runs.
        if not shared:
            clients.pop("BAMBOO_MINILM_PORT")
            clients.pop("BAMBOO_MINILM_KEY")
            expose_client_pack()
        cmd = [nova, "live", "--port", port, "--window", title, "--match"]
        if shared:
            cmd.append("--shared")
        time.sleep(3)
        print("Shared" if shared else "Standalone", "idle Bamboo (MiB)", resident_mib(server.pid))
        with subprocess.Popen([jiandu, "passages"], cwd=client, env=clients, text=True,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as reader:
            try:
                reader.stdin.write(json.dumps(replace) + "\n")
                reader.stdin.flush()
                assert select.select([reader.stdout], [], [], 60)[0]
                assert json.loads(reader.stdout.readline())["semantic"]
                time.sleep(1)
                for _ in range(3):
                    samples = []
                    with subprocess.Popen(cmd + ["安排会议"], env=clients, cwd=client,
                                          stderr=subprocess.PIPE, text=True) as proc:
                        while proc.poll() is None:
                            try:
                                samples.append(resident_mib(proc.pid))
                            except (subprocess.CalledProcessError, ValueError):
                                break  # process exited between poll and ps
                            time.sleep(.008)
                        assert proc.wait(timeout=20) == 0 and "Create Meeting" in proc.stderr.read()
                    print("Bamboo / Jiandu / Nova sampled peak (MiB)",
                          resident_mib(server.pid), resident_mib(reader.pid), max(samples))
                time.sleep(3)
                print("After preview (MiB)", resident_mib(server.pid), resident_mib(reader.pid))
            finally:
                stop(reader)

    def check_replay():
        # Keep Jiandu alive across a port change. A stale proof must never
        # receive a second batch of text, even through a cached client.
        requests = []

        class Replay(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                requests.append((self.command, self.headers.get("x-bamboo-minilm")))
                self.send_response(200)
                self.end_headers()
                if self.server.legacy:
                    nonce = self.headers.get("x-bamboo-minilm-nonce", "")
                    self.wfile.write(hashlib.sha256((LEGACY_MODEL + nonce + key).encode()).hexdigest().encode())
                else:
                    self.wfile.write(old_proof)

            do_POST = do_GET

            def log_message(self, *args):
                pass

        with subprocess.Popen([jiandu, "passages"], cwd=client, env=clients, text=True,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as reader:
            def submit():
                reader.stdin.write(json.dumps(replace) + "\n")
                reader.stdin.flush()
                assert select.select([reader.stdout], [], [], 15)[0]
                return json.loads(reader.stdout.readline())["semantic"]

            try:
                assert submit()
                print("Jiandu shared client RSS (MiB)", resident_mib(reader.pid))
                stop(server)
                with http.server.HTTPServer(("127.0.0.1", int(port)), Replay) as listener:
                    listener.legacy = False
                    worker = threading.Thread(target=listener.serve_forever, daemon=True)
                    worker.start()
                    try:
                        assert not submit()
                        assert requests == [("GET", None)], "unexpected data sent to replacement"
                        # A legacy host may know the current session key and
                        # still use an incompatible encoder with 384 dimensions.
                        requests.clear()
                        listener.legacy = True
                        preview(error="wrong Bamboo MiniLM model or session")
                        assert requests == [("GET", None)], "unexpected data sent to legacy host"
                    finally:
                        listener.shutdown()
                        worker.join()
            finally:
                stop(reader)

    log = folder / "bamboo.log"
    with log.open("wb") as out:
        server = subprocess.Popen([bamboo, "serve", "--bind", "127.0.0.1", "--port", port,
                                   "--workers", "2", "--data-dir", host / "data"], cwd=host,
                                  env=env, stdout=out, stderr=subprocess.STDOUT)
    title = "Nova-Shared-" + str(uuid.uuid4())
    app = None
    try:
        for _ in range(100):
            assert server.poll() is None, "Bamboo exited before accepting requests"
            try:
                nonce = secrets.token_hex(32)
                check = urllib.request.Request(url, headers={"x-bamboo-minilm-nonce": nonce})
                with opener.open(check, timeout=2) as response:
                    old_proof = response.read()
                    assert old_proof == hashlib.sha256((MODEL + nonce + key).encode()).hexdigest().encode()
                break
            except urllib.error.HTTPError:
                raise
            except urllib.error.URLError:
                time.sleep(.1)
        else:
            raise RuntimeError("Bamboo did not start")
        assert post("test", Origin="https://example.org") == 403
        assert post("test", **{"x-bamboo-minilm": "invalid"}) == 403
        assert post("a" * 641) == 400
        assert post("test", model=LEGACY_MODEL) == 400
        if measure is not None:
            app = subprocess.Popen([demo, title, "match"], stdout=subprocess.PIPE)
            assert select.select([app.stdout], [], [], 20)[0] and app.stdout.readline() == b"READY\n"
            compare_rss(measure)
            return
        # A bad or incomplete pack must fail before inference, and a
        # subsequent request after restoring the pack must be able to load.
        tokenizer = pack / "tokenizer.json"
        resolved = tokenizer.resolve(strict=True)
        tokenizer.unlink()
        tokenizer.write_bytes(bytes(3_715_468))
        assert post("corrupt pack") == 503
        tokenizer.unlink()
        tokenizer.symlink_to(resolved)
        before = resident_mib(server.pid)
        print("Jiandu cold replace and query (ms)", recall(), flush=True)
        # Only remove the test symlinks. Neither client has any model files.
        for link in pack.iterdir():
            link.unlink()
        app = subprocess.Popen([demo, title, "match"], stdout=subprocess.PIPE)
        assert select.select([app.stdout], [], [], 20)[0] and app.stdout.readline() == b"READY\n"
        time.sleep(.3)
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            for _ in range(5):
                j = pool.submit(recall)
                print("Concurrent Nova preview / Jiandu replace and query (ms)", preview(), j.result())
        print("Nova OCR preview (ms)", preview(ocr=True))
        assert (client / "capture-checked").exists(), "capture child did not check its environment"
        assert post("hello " * 90, truncate=True) == 200
        assert post("hello " * 90) != 200
        print("Bamboo RSS before / after (MiB)", before, resident_mib(server.pid))
        check_replay()
        loads = log.read_text(errors="replace").count("Loaded shared local MiniLM encoder")
        assert loads == 1, f"expected one encoder load, saw {loads}"
        # Even with a usable standalone pack, explicitly shared clients
        # must not start individual encoders after a disconnect.
        expose_client_pack()
        preview(error="MiniLM unavailable")
        recall(offline=True)
        preview(local=True)
        print("One encoder load, offline refusal, lexical fallback and explicit standalone verified.")
    finally:
        stop(server)
        if app:
            stop(app)


if __name__ == "__main__":
    modes = [False, True] if sys.argv[1] == "bench-shared" else [None]
    for mode in modes:
        with tempfile.TemporaryDirectory(dir="/tmp") as directory:
            run(Path(directory), *(Path(path).resolve(strict=True) for path in sys.argv[2:]), measure=mode)
