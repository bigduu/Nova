//! One named foreground action and a new observation in the same round trip.
//! No app recipes, retained target IDs, or model-provided pointer locations.
use super::{locator, NovaServer, RecognizedCapture, WindowActionParams, DEFAULT_OCR_LANGUAGES};
use crate::{
    platform::{self, mac::elements::foreground as ax, UiNode, UiTarget},
    tools::input::InputTarget,
};
use anyhow::{ensure, Context, Result};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub(super) mod task;
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

fn validate(p: &WindowActionParams) -> Result<()> {
    ensure!(
        locator::valid(&p.window)
            && [&p.press, &p.search, &p.below, &p.expect]
                .into_iter()
                .flatten()
                .all(|v| locator::valid(v)),
        "invalid window or label"
    );
    if let Some(keys) = &p.sequence {
        ensure!(
            p.press.is_none()
                && p.search.is_none()
                && !p.rendered
                && (2..=8).contains(&keys.len())
                && keys.iter().all(|k| locator::valid(k)),
            "invalid or mixed sequence"
        );
    }
    ensure!(
        !(p.search.is_some() && (p.press.is_some() || p.rendered)),
        "search requires a single native action"
    );
    ensure!(
        p.below.is_none() || (p.rendered && p.press.is_some()),
        "below requires a rendered press"
    );
    Ok(())
}

fn control<'a>(nodes: impl Iterator<Item = &'a UiNode>, label: &str) -> Result<usize> {
    let mut matches = nodes.enumerate().filter(|(_, n)| {
        n.name == label && matches!(n.role.as_str(), "AXButton" | "AXRadioButton" | "AXTab")
    });
    let (index, n) = matches.next().context("no matching control")?;
    ensure!(matches.next().is_none(), "ambiguous control");
    ensure!(
        n.states.enabled == Some(true)
            && !n.value.is_redacted()
            && n.actions.iter().any(|a| a == "AXPress"),
        "unavailable control"
    );
    Ok(index)
}

fn labels(scene: &ax::Scene) -> Vec<String> {
    let mut out = Vec::new();
    for item in &scene.snapshot.nodes {
        let n = &item.node;
        if n.value.is_redacted() {
            continue;
        }
        for text in [&n.name[..], n.value.as_filter_text()] {
            let text = text.trim_matches(['\u{200e}', '\u{200f}']).trim();
            if !text.is_empty() && out.last().is_none_or(|last| last != text) {
                out.push(text.chars().take(150).collect());
            }
        }
    }
    out
}

fn response(
    method: &str,
    visible: Vec<String>,
    before: Option<&[String]>,
    expect: Option<&str>,
) -> Result<serde_json::Value> {
    let changed = before.map(|b| b != visible);
    if let Some(text) = expect {
        ensure!(
            visible.iter().any(|s| s == text),
            "expected label not observed"
        );
    }
    let mut budget = 2400;
    let lines: Vec<_> = visible
        .into_iter()
        .take_while(|s| {
            budget -= s.chars().count() as i32 + 1;
            budget >= 0
        })
        .collect();
    Ok(serde_json::json!({
        "method":method,"changed":changed,"observed":expect,
        "visible":lines,"truncated":budget<0
    }))
}

fn search(t: &UiTarget, scene: &ax::Scene, q: &str, cancel: &CancellationToken) -> Result<()> {
    let field = scene.search_field()?;
    ensure!(!cancel.is_cancelled(), "cancelled");
    ax::focus(t, field)?;
    let side = InputTarget::Pid(t.pid);
    std::thread::sleep(Duration::from_millis(80));
    ax::focused_value(t, field)?;
    ensure!(!cancel.is_cancelled(), "cancelled");
    platform::input().key_combo("cmd+a", side)?;
    std::thread::sleep(Duration::from_millis(55));
    ax::focused_value(t, field)?;
    ensure!(!cancel.is_cancelled(), "cancelled");
    platform::input().type_text(q, side)?;
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        std::thread::sleep(Duration::from_millis(60));
        if ax::focused_value(t, field)? == q {
            break;
        }
        ensure!(Instant::now() < until, "search input mismatch");
    }
    ensure!(!cancel.is_cancelled(), "cancelled");
    platform::input().key_combo("enter", side)?;
    Ok(())
}

fn pick(scene: &ax::Scene, label: &str) -> Result<usize> {
    control(scene.snapshot.nodes.iter().map(|n| &n.node), label)
}

fn verified_press(
    first: &ax::Scene,
    fresh: &ax::Scene,
    label: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let old = pick(first, label)?;
    let index = pick(fresh, label)?;
    ensure!(
        first.control(old)?.0 == fresh.control(index)?.0
            && first.snapshot.nodes[old].node == fresh.snapshot.nodes[index].node,
        "control replaced"
    );
    ensure!(!cancel.is_cancelled(), "cancelled");
    fresh.press(index)
}

#[derive(Debug, thiserror::Error)]
#[error("No buttons pressed: {0}")]
pub(super) struct BeforePress(anyhow::Error);

fn preflight(
    t: &UiTarget,
    first: &ax::Scene,
    keys: &[String],
    cancel: &CancellationToken,
) -> Result<()> {
    for (step, label) in keys.iter().enumerate() {
        ensure!(!cancel.is_cancelled(), "cancelled");
        let i = pick(first, label).map_err(|e| {
            anyhow::anyhow!(
                "step {} needs an exact native label ({e}). Retain the user's original words",
                step + 1
            )
        })?;
        ensure!(
            first.snapshot.nodes[i].node.role == "AXButton",
            "sequence requires ordinary buttons"
        );
        first.press_target(i).with_context(|| {
            format!(
                "step {} blocked before first press. Stop and report the obstruction",
                step + 1
            )
        })?;
    }
    ensure!(ax::current(t, true), "panel changed during preflight");
    Ok(())
}

fn sequence(
    t: &UiTarget,
    first: &ax::Scene,
    keys: &[String],
    expect: Option<&str>,
    cancel: &CancellationToken,
) -> Result<serde_json::Value> {
    preflight(t, first, keys, cancel).map_err(BeforePress)?;
    let before = labels(first);
    let mut prior = before.clone();
    let mut steps = Vec::new();
    for (i, label) in keys.iter().enumerate() {
        let fresh = ax::read(t)?;
        ensure!(labels(&fresh) == prior, "panel changed between steps");
        verified_press(first, &fresh, label, cancel)
            .map_err(|e| anyhow::anyhow!("stopped at step {} after {} verified presses ({e}). Do not clear or replay the sequence",i+1,i))?;
        let deadline = Instant::now() + Duration::from_millis(1100);
        loop {
            std::thread::sleep(Duration::from_millis(70));
            ensure!(
                !cancel.is_cancelled() && ax::current(t, true),
                "sequence interrupted"
            );
            let after = labels(&ax::read(t)?);
            if after != prior {
                steps.push(label);
                prior = after;
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "no observed change after step {}",
                i + 1
            );
        }
    }
    let mut report: serde_json::Value = response("AXPress", prior, Some(&before), expect)?;
    report["pressed"] = serde_json::json!(steps);
    Ok(report)
}

fn observe(scene: &ax::Scene, method: &str, expect: Option<&str>) -> Result<serde_json::Value> {
    let mut report = response(method, labels(scene), None, expect)?;
    if scene.snapshot.coverage != platform::UiReadCoverage::Complete {
        report["truncated"] = true.into();
        report["coverage"] = "partial; use rendered=true for visible text".into();
    }
    Ok(report)
}

fn native(
    t: UiTarget,
    p: WindowActionParams,
    cancel: CancellationToken,
    first: ax::Scene,
) -> Result<serde_json::Value> {
    if let Some(keys) = p.sequence {
        return sequence(&t, &first, &keys, p.expect.as_deref(), &cancel);
    }
    let before = labels(&first);
    let method = if let Some(label) = p.press {
        let fresh = ax::read(&t)?;
        verified_press(&first, &fresh, &label, &cancel)?;
        "AXPress"
    } else if let Some(q) = p.search {
        search(&t, &first, &q, &cancel)?;
        "AXSearchField"
    } else {
        return observe(&first, "AX", p.expect.as_deref());
    };
    let until = Instant::now() + Duration::from_secs(if p.expect.is_some() { 5 } else { 2 });
    let mut pause = if method == "AXSearchField" { 350 } else { 90 };
    loop {
        std::thread::sleep(Duration::from_millis(pause));
        let after = labels(&ax::read(&t)?);
        if Instant::now() >= until
            || p.expect
                .as_ref()
                .map_or(after != before, |x| after.contains(x))
        {
            return response(method, after, Some(&before), p.expect.as_deref());
        }
        pause = (pause * 2).min(450);
    }
}

async fn capture(server: &NovaServer, t: &UiTarget) -> Result<RecognizedCapture> {
    ensure!(ax::current(t, false), "window changed before capture");
    let raw = server
        .acquire_raw_capture(None, Some(t.app_name.clone()))
        .await
        .map_err(|_| anyhow::anyhow!("window capture unavailable"))?;
    let rect = t.bounds.context("window bounds missing")?;
    ensure!(
        raw.window_pid == Some(t.pid)
            && raw.view.origin == (rect.x, rect.y)
            && raw.view.region == (rect.width, rect.height),
        "capture window mismatch"
    );
    let image = server
        .ocr_cache
        .read(
            raw,
            DEFAULT_OCR_LANGUAGES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            platform::OcrMode::Auto,
        )
        .await
        .map_err(anyhow::Error::msg)?;
    ensure!(ax::current(t, false), "window changed during capture");
    Ok(image)
}

async fn after_link(
    server: &NovaServer,
    t: &UiTarget,
    expect: Option<&str>,
    method: &str,
    visual: bool,
) -> Result<serde_json::Value> {
    let until = Instant::now() + Duration::from_secs(5);
    let scope = t.clone();
    let title = tokio::task::spawn_blocking(move || -> Result<String> {
        loop {
            std::thread::sleep(Duration::from_millis(120));
            let title = ax::page_title(&scope)?;
            if !title.is_empty() && title != scope.window_title || Instant::now() >= until {
                return Ok(title);
            }
        }
    })
    .await??;
    tokio::time::sleep(Duration::from_millis(360)).await;
    loop {
        let mut report = if visual {
            let image = capture(server, t).await?;
            let visible = image
                .lines
                .iter()
                .map(|l| l.text.trim().to_string())
                .collect();
            response(method, visible, None, None)?
        } else {
            let scope = t.clone();
            let scene = tokio::task::spawn_blocking(move || ax::observe(&scope)).await??;
            observe(&scene, method, None)?
        };
        let scope = t.clone();
        let current = tokio::task::spawn_blocking(move || ax::page_title(&scope)).await??;
        ensure!(current == title, "page changed during verification");
        report["changed"] = serde_json::json!(title != t.window_title);
        report["title"] = serde_json::json!(title);
        if verify_link(&mut report, expect) || Instant::now() >= until {
            return Ok(report);
        }
        tokio::time::sleep(Duration::from_millis(420)).await;
    }
}

// Keep the observed page in a failed postcondition. Hiding it behind a
// generic error can induce an agent to navigate a second time.
fn verify_link(report: &mut serde_json::Value, expect: Option<&str>) -> bool {
    let Some(expected) = expect else { return true };
    if report["title"] == expected
        || report["visible"]
            .as_array()
            .is_some_and(|lines| lines.iter().any(|l| l == expected))
    {
        report["observed"] = expected.into();
        true
    } else {
        report["status"] = "expectation_unmet".into();
        report["instruction"] =
            "Input already dispatched. Report actual title. Do not repeat input.".into();
        false
    }
}

async fn rendered(
    server: &NovaServer,
    t: UiTarget,
    p: WindowActionParams,
    cancel: CancellationToken,
) -> Result<serde_json::Value> {
    let first = capture(server, &t).await?;
    let text = |img: &RecognizedCapture| {
        img.lines
            .iter()
            .map(|l| l.text.trim().to_string())
            .collect::<Vec<_>>()
    };
    let before = text(&first);
    let Some(label) = p.press else {
        return response("OCR", before, None, p.expect.as_deref());
    };
    let line = locator::unique(
        &first.lines,
        &label,
        p.below.as_deref(),
        first.dimensions,
        |_| true,
    )
    .map_err(anyhow::Error::msg)?;
    let point = first.view.to_logical(line.center.0, line.center.1);
    let check = t.clone();
    let method = tokio::task::spawn_blocking(move || -> Result<&'static str> {
        let prior = ax::label_hit(&check, &label, point)?;
        ensure!(!cancel.is_cancelled(), "cancelled");
        if ax::press_web_link(&check, &prior, &label, point)? {
            return Ok("OCR+AXPress");
        }
        platform::mac::input::click_verified_label(point, || {
            !cancel.is_cancelled()
                && ax::label_hit(&check, &label, point).is_ok_and(|hit| hit.0 == prior.0)
        })?;
        Ok("OCR+AX")
    })
    .await??;
    if method == "OCR+AXPress" {
        return after_link(server, &t, p.expect.as_deref(), method, true).await;
    }
    let until = Instant::now() + Duration::from_secs(if p.expect.is_some() { 6 } else { 2 });
    loop {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let after = text(&capture(server, &t).await?);
        if Instant::now() >= until
            || p.expect
                .as_ref()
                .map_or(after != before, |x| after.contains(x))
        {
            return response(method, after, Some(&before), p.expect.as_deref());
        }
    }
}

pub(super) async fn run(server: &NovaServer, p: WindowActionParams) -> Result<serde_json::Value> {
    let _permit = GATE
        .try_acquire()
        .context("another window action is running")?;
    validate(&p)?;
    let host = server.clone();
    let window = p.window.clone();
    let t = tokio::task::spawn_blocking(move || {
        host.invalidate_interaction();
        ax::resolve(&window)
    })
    .await??;
    let cancel = CancellationToken::new();
    let _on_drop = cancel.clone().drop_guard();
    // A webpage link is an AX control. Resolve it even when the caller
    // doesn't know the app technology. OCR still requires explicit consent.
    if p.below.is_none() && (p.press.is_some() || !p.rendered) {
        let scope = t.clone();
        let label = p.press.clone();
        let token = cancel.clone();
        let visual = p.rendered;
        let inspect = p.press.is_none() && p.search.is_none() && p.sequence.is_none();
        enum Route {
            Link,
            Native(ax::Scene),
            Rendered,
        }
        let route = tokio::task::spawn_blocking(move || -> Result<Route> {
            if inspect {
                return Ok(Route::Native(ax::observe(&scope)?));
            }
            let scene = match ax::read(&scope) {
                Ok(s) => s,
                Err(_) if visual => return Ok(Route::Rendered),
                Err(e) => return Err(e),
            };
            ensure!(!token.is_cancelled(), "cancelled");
            if let Some(text) = label {
                if ax::web_link(&scene, &text)? {
                    return Ok(Route::Link);
                }
            }
            Ok(if visual {
                Route::Rendered
            } else {
                Route::Native(scene)
            })
        })
        .await??;
        match route {
            Route::Link => {
                return after_link(server, &t, p.expect.as_deref(), "AXLink", p.rendered).await
            }
            Route::Native(scene) => {
                return tokio::task::spawn_blocking(move || native(t, p, cancel, scene)).await?
            }
            Route::Rendered => {}
        }
    }
    rendered(server, t, p, cancel).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{UiNodeStates, UiNodeValue};
    use serde_json::json;
    fn valid(args: serde_json::Value) -> bool {
        serde_json::from_value::<WindowActionParams>(args).is_ok_and(|p| validate(&p).is_ok())
    }

    #[test]
    fn one_action_only_and_no_raw_coordinates() {
        assert!(valid(json!({"window":"Editor","press":"Preview"})));
        assert!(valid(json!({"window":"Editor","sequence":["A","B"]})));
        assert!(!valid(json!({"window":"Editor","sequence":["A"]})));
        assert!(!valid(json!({"window":"Editor","sequence":vec!["A";9]})));
        assert!(!valid(
            json!({"window":"Editor","sequence":["A","B"],"press":"C"})
        ));
        assert!(!valid(
            json!({"window":"Editor","press":"C","search":"name"})
        ));
        assert!(!valid(json!({"window":"Editor","search":"a\nb"})));
        assert!(!valid(
            json!({"window":"Editor","press":"Save","below":"A"})
        ));
        assert!(!valid(json!({"window":"Editor","x":15,"y":33})));
    }

    fn node(role: &str) -> UiNode {
        UiNode {
            role: role.into(),
            name: "Preview".into(),
            description: String::new(),
            value: UiNodeValue::Absent,
            actions: vec!["AXPress".into()],
            states: UiNodeStates {
                enabled: Some(true),
                ..Default::default()
            },
            bounds: None,
            depth: 1,
            actionable: true,
        }
    }
    #[test]
    fn radio_and_tab_are_controls_but_duplicate_names_never_authorize_input() {
        for role in ["AXButton", "AXRadioButton", "AXTab"] {
            let mut n = node(role);
            assert_eq!(control([&n].into_iter(), "Preview").unwrap(), 0);
            assert!(control([&n].into_iter(), "Pre").is_err());
            n.states.enabled = Some(false);
            assert!(control([&n].into_iter(), "Preview").is_err());
            assert!(control([&n, &node("AXButton")].into_iter(), "Preview").is_err());
        }
        assert!(control([&node("AXLink")].into_iter(), "Preview").is_err());
    }
    #[test]
    fn failed_link_expectation_preserves_evidence_without_claiming_success() {
        let mut result = response("AXLink", vec!["Current version".into()], None, None).unwrap();
        result["title"] = "New page".into();
        assert!(!verify_link(&mut result, Some("New")));
        assert_eq!(result["title"], "New page");
        assert_eq!(result["status"], "expectation_unmet");
        assert!(result["observed"].is_null());
    }
    #[test]
    fn changed_text_is_not_proof_of_expected_label() {
        let before = vec!["Overview".to_string()];
        assert!(response(
            "AXPress",
            vec!["Loading".into()],
            Some(&before),
            Some("Ready")
        )
        .is_err());
    }
}
