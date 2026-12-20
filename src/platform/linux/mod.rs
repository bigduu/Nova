//! Desktop capabilities for Linux. X11 root coordinates are also the units
//! used by XTEST, regardless of the application's GTK scale factor.
//! Wayland uses AT-SPI and per-client consented portal streams.
mod accessibility;
mod capture;
mod input;
mod ocr;
#[cfg(test)]
mod tests;
mod tree;
mod wayland;
mod windows;

pub use accessibility::{activate_wayland_button, focused_editable};
pub use capture::{capture_live_window, display_size};
pub use tree::{CachedElement, UiElement};
pub use wayland::local_grant;
pub use windows::{active_window, focus_window, window_at};

use anyhow::{ensure, Context, Result};
use std::io::Write;
use std::process::{Command, Stdio};
use x11rb::{connection::Connection, protocol::xproto::*, rust_connection::RustConnection};

#[derive(Debug, Default)]
pub(crate) struct Desktop {
    portal: wayland::Portal,
}
static LOCAL: std::sync::LazyLock<Desktop> = std::sync::LazyLock::new(Desktop::default);
pub fn screen_capture() -> &'static dyn super::ScreenCapture {
    &*LOCAL
}
pub fn input() -> &'static dyn super::InputInjector {
    &*LOCAL
}
pub fn window_manager() -> &'static dyn super::WindowManager {
    &*LOCAL
}
pub fn clipboard() -> &'static dyn super::Clipboard {
    &*LOCAL
}
pub fn ocr() -> &'static dyn super::OcrEngine {
    &*LOCAL
}
pub fn ui_tree() -> &'static dyn super::UiTree {
    &*LOCAL
}

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST_STACKING,
        _NET_WM_PID,
        _NET_WM_NAME,
    }
}

struct X11 {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
}

const WAYLAND: &str =
    "X11-specific operation unavailable on Wayland. Use a shared monitor or an accessible control.";
/// Detect the graphical session independently of GTK's chosen backend.
pub fn is_wayland() -> bool {
    use std::env;
    env::var("XDG_SESSION_TYPE").is_ok_and(|s| s.eq_ignore_ascii_case("wayland"))
        || env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty())
        || env::var_os("WAYLAND_SOCKET").is_some_and(|s| !s.is_empty())
}
impl X11 {
    fn connect() -> Result<Self> {
        ensure!(!is_wayland(), WAYLAND);
        let (conn, screen) = x11rb::connect(None).context(
            "Cannot connect to X11. Start Nova from a graphical session with DISPLAY set",
        )?;
        ensure!(
            !conn.query_extension(b"XWAYLAND")?.reply()?.present,
            WAYLAND
        );
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        Ok(Self { conn, root, atoms })
    }
}

// Bound external helper lifetimes and keep text/image contents out of argv,
// diagnostics and the MCP stdio transport. xclip forks a selection owner for
// writes, so it must not inherit a pipe whose EOF Nova would wait for.
fn helper(program: &str, args: &[&str], data: &[u8], read: bool) -> Result<Vec<u8>> {
    let mut child = Command::new("timeout")
        .args(["--kill-after=1s", "15s", program])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(if read { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null())
        .spawn()
        .context("install GNU coreutils to run desktop helpers")?;
    let sent = child
        .stdin
        .take()
        .context("helper input unavailable")?
        .write_all(data);
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "{program} failed ({}). Check that {program} is installed and available in this session",
        output.status
    );
    sent?;
    Ok(output.stdout)
}
