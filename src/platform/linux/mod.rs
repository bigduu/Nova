//! Desktop capabilities for Linux. X11 root coordinates are also the units
//! used by XTEST, regardless of the application's GTK scale factor.
//! Native Wayland windows can still use GIO and the Nova settings/panel UI.
mod accessibility;
mod capture;
mod input;
mod ocr;
#[cfg(test)]
mod tests;
mod tree;
mod windows;

pub use accessibility::focused_editable;
pub use capture::{capture_live_window, display_size};
pub use tree::{CachedElement, UiElement};
pub use windows::{active_window, focus_window, window_at};

use anyhow::{ensure, Context, Result};
use std::io::Write;
use std::process::{Command, Stdio};
use x11rb::{connection::Connection, protocol::xproto::*, rust_connection::RustConnection};

struct Desktop;
pub fn screen_capture() -> &'static dyn super::ScreenCapture {
    &Desktop
}
pub fn input() -> &'static dyn super::InputInjector {
    &Desktop
}
pub fn window_manager() -> &'static dyn super::WindowManager {
    &Desktop
}
pub fn clipboard() -> &'static dyn super::Clipboard {
    &Desktop
}
pub fn ocr() -> &'static dyn super::OcrEngine {
    &Desktop
}
pub fn ui_tree() -> &'static dyn super::UiTree {
    &Desktop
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

const WAYLAND: &str = "Desktop capture and global input require an X11 session. Wayland does not grant access to other apps via XWayland.";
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
