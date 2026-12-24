//! Short-lived, foreground-only AX handles. Never transfer a coordinate or
//! action to a different window, even within the same process.
use super::{attrs::*, hittest, semantic, target, AxHandle};
use crate::platform::{UiReadCoverage, UiReadMode, UiSnapshot, UiSnapshotOptions, UiTarget};
use accessibility::{AXAttribute, AXUIElement};
use anyhow::{ensure, Context, Result};
use core_foundation::{
    base::{CFType, TCFType},
    boolean::CFBoolean,
    string::CFString,
};
use std::time::{Duration, Instant};

pub fn resolve(name: &str) -> Result<UiTarget> {
    let t = target::foreground_target(name, Instant::now() + Duration::from_secs(1))?;
    ensure!(
        current(&t, true),
        "foreground window unavailable or blocked"
    );
    Ok(t)
}

pub fn current(t: &UiTarget, same_page: bool) -> bool {
    (0..3).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(25));
        }
        check(t, same_page)
    })
}
fn check(t: &UiTarget, same_page: bool) -> bool {
    let app = AXUIElement::application(t.pid);
    ax_bool(&app, "AXFrontmost") == Some(true)
        && element_attribute(&app, "AXFocusedWindow").is_some_and(|w| {
            ax_role(&w) == "AXWindow"
                && element_array(&w, "AXSheets").is_empty()
                && ax_bool(&w, "AXModal") != Some(true)
                && ax_window_id(&w).is_some_and(|id| {
                    Some(u64::from(id)) == t.window_id
                        && t.bounds.is_some()
                        && (!same_page || target::global_window_bounds(id) == t.bounds)
                })
                && (!same_page
                    || (ax_title(&w) == t.window_title && ax_document_url(&w) == t.document_url))
        })
}

pub struct Scene {
    pub snapshot: UiSnapshot,
    handles: Vec<Option<semantic::SemanticHandle>>,
}

pub fn read(t: &UiTarget) -> Result<Scene> {
    let scene = observe(t)?;
    ensure!(
        scene.snapshot.coverage == UiReadCoverage::Complete,
        "incomplete controls; inspect rendered text"
    );
    Ok(scene)
}

/// A partial observation may describe a page, never authorize a native action.
pub fn observe(t: &UiTarget) -> Result<Scene> {
    ensure!(current(t, false), "window changed");
    let opts = UiSnapshotOptions {
        mode: UiReadMode::All,
        max_nodes: 500,
        max_chars: 100000,
        deadline: Instant::now() + Duration::from_millis(1500),
    };
    let (snapshot, handles) = semantic::read_snapshot(t, opts, semantic::Scope::Window)?;
    ensure!(
        current(t, false)
            && !snapshot
                .nodes
                .iter()
                .any(|n| matches!(n.node.role.as_str(), "AXDialog" | "AXSheet")),
        "changed or blocked window"
    );
    Ok(Scene { snapshot, handles })
}

fn owned(t: &UiTarget, el: &AXUIElement) -> bool {
    ax_pid(el) == Some(t.pid)
        && element_attribute(el, "AXWindow")
            .and_then(|w| ax_window_id(&w))
            .map(u64::from)
            == t.window_id
        && ax_bool(el, "AXHidden") != Some(true)
        && !is_secure_field(el, &ax_role(el), &ax_subrole(el))
}

impl Scene {
    pub fn control(&self, index: usize) -> Result<&AxHandle> {
        self.handles
            .get(index)
            .and_then(Option::as_ref)
            .filter(|(_, anchor)| anchor.is_some())
            .map(|(h, _)| h)
            .context("no anchored control")
    }

    /// Resolve the receiver without dispatch. A popover can cover a button
    /// even though its AX node is still enabled and reports the same name.
    pub fn press_target(&self, index: usize) -> Result<(&AXUIElement, crate::platform::UiBounds)> {
        let t = &self.snapshot.target;
        let n = &self.snapshot.nodes[index].node;
        let el = &self.control(index)?.0;
        let rect = n.bounds.context("missing control bounds")?;
        let (x, y) = rect.center();
        let hit = hittest::element_at_position(&AXUIElement::system_wide(), x, y)
            .context("missing hit")?;
        ensure!(
            hittest::actionable_self_or_ancestor(&hit).as_ref() == Some(el)
                && owned(t, el)
                && ax_role(el) == n.role
                && ax_label(el) == n.name
                && ax_bool(el, "AXEnabled") == Some(true)
                && click_action_for(el) == Some("AXPress"),
            "control changed or obscured"
        );
        Ok((el, rect))
    }

    pub fn press(&self, index: usize) -> Result<()> {
        let t = &self.snapshot.target;
        let (el, rect) = self.press_target(index)?;
        target::verified_press(
            t.pid,
            t.window_id.context("missing window")?,
            el,
            None,
            || current(t, true),
        )
        .map_err(anyhow::Error::msg)?;
        super::super::cursor_overlay::confirmed_button(rect);
        Ok(())
    }

    pub fn search_value(&self) -> Result<String> {
        Ok(ax_value_string(&self.search_field()?.0))
    }

    pub fn search_field(&self) -> Result<&AxHandle> {
        let mut fields = self
            .snapshot
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.node.role == "AXTextField")
            .filter_map(|(i, _)| self.control(i).ok())
            .filter(|h| ax_subrole(&h.0) == "AXSearchField");
        let field = fields.next().context("no native search field")?;
        ensure!(
            fields.next().is_none()
                && owned(&self.snapshot.target, &field.0)
                && ax_bool(&field.0, "AXEnabled") == Some(true),
            "ambiguous or disabled search field"
        );
        Ok(field)
    }
}

pub fn focus(t: &UiTarget, field: &AxHandle) -> Result<()> {
    ensure!(
        current(t, true) && owned(t, &field.0),
        "search field changed"
    );
    let attr = AXAttribute::<CFType>::new(&CFString::from_static_string("AXFocused"));
    field
        .0
        .set_attribute(&attr, CFBoolean::true_value().as_CFType())
        .map_err(|_| anyhow::anyhow!("cannot focus search field"))
}

pub fn focused_value(t: &UiTarget, field: &AxHandle) -> Result<String> {
    ensure!(current(t, false), "foreground changed during search");
    ensure!(
        owned(t, &field.0) && ax_subrole(&field.0) == "AXSearchField",
        "search field changed"
    );
    let active = element_attribute(&AXUIElement::application(t.pid), "AXFocusedUIElement")
        .context("no focused search field")?;
    ensure!(
        active == field.0 && ax_bool(&active, "AXFocused") == Some(true),
        "different field focused"
    );
    Ok(ax_value_string(&field.0))
}

pub fn label_hit(t: &UiTarget, text: &str, (x, y): (f64, f64)) -> Result<AxHandle> {
    ensure!(current(t, true), "window changed");
    let hit =
        || hittest::element_at_position(&AXUIElement::system_wide(), x, y).context("missing hit");
    let mut el = hit()?;
    // The browser can initially return a layout container. Re-read only
    // the same point, never activate the container or probe adjacent pixels.
    if ax_role(&el) == "AXGroup" && owned(t, &el) {
        std::thread::sleep(Duration::from_millis(45));
        ensure!(current(t, true), "window changed");
        el = hit()?;
    }
    let role = ax_role(&el);
    ensure!(
        owned(t, &el) && ax_bool(&el, "AXEnabled") != Some(false),
        "unavailable hit"
    );
    ensure!(
        matches!(
            role.as_str(),
            "AXStaticText" | "AXLink" | "AXButton" | "AXRadioButton" | "AXTab" | "AXHeading"
        ) && (ax_label(&el) == text || ax_value_string(&el) == text),
        "rendered label does not match live hit ({role})"
    );
    Ok(AxHandle(el))
}

// Chromium may replace a text leaf while its owning link stays fixed.
// Verify the link itself, including its document ancestry and exact hit.
pub fn press_web_link(
    t: &UiTarget,
    hit: &AxHandle,
    label: &str,
    point: (f64, f64),
) -> Result<bool> {
    let Some(link) = hittest::actionable_self_or_ancestor(&hit.0) else {
        return Ok(false);
    };
    if ax_role(&link) != "AXLink" {
        return Ok(false);
    }
    let mut ancestor = link.clone();
    for _ in 0..24 {
        let Some(parent) = element_attribute(&ancestor, "AXParent") else {
            break;
        };
        match ax_role(&parent).as_str() {
            "AXWebArea" => {
                ensure!(
                    ax_label(&link) == label
                        && owned(t, &link)
                        && ax_bool(&link, "AXEnabled") == Some(true)
                        && click_action_for(&link) == Some("AXPress")
                        && element_array(&link, "AXChildren")
                            .iter()
                            .all(|child| matches!(
                                ax_role(child).as_str(),
                                "AXStaticText" | "AXImage"
                            )),
                    "not a simple enabled link"
                );
                let live = label_hit(t, label, point)?;
                ensure!(
                    hittest::actionable_self_or_ancestor(&live.0).as_ref() == Some(&link),
                    "link replaced"
                );
                target::verified_press(
                    t.pid,
                    t.window_id.context("missing window")?,
                    &link,
                    None,
                    || current(t, true),
                )
                .map_err(anyhow::Error::msg)?;
                return Ok(true);
            }
            "AXWindow" => break,
            "AXLink" | "AXButton" => anyhow::bail!("nested interactive element"),
            _ => ancestor = parent,
        }
    }
    Ok(false)
}

pub fn web_link(scene: &Scene, label: &str) -> Result<bool> {
    let t = &scene.snapshot.target;
    if !scene
        .snapshot
        .nodes
        .iter()
        .any(|n| n.node.role == "AXLink" && n.node.name == label)
    {
        return Ok(false);
    }
    let mut candidate = None;
    for (index, n) in scene.snapshot.nodes.iter().enumerate() {
        if n.node.name != label
            || !matches!(
                n.node.role.as_str(),
                "AXLink" | "AXButton" | "AXRadioButton" | "AXTab"
            )
        {
            continue;
        }
        let Some(rect) = n.node.bounds else { continue };
        // A clipped one-point strip has no interior pixel with a margin.
        if rect.width <= 1. || rect.height <= 1. {
            continue;
        }
        let point = rect.center();
        let Some(frame) = t.bounds else { continue };
        if !point_in_rect(point.0, point.1, frame.as_tuple()) {
            continue;
        }
        // Scroll containers can expose an offscreen link as a one-pixel
        // sliver at the viewport edge. Its center hits the container, not
        // the link. Count only controls that would actually receive input.
        let receiver = hittest::element_at_position(&AXUIElement::system_wide(), point.0, point.1)
            .context("missing control hit")?;
        let control = scene.control(index)?;
        if hittest::actionable_self_or_ancestor(&receiver).as_ref() != Some(&control.0) {
            continue;
        }
        ensure!(candidate.is_none(), "ambiguous visible controls");
        candidate = Some((index, point));
    }
    let Some((index, point)) = candidate else {
        return Ok(false);
    };
    if scene.snapshot.nodes[index].node.role != "AXLink" {
        return Ok(false);
    }
    let hit = label_hit(t, label, point)?;
    ensure!(
        hittest::actionable_self_or_ancestor(&hit.0).as_ref() == Some(&scene.control(index)?.0),
        "link obscured"
    );
    press_web_link(t, &hit, label, point)
}

pub fn page_title(t: &UiTarget) -> Result<String> {
    ensure!(current(t, false), "foreground changed");
    let w = element_attribute(&AXUIElement::application(t.pid), "AXFocusedWindow")
        .context("no window")?;
    Ok(ax_title(&w))
}

/// Bind launch to an application identity, never to a matching document title.
/// A localized display name may differ from the on-disk application name.
pub fn launched(name: &str, bundle: Option<&str>) -> Result<UiTarget> {
    let app = objc2_app_kit::NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .context("no foreground app")?;
    let local = app.localizedName().context("no display name")?.to_string();
    let path = app
        .bundleURL()
        .and_then(|url| url.path())
        .context("missing application bundle")?
        .to_string();
    let stem = std::path::Path::new(&path)
        .file_stem()
        .and_then(|s| s.to_str());
    ensure!(
        bundle.map_or_else(
            || local.eq_ignore_ascii_case(name)
                || stem.is_some_and(|s| s.eq_ignore_ascii_case(name)),
            |expected| expected == path
        ),
        "another app is active"
    );
    let target = resolve(&local)?;
    ensure!(
        target.pid == app.processIdentifier(),
        "foreground process changed"
    );
    Ok(target)
}

/// AX headings often put the query in localized quotes. A previous, longer
/// query must not authorize the current result just because it shares a prefix.
pub(crate) fn matches_query(label: &str, query: &str) -> bool {
    let label = label.to_lowercase();
    let query = query.to_lowercase();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !query.is_empty()
        && label.match_indices(&query).any(|(start, matched)| {
            !label[..start].chars().next_back().is_some_and(word)
                && !label[start + matched.len()..]
                    .chars()
                    .next()
                    .is_some_and(word)
        })
}

/// OCR supplies a candidate. Require the actual title leaf of a link in a
/// query-labelled list, never a nearby action, control or search-field echo.
pub fn result_hit(t: &UiTarget, q: &str, title: &str, point: (f64, f64)) -> Result<AxHandle> {
    let hit = label_hit(t, title, point)?;
    ensure!(
        matches!(ax_role(&hit.0).as_str(), "AXStaticText" | "AXLink"),
        "expected a title"
    );
    let mut item = hit.0.clone();
    let mut linked = false;
    for _ in 0..16 {
        let role = ax_role(&item);
        let label = ax_label(&item);
        if role == "AXLink" {
            ensure!(
                !linked
                    && (label == title
                        || label
                            .strip_prefix(title)
                            .is_some_and(|s| s.starts_with([',', '，'])))
                    && owned(t, &item)
                    && ax_bool(&item, "AXEnabled") != Some(false),
                "not the named result link"
            );
            linked = true;
        } else if role == "AXButton" {
            ensure!(
                !linked
                    && label
                        .strip_prefix(title)
                        .is_some_and(|s| s.starts_with([',', '，'])),
                "not a result title"
            );
        } else if linked
            && matches!(role.as_str(), "AXList" | "AXTable" | "AXOutline")
            && matches_query(&label, q)
        {
            ensure!(owned(t, &item), "result list changed");
            return Ok(hit);
        } else if matches!(
            role.as_str(),
            "AXWindow" | "AXSheet" | "AXDialog" | "AXTextField"
        ) {
            break;
        }
        item = element_attribute(&item, "AXParent").context("missing result parent")?;
    }
    anyhow::bail!("not a named link in matching search results")
}

pub fn left_results(t: &UiTarget, q: &str, title: &str, point: (f64, f64)) -> Result<bool> {
    ensure!(current(t, false), "different results window");
    let fresh = resolve(&t.app_name)?;
    ensure!(
        t.pid == fresh.pid && t.window_id == fresh.window_id,
        "changed results window"
    );
    if result_hit(&fresh, q, title, point).is_ok() {
        return Ok(false);
    }
    let scene = read(&fresh)?;
    Ok(!scene.snapshot.nodes.iter().any(|n| {
        matches!(n.node.role.as_str(), "AXList" | "AXTable" | "AXOutline")
            && matches_query(&n.node.name, q)
    }))
}

#[cfg(test)]
mod tests {
    use super::matches_query;

    #[test]
    fn search_headings_require_the_whole_query_in_any_locale() {
        assert!(matches_query("Search Results for “Foo Bar”", "foo bar"));
        assert!(matches_query("“竹子”的搜索结果", "竹子"));
        assert!(matches_query("「竹子」的搜尋結果", "竹子"));
        assert!(!matches_query("“竹子”的搜索结果", "竹"));
        for old in ["foobar", "barfoo", "foo_bar", "foo2"] {
            assert!(!matches_query(&format!("Results for “{old}”"), "foo"));
        }
    }
}
