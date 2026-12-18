//! Browser actions are independent of the foreground window. The model may
//! propose a search, but never a URL, executable, or approval.
use super::{tr, zh, Turn};
use crate::live;
use anyhow::{ensure, Result};
use nova::search::SearchEngine;

pub(super) const DESKTOP: &str = "[[NOVA_DESKTOP]]";
pub(super) const SEARCH: &str = "[[NOVA_SEARCH]]";

pub(super) fn is_control_message(text: &str) -> bool {
    let text = text.trim();
    [DESKTOP, SEARCH]
        .iter()
        .any(|tag| tag.starts_with(text) || text.starts_with(tag))
}

// Match only a complete direct request. Neither model output nor free-form
// arguments may select a program, URL, or shell command.
pub(super) fn open_chrome_request(goal: &str) -> bool {
    let goal = goal
        .trim()
        .trim_end_matches(['。', '.', '!', '！'])
        .to_ascii_lowercase();
    [
        "打开",
        "请打开",
        "启动",
        "请启动",
        "open ",
        "launch ",
        "please open ",
    ]
    .iter()
    .filter_map(|verb| goal.strip_prefix(verb))
    .any(|name| matches!(name.trim(), "chrome" | "google chrome" | "谷歌浏览器"))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    engine: Option<SearchEngine>,
    query: String,
}

fn parse_search(goal: &str, payload: &str) -> Result<(SearchEngine, String)> {
    let Proposal { engine, query } = serde_json::from_str(payload)?;
    // Do not publish a generated answer, extra context, or a rewritten query.
    ensure!(
        goal.contains(&query),
        "search terms must come from the request"
    );
    let engine = live::resolve_search(None, engine, &query)?;
    Ok((engine, query))
}

impl Turn {
    pub(super) async fn open_chrome(&mut self) -> Result<String> {
        self.confirm(
            tr(
                "Open or focus Google Chrome?",
                "打开或切换到 Google Chrome？",
            )
            .into(),
        )
        .await?;
        let cancel = self.cancel.clone();
        let result = tokio::task::spawn_blocking(move || {
            ensure!(!cancel.is_cancelled(), "cancelled");
            let name = if cfg!(windows) {
                "chrome.exe"
            } else {
                "Google Chrome"
            };
            nova::tools::application::open_application(name).map_err(anyhow::Error::from)
        })
        .await?;
        Ok(if result.is_ok() {
            tr(
                "Asked the system to open Google Chrome.",
                "已请求系统打开 Google Chrome。",
            )
        } else {
            tr(
                "Could not launch Google Chrome. Check that it is installed.",
                "系统未能启动 Google Chrome，请检查是否已安装。",
            )
        }
        .into())
    }

    pub(super) async fn search(&mut self, goal: &str, payload: &str) -> Result<String> {
        let Ok((engine, query)) = parse_search(goal, payload) else {
            return Ok(tr(
                "I couldn’t verify the search. Specify Google, Baidu or Bing and the exact terms.",
                "没能核实搜索请求。请写明搜索词，并指定百度、Google 或 Bing。",
            )
            .into());
        };
        let name = match engine {
            SearchEngine::Google => "Google",
            SearchEngine::Baidu => tr("Baidu", "百度"),
            SearchEngine::Bing => "Bing",
        };
        self.confirm(if zh() {
            format!("在 Chrome 中用{name}搜索“{query}”？\n搜索可能会保存在浏览记录中。")
        } else {
            format!("Search {name} in Chrome for “{query}”?\nThis may appear in browser history.")
        })
        .await?;
        let cancel = self.cancel.clone();
        let result = tokio::task::spawn_blocking(move || {
            ensure!(!cancel.is_cancelled(), "cancelled");
            nova::search::open_chrome(engine, &query)
        })
        .await?;
        Ok(if result.is_err() {
            tr(
                "Couldn’t confirm that Chrome opened the search. Check Chrome before retrying.",
                "没能确认 Chrome 是否打开了搜索页，请先查看浏览器再重试。",
            )
            .into()
        } else if zh() {
            format!("已将{name}搜索交给 Chrome。")
        } else {
            format!("Sent the {name} search to Chrome.")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::View;
    use tokio::sync::{mpsc, watch};
    use tokio_util::sync::CancellationToken;

    #[test]
    fn hide_control_messages_even_while_streaming() {
        for tag in [DESKTOP, SEARCH] {
            for i in 1..=tag.len() {
                assert!(is_control_message(&tag[..i]));
            }
        }
        assert!(is_control_message(" [[NOVA_SEARCH]]{\"query\":"));
        assert!(!is_control_message("连接正常"));
        assert!(!is_control_message("Here is [[NOVA_DESKTOP]]"));
    }

    #[test]
    fn browser_search_is_bounded_to_the_requested_terms_and_known_engines() {
        let goal = "Open Chrome and search Bing for Rust & C++";
        let (engine, query) =
            parse_search(goal, r#"{"engine":"bing","query":"Rust & C++"}"#).unwrap();
        assert_eq!(engine, SearchEngine::Bing);
        assert_eq!(query, "Rust & C++");
        for bad in [
            r#"{"query":"Rust & C++","url":"https://other.test"}"#,
            r#"{"engine":"other","query":"Rust"}"#,
            r#"{"query":"secret"}"#,
            r#"{"query":"Rust","query":"C++"}"#,
            r#"{"query":""}"#,
            r#"{"query":" Rust "}"#,
            r#"{"query":"Rust"} extra"#,
        ] {
            assert!(parse_search(goal, bad).is_err());
        }
        assert!(parse_search("search a\nb", r#"{"query":"a\nb"}"#).is_err());
    }

    #[tokio::test]
    async fn compound_chrome_request_displays_search_before_any_dispatch() {
        let (out, mut views) = watch::channel(View::idle(""));
        let (_tx, approvals) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        let mut turn = Turn {
            out,
            approvals,
            cancel: cancel.clone(),
        };
        let task = tokio::spawn(async move {
            turn.search(
                "打开 Chrome, 然后搜索杭州天气",
                r#"{"query":"杭州天气","engine":"baidu"}"#,
            )
            .await
        });
        views.changed().await.unwrap();
        let proposal = views.borrow().clone();
        assert!(proposal.approval.is_some());
        assert!(proposal.message.contains("Chrome"));
        assert!(proposal.message.contains("杭州天气"));
        assert!(proposal.message.contains(tr("Baidu", "百度")));
        cancel.cancel();
        assert!(task.await.unwrap().is_err());
    }
}
