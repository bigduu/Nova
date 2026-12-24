//! Shared native UI state. Changes to the request invalidate the entire
//! proposal, even if the user undoes the edit before clicking Approve.
use super::{activity, zh, Command, Phase, Ui, View};
use std::time::{Duration, Instant};

pub(crate) fn tr(en: &'static str, cn: &'static str) -> &'static str {
    if zh() {
        cn
    } else {
        en
    }
}

pub(super) const START: usize = 1;
pub(super) const APPROVE: usize = 2;
pub(super) const STOP: usize = 3;
pub(super) const FOLD: usize = 4;
pub(super) const QUIT: usize = 5;

// Keep one short reply close to the input. Longer replies scroll within a
// bounded caption, preserving access to the text field.
pub(super) fn caption_lines(view: &View) -> usize {
    if view.message.is_empty() {
        return 0;
    }
    view.message
        .split('\n')
        .map(|line| {
            let units: usize = line
                .chars()
                .map(|ch| if ch.is_ascii() { 1 } else { 2 })
                .sum();
            units.max(1).div_ceil(42)
        })
        .sum::<usize>()
        .min(5)
}

pub(super) struct Controls {
    ui: Ui,
    pub view: View,
    submitted: Option<String>,
    started: Instant,
    phase_since: Instant,
    seconds: Option<u64>,
    checked: Option<std::time::Instant>,
}

impl Controls {
    pub fn new(ui: Ui) -> Self {
        let view = ui.latest().unwrap_or_else(|| View::idle(""));
        let now = Instant::now();
        Self {
            ui,
            view,
            submitted: None,
            started: now,
            phase_since: now,
            seconds: Some(0),
            checked: None,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn sample_wayland_window(&mut self) {
        if self.view.running() {
            return;
        }
        // Replace the slot so a late result cannot overwrite a newer sample.
        self.ui.target = Default::default();
        let slot = self.ui.target.clone();
        let read = self
            .ui
            .handle
            .spawn_blocking(|| super::Foreground::current(None));
        gtk4::glib::spawn_future_local(async move {
            slot.set(read.await.ok().flatten());
        });
    }

    // The orb must sample the previous app before the input gains focus.
    pub fn capture_target(&mut self, force: bool) {
        if !self.view.running()
            && (force
                || self
                    .checked
                    .is_none_or(|last| last.elapsed() >= std::time::Duration::from_millis(500)))
        {
            self.checked = Some(std::time::Instant::now());
            self.ui.capture_target();
        }
    }

    pub fn update(&mut self) -> bool {
        self.update_at(Instant::now())
    }

    fn update_at(&mut self, now: Instant) -> bool {
        // The worker acknowledges a local approval asynchronously. Keep the
        // clock started by the user, even if the acknowledgement arrives late.
        if let Some(view) = self
            .ui
            .latest()
            .filter(|view| view.phase != Phase::Checking || self.view.phase != Phase::Checking)
        {
            if self.view.phase == Phase::Stopping && view.running() {
                return false;
            }
            if !view.running() {
                self.submitted = None;
            }
            if view.phase != self.view.phase {
                self.phase_since = now;
                self.seconds = Some(0);
            }
            if view.phase == Phase::Waiting
                && self.view.phase == Phase::Analyzing
                && now.saturating_duration_since(self.started) < Duration::from_millis(360)
            {
                self.view.phase = Phase::Waiting;
                self.seconds = None;
                return false;
            }
            self.view = view;
            return true;
        }
        if !matches!(
            self.view.phase,
            Phase::Waiting
                | Phase::Checking
                | Phase::Inspecting
                | Phase::Executing
                | Phase::Settling
        ) {
            return false;
        }
        // Keep the initial acknowledgement readable on fast connections.
        // Answers, approvals and errors always bypass this presentation delay.
        let elapsed = now.saturating_duration_since(self.started);
        let seconds = now.saturating_duration_since(self.phase_since).as_secs();
        if elapsed >= Duration::from_millis(360) && self.seconds != Some(seconds) {
            self.view.message = self.view.phase.label(seconds);
            self.seconds = Some(seconds);
            return true;
        }
        false
    }

    pub fn spinner(&self, reduced: bool) -> Option<u8> {
        self.view
            .loading()
            .then(|| activity::frame(self.started.elapsed(), reduced))
    }

    pub fn settings(&self) {
        crate::manager::open(&self.ui.handle);
    }

    pub fn stop(&mut self) {
        if self.view.running() && self.view.phase != Phase::Stopping {
            self.view = View::busy(Phase::Stopping);
            self.ui.send(Command::Stop);
        }
    }

    pub fn action(&mut self, tag: usize, goal: String) {
        if self.view.phase == Phase::Stopping {
            return;
        }
        match tag {
            START if !self.view.running() && !goal.trim().is_empty() => {
                self.submitted = Some(goal.clone());
                self.started = Instant::now();
                self.phase_since = self.started;
                self.seconds = Some(0);
                self.view = View::busy(Phase::Analyzing);
                self.ui.send(Command::Start { goal });
            }
            APPROVE if self.view.running() => {
                if self.submitted.as_ref() != Some(&goal) {
                    self.stop();
                } else if let Some(id) = self.view.approval.take() {
                    self.phase_since = Instant::now();
                    self.seconds = Some(0);
                    self.view = View::busy(Phase::Checking);
                    self.ui.send(Command::Approve(id));
                }
            }
            STOP => self.stop(),
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::Active;
    use std::cell::RefCell;
    use tokio::{
        runtime::Handle,
        sync::{mpsc, watch},
    };
    use tokio_util::sync::CancellationToken;

    struct Fixture {
        controls: Controls,
        cancel: CancellationToken,
        approvals: mpsc::Receiver<u64>,
        updates: watch::Sender<View>,
    }

    impl Fixture {
        fn pending() -> Self {
            let cancel = CancellationToken::new();
            let (tx, approvals) = mpsc::channel(2);
            let (updates, views) = watch::channel(View::idle("Example"));
            let ui = Ui {
                target: Default::default(),
                handle: Handle::current(),
                active: RefCell::new(Some(Active {
                    cancel: cancel.clone(),
                    approvals: tx,
                })),
                views: RefCell::new(views),
            };
            let mut controls = Controls::new(ui);
            controls.submitted = Some("点击搜索".into());
            updates.send_replace(View {
                phase: Phase::Approval,
                approval: Some(7),
                ..View::idle("Search")
            });
            assert!(controls.update());
            Self {
                controls,
                cancel,
                approvals,
                updates,
            }
        }

        fn click(&mut self) {
            self.controls.action(APPROVE, "点击搜索".into());
        }
    }

    #[tokio::test]
    async fn first_frame_is_visible_and_waiting_only_reflows_once_per_second() {
        let mut f = Fixture::pending();
        let t = Instant::now();
        f.controls.started = t;
        f.controls.view = View::busy(Phase::Analyzing);
        let initial = f.controls.view.message.clone();
        assert!(!initial.is_empty());
        assert_eq!(caption_lines(&f.controls.view), 1);
        f.updates.send_replace(View::busy(Phase::Waiting));
        assert!(!f.controls.update_at(t));
        assert_eq!(f.controls.view.message, initial);
        assert_eq!(f.controls.spinner(true), Some(0));
        let updates: Vec<_> = (1..=3000)
            .filter(|ms| f.controls.update_at(t + Duration::from_millis(*ms)))
            .collect();
        assert_eq!(updates, [360, 1000, 2000, 3000]);
        assert_eq!(f.controls.view.message, Phase::Waiting.label(3));
        assert_eq!(caption_lines(&f.controls.view), 1);
        f.updates.send_replace(View::idle("Finished"));
        assert!(f.controls.update_at(t + Duration::from_millis(3001)));
        assert_eq!(f.controls.spinner(false), None);
        assert!(!f.controls.update_at(t + Duration::from_secs(6)));
        assert_eq!(f.controls.view.message, "Finished");
    }

    #[tokio::test]
    async fn verifying_does_not_count_approval_time_or_restart_on_ack() {
        let mut f = Fixture::pending();
        f.controls.started = Instant::now() - Duration::from_secs(8);
        f.controls.phase_since = f.controls.started;
        f.click();
        let now = Instant::now();
        assert!(!f.controls.update_at(now));
        assert_eq!(f.controls.view.message, Phase::Checking.label(0));
        assert!(f.controls.update_at(now + Duration::from_secs(1)));
        f.updates.send_replace(View::busy(Phase::Checking));
        assert!(!f.controls.update_at(now + Duration::from_millis(1200)));
        assert_eq!(f.controls.view.message, Phase::Checking.label(1));
    }

    #[tokio::test]
    async fn approval_interrupts_loading_and_stop_cannot_restart_it() {
        let mut f = Fixture::pending();
        f.controls.view = View::busy(Phase::Analyzing);
        f.updates.send_replace(View::busy(Phase::Waiting));
        f.controls.update();
        assert!(f.controls.spinner(false).is_some());
        f.updates.send_replace(View {
            phase: Phase::Approval,
            approval: Some(9),
            ..View::idle("Approve?")
        });
        assert!(f.controls.update());
        assert_eq!(f.controls.spinner(false), None);
        assert_eq!(f.controls.view.message, "Approve?");
        f.click();
        assert_eq!(f.controls.view.phase, Phase::Checking);
        assert_eq!(f.approvals.try_recv().unwrap(), 9);
        f.updates.send_replace(View::busy(Phase::Executing));
        assert!(f.controls.update());
        assert!(f.controls.spinner(false).is_some());
        f.controls.stop();
        assert_eq!(f.controls.spinner(false), None);
        f.updates.send_replace(View::busy(Phase::Settling));
        assert!(!f.controls.update());
        assert_eq!(f.controls.view.phase, Phase::Stopping);
        assert!(!f.controls.view.message.is_empty());
    }

    #[tokio::test]
    async fn only_the_displayed_action_can_be_approved_once() {
        let mut f = Fixture::pending();
        f.click();
        f.click();
        assert_eq!(f.approvals.try_recv().unwrap(), 7);
        assert!(f.approvals.try_recv().is_err());
        assert!(!f.cancel.is_cancelled());
    }

    #[tokio::test]
    async fn changed_request_invalidates_confirmation_even_without_an_edit_event() {
        let mut f = Fixture::pending();
        f.controls.action(APPROVE, "点击保存".into());
        assert!(f.cancel.is_cancelled());
        assert!(f.approvals.try_recv().is_err());
    }

    #[tokio::test]
    async fn edit_then_undo_and_a_late_proposal_cannot_revive_a_stopped_turn() {
        let mut f = Fixture::pending();
        f.controls.stop();
        assert!(f.cancel.is_cancelled());
        f.updates.send_replace(View {
            phase: Phase::Approval,
            approval: Some(8),
            ..View::idle("Save")
        });
        assert!(!f.controls.update());
        f.click();
        assert_eq!(f.controls.view.approval, None);
        assert!(f.approvals.try_recv().is_err());
        f.updates.send_replace(View::idle(""));
        assert!(f.controls.update());
        assert!(!f.controls.view.running());
    }
}
