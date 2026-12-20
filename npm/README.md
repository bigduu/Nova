# @bigduu/nova

Node launcher for [Nova](https://github.com/bigduu/Nova), a computer-use MCP
server. **Homebrew is the recommended macOS install** (`brew install bigduu/tap/nova`).
On install or first launch, this package downloads the GitHub Release binary for the
package version and current machine, then checks the published `.sha256`.

MCP Registry name: `io.github.bigduu/nova`.

```sh
npx @bigduu/nova --version
npm i -g @bigduu/nova
```

| Platform | Release asset |
| --- | --- |
| macOS 14+ (Apple Silicon and Intel) | `nova-v<version>-universal-apple-darwin.tar.gz` |
| Windows x64 | `nova-v<version>-x86_64-pc-windows-msvc.zip` |
| Windows ARM64 | `nova-v<version>-aarch64-pc-windows-msvc.zip` |
| Linux x64 (glibc) | `nova-v<version>-x86_64-unknown-linux-gnu.tar.gz` |
| Linux ARM64 (glibc) | `nova-v<version>-aarch64-unknown-linux-gnu.tar.gz` |

Requires Node.js 18+. The Rust source is not published in this package.

Linux desktop control requires GTK 4.14+ and a graphical session. See the
[Linux setup guide](https://github.com/bigduu/Nova#linux-desktop) for X11,
AT-SPI and Wayland dependencies. Use `nova --selftest` to check access.
On Wayland, call `screenshot` without a window name, select one monitor in
the system dialog and check which input devices are available. Each MCP
session requests its own grant.

For an MCP client, use non-interactive `npx`.

```json
{
  "mcpServers": {
    "nova": { "command": "npx", "args": ["-y", "@bigduu/nova"] }
  }
}
```

The macOS binary has an ad-hoc signature. Gatekeeper can block the
first run. Windows binaries are not Authenticode-signed, so SmartScreen may
warn. Grant **Accessibility** and **Screen Recording** on macOS to the process
that launches Nova. See the [install guide](https://github.com/bigduu/Nova#install).
