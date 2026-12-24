//! Short-lived, window-scoped AX targets. Never persist them in plans or
//! hand their identity to the model. Bounds are hints for local feedback.
use super::{attrs, hittest, semantic, target, AxHandle};
use crate::platform::{ElementHandle, UiReadCoverage, UiReadMode};
use crate::platform::{UiBounds, UiNode, UiReadError, UiSnapshot, UiSnapshotOptions, UiTarget};
use accessibility::AXUIElement;
use std::{
    cell::Cell,
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Default)]
pub struct LiveScene {
    nodes: Vec<(UiNode, Option<AxHandle>)>,
}

pub fn read_live_scene(
    target: &UiTarget,
    options: UiSnapshotOptions,
) -> Result<(UiSnapshot, LiveScene), UiReadError> {
    scene(target, options, semantic::Scope::LiveWindow)
}

fn scene(
    target: &UiTarget,
    options: UiSnapshotOptions,
    scope: semantic::Scope,
) -> Result<(UiSnapshot, LiveScene), UiReadError> {
    let (snapshot, handles) = semantic::read_snapshot(target, options, scope)?;
    let nodes = snapshot
        .nodes
        .iter()
        .zip(handles)
        .map(|(item, handle)| {
            let button = handle.and_then(|(handle, anchor)| {
                (anchor.is_some() && item.node.role == "AXButton").then_some(handle)
            });
            (item.node.clone(), button)
        })
        .collect();
    Ok((snapshot, LiveScene { nodes }))
}

impl LiveScene {
    fn button(&self, name: &str) -> Option<(usize, &AxHandle, UiBounds)> {
        if name.trim().is_empty() {
            return None;
        }
        let mut matches = self.nodes.iter().enumerate().filter(|(_, (node, _))| {
            node.role == "AXButton" && node.name == name && node.states.enabled != Some(false)
        });
        let (index, (node, handle)) = matches.next()?;
        if matches.next().is_some()
            || node.value.is_redacted()
            || node.states.enabled != Some(true)
            || !node.actions.iter().any(|a| a == "AXPress")
        {
            return None;
        }
        let rect = node.bounds?;
        if !(rect.width > 0.
            && rect.height > 0.
            && rect.center().0.is_finite()
            && rect.center().1.is_finite())
        {
            return None;
        }
        Some((index, handle.as_ref()?, rect))
    }

    pub fn button_bounds(&self, name: &str) -> Option<UiBounds> {
        self.button(name).map(|(_, _, rect)| rect)
    }

    /// Allow a layout shift of the same button. A visually identical replacement
    /// or changed surrounding content requires a new proposal.
    pub fn press(
        &self,
        approved: &Self,
        pid: i32,
        id: u64,
        name: &str,
        check: impl FnOnce() -> bool,
    ) -> Result<(), String> {
        let (old_index, old, _) = approved.button(name).ok_or("no unique approved button")?;
        let (index, current, rect) = self.button(name).ok_or("button unavailable")?;
        if old_index != index
            || old.0 != current.0
            || self.nodes.len() != approved.nodes.len()
            || !self.nodes.iter().zip(&approved.nodes).enumerate().all(
                |(i, ((node, _), (prior, _)))| {
                    if i != index {
                        return node == prior;
                    }
                    let mut adjusted = prior.clone();
                    adjusted.bounds = node.bounds;
                    adjusted == *node
                },
            )
        {
            return Err("approved button or surrounding content changed".into());
        }

        // A hit test can veto an obscured control, but never selects the
        // recipient. Only the AX object from the verified scene receives AXPress.
        let (x, y) = rect.center();
        let app = AXUIElement::application(pid);
        let hit = hittest::element_at_position(&app, x, y)
            .and_then(|hit| hittest::actionable_self_or_ancestor(&hit));
        if hit.as_ref() != Some(&current.0)
            || attrs::click_action_for(&current.0) != Some("AXPress")
        {
            return Err("button obscured or no longer actionable".into());
        }
        target::verified_press(pid, id, &current.0, Some(name), check)
    }
}

// All button handles in a generation share one immutable approval scene.
// The mutex serializes access to the Send-only AX references.
#[derive(Clone)]
struct WindowButton {
    target: UiTarget,
    options: UiSnapshotOptions,
    scene: Arc<Mutex<LiveScene>>,
    name: String,
    deadline: Cell<Instant>,
}

impl std::fmt::Debug for WindowButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WindowButton")
    }
}

pub(super) fn window_snapshot(
    target: &UiTarget,
    options: UiSnapshotOptions,
) -> Result<UiSnapshot, UiReadError> {
    // Compare surrounding text even if the caller wants only controls displayed.
    let mode = options.mode;
    let options = UiSnapshotOptions {
        mode: if mode.includes_interactive() {
            UiReadMode::All
        } else {
            mode
        },
        ..options
    };
    let (mut snapshot, approved) = scene(target, options, semantic::Scope::Window)?;
    let approved = Arc::new(Mutex::new(approved));
    let complete = snapshot.coverage == UiReadCoverage::Complete;
    let guard = approved.lock().expect("new AX scene");
    snapshot.nodes.retain_mut(|item| {
        if !mode.includes_content() && !item.node.actionable {
            return false;
        }
        let name = &item.node.name;
        item.node.actionable = complete
            && mode.includes_interactive()
            && item.node.role == "AXButton"
            && item.node.states.enabled == Some(true)
            && guard.button(name).is_some();
        if item.node.actionable {
            item.handle = Some(Box::new(WindowButton {
                target: target.clone(),
                options,
                scene: approved.clone(),
                name: name.clone(),
                deadline: Cell::new(options.deadline),
            }));
        }
        true
    });
    Ok(snapshot)
}

impl ElementHandle for WindowButton {
    fn allows_pointer_fallback(&self) -> bool {
        false
    }
    fn prepare_for_action(&self, deadline: Instant) -> Result<(), String> {
        self.deadline.set(deadline);
        Ok(())
    }
    fn is_alive(&self) -> bool {
        self.target
            .window_id
            .and_then(|id| u32::try_from(id).ok())
            .and_then(target::global_window_bounds)
            .is_some_and(|frame| Some(frame) == self.target.bounds)
    }
    fn click(&self) -> Result<&'static str, String> {
        let id = self.target.window_id.ok_or("missing window")?;
        let deadline = self.deadline.get();
        let options = UiSnapshotOptions {
            deadline,
            ..self.options
        };
        let (snapshot, fresh) =
            scene(&self.target, options, semantic::Scope::Window).map_err(|e| e.to_string())?;
        if snapshot.coverage != UiReadCoverage::Complete {
            return Err("incomplete AX verification".into());
        }
        let approved = self.scene.lock().map_err(|_| "AX scene unavailable")?;
        fresh.press(&approved, self.target.pid, id, &self.name, || {
            self.is_alive() && Instant::now() < deadline
        })?;
        if let Some(bounds) = fresh.button_bounds(&self.name) {
            super::super::cursor_overlay::confirmed_button(bounds);
        }
        Ok("AXPress")
    }
    fn current_center(&self) -> Option<(f64, f64)> {
        None
    }
    fn try_web_click(
        &self,
        _pid: i32,
        _label: &str,
        _deadline: Instant,
    ) -> Option<Result<String, String>> {
        None
    }
    fn clone_box(&self) -> Box<dyn ElementHandle> {
        Box::new(self.clone())
    }
}
