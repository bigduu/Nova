//! Public search and Chrome launch are single user commands. Neither the
//! foreground window nor a model can choose a URL or executable.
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

fn strip<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes
        .iter()
        .find_map(|p| text.strip_prefix(p))
        .map(str::trim_start)
}

fn command(text: &str) -> &str {
    text.trim()
        .trim_end_matches(['。', '.', '!', '！'])
        .trim_end()
}

fn after_chrome(text: &str) -> Option<&str> {
    let verb = strip(text, &["请", "please "]).unwrap_or(text);
    let app = strip(verb, &["打开", "启动", "open ", "launch "])?;
    strip(app, &["google chrome", "chrome", "谷歌浏览器"])
}

pub(crate) fn open_chrome_request(goal: &str) -> bool {
    after_chrome(&command(goal).to_ascii_lowercase()) == Some("")
}

#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proposal {
    engine: Option<SearchEngine>,
    query: String,
}

const ENGINES: [(&str, SearchEngine); 6] = [
    ("google", SearchEngine::Google),
    ("谷歌", SearchEngine::Google),
    ("baidu", SearchEngine::Baidu),
    ("百度", SearchEngine::Baidu),
    ("bing", SearchEngine::Bing),
    ("必应", SearchEngine::Bing),
];

/// Parse the command grammar, never the subject matter. Only the suffix is
/// search data. Preserve its spelling, including case and internal spaces.
pub(super) fn direct_search(goal: &str) -> Option<Proposal> {
    search_command(goal, false)
}

fn search_command(goal: &str, conversational: bool) -> Option<Proposal> {
    let original = command(goal);
    let lower = original.to_ascii_lowercase();
    let mut text = strip(&lower, &["请", "please "]).unwrap_or(&lower);
    if let Some(tail) = after_chrome(text) {
        let tail = tail.trim_start_matches([',', '，', '。', '.']).trim_start();
        text = strip(
            tail,
            &[
                "然后",
                "并且",
                "并",
                "再",
                "and then ",
                "then ",
                "and ",
                "to ",
            ],
        )
        .unwrap_or(tail);
    }

    let (engine, terms) = if let Some(search) = strip(text, &["search "]) {
        if let Some(terms) = strip(search, &["for "]) {
            (None, terms)
        } else if let Some((name, terms)) = search.split_once(" for ") {
            let (_, engine) = ENGINES.iter().find(|(key, _)| *key == name)?;
            (Some(*engine), terms.trim_start())
        } else {
            (None, search)
        }
    } else {
        let mut engine = None;
        if let Some(named) = strip(text, &["用", "使用", "在"]) {
            let (key, value) = ENGINES.iter().find(|(key, _)| named.starts_with(key))?;
            engine = Some(*value);
            text = named[key.len()..].trim_start();
        }
        // “搜索引擎” and “搜索栏” can be nouns in an ordinary question.
        if strip(text, &["搜索引擎", "搜索栏", "搜索框", "搜索结果"]).is_some() {
            return None;
        }
        let terms = strip(text, &["搜索一下", "搜索", "搜一下"]).or_else(|| {
            if conversational {
                strip(text, &["查一下", "查一查", "查查", "搜一搜", "look up "])
            } else {
                None
            }
        })?;
        (engine, terms.trim_start_matches(['：', ':']).trim_start())
    };
    Some(Proposal {
        engine,
        query: original[original.len() - terms.len()..].to_owned(),
    })
}

// Never turn a chat answer or a model-selected substring into an automatic
// search. For conversational lead-ins the model can clarify or decline, but
// to act it must agree with the user's engine and literal search terms.
pub(super) fn parse_search(goal: &str, payload: &str) -> Option<Proposal> {
    let proposed: Proposal = serde_json::from_str(payload).ok()?;
    let goal = goal.trim_end_matches(['?', '？']).trim_end();
    let lower = goal.to_ascii_lowercase();
    let tail = strip(
        &lower,
        &[
            "请帮我",
            "帮我",
            "麻烦你",
            "能不能帮我",
            "could you ",
            "can you ",
            "would you ",
        ],
    )
    .unwrap_or(&lower);
    let request = search_command(&goal[goal.len() - tail.len()..], true)?;
    (request == proposed).then_some(request)
}

// An automatic handoff only accepts a single public query. Stop before
// dispatch for links, likely account data, or a second requested operation.
fn public_terms(terms: &str) -> bool {
    let lower = terms.to_ascii_lowercase();
    if terms.contains([
        '@', '/', '\\', ':', '：', '，', ',', ';', '；', '？', '?', '。', '=',
    ]) || terms.chars().filter(char::is_ascii_digit).count() >= 11
        || lower
            .split_once('.')
            .is_some_and(|(_, tail)| tail.starts_with(char::is_alphabetic))
    {
        return false;
    }
    let private_or_action = [
        "my", "private", "password", "token", "email", "inbox", "calendar", "then", "click",
        "send", "if", "unless",
    ];
    let phrases = [
        "我的",
        "密码",
        "密钥",
        "验证码",
        "账号",
        "邮箱",
        "日程",
        "通讯录",
        "私密",
        "身份证",
        "银行卡",
        "然后",
        "并且",
        "点击",
        "发送",
        "如果",
        "不要",
        "别搜",
        " and open ",
        " and search ",
    ];
    !lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| private_or_action.contains(&word))
        && !phrases.iter().any(|s| lower.contains(s))
}

fn invalid_search() -> String {
    tr(
        "Please give one public search request with the exact terms.",
        "请只输入一条公开网页搜索指令，并写明搜索词。",
    )
    .into()
}

pub(crate) fn launch_chrome() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        nova::search::launch_chrome()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let name = if cfg!(windows) {
            "chrome.exe"
        } else {
            "Google Chrome"
        };
        nova::tools::application::open_application(name).map_err(anyhow::Error::from)
    }
}

impl Turn {
    pub(super) async fn open_chrome(&mut self) -> Result<String> {
        self.phase(super::Phase::Executing);
        let cancel = self.cancel.clone();
        let result = tokio::task::spawn_blocking(move || {
            ensure!(!cancel.is_cancelled(), "cancelled");
            launch_chrome()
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

    pub(super) async fn search(
        &mut self,
        proposal: Option<Proposal>,
        review: bool,
    ) -> Result<String> {
        let Some(Proposal { engine, query }) = proposal.filter(|p| public_terms(&p.query)) else {
            return Ok(invalid_search());
        };
        let Ok(engine) = live::resolve_search(None, engine, &query) else {
            return Ok(invalid_search());
        };
        let name = match engine {
            SearchEngine::Google => "Google",
            SearchEngine::Baidu => tr("Baidu", "百度"),
            SearchEngine::Bing => "Bing",
        };
        if review {
            self.confirm(if zh() {
                format!("用{name}搜索「{query}」？")
            } else {
                format!("Search {name} for {query:?}?")
            })
            .await?;
        }
        self.phase(super::Phase::Executing);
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
    fn single_search_commands_preserve_case_and_engine() {
        use SearchEngine::*;
        for (goal, engine, query) in [
            ("打开 Chrome, 然后搜索杭州天气", None, "杭州天气"),
            (
                "打开 Chrome, 然后用Google搜索杭州天气",
                Some(Google),
                "杭州天气",
            ),
            (
                "打开谷歌浏览器。然后用百度搜索一下杭州天气。",
                Some(Baidu),
                "杭州天气",
            ),
            ("请用必应搜索：Rust & C++", Some(Bing), "Rust & C++"),
            (
                "Open Chrome and search Bing for Rust & C++",
                Some(Bing),
                "Rust & C++",
            ),
            (
                "Open Google Chrome, then search for Live Weather.",
                None,
                "Live Weather",
            ),
        ] {
            let p = direct_search(goal).unwrap();
            assert_eq!(p.engine, engine);
            assert_eq!(p.query, query);
            assert!(public_terms(&p.query));
        }
    }

    #[test]
    fn model_cannot_add_a_search_change_engines_or_pick_a_substring() {
        let payload = r#"{"engine":"bing","query":"Rust & C++"}"#;
        let goal = "Could you search Bing for Rust & C++";
        assert!(parse_search(goal, payload).is_some());
        for bad in [
            r#"{"query":"Rust & C++","url":"https://other.test"}"#,
            r#"{"engine":"other","query":"Rust & C++"}"#,
            r#"{"engine":"google","query":"Rust & C++"}"#,
            r#"{"engine":"bing","query":"Rust"}"#,
            r#"{"query":"Rust","query":"C++"}"#,
            r#"{"query":"Rust"} extra"#,
        ] {
            assert!(parse_search(goal, bad).is_none());
        }
        for text in [
            "Don't search Bing for Rust & C++",
            "How do I search Bing for Rust & C++",
            "Open Firefox and search Bing for Rust & C++",
            "不要打开 Chrome，然后搜索杭州天气",
            "如果打开 Chrome，然后搜索杭州天气",
            "用百度和必应搜索杭州天气",
            "搜索引擎是什么",
        ] {
            assert!(direct_search(text).is_none());
            assert!(parse_search(text, payload).is_none());
        }
    }

    #[tokio::test]
    async fn conversational_lookups_need_an_exact_model_proposal_and_user_approval() {
        let goal = "帮我用必应查一下杭州天气";
        let payload = r#"{"engine":"bing","query":"杭州天气"}"#;
        assert!(direct_search(goal).is_none());
        assert!(parse_search(goal, r#"{"query":"杭州天气"}"#).is_none());
        assert!(parse_search("不要帮我用必应查一下杭州天气", payload).is_none());
        assert!(parse_search("帮我用必应查一下杭州天气然后发邮件", payload).is_none());
        assert!(
            parse_search("Could you look up Rust & C++?", r#"{"query":"Rust & C++"}"#).is_some()
        );
        let (out, mut views) = watch::channel(View::idle(""));
        let (_tx, approvals) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        let mut turn = Turn {
            dispatched: 0,
            last_button: None,
            out,
            approvals,
            cancel: cancel.clone(),
        };
        let review = async {
            views.changed().await.unwrap();
            let view = views.borrow();
            assert!(view.approval.is_some());
            assert!(view.message.contains("杭州天气"));
            cancel.cancel();
        };
        let (result, ()) = tokio::join!(turn.search(parse_search(goal, payload), true), review);
        assert!(result.is_err());
    }

    #[test]
    fn refuse_private_terms_urls_or_extra_actions() {
        for query in [
            "我的邮箱",
            "我的日程",
            "my calendar",
            "https://other.test",
            "other.test",
            "123456789012345",
            "杭州天气然后点击第一条",
            "weather and then send it",
        ] {
            assert!(!public_terms(query));
        }
    }

    #[tokio::test]
    async fn cancelled_browser_actions_do_not_wait_for_approval_or_dispatch() {
        let (out, views) = watch::channel(View::idle(""));
        let (_tx, approvals) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut turn = Turn {
            dispatched: 0,
            last_button: None,
            out,
            approvals,
            cancel,
        };
        turn.open_chrome().await.unwrap();
        turn.search(
            direct_search("打开 Chrome, 然后用Google搜索杭州天气"),
            false,
        )
        .await
        .unwrap();
        assert!(views.borrow().approval.is_none());
    }
}
