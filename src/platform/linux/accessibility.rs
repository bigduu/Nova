//! Optional, deadline-bound AT-SPI discovery. A helper process isolates
//! blocking toolkit calls. Action arguments travel only through stdin.
use crate::platform::{
    CollectedUiNode, UiBounds, UiNode, UiNodeStates, UiNodeValue, UiPartialReason, UiReadCoverage,
    UiReadError, UiReadErrorKind as Kind, UiReadMode, UiSnapshot, UiSnapshotOptions, UiTarget,
    WindowHandle,
};
use serde::Deserialize;
use std::{
    cell::Cell,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Tree {
    size: [i32; 2],
    rows: Vec<Row>,
    partial: Option<String>,
}
#[derive(Deserialize)]
struct Row {
    id: Option<u64>,
    role: String,
    name: String,
    depth: usize,
    enabled: bool,
    focused: bool,
    rect: [i32; 4],
}

fn unavailable() -> UiReadError {
    UiReadError::new(
        Kind::NoSemanticTree,
        "No accessible AT-SPI tree. Check python3-gi, gir1.2-atspi-2.0 and the desktop accessibility bus.",
    )
}
fn expired() -> UiReadError {
    UiReadError::new(Kind::TimedOut, "AT-SPI deadline expired")
}
fn selected_x11(target: &UiTarget) -> Result<WindowHandle, UiReadError> {
    let id = target.window_id.ok_or_else(unavailable)?;
    let window = super::X11::connect()
        .and_then(|x| x.describe(id.try_into()?))
        .map_err(|_| unavailable())?;
    if window.pid != target.pid
        || window.pid <= 0
        || window.title.is_empty()
        || (!target.window_title.is_empty() && target.window_title != window.title)
        || target
            .bounds
            .is_some_and(|b| b.as_tuple() != (window.x, window.y, window.width, window.height))
    {
        return Err(UiReadError::new(
            Kind::TargetNotFound,
            "X11 selection changed",
        ));
    }
    Ok(window)
}

fn call(request: serde_json::Value, deadline: Instant) -> Result<Vec<u8>, UiReadError> {
    let limit = deadline.saturating_duration_since(Instant::now());
    if limit.as_millis() == 0 {
        return Err(expired());
    }
    let mut child = Command::new("/usr/bin/timeout")
        .args([
            "--signal=KILL",
            &format!("{:.3}", limit.as_secs_f64()),
            "/usr/bin/python3",
            "-I",
            "-c",
            include_str!("atspi.py"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| unavailable())?;
    let sent = child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes());
    let output = child.wait_with_output().map_err(|_| unavailable())?;
    if Instant::now() >= deadline {
        return Err(expired());
    }
    if output.status.code() == Some(3) {
        return Err(UiReadError::new(
            Kind::TargetNotFound,
            "AT-SPI target missing, changed or ambiguous",
        ));
    }
    if sent.is_err() || !output.status.success() {
        return Err(unavailable());
    }
    Ok(output.stdout)
}

#[derive(Deserialize)]
pub(super) struct WaylandWindow {
    pub id: u64,
    pub pid: i32,
    pub title: String,
    pub app_name: String,
    pub active: bool,
    width: i32,
    height: i32,
}

impl WaylandWindow {
    pub fn handle(self) -> WindowHandle {
        // Client-local coordinates only. There is no global origin or
        // stacking order in AT-SPI, and no link to any portal stream.
        WindowHandle {
            id: self.id,
            pid: self.pid,
            title: self.title,
            app_name: self.app_name,
            x: 0.,
            y: 0.,
            width: self.width.into(),
            height: self.height.into(),
            is_visible: true,
        }
    }
}

pub(super) fn wayland_windows(deadline: Instant) -> Result<Vec<WaylandWindow>, UiReadError> {
    let data = call(serde_json::json!({"list_windows": true}), deadline)?;
    serde_json::from_slice(&data).map_err(|_| unavailable())
}

fn run(
    target: &UiTarget,
    options: UiSnapshotOptions,
    action: Option<serde_json::Value>,
) -> Result<(Vec<u8>, Option<WindowHandle>), UiReadError> {
    let mut request = serde_json::json!({"pid":target.pid,
        "content":options.mode.includes_content(), "nodes":options.max_nodes.min(1024),
        "chars":options.max_chars.min(65536), "action":action});
    let window = if super::is_wayland() {
        let id = target
            .window_id
            .filter(|&id| id > 0)
            .ok_or_else(unavailable)?;
        request["id"] = id.into();
        request["title"] = serde_json::json!(target.window_title);
        request["bounds"] = serde_json::json!(target.bounds.map(UiBounds::as_tuple));
        None
    } else {
        let w = selected_x11(target)?;
        request["title"] = serde_json::json!(w.title);
        Some(w)
    };
    Ok((call(request, options.deadline)?, window))
}

// GTK 4.14 can report a content origin paired with the full widget size.
// Clip the displayed bounds only. Button activation revalidates the original
// AT-SPI rectangle, never the clipped coordinates.
fn visible_rect(rect: [i32; 4], size: [i32; 2]) -> Option<[f64; 4]> {
    let [x, y, width, height] = rect.map(f64::from);
    let [window_width, window_height] = size.map(f64::from);
    let right = (x + width).min(window_width);
    let bottom = (y + height).min(window_height);
    let left = x.max(0.);
    let top = y.max(0.);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

pub(super) fn read_snapshot(
    target: &UiTarget,
    options: UiSnapshotOptions,
) -> Result<UiSnapshot, UiReadError> {
    let (data, window) = run(target, options, None)?;
    let tree: Tree = serde_json::from_slice(&data).map_err(|_| unavailable())?;
    if tree.size.iter().any(|v| *v <= 0) {
        return Err(unavailable());
    }
    let (origin_x, origin_y, sx, sy) = if let Some(window) = window {
        let current = selected_x11(target)?;
        if current.title != window.title
            || current.x != window.x
            || current.y != window.y
            || current.width != window.width
            || current.height != window.height
        {
            return Err(unavailable());
        }
        (
            window.x,
            window.y,
            window.width / f64::from(tree.size[0]),
            window.height / f64::from(tree.size[1]),
        )
    } else {
        // The helper checks the selected window's identity and client size
        // before walking and again before returning or performing an action.
        (0., 0., 1., 1.)
    };
    let mut reason = tree.partial.as_deref().map(|s| match s {
        "nodes" => UiPartialReason::NodeLimit,
        "chars" => UiPartialReason::CharacterLimit,
        _ => UiPartialReason::ProviderPartial,
    });
    let mut nodes = Vec::new();
    for row in tree.rows {
        let Some([x, y, width, height]) = visible_rect(row.rect, tree.size) else {
            reason.get_or_insert(UiPartialReason::ProviderPartial);
            continue;
        };
        let actionable = row.enabled && row.role == "Button";
        nodes.push(CollectedUiNode {
            handle: actionable.then(|| {
                Box::new(Button {
                    target: target.clone(),
                    id: row.id,
                    name: row.name.clone(),
                    rect: row.rect,
                    deadline: Cell::new(None),
                }) as Box<dyn crate::platform::ElementHandle>
            }),
            node: UiNode {
                role: row.role,
                name: row.name,
                description: String::new(),
                value: UiNodeValue::Absent,
                actions: if actionable {
                    vec!["click".to_owned()]
                } else {
                    vec![]
                },
                states: UiNodeStates {
                    enabled: Some(row.enabled),
                    focused: Some(row.focused),
                    ..Default::default()
                },
                bounds: Some(UiBounds {
                    x: origin_x + x * sx,
                    y: origin_y + y * sy,
                    width: width * sx,
                    height: height * sy,
                }),
                depth: row.depth,
                actionable,
            },
        });
    }
    let coverage = if reason.is_some() {
        UiReadCoverage::Partial
    } else if nodes.is_empty() {
        UiReadCoverage::Empty
    } else {
        UiReadCoverage::Complete
    };
    Ok(UiSnapshot {
        target: target.clone(),
        nodes,
        coverage,
        truncated: reason.is_some(),
        partial_reason: reason,
    })
}

fn window_target(pid: i32, id: u64) -> UiTarget {
    UiTarget {
        pid,
        window_id: Some(id),
        app_name: String::new(),
        window_title: String::new(),
        bounds: None,
        document_url: None,
    }
}

/// Re-resolve an exact Live label inside the selected AT-SPI window. This
/// invokes the accessible action directly, without using screen coordinates.
pub fn activate_wayland_button(pid: i32, id: u64, label: &str) -> Result<(), String> {
    if !super::is_wayland() || pid <= 0 || id == 0 || label.trim().is_empty() {
        return Err("An exact Wayland window and button label are required".into());
    }
    action(
        &window_target(pid, id),
        serde_json::json!({"operation":"click", "name":label, "exact":true}),
        Instant::now() + Duration::from_secs(1),
    )
    .map(|_| ())
}

pub fn focused_editable(pid: i32, id: u64) -> bool {
    let target = window_target(pid, id);
    let options = UiSnapshotOptions {
        mode: UiReadMode::Interactive,
        max_nodes: 128,
        max_chars: 8192,
        deadline: Instant::now() + Duration::from_millis(500),
    };
    read_snapshot(&target, options).is_ok_and(|s| {
        s.coverage == UiReadCoverage::Complete
            && s.nodes.iter().any(|n| {
                n.node.role == "Edit"
                    && n.node.states.focused == Some(true)
                    && n.node.states.enabled == Some(true)
            })
    })
}

pub(super) fn action(
    target: &UiTarget,
    action: serde_json::Value,
    deadline: Instant,
) -> Result<String, String> {
    let options = UiSnapshotOptions {
        mode: UiReadMode::Interactive,
        max_nodes: 512,
        max_chars: 32768,
        deadline,
    };
    run(target, options, Some(action)).map_err(|e| {
        match e.kind {
            Kind::TimedOut => "AT-SPI action timed out. Verify the result before retrying.",
            _ => "AT-SPI control missing, ambiguous, disabled, changed or unsupported.",
        }
        .to_owned()
    })?;
    Ok("AT-SPI action completed".into())
}

#[derive(Debug, Clone)]
struct Button {
    target: UiTarget,
    id: Option<u64>,
    name: String,
    rect: [i32; 4],
    deadline: Cell<Option<Instant>>,
}

impl crate::platform::ElementHandle for Button {
    fn prepare_for_action(&self, deadline: Instant) -> Result<(), String> {
        self.deadline.set(Some(deadline));
        Ok(())
    }
    fn click(&self) -> Result<&'static str, String> {
        let deadline = self.deadline.take().ok_or("button was not prepared")?;
        action(
            &self.target,
            serde_json::json!({"operation":"click","name":self.name,"rect":self.rect,"id":self.id}),
            deadline,
        )?;
        Ok("click")
    }
    fn is_alive(&self) -> bool {
        if super::is_wayland() {
            let Some(deadline) = self.deadline.get() else {
                return false;
            };
            return wayland_windows(deadline).is_ok_and(|windows| {
                windows.iter().any(|w| {
                    Some(w.id) == self.target.window_id
                        && w.pid == self.target.pid
                        && (self.target.window_title.is_empty()
                            || w.title == self.target.window_title)
                })
            });
        }
        selected_x11(&self.target).is_ok()
    }
    fn current_center(&self) -> Option<(f64, f64)> {
        None
    }
    fn try_web_click(&self, _: i32, _: &str, _: Instant) -> Option<Result<String, String>> {
        None
    }
    fn clone_box(&self) -> Box<dyn crate::platform::ElementHandle> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::visible_rect;

    #[test]
    fn clips_gtk_content_offsets_and_rejects_offscreen_nodes() {
        let size = [520, 250];
        assert_eq!(
            visible_rect([17, 5, 520, 34], size),
            Some([17., 5., 503., 34.])
        );
        assert_eq!(visible_rect([-3, -2, 10, 10], size), Some([0., 0., 7., 8.]));
        assert_eq!(visible_rect([i32::MIN, 0, 520, 34], size), None);
        assert_eq!(visible_rect([520, 5, 20, 34], size), None);
        assert_eq!(visible_rect([0, 0, 0, 34], size), None);
    }
}
