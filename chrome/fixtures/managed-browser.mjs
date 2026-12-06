// macOS, Node 22+. Set NOVA_BIN (debug build) and NOVA_TEST_CHROMIUM (Chrome for Testing executable).
// The DevTools pipe observes only the browser started by this fixture.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, realpath, rm, stat, writeFile } from "node:fs/promises";
import { createConnection } from "node:net";
import { setTimeout as delay } from "node:timers/promises";
import path from "node:path";

assert.equal(process.platform, "darwin");
const nova = await realpath(process.env.NOVA_BIN ?? "target/debug/nova");
assert.ok(process.env.NOVA_TEST_CHROMIUM, "Set NOVA_TEST_CHROMIUM to the Chrome for Testing executable");
const chromium = await realpath(process.env.NOVA_TEST_CHROMIUM);
const temp = await mkdtemp("/tmp/nova-browser-e2e-");
const wrapper = path.join(temp, "chromium");
const launchProfile = path.join(temp, "profile-path");
const serviceSocket = path.join(temp, "service.sock");
const environment = { ...process.env, NOVA_APP_SOCKET: serviceSocket,
  NOVA_CHROME_SOCKET: path.join(temp, "chrome.sock"), NOVA_APP_ALLOW_UNBUNDLED_SERVICE: "1",
  NOVA_TEST_CHROMIUM: chromium, NOVA_TEST_LAUNCH_PROFILE: launchProfile };

async function waitFor(probe, description) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    const result = await probe();
    if (result) return result;
    await delay(25);
  }
  throw new Error(`Timed out waiting for ${description}`);
}

function rpc(output, input, delimiter) {
  let next = 0;
  let buffer = "";
  const pending = new Map();
  input.setEncoding("utf8");
  input.on("data", (data) => {
    buffer += data;
    let end;
    while ((end = buffer.indexOf(delimiter)) >= 0) {
      const line = buffer.slice(0, end);
      buffer = buffer.slice(end + delimiter.length);
      if (!line) continue;
      const response = JSON.parse(line);
      pending.get(response.id)?.(response);
    }
  });
  input.on("close", () => {
    for (const finish of pending.values()) finish({ error: { message: "RPC stream closed" } });
  });
  return (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++next;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(`No reply for ${method}`));
    }, 35_000);
    pending.set(id, ({ error, result }) => {
      pending.delete(id);
      clearTimeout(timer);
      if (error) reject(new Error(`${method}: ${error.message}`));
      else resolve(result);
    });
    const message = { id, method, params };
    output.write(JSON.stringify(delimiter === "\n" ? { jsonrpc: "2.0", ...message } : message) + delimiter);
  });
}

function launch(args, stdio) {
  const child = spawn(nova, args, { env: environment, stdio });
  const exited = once(child, "exit");
  exited.catch(() => {});
  return { child, exited };
}

async function stop(process) {
  if (!process) return;
  process.child.kill("SIGTERM");
  try {
    await waitFor(() => process.child.exitCode !== null || process.child.signalCode !== null, "owned process exit");
  } finally {
    if (process.child.exitCode === null && process.child.signalCode === null) process.child.kill("SIGKILL");
    await process.exited;
  }
}

let service, browser, connection;
try {
  await writeFile(wrapper, `#!/bin/sh
if [ "$1" = "--version" ]; then exec "$NOVA_TEST_CHROMIUM" "$@"; fi
for arg do
  case "$arg" in
    --user-data-dir=*) printf "%s\\n" "\${arg#*=}" > "$NOVA_TEST_LAUNCH_PROFILE" ;;
  esac
done
exec "$NOVA_TEST_CHROMIUM" --headless --disable-background-networking --remote-debugging-pipe "$@"
`, { mode: 0o700 });
  service = launch(["--app-service"], ["ignore", "ignore", "inherit"]);
  await waitFor(() => stat(serviceSocket).catch(() => null), "Nova app service");
  connection = createConnection(serviceSocket);
  await once(connection, "connect");
  const mcp = rpc(connection, connection, "\n");
  await mcp("initialize", { protocolVersion: "2024-11-05", capabilities: {},
    clientInfo: { name: "nova-browser-e2e", version: "1.0.0" } });
  connection.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
  const call = (name, args = {}) => mcp("tools/call", { name, arguments: args });
  const readPage = () => call("ax_read", { target: "paired_page", mode: "all" });

  let previousProfile, previousHost;
  for (const exitSignal of ["SIGTERM", "SIGINT"]) {
    await rm(launchProfile, { force: true });
    browser = launch(["browser", "open", "--executable", wrapper], ["ignore", "ignore", "inherit", "pipe", "pipe"]);
    const cdp = rpc(browser.child.stdio[3], browser.child.stdio[4], "\0");
    const version = await cdp("Browser.getVersion");
    const profile = (await readFile(launchProfile, "utf8")).trim();
    assert.notEqual(profile, previousProfile);
    previousProfile = profile;
    const targets = async (filter) => (await cdp("Target.getTargets", { filter })).targetInfos;
    const worker = await waitFor(async () => (await targets([{ type: "service_worker" }]))
      .find(({ url }) => /^chrome-extension:\/\/[a-p]{32}\/service-worker\.js$/.test(url)), "bundled extension worker");
    const origin = worker.url.replace(/\/service-worker\.js$/, "");
    const id = origin.split("/").at(-1);
    const hostManifest = JSON.parse(await readFile(path.join(profile, "NativeMessagingHosts", "com.zenith.nova.chrome.json")));
    assert.deepEqual(hostManifest.allowed_origins, [`${origin}/`]);
    assert.equal(hostManifest.path, nova);
    assert.equal((await stat(profile)).mode & 0o077, 0);
    const status = await waitFor(async () => {
      const response = await call("chrome_status");
      return response.isError ? null : JSON.parse(response.content[0].text);
    }, "real native host handshake");
    assert.equal(status.result.paired, false);
    assert.equal(status.result.ownership.status, "process_relationship_observed");
    assert.notDeepEqual(status.result.ownership.host, previousHost);
    previousHost = status.result.ownership.host;
    assert.equal((await readPage()).isError, true);

    assert.ok(browser.child.kill(exitSignal));
    assert.deepEqual(await browser.exited, [0, null]);
    browser = null;
    await assert.rejects(stat(profile), { code: "ENOENT" });
    console.log(JSON.stringify({ browser: version.product, extensionId: id, nativeHost: true }));
  }
  const unsupported = spawnSync(nova, ["browser", "open", "--executable", "/usr/bin/true"], { encoding: "utf8" });
  assert.equal(unsupported.status, 1);
  assert.match(unsupported.stderr, /use Chrome for Testing or Chromium/);
} finally {
  connection?.destroy();
  try {
    await Promise.all([stop(browser), stop(service)]);
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
}
