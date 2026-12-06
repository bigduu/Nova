# Nova for Chromium

## Open with the bundled extension on macOS

With Nova.app running, start a separate browser session from the Nova CLI.

```sh
nova browser open
```

Nova finds Chrome for Testing or Chromium in `~/Applications` or
`/Applications`. For a browser installed elsewhere, use
`nova browser open --executable "/path/to/browser executable"`.
The launcher loads the bundled extension and registers the matching native
host inside a new temporary browser profile. It removes that profile when the
browser exits normally. Install a supported browser first.
[Chrome for Testing downloads](https://developer.chrome.com/docs/automation-and-testing/download-test-binaries)

Use `nova mcp` in your MCP client. Navigate to the intended HTTP(S) page, open
Nova from the browser's Extensions menu, and choose **Use this tab**. Ask the
client to call `chrome_pair`, then confirm the displayed origin with
**Pair this page**. Once paired, use `ax_read(target="paired_page")`.

Google Chrome Stable requires its own extension installation flow.
[Chrome extension distribution](https://developer.chrome.com/docs/extensions/how-to/distribute)

## Extension and host

The browser integration has two parts.

- `extension/` is an unpacked Manifest V3 extension.
- `native-host/` is the native messaging host and the reusable Nova.app Unix
  socket bridge.

The bridge never turns DOM actions into screen coordinates. A page must first
be explicitly paired, and every action is addressed to the exact top-level
`tabId` + Chrome `documentId` + page nonce + pairing epoch returned by `pair`.
Navigation, site permission removal, native-host disconnect, extension restart, or explicit release
revokes that route.

The extension installs with `nativeMessaging`, `activeTab`, and `scripting`,
without automatic page injection. Open its popup on an HTTP(S) page and click
**Use this tab** for temporary access. **Allow this site** requests only the
displayed scheme/hostname, across ports and without subdomains; Chrome stores
that optional permission. **Revoke site access** removes it and revokes affected
pairings. A permission grant alone does not pair a document. After navigation,
enable and pair the new document again. The popup accepts HTTP(S) pages only
and excludes Chrome Web Store pages. Page scripts run when you enable a page.

Keep the popup open to receive new Pair requests and authorization changes.
It refreshes on worker state notifications, without polling or replacing an
unchanged reviewed candidate. Actions run one at a time; expired or revoked
controls are disabled, and a new valid state clears an older error. After a
timeout, navigation, release, or Nova disconnect, request a new pairing.
See the [popup tests](extension/test/popup.test.js) and [worker tests](extension/test/service-worker.test.js) for the pairing lifecycle. [Canonical MCP acceptance](../tests/e2e_chrome_canonical.rs) and [native-host tests](native-host/tests/) exercise the bridge. The [Chrome tracker](https://github.com/bigduu/Nova/issues/23) links the recorded browser and platform runs.

## Wire protocol source

- [Extension envelope and validation](extension/lib/protocol.js)
- [Native host types](native-host/src/protocol.rs) and [Chrome message framing](native-host/src/framing.rs)
- [Protocol tests](extension/test/protocol.test.js) and [bridge E2E](../tests/e2e_chrome_canonical.rs)

## Developer setup (macOS)

1. Build the host:

   ```sh
   cargo build --release --manifest-path chrome/native-host/Cargo.toml
   ```

2. Open `chrome://extensions`, enable Developer mode, choose **Load unpacked**,
   and select `chrome/extension`.
3. Copy the extension ID shown by Chrome, then install the native-host manifest:

   ```sh
   chrome/native-host/install-macos.sh EXTENSION_ID
   ```

4. Keep Nova.app running. The host connects only to
   `/tmp/nova-app-<uid>/chrome.sock` (override with `NOVA_CHROME_SOCKET` for an
   isolated test instance).
5. On the intended page, open the extension popup and click **Use this tab**.
   Optionally choose **Allow this site** for ongoing permission on that host.
6. Ask Nova to run `chrome_pair`, open the extension popup within 30 seconds, inspect
   the displayed origin, and click **Pair this page**.

The native bridge uses a private same-user socket. The local developer workflow
registers a source build of the unpacked extension.

## Tests

```sh
npm test --prefix chrome/extension
cargo build --locked --manifest-path chrome/native-host/Cargo.toml
NOVA_TEST_CHROME_HOST="$PWD/chrome/native-host/target/debug/nova-chrome-host" \
  cargo test --locked --manifest-path chrome/native-host/Cargo.toml
```

The JavaScript tests exercise the state machine and protocol without launching
Chrome. The Rust tests cover native-messaging framing, NDJSON limits, message
validation/redaction, socket-path safety, and peer-authentication helpers.

The macOS browser acceptance uses a debug Nova binary and a Chrome for Testing
executable. It opens two temporary profiles and verifies automatic extension
loading, native-host connection, read refusal before pairing, and profile
cleanup after interruption. Use the toolbar steps above to verify a paired read
on a real HTTP(S) page.

```sh
cargo build --locked
NOVA_TEST_CHROMIUM="/path/to/Google Chrome for Testing" node chrome/fixtures/managed-browser.mjs
```
