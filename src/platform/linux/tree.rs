use super::{accessibility, focus_window, Desktop};
use crate::platform::{
    self, ElementHandle, UiBounds, UiReadError, UiReadErrorKind, UiReadMode, UiSnapshot,
    UiSnapshotOptions, UiTarget, UiTree, WindowHandle,
};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct UiElement {
    pub role: String,
    pub label: String,
    pub value: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl UiElement {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }
}
#[derive(Debug, Clone)]
pub struct CachedElement {
    pub number: u32,
    pub handle: Box<dyn ElementHandle>,
    pub center: (f64, f64),
    pub role: String,
    pub label: String,
    pub pid: i32,
}

fn unique_target(pid: i32, deadline: Instant) -> Result<UiTarget, String> {
    if super::is_wayland() {
        return platform::ui_tree()
            .resolve_target(None, Some(pid), deadline)
            .map_err(|e| e.to_string());
    }
    let mut windows = platform::window_manager()
        .list_windows()?
        .into_iter()
        .filter(|w| w.pid == pid && w.pid > 0 && w.is_visible && !w.title.is_empty());
    let window = windows
        .next()
        .filter(|_| windows.next().is_none())
        .ok_or("Select a single application window or use ax_read and ax_activate")?;
    Ok(target_from_window(window))
}

fn target_from_window(selected: WindowHandle) -> UiTarget {
    UiTarget {
        pid: selected.pid,
        app_name: selected.app_name,
        window_title: selected.title,
        window_id: Some(selected.id),
        document_url: None,
        bounds: Some(UiBounds {
            x: selected.x,
            y: selected.y,
            width: selected.width,
            height: selected.height,
        }),
    }
}

fn wayland_target(
    windows: Vec<accessibility::WaylandWindow>,
    q: &str,
    preferred_pid: Option<i32>,
) -> Result<UiTarget, UiReadError> {
    // The desktop registry has no stacking order. Require a single match,
    // using ACTIVE only when the caller hasn't specified any selector.
    let mut candidates = windows.into_iter().filter(|w| {
        if q.is_empty() {
            preferred_pid.map_or(w.active, |pid| w.pid == pid)
        } else {
            w.title.to_lowercase().contains(q) || w.app_name.to_lowercase().contains(q)
        }
    });
    let window = candidates.next().ok_or_else(|| {
        UiReadError::new(
            UiReadErrorKind::TargetNotFound,
            "No matching Wayland AT-SPI window. Specify a visible window title.",
        )
    })?;
    if candidates.next().is_some() {
        return Err(UiReadError::new(
            UiReadErrorKind::TargetNotFound,
            "Ambiguous Wayland AT-SPI window. Specify a unique title.",
        ));
    }
    Ok(target_from_window(window.handle()))
}

impl UiTree for Desktop {
    fn resolve_target(
        &self,
        query: Option<&str>,
        preferred_pid: Option<i32>,
        deadline: Instant,
    ) -> Result<UiTarget, UiReadError> {
        let q = query.unwrap_or_default().to_lowercase();
        if super::is_wayland() {
            return wayland_target(accessibility::wayland_windows(deadline)?, &q, preferred_pid);
        }
        let windows = platform::window_manager()
            .list_windows()
            .map_err(|e| UiReadError::new(UiReadErrorKind::BackendFailure, e))?;
        if Instant::now() >= deadline {
            return Err(UiReadError::new(
                UiReadErrorKind::TimedOut,
                "X11 target resolution expired",
            ));
        }
        let selected = windows
            .into_iter()
            .find(|w| {
                w.pid > 0
                    && !w.title.is_empty()
                    && if q.is_empty() {
                        preferred_pid.is_none_or(|pid| pid == w.pid)
                    } else {
                        w.title.to_lowercase().contains(&q)
                            || w.app_name.to_lowercase().contains(&q)
                    }
            })
            .ok_or_else(|| {
                UiReadError::new(
                    UiReadErrorKind::TargetNotFound,
                    "no matching X11 window with a process ID",
                )
            })?;
        Ok(target_from_window(selected))
    }
    fn read_snapshot(
        &self,
        target: &UiTarget,
        options: UiSnapshotOptions,
    ) -> Result<UiSnapshot, UiReadError> {
        accessibility::read_snapshot(target, options)
    }

    fn collect_actionable(
        &self,
        pid: i32,
        max: usize,
        clip: Option<(f64, f64, f64, f64)>,
    ) -> Vec<(UiElement, Box<dyn ElementHandle>)> {
        // A Wayland window's client-relative rectangles must never be
        // interpreted as global marks on a shared monitor.
        if super::is_wayland() {
            return vec![];
        }
        let deadline = Instant::now() + Duration::from_millis(450);
        let Ok(target) = unique_target(pid, deadline) else {
            return vec![];
        };
        let options = UiSnapshotOptions {
            mode: UiReadMode::Interactive,
            max_nodes: max,
            max_chars: 8192,
            deadline,
        };
        let Ok(snapshot) = self.read_snapshot(&target, options) else {
            return vec![];
        };
        snapshot
            .nodes
            .into_iter()
            .filter_map(|item| {
                let node = item.node;
                let b = node.bounds?;
                let (x, y) = b.center();
                if clip.is_some_and(|(l, t, w, h)| x < l || y < t || x >= l + w || y >= t + h) {
                    return None;
                }
                Some((
                    UiElement {
                        role: node.role,
                        label: node.name,
                        value: String::new(),
                        x: b.x,
                        y: b.y,
                        width: b.width,
                        height: b.height,
                    },
                    item.handle?,
                ))
            })
            .collect()
    }
    fn ax_click(&self, pid: i32, query: &str, deadline: Instant) -> Result<String, String> {
        accessibility::action(
            &unique_target(pid, deadline)?,
            serde_json::json!({"operation":"click","name":query}),
            deadline,
        )
    }
    fn ax_set_value(
        &self,
        pid: i32,
        query: &str,
        value: &str,
        deadline: Instant,
    ) -> Result<String, String> {
        accessibility::action(
            &unique_target(pid, deadline)?,
            serde_json::json!({"operation":"set","name":query,"value":value}),
            deadline,
        )
    }
    fn ax_focus(&self, pid: i32, query: &str, deadline: Instant) -> Result<String, String> {
        accessibility::action(
            &unique_target(pid, deadline)?,
            serde_json::json!({"operation":"focus","name":query}),
            deadline,
        )
    }
    fn raise_app(&self, pid: i32) {
        if let Ok(windows) = platform::window_manager().list_windows() {
            if let Some(w) = windows.into_iter().find(|w| w.pid == pid) {
                let _ = focus_window(pid, w.id);
            }
        }
    }
    fn dump_tree(&self, pid: i32, max_nodes: usize) -> String {
        let deadline = Instant::now() + Duration::from_secs(2);
        self.resolve_target(None, Some(pid), deadline)
            .and_then(|t| {
                self.read_snapshot(
                    &t,
                    UiSnapshotOptions {
                        deadline,
                        mode: UiReadMode::All,
                        max_nodes,
                        max_chars: 4096,
                    },
                )
            })
            .map(|s| {
                s.nodes
                    .into_iter()
                    .map(|item| format!("{} {}\n", item.node.role, item.node.name))
                    .collect()
            })
            .unwrap_or_else(|err| err.to_string())
    }
    fn keep_warm(&self, _pid: i32) {}
    fn clear_warm(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows() -> Vec<accessibility::WaylandWindow> {
        serde_json::from_value(serde_json::json!([
            {"id": 11, "pid": 4, "title": "Draft", "app_name": "Notes",
             "width": 500, "height": 400, "active": false},
            {"id": 12, "pid": 4, "title": "Review", "app_name": "Notes",
             "width": 800, "height": 600, "active": true},
        ]))
        .unwrap()
    }

    #[test]
    fn wayland_selection_uses_explicit_title_or_unique_active_window() {
        let target = wayland_target(windows(), "", None).unwrap();
        assert_eq!(target.window_id, Some(12));
        assert_eq!(target.bounds.unwrap().as_tuple(), (0., 0., 800., 600.));
        let target = wayland_target(windows(), "draft", None).unwrap();
        assert_eq!(target.window_id, Some(11));
        assert_eq!(target.pid, 4);
    }

    #[test]
    fn wayland_selection_never_guesses_process_or_stacking_order() {
        assert!(wayland_target(windows(), "notes", Some(4)).is_err());
        assert!(wayland_target(windows(), "", Some(4)).is_err());
        assert!(wayland_target(windows(), "", Some(5)).is_err());
        let mut none = windows();
        none[1].active = false;
        assert!(wayland_target(none, "", None).is_err());
        let mut both = windows();
        both[0].active = true;
        assert!(wayland_target(both, "", None).is_err());
    }
}
