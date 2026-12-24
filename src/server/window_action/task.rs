//! One model decision for a fixed, explicitly requested desktop task.
//! Only the launch step may change applications. All later reads and actions
//! stay bound to the original process and window, including across searches.
use super::{ax, capture, labels, locator, response, search, sequence, NovaServer, GATE};
use crate::platform::{self, UiTarget};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DesktopTaskParams {
    /// Exact application name to launch or focus, as requested by the user.
    app: String,
    /// press for exact native button labels on one panel, search for independent terms in a native search field.
    action: TaskAction,
    /// Copy ALL quoted labels (1–8) or search terms (1–3) verbatim in order. Never convert words to symbols. 原样保留「」内的文字。 No conditional or consequential actions.
    items: Vec<String>,
    /// With ONE query only, open this exact user-named result title via visible text and a verified list link. No partial matches.
    result: Option<String>,
    /// Host only. Continue in the exact foreground window of a verified launch.
    resume: Option<LaunchWindow>,
}

#[derive(Debug, Clone, Copy, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LaunchWindow {
    pid: i32,
    window: u64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum TaskAction {
    /// Host only. Launch and verify without input, requires empty items.
    Launch,
    Press,
    Search,
}

pub(crate) struct Plan {
    resume: Option<LaunchWindow>,
    operation: Operation,
}

enum Operation {
    Launch,
    Buttons(Vec<String>),
    Search(Vec<String>, Option<String>),
}

impl DesktopTaskParams {
    pub(crate) fn plan(self) -> Result<(String, Plan)> {
        let Self {
            app,
            action,
            items,
            result,
            resume,
        } = self;
        ensure!(
            locator::valid(&app) && !app.starts_with('-') && !app.contains(['/', ':']),
            "expected a plain application name"
        );
        let valid = |labels: &[String], max: usize| {
            !labels.is_empty() && labels.len() <= max && labels.iter().all(|x| locator::valid(x))
        };
        let plan = match (action, items, result) {
            (TaskAction::Launch, items, None) if items.is_empty() && resume.is_none() => {
                Operation::Launch
            }
            (TaskAction::Press, keys, None) if valid(&keys, 8) => Operation::Buttons(keys),
            (TaskAction::Search, q, result)
                if valid(&q, 3)
                    && result
                        .as_ref()
                        .is_none_or(|s| q.len() == 1 && locator::valid(s)) =>
            {
                Operation::Search(q, result)
            }
            _ => anyhow::bail!(
                "choose either 1-8 buttons or 1-3 searches; result requires exactly one search"
            ),
        };
        Ok((
            app,
            Plan {
                operation: plan,
                resume,
            },
        ))
    }
}

fn launch(app: &str, resume: Option<LaunchWindow>, cancel: &CancellationToken) -> Result<UiTarget> {
    ensure!(!cancel.is_cancelled(), "cancelled");
    let bundle = platform::mac::window::localized_bundle(app)?;
    ensure!(!cancel.is_cancelled(), "cancelled");
    if let Some(expected) = resume {
        let t = ax::launched(app, bundle.as_deref())?;
        ensure!(
            t.pid == expected.pid && t.window_id == Some(expected.window) && ax::current(&t, true),
            "launch window changed; refusing to refocus or send input"
        );
        return Ok(t);
    }
    crate::tools::application::open_application(bundle.as_deref().unwrap_or(app))?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        ensure!(!cancel.is_cancelled(), "cancelled");
        if let Ok(target) = ax::launched(app, bundle.as_deref()) {
            return Ok(target);
        }
        ensure!(
            Instant::now() < until,
            "could not verify launched app and focused window"
        );
        std::thread::sleep(Duration::from_millis(70));
    }
}

fn snapshot(t: &UiTarget, cancel: &CancellationToken, searching: bool) -> Result<ax::Scene> {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        ensure!(
            !cancel.is_cancelled() && ax::current(t, true),
            "window changed or cancelled"
        );
        let scene = ax::read(t)?;
        if !searching || scene.search_field().is_ok() || Instant::now() >= until {
            return Ok(scene);
        }
        std::thread::sleep(Duration::from_millis(90));
    }
}

fn result_text<'a>(
    nodes: impl Iterator<Item = &'a platform::UiNode>,
) -> impl Iterator<Item = &'a str> {
    nodes
        .filter(|n| {
            !matches!(n.role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox")
                && !n.value.is_redacted()
        })
        .flat_map(|n| [n.name.as_str(), n.value.as_filter_text()])
        .filter(|text| !text.is_empty())
}

fn evidence<'a>(
    nodes: impl Iterator<Item = &'a platform::UiNode>,
    query: &str,
    prior: &HashSet<&str>,
) -> bool {
    result_text(nodes).any(|text| !prior.contains(text) && ax::matches_query(text, query))
}

fn queries(
    mut t: UiTarget,
    terms: Vec<String>,
    cancel: &CancellationToken,
) -> Result<(UiTarget, Vec<Value>)> {
    let mut replies = Vec::new();
    for (i, q) in terms.into_iter().enumerate() {
        let scene = snapshot(&t, cancel, true)?;
        let before = labels(&scene);
        // A stable sidebar or old result can already mention the next term.
        // Require fresh evidence on a query change, but allow repeat searches.
        let prior = if scene.search_value()? == q {
            HashSet::new()
        } else {
            result_text(scene.snapshot.nodes.iter().map(|n| &n.node)).collect()
        };
        search(&t, &scene, &q, cancel).with_context(|| format!("search {} interrupted", i + 1))?;
        let until = Instant::now() + Duration::from_secs(3);
        std::thread::sleep(Duration::from_millis(240));
        let mut previous = None;
        loop {
            ensure!(
                !cancel.is_cancelled() && ax::current(&t, false),
                "search interrupted"
            );
            let fresh = ax::resolve(&t.app_name)?;
            ensure!(
                fresh.pid == t.pid && fresh.window_id == t.window_id,
                "search window replaced"
            );
            let next = ax::read(&fresh)?;
            let lines = labels(&next);
            // The editable field echo alone is not evidence of new results.
            if previous.as_ref() == Some(&lines)
                && evidence(next.snapshot.nodes.iter().map(|n| &n.node), &q, &prior)
                && next.search_value()? == q
                && ax::current(&fresh, true)
            {
                let mut report = response("AXSearchField", lines, Some(&before), None)?;
                report["query"] = json!(q);
                replies.push(report);
                t = fresh;
                break;
            }
            ensure!(
                Instant::now() < until,
                "search {} submitted but no stable matching content",
                i + 1
            );
            previous = Some(lines);
            std::thread::sleep(Duration::from_millis(110));
        }
    }
    Ok((t, replies))
}

async fn open_result(
    server: &NovaServer,
    t: UiTarget,
    query: String,
    title: String,
    cancel: CancellationToken,
) -> Result<Value> {
    let until = Instant::now() + Duration::from_secs(5);
    let point = loop {
        ensure!(!cancel.is_cancelled(), "cancelled");
        let image = capture(server, &t).await?;
        if image.lines.iter().any(|l| l.text.trim() == title) {
            let line = locator::unique(&image.lines, &title, None, image.dimensions, |_| true)
                .map_err(anyhow::Error::msg)?;
            break image.view.to_logical(line.center.0, line.center.1);
        }
        ensure!(Instant::now() < until, "exact result title not visible");
        tokio::time::sleep(Duration::from_millis(180)).await;
    };
    let scope = t.clone();
    let label = title.clone();
    let term = query.clone();
    let token = cancel.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let prior = ax::result_hit(&scope, &query, &label, point)?;
        ensure!(!token.is_cancelled(), "cancelled");
        platform::mac::input::click_verified_label(point, || {
            !token.is_cancelled()
                && ax::result_hit(&scope, &query, &label, point).is_ok_and(|live| live.0 == prior.0)
        })?;
        Ok(())
    })
    .await??;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        ensure!(!cancel.is_cancelled(), "cancelled");
        let scope = t.clone();
        let q = term.clone();
        let label = title.clone();
        let departed =
            tokio::task::spawn_blocking(move || ax::left_results(&scope, &q, &label, point))
                .await??;
        if departed {
            let after = capture(server, &t).await?;
            let lines: Vec<_> = after
                .lines
                .iter()
                .map(|l| l.text.trim().to_string())
                .collect();
            if locator::unique(&after.lines, &title, None, after.dimensions, |_| true).is_ok() {
                let mut report = response("OCR+AX", lines, None, Some(&title))?;
                report["changed"] = true.into();
                return Ok(report);
            }
        }
        ensure!(
            Instant::now() < until,
            "result clicked but destination not verified"
        );
    }
}

pub(crate) async fn run(server: &NovaServer, app: String, plan: Plan) -> Result<Value> {
    let _permit = GATE
        .try_acquire()
        .context("another window action is running")?;
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let token = cancel.clone();
    let host = server.clone();
    let t = tokio::task::spawn_blocking(move || {
        host.invalidate_interaction();
        launch(&app, plan.resume, &token)
    })
    .await??;
    ensure!(!cancel.is_cancelled(), "cancelled");
    match plan.operation {
        Operation::Launch => {
            let verified = LaunchWindow {
                pid: t.pid,
                window: t.window_id.context("missing launch window id")?,
            };
            Ok(json!({"nova_launch": verified}))
        }
        Operation::Buttons(keys) => {
            tokio::task::spawn_blocking(move || {
                let scene = snapshot(&t, &cancel, false)?;
                sequence(&t, &scene, &keys, None, &cancel)
            })
            .await?
        }
        Operation::Search(terms, result) => {
            let token = cancel.clone();
            let first = terms[0].clone();
            let (t, replies) =
                tokio::task::spawn_blocking(move || queries(t, terms, &token)).await??;
            if let Some(title) = result {
                let mut page = open_result(server, t, first.clone(), title, cancel).await?;
                page["query"] = json!(first);
                Ok(page)
            } else {
                Ok(json!({"searches":replies}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn valid(params: Value) -> bool {
        serde_json::from_value::<DesktopTaskParams>(params).is_ok_and(|task| task.plan().is_ok())
    }
    #[test]
    fn launch_is_input_free_and_cannot_be_a_resume() {
        let launch = json!({"app":"Sample","action":"launch","items":[]});
        assert!(valid(launch.clone()));
        for (field, value) in [
            ("result", json!("First")),
            ("items", json!(["7"])),
            ("resume", json!({"pid":123,"window":4})),
        ] {
            let mut request = launch.clone();
            request[field] = value;
            assert!(!valid(request));
        }
        assert!(!valid(
            json!({"app":"Sample","action":"press","items":["7"],"resume":{"pid":123}})
        ));
        assert!(valid(
            json!({"app":"Sample","action":"press","items":["7"],"resume":{"pid":123,"window":4}})
        ));
    }
    #[test]
    fn invalid_plans_are_rejected_before_launch() {
        assert!(!valid(json!({"app":"Sample"})));
        assert!(!valid(json!({"app":"Sample","action":"press"})));
        assert!(!valid(json!({"app":"Sample","items":["A"]})));
        let schema = serde_json::to_value(schemars::schema_for!(DesktopTaskParams)).unwrap();
        for field in ["app", "action", "items"] {
            assert!(schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == field));
        }
        for app in ["-g", "/tmp/App", "file:App", "\n", " App"] {
            assert!(!valid(json!({"app":app,"action":"press","items":["A"]})));
        }
        assert!(!valid(
            json!({"app":"Sample","action":"other","items":["A"]})
        ));
        assert!(!valid(
            json!({"app":"Sample","action":"press","items":["A"],"result":"B"})
        ));
        assert!(!valid(
            json!({"app":"Sample","action":"press","items":["A"],"x":78})
        ));
        assert!(!valid(
            json!({"app":"Sample","action":"press","items":vec!["A";9]})
        ));
        assert!(!valid(json!({"app":"Sample","action":"search","items":[]})));
        assert!(!valid(
            json!({"app":"Sample","action":"search","items":["a","b"],"result":"a"})
        ));
        assert!(!valid(
            json!({"app":"Sample","action":"search","items":vec!["a";4]})
        ));
        assert!(!valid(
            json!({"app":"Sample","action":"search","items":["abc\nxyz"]})
        ));
    }
    #[test]
    fn field_echo_stale_results_or_redacted_text_cannot_confirm_a_search() {
        let mut n = platform::UiNode {
            role: "AXTextField".into(),
            name: "Search".into(),
            description: String::new(),
            value: platform::UiNodeValue::Text("Orchid".into()),
            actions: vec![],
            states: Default::default(),
            bounds: None,
            depth: 0,
            actionable: false,
        };
        let empty = HashSet::new();
        assert!(!evidence([&n].into_iter(), "orchid", &empty));
        n.role = "AXStaticText".into();
        assert!(evidence([&n].into_iter(), "orchid", &empty));
        let prior = HashSet::from(["Orchid"]);
        assert!(!evidence([&n].into_iter(), "orchid", &prior));
        n.name = "Results for “Orchid”".into();
        assert!(evidence([&n].into_iter(), "orchid", &prior));
        n.name = "Results for “foobar”".into();
        assert!(!evidence([&n].into_iter(), "foo", &empty));
        n.name = "Orchid".into();
        n.value = platform::UiNodeValue::Redacted;
        assert!(!evidence([&n].into_iter(), "orchid", &empty));
    }
    #[test]
    fn fixed_plans_preserve_order_and_repetitions() {
        let task: DesktopTaskParams =
            serde_json::from_value(json!({"app":"Sample","action":"press","items":["8","8","7"]}))
                .unwrap();
        let Operation::Buttons(keys) = task.plan().unwrap().1.operation else {
            panic!()
        };
        assert_eq!(keys, ["8", "8", "7"]);
        assert!(valid(
            json!({"app":"Example","action":"search","items":["A","B","C"]})
        ));
        assert!(valid(
            json!({"app":"Example","action":"search","items":["A"],"result":"A title"})
        ));
    }
}
