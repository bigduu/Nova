# Nova desktop plugin for Bamboo

Use [Nova](https://github.com/bigduu/Nova) to operate desktop apps, native
dialogs and browser window controls on macOS, Windows and Linux. For web
pages in [Bamboo](https://github.com/bigduu/Bamboo-agent) or Bodhi, use the
built-in `browser` tool first. If it is unavailable, ask the user before
opening an external browser.

## Desktop controls

1. Read labels, values and control state with `ax_read`.
2. For an exact match, use `ax_activate(snapshot_id,node_id)` with a fresh
   snapshot. Each attempt consumes the snapshot, even if the action fails.
3. Use focused OCR for rendered text missing from the semantic tree.
4. Use a focused screenshot or zoom for visual details. Use coordinates
   only when the control cannot be identified another way.

`read_ui` and `click_mark` remain compatibility aliases. If Nova reports
`permission_denied`, resolve the missing permission before trying again.

## Upgrading from a two-server installation

Use Bamboo's automatic update or the official `@bigduu/nova` npm source to
upgrade a verified two-server installation. URL and local bundle installs
cannot perform this migration. Bamboo removes the old debugging entry only
when it is disabled and the original settings and preset are intact.

For browser debugging,
configure the [upstream MCP server](https://github.com/ChromeDevTools/chrome-devtools-mcp)
independently of Nova. If you customized or enabled the old entry, move
those settings first and restore the original disabled entry before updating.
On macOS, update Nova.app as well as the connector so that the running
service returns the new desktop instructions.

## What's in this bundle

- `plugin.json` registers one desktop MCP server (`nova`), the
  `nova-grounding` skill and a `nova_desktop` prompt preset. Bamboo places
  the executable under `bin/<platform>/nova[.exe]`.
- `skills/nova-grounding/SKILL.md` — the AX-first read/action and ordered
  OCR/screenshot fallback workflow.

The `nova` binary itself is **not** in this bundle. `plugin.json`'s
`artifacts` point at the platform archives published alongside Nova's
GitHub Releases (built by `.github/workflows/release.yml`); the installer
downloads, sha256-verifies, and unpacks the one matching your OS.

The desktop server runs `nova mcp`. On macOS this command connects to the
separately installed **Nova.app**. On Windows and Linux the binary serves
MCP directly over stdio.

## Planning desktop actions

Connected clients receive guidance to plan by label, verify the previous result
and resolve the next control from a fresh read. The signed preset and skill
carry the same guidance. The interactive `nova live --stream` and `nova agent`
commands need a terminal. MCP clients use the advertised read and activation tools.

## Release packaging

This bundle is what a release actually publishes as
`nova-plugin-v<version>.tar.gz` (see the `plugin-manifest` job in
`release.yml`) — the committed `plugin.json` here is a TEMPLATE with
placeholder `version`/`artifacts` (a valid-shaped dummy version and sha256,
so it validates on its own), filled in with the real version and the real
checksums of that release's archives by
`packaging/plugin/generate-manifest.sh` at tag time.

## Installing

On macOS, first install the matching Nova.app development preview independently
of Bodhi and this plugin, at `/Applications/Nova.app` or
`~/Applications/Nova.app`, and open it once. See
[Nova.app installation](https://github.com/bigduu/Nova#novaapp-development-preview)
for checksum verification and installation. The app archive is
`nova-v<version>-universal-apple-darwin-development-app.zip`; the plugin installer
downloads the CLI archive only and does **not** install or update the app.
Keep the app outside Bodhi.app and the plugin directory so a Bodhi/plugin update
does not replace Nova's permission-bearing application.

Use a plugin, CLI, and app from the same current version. `v0.2.1` predates both
the managed `mcp` command and the app package; the current source/development
preview is needed until a release containing them is published. These plugin
defaults apply to the next release containing this change, and do not modify
an already installed `v0.2.1` plugin. An unavailable app causes a clear
connection error, with no fallback to running desktop tools inside Bamboo/Bodhi.
Windows needs no separate Nova.app installation.

The current Nova source also offers passive `nova app status` and explicit
`nova app install --archive <local-app.zip> --sha256 <trusted-hex> [--local-sign]` for an
initial user-level app installation. These commands are not in the published
v0.3.0 connector, and this plugin does not invoke them yet. The helper refuses
existing canonical apps, validates the matching app and preserves quarantine
unless `--local-sign` is selected. It neither launches the app nor requests TCC
permissions or accesses a keychain. App upgrades
and replacement remain separate from plugin updates. See the source README's
[initial app setup](https://github.com/bigduu/Nova#initial-app-setup-and-explicit-local-signing) for JSON
states and the development-signing limitation.

A URL install is verified against the bundle's checksum by default — grab the
`.sha256` published next to the bundle on the release page and pass it:

```sh
# The .sha256 sidecar's hex is on the release page next to the bundle.
bamboo plugin install \
  https://github.com/bigduu/Nova/releases/download/v<version>/nova-plugin-v<version>.tar.gz \
  --sha256 <hex-from-nova-plugin-v<version>.tar.gz.sha256>
```

Installing from a URL **without** a checksum is refused (so a tampered or
wrong-URL `.tar.gz` can't be silently trusted); pass `--allow-unverified` only
if you knowingly accept that risk.

## Publisher signature (authenticity, not just integrity)

The `.sha256` above only proves the bundle wasn't corrupted in transit — it
says nothing about *who* produced it. On top of that, `nova-plugin-v<version>.tar.gz`
is signed with **ed25519**: the `plugin-manifest` job in `release.yml` signs
the exact bundle bytes with a private key held as the `NOVA_PLUGIN_SIGNING_KEY`
GitHub Actions secret, and publishes the signature as a sidecar,
`nova-plugin-v<version>.tar.gz.sig` (the raw 64-byte signature, lowercase hex
— 128 chars), next to the bundle and its checksum on the release page. The
release job also self-verifies the signature against the public key below
before publishing, so a broken/mismatched signing key fails the release
instead of shipping an unverifiable `.sig`.

The matching public key is committed at
[`signing-key.pub`](./signing-key.pub) in this same directory:

```
e3c429e1be50098b12c6f45737abf457189b668535875b5b3e2b4349be86ea59
```

That file is committed for transparency/reference only — **bamboo ships this
same key baked into its own default trusted-publishers store**, so
installing an official, signed Nova release needs no extra flags: `bamboo
plugin install` verifies the `.sig` against its built-in key automatically.
(A pre-signing release, or one cut before the secret was provisioned, has no
`.sig`; bamboo requires an explicit `--allow-unsigned` to install those.)

To trust a **third-party** (non-official) build of a plugin signed with a
different key, add that key to bamboo's own trust store yourself — bamboo's
plugin-trust layer supports registering additional trusted publisher keys
alongside its built-in defaults; see bamboo's plugin-trust documentation for
the exact command.

## macOS permissions (read this before first use)

Nova needs two TCC-gated macOS permissions:

- **Screen Recording** — for `screenshot`, `ocr`, `list_windows`.
- **Accessibility** — for `ax_read`, semantic activation, and input.

`ax_read` does not require Screen Recording. Startup and **Refresh Status**
only check current permissions. Use **Request Accessibility…** or
**Request Screen Recording…** in Nova's menu to request each permission
explicitly. Screen Recording is needed for the capture tools above.

Grant these permissions to **Nova.app**, which runs independently through macOS
LaunchServices. The plugin's `nova mcp` process only forwards MCP bytes; it does
not initialize desktop APIs or request permissions in Bamboo/Bodhi's process
chain.

1. Open **System Settings → Privacy & Security → Accessibility**, add the
   installed Nova.app if needed, and enable it. Do the same under **Screen
   Recording** when using capture tools.
2. Choose **Refresh Status** in Nova's menu and retry the Nova tool. If macOS
   requires the application to restart, quit and reopen **Nova.app**, then
   reconnect/reload only the **Nova MCP server** in the client. **Bodhi's main
   window can stay open.** Interrupted MCP requests are not replayed automatically.
3. If the app cannot be found, check its installation path and open it once.
   Remove a development `NOVA_APP_SOCKET` override for normal use; an override
   deliberately disables automatic app launch. Do not switch the plugin back
   to empty arguments or grant permissions to the plugin connector as a repair.

Upgrading only Bodhi or the plugin leaves the independently installed Nova.app
as the desktop permission subject. This change establishes that process
boundary; real signed-upgrade/TCC acceptance remains release work. The app
preview is ad-hoc signed, not notarized: replacing or re-signing Nova.app itself
can still require granting permissions again. Developer ID signing and stable
Nova updates are separate prerequisites for a production upgrade experience.

Windows currently ships no Nova-side automation permission model equivalent
to macOS TCC; the Windows binary is otherwise unsigned (no Authenticode
cert yet), so Windows SmartScreen may warn on first run — expected, not a
plugin-packaging defect.

## Linux

The unified `@bigduu/nova` package contains Linux x64 and ARM64 binaries. A compatible Bamboo
host selects the matching signed executable for this architecture. The direct
URL manifest supports one Linux artifact and targets x64 only. Use the native
ARM64 archive for standalone ARM64 installations. See [Linux setup](https://github.com/bigduu/Nova#linux-desktop)
for GTK, AT-SPI and PipeWire dependencies.

## Windows architecture note

bamboo's plugin schema gates `artifacts`/`${platform_bin}` by OS only
(`macos` / `windows` / `linux`) — there is no per-CPU-architecture key.
Nova's release ships both `x86_64-pc-windows-msvc` and
`aarch64-pc-windows-msvc` builds; this plugin's `windows` artifact points at
the **x86_64** build for broad compatibility (it also runs under Windows'
built-in x64 emulation on ARM64, whereas an ARM64-only binary would not run
on the far more common x64 hosts). Native ARM64 users get a slightly slower
emulated binary until the plugin schema grows a per-arch key (e.g.
`windows-arm64`) — tracked as a follow-up, not solved in this bundle.

The 0.3.1 source's explicit `--local-sign` option selects `local_ad_hoc` mode:
it removes only the verified private app stage's quarantine, ad-hoc signs its
executable and app inside out, and verifies both signatures. It never accesses
a keychain, creates a certificate or changes trust. The result reports
`signing: "ad_hoc"` and `development: true`, and is not Apple-notarized. A fixed
bundle identifier does not preserve TCC grants across ad-hoc app updates.
`app status` stays passive. The app archive and connector must have the same
release version. No plugin install/update may silently enable this operation,
replace an existing Nova.app, or grant TCC.
