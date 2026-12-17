//! Plans contain intent only. A semantic hint must come from the request,
//! never from the screen or a generated coordinate.
use super::{plan::valid_label, semantic, Controls, Options};
use anyhow::{ensure, Context, Result};

#[derive(Clone, PartialEq)]
pub(super) enum Target {
    Exact(String),
    Match(String),
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exact(name) => std::fmt::Debug::fmt(name, f),
            Self::Match(hint) => f.debug_tuple("Match").field(hint).finish(),
        }
    }
}

impl Target {
    pub fn text(&self) -> &str {
        match self {
            Self::Exact(name) | Self::Match(name) => name,
        }
    }

    // Quoted targets are exact. Never weaken them to a similarity lookup.
    pub fn from_request(goal: &str, text: &str) -> Result<Self> {
        ensure!(
            !goal.contains(['"', '“', '”']) && goal.contains(text) && short_label(text),
            "expected a short unquoted button label from the request"
        );
        Ok(Self::Match(text.to_owned()))
    }

    pub fn simple(goal: &str) -> Option<Self> {
        let goal = goal.trim();
        let text = [
            "点击",
            "请点击",
            "按下",
            "Click ",
            "click ",
            "Press ",
            "press ",
        ]
        .iter()
        .find_map(|prefix| goal.strip_prefix(prefix))?
        .trim();
        Self::from_request(goal, text).ok()
    }

    pub async fn resolve(self, controls: &Controls, options: &Options) -> Result<String> {
        match self {
            Self::Exact(name) => Ok(name),
            Self::Match(text) => {
                ensure!(controls.complete, "incomplete native control list");
                if controls.resolve(&text)?.is_some() {
                    return Ok(text);
                }
                let labels = controls.named_buttons();
                let shared = options.shared_port()?;
                let name = tokio::task::spawn_blocking(move || {
                    let index = semantic::select(&text, &labels, true, shared)?;
                    Ok::<_, anyhow::Error>(labels[index].clone())
                })
                .await??;
                controls
                    .resolve(&name)?
                    .context("local target disappeared")?;
                eprintln!("MiniLM proposed native button {name:?}. Verify before approving.");
                Ok(name)
            }
        }
    }
}

impl Controls {
    pub fn named_buttons(&self) -> Vec<String> {
        self.buttons
            .iter()
            .filter(|(label, _, _)| !label.trim().is_empty())
            .map(|(label, _, _)| label.clone())
            .collect()
    }
}

// Keep this fast path deliberately narrow. Multi-step language goes to the
// planner, and a model output must pass the same short-label constraints.
fn short_label(text: &str) -> bool {
    valid_label(text)
        && text.chars().count() <= 32
        && text.chars().all(|c| c.is_alphanumeric() || c == ' ')
        && text.split_whitespace().count() <= 4
        && !text.contains([
            '不', '别', '勿', '再', '若', '如', '后', '并', '或', '先', '且',
        ])
        && !text.split_whitespace().any(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "if" | "not"
                    | "never"
                    | "unless"
                    | "then"
                    | "before"
                    | "after"
                    | "and"
                    | "or"
                    | "except"
                    | "without"
                    | "until"
            )
        })
}
