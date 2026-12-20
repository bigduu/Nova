//! Shared native UI state. Changes to the request invalidate the entire
//! proposal, even if the user undoes the edit before clicking Approve.
use super::{zh, Command, Ui, View};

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
    stopping: bool,
    checked: Option<std::time::Instant>,
}

impl Controls {
    pub fn new(ui: Ui) -> Self {
        let view = ui.latest().unwrap_or_else(|| View {
            message: String::new(),
            running: false,
            approval: None,
        });
        Self {
            ui,
            view,
            submitted: None,
            stopping: false,
            checked: None,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn sample_wayland_window(&mut self) {
        if self.view.running {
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
        if !self.view.running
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
        let Some(view) = self.ui.latest() else {
            return false;
        };
        if !view.running {
            self.stopping = false;
            self.submitted = None;
        }
        if self.stopping {
            return false;
        }
        self.view = view;
        true
    }

    pub fn settings(&self) {
        crate::manager::open(&self.ui.handle);
    }

    pub fn stop(&mut self) {
        if self.view.running && !self.stopping {
            self.stopping = true;
            self.view.approval = None;
            self.ui.send(Command::Stop);
        }
    }

    pub fn action(&mut self, tag: usize, goal: String) {
        if self.stopping {
            return;
        }
        match tag {
            START if !self.view.running && !goal.trim().is_empty() => {
                self.submitted = Some(goal.clone());
                self.view.running = true;
                self.view.approval = None;
                self.view.message.clear();
                self.ui.send(Command::Start { goal });
            }
            APPROVE if self.view.running => {
                if self.submitted.as_ref() != Some(&goal) {
                    self.stop();
                } else if let Some(id) = self.view.approval.take() {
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
                running: true,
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
            running: true,
            approval: Some(8),
            ..View::idle("Save")
        });
        assert!(!f.controls.update());
        f.click();
        assert_eq!(f.controls.view.approval, None);
        assert!(f.approvals.try_recv().is_err());
        f.updates.send_replace(View::idle(""));
        assert!(f.controls.update());
        assert!(!f.controls.view.running);
    }
}
