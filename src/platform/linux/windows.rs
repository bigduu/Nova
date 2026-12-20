use super::{accessibility, is_wayland, Desktop, X11};
use crate::{
    error::NovaError,
    platform::{WindowHandle, WindowManager},
    tools::application::ApplicationInfo,
};
use anyhow::{bail, ensure, Context, Result};
use gtk4::gio::{self, prelude::*};
use std::time::{Duration, Instant};
use x11rb::protocol::xproto::*;

impl X11 {
    fn property(&self, window: Window, key: Atom) -> Result<GetPropertyReply> {
        Ok(self
            .conn
            .get_property(false, window, key, AtomEnum::ANY, 0, 4096)?
            .reply()?)
    }
    fn cardinal(&self, window: Window, key: Atom) -> Option<u32> {
        self.property(window, key).ok()?.value32()?.next()
    }
    fn pid(&self, window: Window) -> Option<i32> {
        self.cardinal(window, self.atoms._NET_WM_PID)
            .and_then(|p| i32::try_from(p).ok())
            .filter(|p| *p > 0)
    }
    pub(super) fn describe(&self, id: Window) -> Result<WindowHandle> {
        let attr = self.conn.get_window_attributes(id)?;
        let bounds = self.conn.get_geometry(id)?;
        let origin = self.conn.translate_coordinates(id, self.root, 0, 0)?;
        let visible = attr.reply()?.map_state == MapState::VIEWABLE;
        ensure!(visible, "window is not visible");
        let bounds = bounds.reply()?;
        let origin = origin.reply()?;
        ensure!(origin.same_screen, "window is on another screen");
        let mut title = self.property(id, self.atoms._NET_WM_NAME)?.value;
        if title.is_empty() {
            title = self.property(id, AtomEnum::WM_NAME.into())?.value
        }
        let class = self.property(id, AtomEnum::WM_CLASS.into())?.value;
        let name = class
            .split(|b| *b == 0)
            .rfind(|s| !s.is_empty())
            .unwrap_or_default();
        Ok(WindowHandle {
            id: id.into(),
            pid: self.pid(id).unwrap_or_default(),
            title: String::from_utf8_lossy(&title)
                .trim_end_matches('\0')
                .to_owned(),
            app_name: String::from_utf8_lossy(name).into_owned(),
            x: origin.dst_x.into(),
            y: origin.dst_y.into(),
            width: bounds.width.into(),
            height: bounds.height.into(),
            is_visible: visible,
        })
    }
    pub(super) fn windows(&self) -> Result<Vec<WindowHandle>> {
        let clients = self.property(self.root, self.atoms._NET_CLIENT_LIST_STACKING)?;
        let ids: Vec<u32> = match clients.value32() {
            Some(ids) => ids.collect(),
            None => self.conn.query_tree(self.root)?.reply()?.children,
        };
        // Both EWMH and QueryTree return bottom-to-top. A client may
        // disappear between the list and the individual property reads.
        Ok(ids
            .into_iter()
            .rev()
            .filter_map(|id| self.describe(id).ok())
            .collect())
    }
    pub(super) fn owner_at(&self, x: i16, y: i16) -> Option<(i32, u64)> {
        // Follow the actual stacking order including override-redirect
        // popups. Testing a bounding box alone can hit a covering client.
        let mut parent = self.root;
        for _ in 0..32 {
            let hit = self
                .conn
                .translate_coordinates(self.root, parent, x, y)
                .ok()?
                .reply()
                .ok()?;
            if !hit.same_screen || hit.child == 0 {
                break;
            }
            parent = hit.child;
            if let Some(pid) = self.pid(parent) {
                return Some((pid, parent.into()));
            }
        }
        None
    }
    pub(super) fn focused(&self) -> Option<(i32, u64)> {
        // Keyboard focus can belong to a widget nested below the client.
        let mut id = self.conn.get_input_focus().ok()?.reply().ok()?.focus;
        for _ in 0..32 {
            if id <= 1 || id == self.root {
                break;
            }
            if let Some(pid) = self.pid(id) {
                return Some((pid, id.into()));
            }
            id = self.conn.query_tree(id).ok()?.reply().ok()?.parent;
        }
        None
    }
    fn focus(&self, pid: i32, id: u64) -> Result<()> {
        let win = Window::try_from(id)?;
        ensure!(
            self.pid(win) == Some(pid),
            "selected X11 window has changed"
        );
        if self.focused() == Some((pid, id)) {
            return Ok(());
        }
        let event =
            ClientMessageEvent::new(32, win, self.atoms._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )?
            .check()?;
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            if self.focused() == Some((pid, id)) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        bail!("window manager did not focus the selected X11 window")
    }
}

/// An active AT-SPI frame or the focused X11 client, excluding WM frames.
pub fn active_window() -> Option<(i32, u64)> {
    if is_wayland() {
        let windows =
            accessibility::wayland_windows(Instant::now() + Duration::from_millis(450)).ok()?;
        let mut active = windows.into_iter().filter(|w| w.active);
        let w = active.next()?;
        return active.next().is_none().then_some((w.pid, w.id));
    }
    X11::connect().ok()?.focused()
}
/// The topmost X11 client at a global screen point.
pub fn window_at(x: i32, y: i32) -> Option<(i32, u64)> {
    if is_wayland() {
        return None;
    }
    X11::connect()
        .ok()?
        .owner_at(x.try_into().ok()?, y.try_into().ok()?)
}
/// Request foreground ownership for the exact X11 client and wait for the WM.
pub fn focus_window(pid: i32, id: u64) -> Result<(), String> {
    if is_wayland() {
        return (active_window() == Some((pid, id)))
            .then_some(())
            .ok_or_else(|| "Bring the selected Wayland window to the foreground first".into());
    }
    X11::connect()
        .and_then(|x| x.focus(pid, id))
        .map_err(|e| e.to_string())
}

// Resolve only installed desktop entries. Neither user text nor .desktop
// Exec lines are interpreted by a shell in Nova.
fn matches_app(app: &gio::AppInfo, name: &str) -> bool {
    app.name().eq_ignore_ascii_case(name)
        || app.display_name().eq_ignore_ascii_case(name)
        || app.id().is_some_and(|id| {
            id.eq_ignore_ascii_case(name)
                || id.trim_end_matches(".desktop").eq_ignore_ascii_case(name)
        })
}
fn launch(name: &str) -> Result<()> {
    let name = name.trim();
    ensure!(!name.is_empty(), "missing application name");
    // On Wayland let the installed application's activation protocol decide
    // whether to present an existing window or open a new one.
    if !is_wayland() {
        if let Ok(windows) = super::window_manager().list_windows() {
            if let Some(window) = windows
                .into_iter()
                .find(|w| w.pid > 0 && w.app_name.eq_ignore_ascii_case(name))
            {
                return X11::connect()?.focus(window.pid, window.id);
            }
        }
    }
    let mut matches = gio::AppInfo::all()
        .into_iter()
        .filter(|a| a.should_show() && matches_app(a, name));
    let app = matches
        .next()
        .context("application not found; use an installed application name or desktop ID")?;
    ensure!(
        matches.next().is_none(),
        "ambiguous application name; specify its desktop ID"
    );
    // AppInfo::launch inherits the caller's stdout. An application that
    // logs to stdout would corrupt the MCP JSON stream and retain its pipe
    // after Nova exits. Isolate the launcher's three standard descriptors.
    let path = app
        .find_property("filename")
        .and_then(|_| app.property_value("filename").get::<String>().ok())
        .filter(|path| std::path::Path::new(path).is_absolute())
        .context("GIO application has no installed desktop file")?;
    super::helper("gio", &["launch", &path], &[], false)?;
    Ok(())
}
impl WindowManager for Desktop {
    fn list_windows(&self) -> Result<Vec<WindowHandle>, String> {
        if is_wayland() {
            return accessibility::wayland_windows(Instant::now() + Duration::from_secs(1))
                .map(|windows| windows.into_iter().map(|w| w.handle()).collect())
                .map_err(|e| e.to_string());
        }
        X11::connect()
            .and_then(|x| x.windows())
            .map_err(|e| e.to_string())
    }
    fn list_applications(&self) -> crate::error::Result<Vec<ApplicationInfo>> {
        let mut apps: Vec<_> = gio::AppInfo::all()
            .into_iter()
            .filter(|a| a.should_show())
            .map(|a| ApplicationInfo {
                name: a.display_name().to_string(),
                path: a
                    .executable()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                bundle_id: a.id().map(|id| id.to_string()),
            })
            .collect();
        apps.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(apps)
    }
    fn open_application(&self, name: &str) -> crate::error::Result<()> {
        launch(name).map_err(|e| NovaError::Application(e.to_string()))
    }
}
