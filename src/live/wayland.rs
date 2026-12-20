//! AT-SPI coordinates belong to one client. They cannot be projected onto a
//! portal monitor. Revalidate the named control and invoke its native action.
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
) -> Result<()> {
    let expected = options.expect.as_deref();
    let mut applied = Vec::new();
    loop {
        if plan.pending.is_empty() && plan.feed.is_some() {
            plan.receive().await?;
        }
        window.check_pointer()?;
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
        let fresh = window.controls(None, expected).await;
        ensure!(
            fresh.complete && !fresh.expected_visible && fresh.buttons == before.buttons,
            "accessible controls changed, stopped"
        );
        plan.check_stream().await?;
        history.check_scope(window)?;
        window.check_pointer()?;
        window.activate_button(&name).await?;
        history.applied(Some(&name));
        applied.push(name);
        eprintln!(
            "{}",
            tr("Confirmed input dispatched.", "已执行确认的操作。")
        );
        if expected.is_some() || !plan.pending.is_empty() || plan.feed.is_some() {
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }
}
