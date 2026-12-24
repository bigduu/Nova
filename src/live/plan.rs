//! A queued step names a button. Never retain coordinates across observations.
use super::{Action, Options, Target};
use anyhow::{ensure, Context, Result};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Controls {
    #[cfg(target_os = "macos")]
    pub scene: Option<std::sync::Mutex<nova::platform::mac::elements::LiveScene>>,
    pub buttons: Vec<(String, u32, u32)>,
    pub expected_visible: bool,
    pub complete: bool,
}

impl Controls {
    #[cfg(target_os = "macos")]
    pub fn button_bounds(&self, name: &str) -> Option<nova::platform::UiBounds> {
        self.scene.as_ref()?.lock().ok()?.button_bounds(name)
    }

    /// A transition can shorten the settling delay, but only a fresh
    /// frame and fresh resolution after approval can authorize input.
    pub fn next_ready(&self, before: &Self, pressed: &str, next: &str) -> bool {
        self.complete
            && before.complete
            && pressed != next
            && matches!(self.resolve(next), Ok(Some(_)))
            && (matches!(before.resolve(next), Ok(None))
                || matches!(self.resolve(pressed), Ok(None)))
    }

    /// Only offer names that can be mapped back to one actionable control.
    /// Text planning sees just labels. Vision sees just centers plus the frame.
    pub fn candidates(&self) -> Vec<(&str, u32, u32)> {
        if !self.complete {
            return Vec::new();
        }
        self.buttons
            .iter()
            .filter(|(label, _, _)| valid_label(label) && self.resolve(label).is_ok())
            .map(|(label, x, y)| (label.as_str(), *x, *y))
            .take(48)
            .collect()
    }

    pub fn labels(&self) -> Vec<&str> {
        self.candidates()
            .into_iter()
            .map(|(name, _, _)| name)
            .collect()
    }

    // A visual click exactly on a known button also gets a name check
    // after approval. Do not snap a nearby point or reuse stale coordinates.
    pub fn button_at(&self, x: u32, y: u32) -> Result<Option<&str>> {
        let mut matches = self
            .buttons
            .iter()
            .filter(|(_, bx, by)| (*bx, *by) == (x, y));
        let Some((name, _, _)) = matches.next() else {
            return Ok(None);
        };
        ensure!(
            matches.next().is_none() && valid_label(name),
            "ambiguous visual button"
        );
        self.resolve(name)?;
        Ok(Some(name))
    }

    pub fn resolve(&self, label: &str) -> Result<Option<Action>> {
        let mut matches = self.buttons.iter().filter(|(name, _, _)| name == label);
        let Some(&(_, x, y)) = matches.next() else {
            return Ok(None);
        };
        ensure!(
            self.complete && matches.next().is_none(),
            "ambiguous button or incomplete accessibility tree"
        );
        Ok(Some(Action::Click { x, y }))
    }
}

pub(super) fn valid_label(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= 160
        && !text.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[derive(Default)]
pub(super) struct Plan {
    pub pending: VecDeque<Target>,
    pub direct: bool,
    pub feed: Option<super::stream::Feed>,
}

impl Plan {
    // Match the entire imperative, never a substring of a negated or conditional request.
    pub fn offline(goal: &str, controls: &Controls, limit: u8) -> Result<Self> {
        let goal = goal.trim();
        let labels = if let Some(text) = goal.strip_prefix("点击") {
            text.split("，然后点击").map(str::trim).collect::<Vec<_>>()
        } else if let Some(text) = goal
            .strip_prefix("click ")
            .or_else(|| goal.strip_prefix("Click "))
            .or_else(|| goal.strip_prefix("Press "))
            .or_else(|| goal.strip_prefix("press "))
        {
            text.split(" then click ").map(str::trim).collect()
        } else {
            return Ok(Self::default());
        };
        let Some(labels) = labels
            .into_iter()
            .map(|text| {
                let label = text
                    .strip_prefix('“')
                    .and_then(|s| s.strip_suffix('”'))
                    .or_else(|| text.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
                    .unwrap_or(text);
                (valid_label(label) && !label.contains(['“', '”', '"'])).then(|| label.to_owned())
            })
            .collect::<Option<VecDeque<_>>>()
        else {
            return Ok(Self::default());
        };
        if controls.resolve(&labels[0])?.is_none() {
            return Ok(Self::default());
        }
        ensure!(
            labels.len() <= usize::from(limit),
            "plan exceeds action limit"
        );
        Ok(Self {
            pending: labels.into_iter().map(Target::Exact).collect(),
            direct: true,
            feed: None,
        })
    }

    pub fn proposed(buttons: Vec<String>, remaining: usize) -> Result<Self> {
        ensure!(
            (1..=4).contains(&buttons.len())
                && buttons.len() <= remaining
                && buttons.iter().all(|s| valid_label(s)),
            "invalid button plan or action limit exceeded"
        );
        Ok(Self {
            pending: buttons.into_iter().map(Target::Exact).collect(),
            direct: false,
            feed: None,
        })
    }

    pub async fn next(
        &mut self,
        controls: &Controls,
        options: &Options,
    ) -> Result<(Action, String)> {
        let name = self
            .pending
            .pop_front()
            .context("empty plan")?
            .resolve(controls, options)
            .await?;
        let action = controls
            .resolve(&name)?
            .context("planned button missing or disabled, stopped")?;
        Ok((action, name))
    }
}
