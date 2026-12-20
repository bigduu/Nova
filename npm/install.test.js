"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const { gzipSync } = require("node:zlib");
const { releaseFor, extractBinary, unsupportedMessage } = require("./install.js");
const pkg = require("./package.json");

function archive(data, name = "nova", type = "0") {
  const tar = Buffer.alloc(2048);
  tar.write(name);
  tar.write(data.length.toString(8).padStart(11, "0"), 124);
  tar.write(type, 156);
  data.copy(tar, 512);
  return gzipSync(tar);
}

function elf(machine) {
  const data = Buffer.alloc(64);
  data.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
  data.writeUInt16LE(3, 16);
  data.writeUInt16LE(machine, 18);
  return data;
}

for (const [cpu, target, machine] of [["x64", "x86_64", 62], ["arm64", "aarch64", 183]]) {
  test(`Linux ${cpu} selects and validates its own release executable`, () => {
    assert.ok(pkg.os.includes("linux") && pkg.cpu.includes(cpu));
    const release = releaseFor("linux", cpu);
    assert.equal(release.asset, `nova-v${pkg.version}-${target}-unknown-linux-gnu.tar.gz`);
    const extract = bytes => extractBinary(bytes, release.format, release.binaryName, release.elfMachine);
    const data = elf(machine);
    assert.deepEqual(extract(archive(data)), data);
    assert.throws(() => extract(archive(elf(machine === 62 ? 183 : 62))), /Linux executable/);
    assert.throws(() => extract(archive(data.subarray(0, 8))), /Linux executable/);
    assert.throws(() => extract(archive(data, "other/nova")), /not found/);
    assert.throws(() => extract(archive(data, "nova", "2")), /not found/);
  });

  test(`macOS and Windows ${cpu} keep their published asset names`, () => {
    const mac = releaseFor("darwin", cpu);
    assert.equal(mac.asset, `nova-v${pkg.version}-universal-apple-darwin.tar.gz`);
    assert.throws(() => extractBinary(archive(elf(machine)), mac.format, mac.binaryName), /Mach-O/);
    assert.equal(releaseFor("win32", cpu).asset, `nova-v${pkg.version}-${target}-pc-windows-msvc.zip`);
  });
}

test("unsupported platforms cannot accidentally select a release", () => {
  assert.equal(releaseFor("linux", "arm"), null);
  assert.equal(releaseFor("freebsd", "x64"), null);
  assert.match(unsupportedMessage("linux", "arm"), /x64 or ARM64/);
});
