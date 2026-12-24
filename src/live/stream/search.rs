//! Classify a windowless command before the search terms arrive. Only the
//! validated final result can reach browser preview or confirmation.
use crate::live::{planning::SEARCH_SCOPE, Action, ModelClient};
use anyhow::{bail, ensure, Context, Result};
use nova::search::SearchEngine;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;

const FORMAT: &str = r#"Emit compact JSON lines. First emit the intent, then a newline. Use exactly one of these formats:
Public lookup (omit engine unless explicitly requested):
{"intent":"search","engine":"bing"}
{"query":"Rust & C++"}
Missing detail:
{"intent":"clarify"}
{"question":"Which city?"}
For an explicit instruction to operate controls in the current app, emit only {"intent":"window"}. No window has been selected. Never search for the instruction itself.
For stop emit only {"intent":"stop"}."#;

#[derive(Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case", deny_unknown_fields)]
enum Intent {
    Search { engine: Option<SearchEngine> },
    Clarify {},
    Window {},
    Stop {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    question: String,
}

async fn read<T: serde::de::DeserializeOwned>(lines: &mut mpsc::Receiver<String>) -> Result<T> {
    let line = lines.recv().await.context("incomplete streamed intent")?;
    serde_json::from_str(&line).map_err(|_| anyhow::anyhow!("invalid streamed intent"))
}

async fn interpret(
    mut lines: mpsc::Receiver<String>,
    progress: impl FnOnce(&str),
) -> Result<Action> {
    let action = match read(&mut lines).await? {
        Intent::Search { engine } => {
            progress("Public search requested. Checking search terms…");
            let Query { query } = read(&mut lines).await?;
            Action::Search { engine, query }
        }
        Intent::Clarify {} => {
            progress("Missing a detail. Checking the question…");
            let Question { question } = read(&mut lines).await?;
            Action::Clarify { question }
        }
        Intent::Window {} => {
            bail!("Select the target window with --window to operate its controls.")
        }
        Intent::Stop {} => Action::Stop {},
    };
    ensure!(
        lines.recv().await.is_none(),
        "unexpected extra streamed decision"
    );
    Ok(action)
}

impl ModelClient {
    pub(in crate::live) async fn stream_search(&self, goal: &str) -> Result<Action> {
        let prompt = format!("{SEARCH_SCOPE}\n{FORMAT}");
        let (tx, lines) = mpsc::channel(2);
        let start = std::time::Instant::now();
        let ((), action) = tokio::try_join!(
            biased;
            self.stream_lines(&prompt, json!(goal), tx),
            interpret(lines, |message| eprintln!("{message} ({} ms)", start.elapsed().as_millis())),
        )?;
        Ok(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn intent_progress_precedes_query_but_proposal_waits_for_end() {
        let (tx, rx) = mpsc::channel(2);
        let (progress, seen) = tokio::sync::oneshot::channel();
        let decision = tokio::spawn(interpret(rx, |_| progress.send(()).unwrap()));
        tx.send(r#"{"intent":"search"}"#.into()).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), seen)
            .await
            .unwrap()
            .unwrap();
        tx.send(r#"{"query":"天气"}"#.into()).await.unwrap();
        tokio::task::yield_now().await;
        assert!(!decision.is_finished());
        drop(tx);
        assert_eq!(
            decision.await.unwrap().unwrap(),
            Action::Search {
                engine: None,
                query: "天气".into()
            }
        );
    }
}
