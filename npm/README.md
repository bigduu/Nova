# @bigduu/nova

Node launcher for [Nova](https://github.com/bigduu/Nova), a computer-use MCP
server. **Homebrew is the recommended macOS install** (`brew install bigduu/tap/nova`).
On install or first launch, this package downloads the GitHub Release binary for the
package version and current machine, then checks the published `.sha256`.

MCP Registry name: `io.github.bigduu/nova`.

```sh
npm install --global @bigduu/nova@latest
nova --version
nova live
```

In [Nova 0.3.7](https://github.com/bigduu/Nova/releases/tag/v0.3.7),
`nova live` opens the floating orb. Click it to type a request. The existing
`nova overlay` command opens the same panel. Use `nova settings` to open the
model center. To try the orb without installing globally, run
`npx -y @bigduu/nova@0.3.7 live`.

Pass a task to `nova live` to preview it in the terminal. For example,
`nova live "打开 Chrome"` shows the proposed action without launching Chrome.
To proceed, run `nova live --execute "Open Chrome"` and confirm in the terminal.
Use `--search` for literal keywords or `--window` to target a visible window.

```sh
nova live "Open Chrome"
nova live --search --engine bing "Rust programming language"
nova live --window "Demo" --local-only "Click Save"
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
