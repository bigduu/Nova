//! Bounded, screenshot-free semantic AX snapshot collection.
//!
//! This is intentionally independent from Set-of-Mark discovery. In
//! particular it never asks ScreenCaptureKit to identify a window: the
//! `UiTarget` was resolved through AX/NSWorkspace and the tree is walked
//! directly from the application root.

use super::attrs::{
    ax_actions, ax_bool, ax_role, ax_value_string, ax_window_id, is_secure_role,
    process_is_trusted, rects_intersect, AttributeBatch, CLICK_ACTIONS,
};
use super::model::{is_actionable, AxHandle};
use super::walk::{child_elements, CoordLift, MAX_DEPTH};
use super::warmth::enable_web_accessibility;
use crate::platform::{
    UiBounds, UiNode, UiNodeStates, UiNodeValue, UiPartialReason, UiReadCoverage, UiReadError,
    UiReadErrorKind, UiReadMode, UiSnapshot, UiSnapshotOptions, UiTarget,
};
use accessibility::AXUIElement;
use core_foundation::base::TCFType;
use std::collections::HashSet;
use std::time::{Duration, Instant};

const MAX_VISITED_NODES: usize = 6_000;
const MAX_FIELD_CHARS: usize = 4_096;
const WEB_MATERIALIZE_BUDGET: Duration = Duration::from_secs(5);
const WEB_MATERIALIZE_STEP: Duration = Duration::from_millis(300);
const WEB_STABLE_PASSES: usize = 2;

const SCOPE_ATTRIBUTES: &[&str] = &["AXRole", "AXHidden", "AXMinimized", "AXPosition", "AXSize"];
// AXValue must only be read after the protected-content check.
const NODE_ATTRIBUTES: &[&str] = &[
    "AXSubrole",
    "AXProtectedContent",
    "AXTitle",
    "AXLabel",
    "AXDescription",
    "AXHelp",
    "AXEnabled",
    "AXFocused",
    "AXSelected",
    "AXExpanded",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct WebRichness {
    saw_area: bool,
    descendants: usize,
    emitted: usize,
}

impl WebRichness {
    fn is_materialized(self) -> bool {
        self.saw_area && self.descendants > 0
    }
}

fn observe_web_pass(
    best: &mut WebRichness,
    stable_passes: &mut usize,
    candidate: WebRichness,
) -> bool {
    if candidate > *best {
        *best = candidate;
        *stable_passes = 0;
        true
    } else if candidate == *best && candidate.is_materialized() {
        *stable_passes += 1;
        true
    } else {
        *stable_passes = 0;
        false
    }
}

#[derive(Debug, Clone)]
pub(super) struct SemanticAnchor {
    pub window: AxHandle,
    pub window_id: u32,
}

pub(super) struct SemanticElement {
    pub node: UiNode,
    pub handle: Option<SemanticHandle>,
}

pub(super) type SemanticHandle = (AxHandle, Option<SemanticAnchor>);

fn deadline_error() -> UiReadError {
    UiReadError::new(
        UiReadErrorKind::TimedOut,
        "Accessibility tree read exceeded its deadline",
    )
}

fn clean_field(value: String) -> String {
    let value = value.trim();
    if value.chars().count() <= MAX_FIELD_CHARS {
        return value.to_string();
    }
    value.chars().take(MAX_FIELD_CHARS).collect()
}

fn bounds(rect: (f64, f64, f64, f64)) -> UiBounds {
    UiBounds {
        x: rect.0,
        y: rect.1,
        width: rect.2,
        height: rect.3,
    }
}

fn node_chars(node: &UiNode) -> usize {
    node.role.chars().count()
        + node.name.chars().count()
        + node.description.chars().count()
        + node.value.as_filter_text().chars().count()
        + node
            .actions
            .iter()
            .map(|action| action.chars().count())
            .sum::<usize>()
}

fn readable_role(role: &str) -> bool {
    matches!(
        role,
        "AXStaticText"
            | "AXHeading"
            | "AXLabel"
            | "AXTextField"
            | "AXSecureTextField"
            | "AXTextArea"
            | "AXComboBox"
            | "AXLink"
            | "AXButton"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXMenuItem"
            | "AXTab"
            | "AXRow"
            | "AXCell"
            | "AXListItem"
    )
}

fn scrollable_state(role: &str) -> Option<bool> {
    (role == "AXScrollArea").then_some(true)
}

fn should_emit(
    mode: UiReadMode,
    actionable: bool,
    content: bool,
    scrollable: Option<bool>,
) -> bool {
    (mode.includes_interactive() && actionable)
        || (mode.includes_content() && (content || scrollable == Some(true)))
}

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Application,
    Window,
    LiveWindow,
}

impl Scope {
    fn excludes(self, depth: usize, role: &str) -> bool {
        // A macOS application's global menu is a sibling of its windows.
        // Services alone can exhaust Live's entire per-window node budget.
        matches!(self, Self::LiveWindow) && depth == 1 && role == "AXMenuBar"
    }
}

// AX can vend different CF wrappers for the same remote object across
// AXChildren / AXRows / AXVisibleChildren. Retain the identity for one walk,
// using CFHash + CFEqual so two *different* same-label buttons stay distinct.
#[derive(PartialEq, Eq)]
struct Identity(AXUIElement);
impl std::hash::Hash for Identity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // SAFETY: the retained AXUIElement is a live CF object.
        state.write_usize(unsafe { core_foundation::base::CFHash(self.0.as_CFTypeRef()) } as usize);
    }
}

struct Walk<'a> {
    scope: Scope,
    target: &'a UiTarget,
    options: UiSnapshotOptions,
    out: Vec<SemanticElement>,
    seen: HashSet<Identity>,
    chars: usize,
    partial_reason: Option<UiPartialReason>,
    web: WebRichness,
}

impl<'a> Walk<'a> {
    fn run(
        root: &AXUIElement,
        target: &'a UiTarget,
        options: UiSnapshotOptions,
        scope: Scope,
    ) -> Self {
        let mut walk = Self {
            scope,
            target,
            options,
            out: Vec::new(),
            seen: HashSet::new(),
            chars: 0,
            partial_reason: None,
            web: WebRichness::default(),
        };
        walk.recurse(root, 0, false, None, None);
        walk
    }

    fn stop(&mut self, reason: UiPartialReason) {
        if self.partial_reason.is_none() {
            self.partial_reason = Some(reason);
        }
    }

    fn recurse(
        &mut self,
        element: &AXUIElement,
        depth: usize,
        in_web: bool,
        lift: Option<CoordLift>,
        anchor: Option<SemanticAnchor>,
    ) {
        if self.partial_reason.is_some() {
            return;
        }
        if Instant::now() >= self.options.deadline {
            self.stop(UiPartialReason::Deadline);
            return;
        }
        if self.seen.len() >= MAX_VISITED_NODES {
            self.stop(UiPartialReason::ProviderPartial);
            return;
        }
        if depth >= MAX_DEPTH {
            self.stop(UiPartialReason::ProviderPartial);
            return;
        }

        if !self.seen.insert(Identity(element.clone())) {
            return;
        }

        let scope = AttributeBatch::read(element, SCOPE_ATTRIBUTES);
        let role = scope.text("AXRole");
        if self.scope.excludes(depth, &role)
            || scope.flag("AXHidden") == Some(true)
            || scope.flag("AXMinimized") == Some(true)
        {
            return;
        }

        // A concrete non-target sibling window can be pruned without losing
        // browser content exposed directly under the application root.
        let window_id = if role == "AXWindow" && self.target.window_id.is_some() {
            ax_window_id(element)
        } else {
            None
        };
        if let (Some(expected), Some(actual)) = (self.target.window_id, window_id) {
            if expected != u64::from(actual) {
                return;
            }
        }

        let clip = self.target.bounds.map(UiBounds::as_tuple);
        let target_window_id = self.target.window_id.and_then(|id| u32::try_from(id).ok());
        let is_target_window = window_id.is_some() && window_id == target_window_id;
        let lift = match (lift, clip, is_target_window) {
            (None, Some(clip), true) => CoordLift::derive(element, clip, target_window_id),
            _ => lift,
        };
        let anchor = if is_target_window {
            target_window_id.map(|window_id| SemanticAnchor {
                window: AxHandle(element.clone()),
                window_id,
            })
        } else {
            anchor
        };
        // AX bounds are not assumed global unless they can be reconciled with
        // the independent CoreGraphics metadata anchor selected above. When
        // that anchor is unavailable, semantic actions remain usable but
        // coordinate output/fallback is deliberately omitted.
        let rect = if anchor.is_some() && clip.is_some() {
            scope.rect().map(|rect| CoordLift::lift(lift, rect))
        } else {
            None
        };
        if matches!(
            (clip, rect),
            (Some(clip), Some(rect))
                if rect.2 >= 1.0 && rect.3 >= 1.0 && !rects_intersect(rect, clip)
        ) {
            return;
        }
        let in_web = in_web || role == "AXWebArea";
        let web_descendant = in_web && role != "AXWebArea";
        if role == "AXWebArea" {
            self.web.saw_area = true;
        } else if web_descendant {
            self.web.descendants += 1;
        }

        let actions = ax_actions(element);
        let scrollable = scrollable_state(&role);
        let actionable = is_actionable(&role)
            || CLICK_ACTIONS
                .iter()
                .any(|expected| actions.iter().any(|actual| actual == expected));

        // Classify secure controls before reading AXValue. This ordering is a
        // security boundary: even a value that would later be redacted must
        // never enter a temporary String.
        let attributes = AttributeBatch::read(element, NODE_ATTRIBUTES);
        let subrole = attributes.text("AXSubrole");
        let secure =
            is_secure_role(&role, &subrole) || attributes.flag("AXProtectedContent") == Some(true);
        let title = clean_field(attributes.text("AXTitle"));
        let explicit_label = clean_field(attributes.text("AXLabel"));
        let ax_description = clean_field(attributes.text("AXDescription"));
        let help = clean_field(attributes.text("AXHelp"));
        let name = if !title.is_empty() {
            title
        } else if !explicit_label.is_empty() {
            explicit_label
        } else {
            ax_description.clone()
        };
        let description = match (ax_description.as_str(), help.as_str()) {
            ("", "") => String::new(),
            ("", help) => help.to_string(),
            (description, "") => description.to_string(),
            (description, help) if description == help => description.to_string(),
            (description, help) => format!("{description}; {help}"),
        };
        let value = if secure {
            UiNodeValue::Redacted
        } else if readable_role(&role) || role == "AXDocument" || role == "AXWebArea" {
            let value = clean_field(ax_value_string(element));
            if value.is_empty() {
                UiNodeValue::Absent
            } else {
                UiNodeValue::Text(value)
            }
        } else {
            UiNodeValue::Absent
        };
        let content = readable_role(&role)
            || !name.is_empty()
            || !description.is_empty()
            || !matches!(&value, UiNodeValue::Absent);

        if should_emit(self.options.mode, actionable, content, scrollable) {
            let checked = if !secure
                && matches!(role.as_str(), "AXCheckBox" | "AXRadioButton" | "AXSwitch")
            {
                ax_bool(element, "AXValue")
            } else {
                None
            };
            let node = UiNode {
                role: role.clone(),
                name,
                description,
                value,
                actions,
                states: UiNodeStates {
                    enabled: attributes.flag("AXEnabled"),
                    focused: attributes.flag("AXFocused"),
                    selected: attributes.flag("AXSelected"),
                    checked,
                    expanded: attributes.flag("AXExpanded"),
                    scrollable,
                },
                bounds: rect.map(bounds),
                depth,
                actionable,
            };
            let chars = node_chars(&node);
            if self.out.len() >= self.options.max_nodes {
                self.stop(UiPartialReason::NodeLimit);
            } else if self.chars.saturating_add(chars) > self.options.max_chars {
                self.stop(UiPartialReason::CharacterLimit);
            } else {
                self.chars += chars;
                self.out.push(SemanticElement {
                    handle: actionable.then(|| (AxHandle(element.clone()), anchor.clone())),
                    node,
                });
                if web_descendant {
                    self.web.emitted += 1;
                }
            }
        }

        if self.partial_reason.is_none() {
            for child in child_elements(element, &role) {
                self.recurse(&child, depth + 1, in_web, lift, anchor.clone());
                if self.partial_reason.is_some() {
                    break;
                }
            }
        }
    }
}

pub(super) fn read_snapshot(
    target: &UiTarget,
    options: UiSnapshotOptions,
    scope: Scope,
) -> Result<(UiSnapshot, Vec<Option<SemanticHandle>>), UiReadError> {
    if !process_is_trusted() {
        return Err(UiReadError::new(
            UiReadErrorKind::PermissionDenied,
            "macOS Accessibility permission is not granted to the process hosting Nova",
        ));
    }
    if Instant::now() >= options.deadline {
        return Err(deadline_error());
    }

    let app = AXUIElement::application(target.pid);
    app.set_messaging_timeout(
        options
            .deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .clamp(0.05, 0.5),
    )
    .map_err(|error| {
        UiReadError::new(
            UiReadErrorKind::BackendFailure,
            format!("failed to set AX provider timeout: {error:?}"),
        )
    })?;
    if ax_role(&app).is_empty() {
        return Err(UiReadError::new(
            UiReadErrorKind::NoSemanticTree,
            format!("{} does not expose an Accessibility tree", target.app_name),
        ));
    }

    // Best effort: ask Chromium/Electron to materialize its semantic web tree.
    // A cold provider gets a bounded wait for non-empty descendants and a
    // stable richness plateau; this path never invokes a screenshot fallback.
    let web_capable = enable_web_accessibility(&app);
    let window;
    let root = if matches!(scope, Scope::Window) {
        let id = target
            .window_id
            .and_then(|id| u32::try_from(id).ok())
            .filter(|id| *id != 0)
            .ok_or_else(|| {
                UiReadError::new(
                    UiReadErrorKind::TargetNotFound,
                    "no identifiable native window",
                )
            })?;
        window = super::target::app_windows(&app, options.deadline)?
            .into_iter()
            .find(|w| ax_window_id(w) == Some(id))
            .ok_or_else(|| {
                UiReadError::new(
                    UiReadErrorKind::TargetNotFound,
                    "selected window disappeared",
                )
            })?;
        &window
    } else {
        &app
    };
    let mut walk = Walk::run(root, target, options, scope);
    if web_capable && !walk.web.is_materialized() && walk.partial_reason.is_none() {
        let materialize_deadline =
            std::cmp::min(options.deadline, Instant::now() + WEB_MATERIALIZE_BUDGET);
        let mut best = walk.web;
        let mut stable_passes = 0;
        while Instant::now() < materialize_deadline && stable_passes < WEB_STABLE_PASSES {
            let remaining = materialize_deadline.saturating_duration_since(Instant::now());
            std::thread::sleep(std::cmp::min(WEB_MATERIALIZE_STEP, remaining));
            if Instant::now() >= materialize_deadline {
                break;
            }
            let _ = enable_web_accessibility(&app);
            let retry = Walk::run(root, target, options, scope);
            if retry.partial_reason.is_some() {
                walk = retry;
                break;
            }
            if observe_web_pass(&mut best, &mut stable_passes, retry.web) {
                walk = retry;
            }
        }
        if (stable_passes < WEB_STABLE_PASSES || !walk.web.is_materialized())
            && walk.partial_reason.is_none()
        {
            walk.stop(if Instant::now() >= options.deadline {
                UiPartialReason::Deadline
            } else {
                UiPartialReason::ProviderPartial
            });
        }
    }
    if walk.out.is_empty() && walk.partial_reason == Some(UiPartialReason::Deadline) {
        return Err(deadline_error());
    }

    let coverage = if walk.out.is_empty() {
        UiReadCoverage::Empty
    } else if walk.partial_reason.is_some() {
        UiReadCoverage::Partial
    } else {
        UiReadCoverage::Complete
    };
    let truncated = walk.partial_reason.is_some();
    let (nodes, handles): (Vec<_>, Vec<_>) = walk
        .out
        .into_iter()
        .map(|element| (element.node, element.handle))
        .unzip();
    let snapshot = UiSnapshot {
        target: target.clone(),
        nodes: nodes
            .into_iter()
            .map(|node| crate::platform::CollectedUiNode { node, handle: None })
            .collect(),
        coverage,
        truncated,
        partial_reason: walk.partial_reason,
    };
    Ok((snapshot, handles))
}

#[test]
fn only_live_window_reads_skip_the_application_menu_bar() {
    assert!(Scope::LiveWindow.excludes(1, "AXMenuBar"));
    assert!(!Scope::Application.excludes(1, "AXMenuBar"));
    assert!(!Scope::LiveWindow.excludes(2, "AXMenuBar"));
    assert!(!Scope::LiveWindow.excludes(1, "AXWindow"));
    assert!(!Scope::LiveWindow.excludes(1, "AXWebArea"));
}

#[cfg(test)]
mod tests {
    use super::{observe_web_pass, scrollable_state, should_emit, WebRichness, WEB_STABLE_PASSES};
    use crate::platform::UiReadMode;

    #[test]
    fn semantic_metadata_unnamed_scroll_area_is_content_without_an_action_mark() {
        let scrollable = scrollable_state("AXScrollArea");
        assert_eq!(scrollable, Some(true));
        assert!(should_emit(UiReadMode::All, false, false, scrollable));
        assert!(should_emit(UiReadMode::Content, false, false, scrollable));
        assert!(!should_emit(
            UiReadMode::Interactive,
            false,
            false,
            scrollable
        ));
        assert_eq!(scrollable_state("AXGroup"), None);
        assert!(!should_emit(UiReadMode::Content, false, false, None));
    }

    #[test]
    fn web_area_without_descendants_is_not_materialized() {
        assert!(!WebRichness {
            saw_area: true,
            descendants: 0,
            emitted: 1,
        }
        .is_materialized());
    }

    #[test]
    fn web_area_with_descendants_is_materialized() {
        assert!(WebRichness {
            saw_area: true,
            descendants: 1,
            emitted: 0,
        }
        .is_materialized());
    }

    #[test]
    fn web_materialization_waits_for_a_stable_richness_plateau() {
        let empty = WebRichness {
            saw_area: true,
            descendants: 0,
            emitted: 0,
        };
        let rich = WebRichness {
            saw_area: true,
            descendants: 3,
            emitted: 2,
        };
        let mut best = WebRichness::default();
        let mut stable_passes = 0;

        assert!(observe_web_pass(&mut best, &mut stable_passes, empty));
        assert_eq!(stable_passes, 0);
        assert!(observe_web_pass(&mut best, &mut stable_passes, rich));
        assert_eq!(stable_passes, 0);
        for expected in 1..=WEB_STABLE_PASSES {
            assert!(observe_web_pass(&mut best, &mut stable_passes, rich));
            assert_eq!(stable_passes, expected);
        }
    }
}
