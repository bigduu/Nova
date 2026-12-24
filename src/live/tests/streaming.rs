use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const FIRST: &str = r#"{"press":[1,2,1]}"#;
const LAST: &str = r#"{"press":[2,2,2]}"#;

fn chunk(content: &str, stop: bool) -> String {
    let reason = stop.then_some("stop");
    let data = json!({"model":format!("magpie/{MODEL}"), "choices":[{"index":0,
        "delta":{"content":content},"finish_reason":reason}]});
    format!("data: {data}\n\n")
}

// The server cannot finish until Fake::apply acknowledges the first input.
// No sleep or timing threshold can turn a buffered implementation green.
async fn gated_host(notify: Arc<tokio::sync::Notify>, suffix: &'static str) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        for _ in 0..3 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(stream);
            let mut request_line = String::new();
            io.read_line(&mut request_line).await.unwrap();
            let mut size = 0;
            loop {
                let mut line = String::new();
                assert!(io.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                    size = n.trim().parse::<usize>().unwrap();
                }
            }
            let mut body = vec![0; size];
            io.read_exact(&mut body).await.unwrap();
            let socket = io.get_mut();
            if request_line.starts_with("GET ") {
                let id = format!("magpie/{MODEL}");
                let data = match request_line.split_whitespace().nth(1) {
                    Some("/api/v1/execute/defaults") => json!({"provider":"magpie","model":MODEL}),
                    Some("/openai/v1/models") => {
                        json!({"bamboo_vision_model":id,"data":[{"id":id,"owned_by":"magpie"}]})
                    }
                    _ => panic!("Unexpected discovery path"),
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{data}").as_bytes()).await.unwrap();
                continue;
            }
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["stream"], true);
            assert!(request["messages"][1]["content"].is_string());
            socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\n\r\n").await.unwrap();
            socket
                .write_all(chunk(&format!("{FIRST}\n"), false).as_bytes())
                .await
                .unwrap();
            notify.notified().await;
            socket
                .write_all(chunk(suffix, true).as_bytes())
                .await
                .unwrap();
            socket.write_all(b"data: [DONE]\n\n").await.unwrap();
        }
    });
    port
}

#[tokio::test]
async fn stream_executes_before_eof_rechecks_labels_and_never_repeats() {
    for (last, answers, ok, inputs) in [
        (LAST, "yes\nyes\n", true, 2),
        (LAST, "yes\nno\n", false, 1),
        (FIRST, "yes\nyes\n", false, 1),
        ("", "yes\nyes\n", false, 1),
        (VISION, "yes\nyes\n", false, 1),
        (r#"{"press":[2,2,1]}"#, "yes\nyes\n", false, 1),
    ] {
        let signal = Arc::new(tokio::sync::Notify::new());
        let port = gated_host(signal.clone(), last).await;
        let mut window = Fake {
            first_press: Some(signal),
            ..Fake::default()
        };
        let opts = Options {
            port: Some(port),
            stream: true,
            max_steps: 2,
            expect: Some("Success".into()),
            ..options()
        };
        let result = tokio::time::timeout(
            Duration::from_secs(4),
            session(&opts, &mut window, answers.as_bytes()),
        )
        .await
        .expect("first step was buffered");
        assert_eq!(result.is_ok(), ok, "{result:?}");
        assert_eq!(window.inputs, inputs);
    }
}

#[tokio::test]
async fn streamed_decisions_require_valid_scope_and_approval() {
    for (reply, ok) in [
        (r#"{"press":[1,1,1]}"#, true),
        (r#"{"press":[1,1,2]}"#, false),
        (r#"{"press":[1,1,1],"x":20}"#, false),
        (FIRST, false),
        (LAST, false),
        (CLICK, false),
        ("[1]", false),
        ("{\"action\":\"vision\"}\n{\"action\":\"vision\"}", false),
    ] {
        let (port, requests) = host(vec![reply]).await;
        let mut window = Fake::default();
        let opts = Options {
            port: Some(port),
            stream: true,
            execute: false,
            ..options()
        };
        let result = session(&opts, &mut window, &b"yes\n"[..]).await;
        assert_eq!(result.is_ok(), ok, "{reply} {result:?}");
        assert_eq!((window.inputs, window.observations), (0, 0));
        assert_eq!(requests.lock().unwrap().len(), 1);
    }
    let (port, requests) = host(vec![VISION, CLICK]).await;
    let opts = Options {
        port: Some(port),
        stream: true,
        ..options()
    };
    let mut window = Fake::default();
    assert!(session(&opts, &mut window, &b"no\n"[..]).await.is_err());
    assert_eq!(window.inputs, 0);
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["stream"], true);
    assert_eq!(calls[1]["stream"], false);
    assert_eq!(calls[1]["bamboo_require_vision"], true);
}

#[test]
fn new_flags_never_implicitly_enable_remote_access_or_memory() {
    use clap::Parser;
    let cli = |args: &[&str]| {
        crate::Cli::try_parse_from(
            ["nova", "live", "--window", "Demo"]
                .into_iter()
                .chain(args.iter().copied())
                .chain(["goal"]),
        )
    };
    assert!(cli(&["--stream"]).is_ok());
    assert!(cli(&["--match", "--shared", "--prewarm"]).is_ok());
    assert!(cli(&[
        "--jiandu",
        "exe",
        "--routines-dir",
        "dir",
        "--expect",
        "Done",
        "--local-only"
    ])
    .is_ok());
    for flags in [
        &["--stream", "--local-only"][..],
        &["--stream", "--match"],
        &["--stream", "--vision"],
        &["--prewarm"],
        &["--similar-routines"],
        &["--match", "--prewarm"],
        &["--routines-dir", "dir"],
        &["--jiandu", "exe"],
        &["--jiandu", "exe", "--routines-dir", "dir"],
    ] {
        assert!(cli(flags).is_err(), "{flags:?}");
    }
}

#[tokio::test]
async fn capture_starts_before_the_future_button_line_arrives() {
    // This server waits for the next observation, not just the first click.
    // A serial receive-then-capture loop deadlocks here. Finish isn't visible
    // on page one and only enters the table via the user's quoted label.
    let signal = Arc::new(tokio::sync::Notify::new());
    let port = gated_host(signal.clone(), LAST).await;
    let opts = Options {
        goal: "Please press Next, then press “Finish” on page two".into(),
        max_steps: 2,
        port: Some(port),
        stream: true,
        expect: Some("Success".into()),
        ..options()
    };
    let mut window = Fake {
        after_press_frame: Some(signal),
        ..Fake::default()
    };
    tokio::time::timeout(
        Duration::from_secs(4),
        session(&opts, &mut window, &b"yes\nyes\n"[..]),
    )
    .await
    .expect("capture waited for the rest of the stream")
    .unwrap();
    assert_eq!((window.inputs, window.observations), (2, 4));
}

#[tokio::test]
async fn later_names_cannot_be_first_invented_or_missing_at_dispatch() {
    const PLAN: &str = "{\"press\":[1,2,1]}\n{\"press\":[2,2,2]}";
    for (goal, reply, inputs) in [
        ("Next followed by \"Finish\"", r#"{"press":[1,1,2]}"#, 0),
        ("Next followed by Finish", PLAN, 0),
        ("Next followed by \"Finish“", PLAN, 0),
        ("Next followed by \"Absent\"", PLAN, 1),
    ] {
        let (port, requests) = host(vec![reply]).await;
        let opts = Options {
            port: Some(port),
            goal: goal.into(),
            stream: true,
            max_steps: 2,
            ..options()
        };
        let mut window = Fake::default();
        assert!(session(&opts, &mut window, &b"yes\nyes\n"[..])
            .await
            .is_err());
        assert_eq!(window.inputs, inputs);
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let payload: Value =
            serde_json::from_str(calls[0]["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(payload["buttons"], json!({"1":"Next"}));
        if inputs == 1 {
            assert_eq!(payload["later_buttons"], json!({"2":"Absent"}));
        }
    }
}

#[test]
fn early_capture_requires_a_verified_transition() {
    let snapshot = |names: &[&str]| Controls {
        complete: true,
        buttons: names.iter().map(|s| (s.to_string(), 4, 8)).collect(),
        expected_visible: false,
        #[cfg(target_os = "macos")]
        scene: None,
    };
    let before = snapshot(&["Next"]);
    let after = snapshot(&["Finish"]);
    assert!(after.next_ready(&before, "Next", "Finish"));
    let both = snapshot(&["Next", "Finish"]);
    assert!(!both.next_ready(&both, "Next", "Finish"));
    assert!(after.next_ready(&both, "Next", "Finish"));
    assert!(!snapshot(&["Finish", "Finish"]).next_ready(&before, "Next", "Finish"));
    assert!(!before.next_ready(&before, "Next", "Next"));
    assert!(!Controls {
        complete: false,
        ..after
    }
    .next_ready(&before, "Next", "Finish"));
}

#[test]
fn local_targets_are_short_verbatim_labels_and_never_weaken_quotes() {
    for goal in [
        "点击搜索",
        "请点击安排会议",
        "Press Search",
        "click create meeting",
    ] {
        assert!(Target::simple(goal).is_some(), "{goal}");
    }
    for goal in [
        "不要点击搜索",
        "点击搜索然后点击完成",
        "点击“搜索”",
        "click Search if online",
        "click Save and exit",
        "press X\nsubmit",
        "click A then click B",
        "click not now",
    ] {
        assert!(Target::simple(goal).is_none(), "{goal}");
    }
    for (goal, text) in [
        ("点击搜索", "发送"),
        ("Please disconnect", "connect"),
        ("unsubscribe", "subscribe"),
        ("StartDemo", "Start"),
        ("取消订阅", "订阅"),
        ("按保存", "保存"),
    ] {
        assert_eq!(Target::from_request(goal, text).is_ok(), goal == "按保存");
    }
    assert!(Target::from_request("点击“搜索”", "搜索").is_err());
}

#[tokio::test]
async fn a_stream_can_only_request_local_matching_for_user_supplied_targets() {
    for (raw, goal, ok) in [
        (r#"{"match":[1,1,"搜索"]}"#, Some("请先按搜索"), true),
        (r#"{"match":[1,1,"搜索"]}"#, None, false),
        (r#"{"match":[1,1,"提交"]}"#, Some("请先按搜索"), false),
        (r#"{"match":[1,1,"搜索"]}"#, Some("请先按“搜索”"), false),
        (r#"{"match":[1,1,"搜索"],"x":5}"#, Some("搜索"), false),
        (r#"{"match":[1,1,"搜索"]}"#, Some("搜索"), true),
    ] {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let (out, mut targets) = tokio::sync::mpsc::channel(1);
        tx.send(raw.to_owned()).await.unwrap();
        drop(tx);
        let result = super::super::stream::Feed::parse(rx, out, &[], 0, 1, goal).await;
        assert_eq!(result.is_ok(), ok, "{result:?}");
        assert_eq!(
            targets.recv().await,
            ok.then(|| (Target::Match("搜索".into()), true))
        );
    }
}

#[tokio::test]
#[ignore = "requires the pinned MiniLM pack under ~/.bamboo"]
async fn simple_requests_skip_the_llm_and_streamed_hints_resolve_on_the_new_page() {
    let (port, calls) = host(vec![]).await;
    let mut opts = Options {
        stream: true,
        goal: "点击下一步".into(),
        port: Some(port),
        max_steps: 2,
        ..options()
    };
    let mut window = Fake::default();
    session(&opts, &mut window, &b"yes\n"[..]).await.unwrap();
    assert_eq!(window.inputs, 1);
    assert!(calls.lock().unwrap().is_empty());

    const PLAN: &str = "{\"match\":[1,2,\"下一步\"]}\n{\"match\":[2,2,\"完成\"]}";
    let (port, calls) = host(vec![PLAN]).await;
    opts.port = Some(port);
    opts.goal = "先按下一步，再按完成".into();
    opts.expect = Some("Success".into());
    let mut window = Fake::default();
    session(&opts, &mut window, &b"yes\nyes\n"[..])
        .await
        .unwrap();
    assert_eq!(window.inputs, 2);
    let requests = calls.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["stream"], true);
    let content: Value =
        serde_json::from_str(requests[0]["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(content["local_match"], true);
    assert_eq!(content["buttons"], json!({"1":"Next"}));
}

#[tokio::test]
async fn windowless_stream_pins_bamboo_and_only_accepts_one_public_lookup() {
    use crate::{Cli, Commands};
    use clap::Parser;
    const SEARCH: &str = "{\"intent\":\"search\",\"engine\":\"bing\"}\n{\"query\":\"Rust & C++\"}";
    let (port, calls) = host(vec![
        SEARCH,
        "{\"intent\":\"clarify\"}\n{\"question\":\"哪个城市？\"}",
        r#"{"intent":"window"}"#,
        r#"{"intent":"stop"}"#,
        r#"{"intent":"search"}"#,
        "{\"intent\":\"search\"}\n{\"query\":\"one\",\"url\":\"bad\"}",
        "{\"intent\":\"search\"}\n{\"query\":\"one\"}\n{\"query\":\"two\"}",
        "{\"intent\":\"clarify\"}\n{\"query\":\"one\"}",
        "{\"intent\":\"search\"}\n{\"query\":\"bad\\nquery\"}",
        SEARCH,
    ])
    .await;
    let goal = "用必应帮我查查 Rust & C++";
    let Some(Commands::Live {
        task: Some(mut opts),
    }) = Cli::try_parse_from([
        "nova",
        "live",
        "--stream",
        "--port",
        &port.to_string(),
        "--model",
        MODEL,
        goal,
    ])
    .unwrap()
    .command
    else {
        panic!()
    };
    assert!(!opts.execute);
    assert_eq!(
        search_query(&opts).await.unwrap(),
        (SearchEngine::Bing, "Rust & C++".into())
    );
    for expected in ["哪个城市？", "--window", "No clear search"] {
        assert!(search_query(&opts)
            .await
            .unwrap_err()
            .to_string()
            .contains(expected));
    }
    for _ in 0..5 {
        assert!(search_query(&opts).await.is_err());
    }
    opts.engine = Some(SearchEngine::Google);
    assert!(search_query(&opts)
        .await
        .unwrap_err()
        .to_string()
        .contains("conflicts"));
    assert!(Cli::try_parse_from(["nova", "live", "--stream", "--search", "test"]).is_err());
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 10);
    for body in calls.iter() {
        assert_eq!(body["model"], format!("magpie/{MODEL}"));
        assert_eq!(body["stream"], true);
        assert_eq!(body["reasoning_effort"], "none");
        assert_eq!(body["messages"][1], json!({"role":"user","content":goal}));
        assert!(body.get("tools").is_none() && body.get("bamboo_require_vision").is_none());
    }
}

#[tokio::test]
async fn clarification_only_names_visible_candidates_after_the_complete_stream() {
    use super::super::stream::Clarification;
    for (reply, valid) in [
        (r#"{"clarify":[1,2]}"#, true),
        (r#"{"clarify":[0,2]}"#, false),
        (r#"{"clarify":[1,1]}"#, false),
        (r#"{"clarify":[1,3]}"#, false),
        (r#"{"clarify":[1,2],"question":"invented"}"#, false),
        ("{\"clarify\":[1,2]}\n{\"press\":[1,1,2]}", false),
        ("{\"action\":\"vision\"}\n{\"clarify\":[1,2]}", false),
    ] {
        let (port, calls) = host(vec![reply]).await;
        let opts = Options {
            port: Some(port),
            stream: true,
            goal: "帮我导出，接着按“Finish”".into(),
            ..options()
        };
        let model = ModelClient::connect(port, None).await.unwrap();
        let buttons = ["Export PDF", "Export CSV"];
        let err = Plan::streamed(&model, &opts, &buttons, &Controls::default())
            .await
            .err()
            .unwrap();
        assert_eq!(err.is::<Clarification>(), valid, "{reply} {err}");
        if valid {
            assert!(buttons.iter().all(|name| err.to_string().contains(name)));
        }
        assert_eq!(calls.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
#[ignore = "sends synthetic command text and button labels to Bamboo DeepSeek Flash on NOVA_TEST_BAMBOO_PORT"]
async fn bamboo_deepseek_live_stream_resolves_semantics_without_desktop_access() {
    let port = std::env::var("NOVA_TEST_BAMBOO_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let model = ModelClient::connect(port, Some("remote-magpie/auto/deepseek-flash"))
        .await
        .unwrap();
    let preview = |goal: &str| Options {
        goal: goal.into(),
        port: Some(port),
        stream: true,
        execute: false,
        max_steps: 4,
        ..options()
    };
    let controls = Controls {
        complete: true,
        buttons: ["Next", "Cancel", "Finish", "Previous"]
            .into_iter()
            .map(|s| (s.into(), 0, 0))
            .collect(),
        ..Controls::default()
    };
    let plan = Plan::streamed(
        &model,
        &preview("先到下一页，再结束向导"),
        &controls.labels(),
        &controls,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        plan.pending.into_iter().collect::<Vec<_>>(),
        [Target::Exact("Next".into()), Target::Exact("Finish".into())]
    );
    let err = Plan::streamed(
        &model,
        &preview("帮我选一下导出"),
        &["Export PDF", "Export CSV"],
        &controls,
    )
    .await
    .err()
    .unwrap();
    assert!(err.is::<super::super::stream::Clarification>(), "{err}");
    assert!(matches!(
        model.stream_search("不要搜索天气").await.unwrap(),
        Action::Stop {}
    ));
    assert!(matches!(
        model.stream_search("帮我查查明天天气").await.unwrap(),
        Action::Clarify { .. }
    ));
    assert!(
        matches!(model.stream_search("用必应帮我查一下 Rust 异步编程").await.unwrap(), Action::Search {engine: Some(SearchEngine::Bing),query} if query.contains("Rust"))
    );
}
