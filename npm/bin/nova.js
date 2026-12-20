#!/usr/bin/env node
"use strict";

const { spawnSync } = require("node:child_process");
const path = require("node:path");

// Relative to this launcher, including when npm invokes it via a global symlink.
function binaryFor(platform, arch) {
  if (arch !== "x64" && arch !== "arm64") return null;
  switch (platform) {
    case "darwin":
      return "macos/nova";
    case "linux":
      return arch === "arm64" ? "linux-arm64/nova" : "linux/nova";
    case "win32":
      return arch === "arm64" ? "windows-arm64/nova.exe" : "windows/nova.exe";
    default:
      return null;
  }
}

function launch() {
  const binary = binaryFor(process.platform, process.arch);
  if (!binary) {
    console.error(`[nova] Unsupported platform: ${process.platform} ${process.arch}`);
    return 1;
  }

  // Keep stdout byte-transparent for MCP clients, even on launch failures.
  const child = spawnSync(path.join(__dirname, binary), process.argv.slice(2), {
    stdio: "inherit",
  });
  if (child.error) {
    console.error(`[nova] Failed to launch ${binary}: ${child.error.message}`);
    return 1;
  }
  return child.status ?? 1;
}

if (require.main === module) process.exitCode = launch();
module.exports = { binaryFor };
