//! Optional, deadline-bound AT-SPI discovery. A helper process isolates
//! blocking toolkit calls. Action arguments travel only through stdin.
use crate::platform::{
    CollectedUiNode, UiBounds, UiNode, UiNodeStates, UiNodeValue, UiPartialReason, UiReadCoverage,
    UiReadError, UiReadErrorKind as Kind, UiReadMode, UiSnapshot, UiSnapshotOptions, UiTarget,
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
    role: String,
    name: String,
    depth: usize,
    enabled: bool,
    focused: bool,
    rect: [i32; 4],
}

fn unavailable() -> UiReadError {
    UiReadError::new(Kind::NoSemanticTree, "No accessible AT-SPI tree. Check python3-gi, gir1.2-atspi-2.0 and the desktop accessibility bus.")
}
fn expired() -> UiReadError {
    UiReadError::new(Kind::TimedOut, "AT-SPI deadline expired")
}
fn selected(target: &UiTarget) -> Result<crate::platform::WindowHandle, UiReadError> {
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

fn run(
    target: &UiTarget,
    options: UiSnapshotOptions,
    action: Option<serde_json::Value>,
) -> Result<Vec<u8>, UiReadError> {
    let window = selected(target)?;
    let limit = options.deadline.saturating_duration_since(Instant::now());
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
    let request = serde_json::json!({"title":window.title, "pid":window.pid,
        "content":options.mode.includes_content(), "nodes":options.max_nodes.min(1024),
        "chars":options.max_chars.min(65536), "action":action});
    let sent = child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes());
    let output = child.wait_with_output().map_err(|_| unavailable())?;
    if Instant::now() >= options.deadline {
        return Err(expired());
    }
    if sent.is_err() || !output.status.success() {
        return Err(unavailable());
    }
    Ok(output.stdout)
}

pub(super) fn read_snapshot(
    target: &UiTarget,
    options: UiSnapshotOptions,
) -> Result<UiSnapshot, UiReadError> {
    let window = selected(target)?;
    let data = run(target, options, None)?;
    let tree: Tree = serde_json::from_slice(&data).map_err(|_| unavailable())?;
    let current = selected(target)?;
    if current.title != window.title
        || current.x != window.x
        || current.y != window.y
        || current.width != window.width
        || current.height != window.height
        || tree.size.iter().any(|v| *v <= 0)
    {
        return Err(unavailable());
    }
    let sx = window.width / f64::from(tree.size[0]);
    let sy = window.height / f64::from(tree.size[1]);
    let mut reason = tree.partial.as_deref().map(|s| match s {
        "nodes" => UiPartialReason::NodeLimit,
        "chars" => UiPartialReason::CharacterLimit,
        _ => UiPartialReason::ProviderPartial,
    });
    let mut nodes = Vec::new();
    for row in tree.rows {
        let [x, y, width, height] = row.rect.map(f64::from);
        if width <= 0.
            || height <= 0.
            || x < 0.
            || y < 0.
            || x + width > f64::from(tree.size[0])
            || y + height > f64::from(tree.size[1])
        {
            reason.get_or_insert(UiPartialReason::ProviderPartial);
            continue;
        }
        let actionable = row.enabled && row.role == "Button";
        nodes.push(CollectedUiNode {
            handle: actionable.then(|| {
                Box::new(Button {
                    target: target.clone(),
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
                    x: window.x + x * sx,
                    y: window.y + y * sy,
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

pub fn focused_editable(pid: i32, id: u64) -> bool {
    let target = UiTarget {
        pid,
        window_id: Some(id),
        app_name: String::new(),
        window_title: String::new(),
        bounds: None,
        document_url: None,
    };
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
            serde_json::json!({"operation":"click","name":self.name,"rect":self.rect}),
            deadline,
        )?;
        Ok("click")
    }
    fn is_alive(&self) -> bool {
        selected(&self.target).is_ok()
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
