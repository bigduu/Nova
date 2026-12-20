# @bigduu/nova

[Nova](https://github.com/bigduu/Nova) brings desktop control to Nova Live,
the command line and MCP clients. Starting with 0.3.8, Bamboo and the CLI
use the same package, **`@bigduu/nova`**. It includes the native executables
for all supported platforms and the signed Bamboo integration. The launcher
runs the bundled executable for your system. No install scripts or separate
binary downloads are required.

## Install and update

Use Node.js 18 or later for the CLI.

```sh
npm install --global @bigduu/nova@latest
nova --version
nova live
```

Run `npm update --global @bigduu/nova` to update the global CLI. In Bamboo,
install or update **Nova** from the plugin settings. Bamboo verifies the
signed release and uses its own managed copy. No global CLI install is required.

## Nova Live

`nova live` opens the floating orb. Click it to type a request. The existing
`nova overlay` command opens the same panel. Use `nova settings` to open the
model center. To try the orb without installing globally, run
`npx -y @bigduu/nova@latest live`.

Pass a task to `nova live` to preview it in the terminal. For example,
`nova live "打开 Chrome"` shows the proposed action without launching Chrome.
To proceed, run `nova live --execute "Open Chrome"` and confirm in the terminal.
Use `--search` for literal keywords or `--window` to target a visible window.

```sh
nova live "Open Chrome"
nova live --search --engine bing "Rust programming language"
nova live --window "Demo" --local-only "Click Save"
```

## Supported platforms

| Platform | Bundled executable |
| --- | --- |
| macOS 14+ (Apple Silicon and Intel) | `bin/macos/nova` |
| Windows x64 | `bin/windows/nova.exe` |
| Windows ARM64 | `bin/windows-arm64/nova.exe` |
| Linux x64 (glibc) | `bin/linux/nova` |
| Linux ARM64 (glibc) | `bin/linux-arm64/nova` |

Linux desktop control requires GTK 4.14+ and a graphical session. See the
[Linux setup guide](https://github.com/bigduu/Nova#linux-desktop) for X11,
AT-SPI and Wayland dependencies. Use `nova --selftest` to check access.
On Wayland, call `screenshot` without a window name, select one monitor in
the system dialog and check which input devices are available. Each MCP
session requests its own grant.

## MCP clients

The MCP Registry name is `io.github.bigduu/nova`. For direct stdio, use
non-interactive `npx` with no Nova arguments.

```json
{
  "mcpServers": {
    "nova": { "command": "npx", "args": ["-y", "@bigduu/nova"] }
  }
}
```

On macOS, grant **Accessibility** and **Screen Recording** to the app that
launches Nova in direct stdio mode. Bamboo uses `nova mcp`. On macOS this
managed mode requires a [separate Nova.app installation](https://github.com/bigduu/Nova#managed-mode-with-novaapp).
Grant permissions to Nova.app for managed mode. The standalone Live orb works
without Nova.app.

The macOS binary has an ad-hoc signature, so Gatekeeper may block the first
run. Windows binaries lack Authenticode signatures and may trigger SmartScreen.
See the [install guide](https://github.com/bigduu/Nova#install).
