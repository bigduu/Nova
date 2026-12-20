"use strict";

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { binaryFor } = require("./bin/nova.js");
const pkg = require("./package.json");

test("npm exposes nova without install hooks or a downloader", () => {
  assert.equal(pkg.name, "@bigduu/nova");
  assert.deepEqual(pkg.bin, { nova: "bin/nova.js" });
  assert.deepEqual(Object.keys(pkg.scripts), ["test"]);
  assert.ok(pkg.files.includes(pkg.bin.nova));
  assert.ok(!pkg.files.includes("install.js"));
});

for (const [os, arch, file] of [
  ["darwin", "arm64", "macos/nova"],
  ["darwin", "x64", "macos/nova"],
  ["linux", "arm64", "linux-arm64/nova"],
  ["linux", "x64", "linux/nova"],
  ["win32", "arm64", "windows-arm64/nova.exe"],
  ["win32", "x64", "windows/nova.exe"],
]) {
  test(`${os} ${arch} launches a bundled executable`, () => {
    assert.ok(pkg.os.includes(os) && pkg.cpu.includes(arch));
    assert.equal(binaryFor(os, arch), file);
    assert.ok(pkg.files.includes(`bin/${file}`));
  });
}

test("unsupported hosts have no fallback", () => {
  for (const platform of pkg.os) assert.equal(binaryFor(platform, "ia32"), null);
  assert.equal(binaryFor("freebsd", "x64"), null);
});

// Run the actual launcher outside the source tree. Node stands in for the
// host executable so the test needs neither release assets nor network access.
function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "nova launcher "));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const launcher = path.join(root, pkg.bin.nova);
  const binary = path.join(root, "bin", binaryFor(process.platform, process.arch));
  fs.mkdirSync(path.dirname(binary), { recursive: true });
  fs.copyFileSync(path.join(__dirname, pkg.bin.nova), launcher);
  return { launcher, binary };
}

test("passes arguments, MCP bytes, stderr and exit status through unchanged", t => {
  const { launcher, binary } = fixture(t);
  if (process.platform === "win32") fs.copyFileSync(process.execPath, binary);
  else fs.symlinkSync(process.execPath, binary);
  const args = ["live", "打开 Chrome", "--search", "a & b", "", "$HOME"];
  const script = `
    const fs = require("node:fs");
    fs.writeFileSync(1, fs.readFileSync(0));
    fs.writeFileSync(2, JSON.stringify(process.argv.slice(1)));
    process.exitCode = 37;
  `;
  const input = Buffer.from('{"jsonrpc":"2.0","method":"你好"}\r\n');
  const result = spawnSync(process.execPath, [launcher, "-e", script, "--", ...args], {
    input, timeout: 5000,
  });
  assert.ifError(result.error);
  assert.equal(result.status, 37, result.stderr.toString());
  assert.deepEqual(result.stdout, input);
  assert.deepEqual(JSON.parse(result.stderr), args);
});

test("a missing packaged binary fails locally without writing to the MCP channel", t => {
  const { launcher } = fixture(t);
  const result = spawnSync(process.execPath, [launcher, "--version"], { timeout: 5000 });
  assert.ifError(result.error);
  assert.equal(result.status, 1);
  assert.equal(result.stdout.length, 0);
  assert.match(result.stderr.toString(), /Failed to launch .*ENOENT/);
});
