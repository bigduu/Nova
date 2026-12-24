//! Named actions use the native backend (AX or AT-SPI). Never project
//! accessibility bounds onto a screenshot or use them for pointer input.
use super::{history::History, overlay, tr, Options, Plan, Window};
use anyhow::{ensure, Result};
use std::time::{Duration, Instant};
use tokio::io::AsyncBufReadExt;

pub(super) async fn execute(
    options: &Options,
    window: &mut impl Window,
    mut plan: Plan,
    mut history: History,
    mut approval: impl tokio::io::AsyncBufRead + Unpin,
    mut panel: Option<&mut overlay::Turn>,
    client: &mut super::Planner,
) -> Result<()> {
    let expected = options.expect.as_deref();
    let mut applied = Vec::new();
    loop {
        if plan.pending.is_empty() && plan.feed.is_some() {
            if let Some(ui) = panel.as_deref() {
                ui.phase(overlay::Phase::Waiting);
            }
            plan.receive().await?;
        }
        window.check_pointer()?;
        if let Some(ui) = panel.as_deref() {
            ui.phase(overlay::Phase::Inspecting);
        }
        // Toolkits can queue an accessible press and finish its animation
        // later. Retry observations only, never repeat the press.
        let deadline = Instant::now() + Duration::from_millis(1200);
        let before = loop {
            let controls = window.controls(None, expected).await;
            let ready = controls.complete
                && (controls.expected_visible
                    || plan
                        .pending
                        .front()
                        .is_some_and(|t| controls.resolve(t.text()).ok().flatten().is_some()));
            if applied.is_empty()
                || ready
                || Instant::now() >= deadline
                || (plan.pending.is_empty() && expected.is_none())
            {
                break controls;
            }
            tokio::time::sleep(Duration::from_millis(70)).await;
            window.check_pointer()?;
        };
        window.check_pointer()?;
        plan.check_stream().await?;
        if before.complete && expected.is_some() && before.expected_visible {
            if plan.pending.is_empty() && plan.feed.is_none() {
                history.verified(window, options).await;
            }
            eprintln!(
                "Verified exact status locally after {} action(s).",
                applied.len()
            );
            return Ok(());
        }
        if plan.pending.is_empty() {
            if expected.is_some()
                && !window.semantic_only()
                && !history.replaying()
                && !applied.is_empty()
            {
                // Preserve the optional final vision check for canvas status.
                // No previous point, image, or further action is authorized.
                let model = client.model(options).await?;
                let frame = super::planning_frame(window, true).await?;
                window.check_pointer()?;
                let decision = model
                    .decide(options, &frame, &applied, &before, true, None)
                    .await?;
                ensure!(
                    matches!(decision, super::Action::Done {}),
                    "expected status not verified"
                );
                return Ok(());
            }
            ensure!(
                !applied.is_empty() && expected.is_none(),
                "no further accessible button or expected status"
            );
            eprintln!("Requested button presses dispatched. No status check requested.");
            return Ok(());
        }
        ensure!(
            options.execute && applied.len() < usize::from(options.max_steps),
            "action limit reached"
        );
        let (action, name) = plan.next(&before, options).await?;
        ensure!(!applied.contains(&name), "repeated button blocked");
        eprintln!(
            "Accessibility button {name:?} ({} queued)",
            plan.pending.len()
        );
        eprintln!("Step {} (native action, no screenshot)", applied.len() + 1);
        #[cfg(target_os = "macos")]
        let cue = before.button_bounds(&name).map(overlay::Cue::button);
        let prompt = format!(
            "{:?} · {}",
            options.window.as_deref().unwrap_or_default(),
            action.prompt(Some(&name))
        );
        if let Some(ui) = panel.as_deref_mut() {
            ui.confirm(prompt).await?;
            window.approved()?;
        } else {
            eprintln!("{prompt}");
            eprintln!("Type yes to perform this action, or press Return to stop.");
            let mut answer = String::new();
            approval.read_line(&mut answer).await?;
            ensure!(answer.trim() == "yes", "cancelled");
        }
        let execution = Instant::now();
        if let Some(ui) = panel.as_deref() {
            ui.phase(overlay::Phase::Checking);
        }
        let fresh = window.controls(None, expected).await;
        ensure!(
            fresh.complete && !fresh.expected_visible && fresh.resolve(&name)?.is_some(),
            "accessible controls changed, stopped"
        );
        plan.check_stream().await?;
        history.check_scope(window)?;
        window.check_pointer()?;
        if let Some(ui) = panel.as_deref() {
            ui.phase(overlay::Phase::Executing);
        }
        #[cfg(target_os = "macos")]
        let destination = fresh.button_bounds(&name);
        window.activate_button(&name, before, fresh).await?;
        #[cfg(target_os = "macos")]
        if let (Some(cue), Some(bounds)) = (cue, destination) {
            cue.button_dispatched(bounds);
        }
        window.dispatched();
        if let Some(ui) = panel.as_deref_mut() {
            ui.dispatched(Some(&name));
        }
        history.applied(Some(&name));
        applied.push(name);
        eprintln!(
            "{} ({} ms)",
            tr("Confirmed input dispatched.", "已执行确认的操作。"),
            execution.elapsed().as_millis()
        );
        if expected.is_none() && plan.pending.is_empty() && plan.feed.is_none() {
            eprintln!("Requested button presses dispatched. No status check requested.");
            return Ok(());
        }
        if let Some(ui) = panel.as_deref() {
            ui.phase(overlay::Phase::Settling);
        }
        tokio::time::sleep(Duration::from_millis(35)).await;
    }
}
