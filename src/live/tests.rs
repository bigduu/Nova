use super::*;
use axum::{
    routing::{get, post},
    Json, Router,
};
use nova::display::view::ViewFrame;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const MODEL: &str = "remote-magpie/auto/dashscope.deepseek-v4.1-flash-1017";
const VISION: &str = r#"{"action":"vision"}"#;
const CLICK: &str = r#"{"action":"click","x":25,"y":10}"#;

fn options() -> Options {
    Options {
        window: Some("Test".into()),
        port: None,
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        local_model: None,
        model: None,
        stream: false,
        prewarm: false,
        similar_routines: false,
        jiandu: None,
        routines_dir: None,
        execute: true,
        expect: None,
        local_only: false,
        shared: false,
        local_match: false,
        ocr: false,
        vision: false,
        engine: None,
        search: false,
        max_steps: 1,
        goal: "Go to the next page".into(),
    }
}

#[derive(Default)]
struct Fake {
    native: bool,
    inputs: usize,
    observations: usize,
    stale: bool,
    takeover: bool,
    changed_label: bool,
    no_controls: bool,
    bad_ocr: bool,
    duplicate_ocr: bool,
    changed_scope: bool,
    first_press: Option<Arc<tokio::sync::Notify>>,
    after_press_frame: Option<Arc<tokio::sync::Notify>>,
}

impl Window for Fake {
    fn native_buttons(&self) -> bool {
        self.native
    }
    async fn activate_button(
        &mut self,
        name: &str,
        before: Controls,
        fresh: Controls,
    ) -> Result<()> {
        ensure!(
            self.native && before.buttons == fresh.buttons && fresh.resolve(name)?.is_some(),
            "button changed"
        );
        self.inputs += 1;
        Ok(())
    }

    fn routine_scope(&self) -> Option<String> {
        Some(
            if self.changed_scope && self.observations >= 2 {
                "other"
            } else {
                "fixture"
            }
            .to_owned(),
        )
    }

    async fn observe(&mut self) -> Result<Frame> {
        self.observations += 1;
        if self.inputs == 1 {
            if let Some(signal) = &self.after_press_frame {
                signal.notify_one();
            }
        }
        let changed = self.inputs > 0 || self.stale && self.observations > 1;
        Ok(Frame {
            jpeg: vec![u8::from(changed)],
            width: 100,
            height: 50,
            view: ViewFrame {
                origin: (20., 30.),
                region: (50., 25.),
                screenshot: (100., 50.),
            },
            target_pid: Some(11),
        })
    }
    async fn read_text(&self, _: &Frame) -> Result<Vec<nova::platform::OcrLine>> {
        let line = nova::platform::OcrLine {
            text: if self.changed_label && self.observations > 1 {
                "Back"
            } else {
                "Next"
            }
            .into(),
            center: (25., 10.),
            confidence: if self.bad_ocr { 0.31 } else { 0.99 },
        };
        Ok(vec![line; if self.duplicate_ocr { 2 } else { 1 }])
    }
    async fn controls(&self, _: Option<&Frame>, expected: Option<&str>) -> Controls {
        if self.no_controls {
            return Controls::default();
        }
        let mut result = Controls {
            complete: true,
            buttons: vec![(
                if self.changed_label && self.observations > 1 {
                    "Other"
                } else if self.inputs == 0 {
                    "Next"
                } else {
                    "Finish"
                }
                .to_owned(),
                25,
                10,
            )],
            expected_visible: self.inputs >= 2 && expected == Some("Success"),
            #[cfg(target_os = "macos")]
            scene: None,
        };
        if self.first_press.is_some() && self.inputs == 0 {
            result.buttons.push(("Finish".into(), 60, 15));
        }
        result
    }
    fn check_pointer(&self) -> Result<()> {
        ensure!(!self.takeover || self.observations < 2, "mouse takeover");
        Ok(())
    }
    fn apply(&mut self, _: &Frame, action: &Action, _: Option<&str>) -> Result<()> {
        assert_eq!(action, &Action::Click { x: 25, y: 10 });
        self.inputs += 1;
        if let Some(notify) = self.first_press.as_ref() {
            notify.notify_one();
        }
        Ok(())
    }
}

async fn host(replies: Vec<&'static str>) -> (u16, Arc<Mutex<Vec<Value>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let calls = requests.clone();
    let id = format!("magpie/{MODEL}");
    let catalog = json!({"bamboo_vision_model":id,"data":[{"id":id,"owned_by":"magpie"}]});
    let app=Router::new().route("/openai/v1/models",get(move || async move{Json(catalog)}))
        .route("/openai/v1/chat/completions",post(move |Json(body):Json<Value>| {
            let mut recorded = calls.lock().unwrap();
            let content=replies[recorded.len()];
            recorded.push(body);
            let result=json!({"model":id,"choices":[{"message":{"content":content},"finish_reason":"stop"}]});
            async move {Json(result)}
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, requests)
}

#[tokio::test]
async fn pinned_gateway_receives_fresh_frame_after_confirmed_action() {
    let (port, requests) = host(vec![VISION, CLICK, r#"{"action":"done"}"#]).await;
    assert!(ModelClient::connect(port, Some("other/model"))
        .await
        .is_err());
    assert!(requests.lock().unwrap().is_empty());
    let mut window = Fake::default();
    session(
        &Options {
            port: Some(port),
            ..options()
        },
        &mut window,
        &b"yes\n"[..],
    )
    .await
    .unwrap();
    assert_eq!((window.inputs, window.observations), (1, 3));
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[0]["messages"][1]["content"].is_string());
    for (i, request) in requests.iter().skip(1).enumerate() {
        assert_eq!(request["model"], format!("magpie/{MODEL}"));
        assert_eq!(request["bamboo_require_vision"], true);
        let content = &request["messages"][1]["content"];
        let task: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(request["reasoning_effort"], "none");
        assert_eq!(
            task["button_centers"],
            if i == 0 { json!([[25, 10]]) } else { json!([]) }
        );
        assert_eq!(task["verify_only"], i > 0);
        assert_eq!(task["attempts"].as_array().unwrap().len(), i);
        assert_eq!(
            content[1]["image_url"]["url"],
            format!("data:image/jpeg;base64,{}", ["AA==", "AQ=="][i])
        );
    }
}

#[tokio::test]
async fn preview_denial_takeover_and_stale_frame_cannot_inject() {
    for (preview, stale, takeover, answer) in [
        (true, false, false, "yes\n"),
        (false, false, false, ""),
        (false, false, false, "no\n"),
        (false, true, false, "yes\n"),
        (false, false, true, "yes\n"),
    ] {
        let (port, _) = host(vec![VISION, CLICK]).await;
        let mut window = Fake {
            stale,
            takeover,
            ..Default::default()
        };
        let opts = Options {
            port: Some(port),
            execute: !preview,
            ..options()
        };
        assert_eq!(
            session(&opts, &mut window, answer.as_bytes()).await.is_ok(),
            preview
        );
        assert_eq!(window.inputs, 0);
    }
}

#[tokio::test]
async fn invalid_actions_and_extra_steps_fail_closed() {
    for reply in [
        "not JSON",
        r#"{"action":"shell"}"#,
        r#"{"action":"click","x":100,"y":1}"#,
        r#"{"action":"click","x":1,"y":0,"cmd":"oops"}"#,
        r#"{"action":"type","text":"hello\n"}"#,
        r#"{"action":"scroll","x":1,"y":2,"lines":-9}"#,
        r#"{"action":"stop"}"#,
    ] {
        let (port, _) = host(vec![VISION, reply]).await;
        let mut window = Fake::default();
        assert!(session(
            &Options {
                port: Some(port),
                ..options()
            },
            &mut window,
            &b"yes\n"[..]
        )
        .await
        .is_err());
        assert_eq!(window.inputs, 0);
    }
    let (port, _) = host(vec![VISION, CLICK, CLICK]).await;
    let mut window = Fake::default();
    let error = session(
        &Options {
            port: Some(port),
            ..options()
        },
        &mut window,
        &b"yes\nyes\n"[..],
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("limit"));
    assert_eq!(window.inputs, 1);
}

#[test]
fn live_defaults_to_preview_and_cannot_share_a_transport() {
    use crate::{Cli, Commands};
    use clap::Parser;
    let args = ["nova", "live", "--window", "Demo", "next"];
    let Some(Commands::Live { task: Some(opts) }) = Cli::try_parse_from(args).unwrap().command
    else {
        panic!()
    };
    assert!(!opts.execute);
    assert_eq!(opts.model, None);
    assert_eq!(opts.port, None);
    assert!(Cli::try_parse_from(["nova", "--http", "live", "--window", "Demo", "next"]).is_err());
    assert!(Cli::try_parse_from(args.into_iter().chain(["--max-steps", "0"])).is_err());
}

#[tokio::test]
async fn named_steps_need_individual_approval_and_fresh_matching_controls() {
    let mut options = Options {
        goal: "点击“Next”，然后点击“Finish”".into(),
        local_only: true,
        expect: Some("Success".into()),
        max_steps: 2,
        ..options()
    };
    let mut fake = Fake::default();
    session(&options, &mut fake, &b"yes\nyes\n"[..])
        .await
        .unwrap();
    assert_eq!((fake.observations, fake.inputs), (4, 2));
    for (changed_label, stale, answer, inputs) in [
        (false, false, "yes\nno\n", 1),
        (true, false, "yes\n", 0),
        (false, true, "yes\n", 0),
    ] {
        let mut fake = Fake {
            changed_label,
            stale,
            ..Default::default()
        };
        assert!(session(&options, &mut fake, answer.as_bytes())
            .await
            .is_err());
        assert_eq!(fake.inputs, inputs);
    }
    options.max_steps = 1;
    let mut fake = Fake::default();
    assert!(session(&options, &mut fake, &b"yes\n"[..]).await.is_err());
    assert_eq!(fake.inputs, 0);
    options.goal = "Do not click Next".into();
    assert!(session(&options, &mut fake, &b"yes\n"[..]).await.is_err());
    assert_eq!(fake.inputs, 0);
}

#[test]
fn duplicate_and_unreliable_targets_cannot_be_queued() {
    let mut controls = Controls {
        complete: true,
        buttons: vec![("Next".into(), 2, 4), ("Next".into(), 4, 5)],
        ..Default::default()
    };
    assert!(Plan::offline("Click Next", &controls, 1).is_err());
    controls.buttons.pop();
    controls.complete = false;
    assert!(controls.resolve("Next").is_err());
    assert!(Plan::proposed(vec!["Next".into(), "Finish".into()], 1).is_err());
    assert!(Plan::proposed(vec!["Next".into(), "\n".into()], 2).is_err());
}

#[tokio::test]
async fn one_model_plan_can_complete_two_confirmed_actions_without_uploading_again() {
    let (port, requests) = host(vec![
        VISION,
        r#"{"action":"plan","buttons":["Next","Finish"]}"#,
    ])
    .await;
    let options = Options {
        port: Some(port),
        goal: "Complete the Next and Finish steps".into(),
        expect: Some("Success".into()),
        max_steps: 2,
        ..options()
    };
    let mut fake = Fake::default();
    session(&options, &mut fake, &b"yes\nyes\n"[..])
        .await
        .unwrap();
    assert_eq!(fake.inputs, 2);
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[0]["bamboo_require_vision"].is_null());
    assert_eq!(calls[1]["bamboo_require_vision"], true);
}

fn test_image(changed: bool) -> Frame {
    let mut image = image::RgbImage::new(480, 320);
    if changed {
        for y in 160..180 {
            for x in 130..160 {
                image.put_pixel(x, y, image::Rgb([255; 3]));
            }
        }
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&image)
        .unwrap();
    Frame {
        jpeg,
        width: 480,
        height: 320,
        view: ViewFrame {
            origin: (0., 0.),
            region: (480., 320.),
            screenshot: (480., 320.),
        },
        target_pid: Some(11),
    }
}

#[tokio::test]
async fn small_delta_is_verification_only_and_can_request_full_context() {
    let before = test_image(false);
    let mut after = test_image(true);
    assert!(delta::changed_region(&before, &before).is_none());
    let opts = Options {
        expect: Some("Ready".to_owned()),
        ..options()
    };
    let (port, requests) = host(vec![r#"{"action":"full"}"#, r#"{"action":"done"}"#, CLICK]).await;
    let client = ModelClient::connect(port, None).await.unwrap();
    let result = client
        .decide(
            &opts,
            &after,
            &[] as &[Action],
            &Controls::default(),
            true,
            Some(&before),
        )
        .await
        .unwrap();
    assert_eq!(result, Action::Done {});
    assert!(client
        .decide(
            &opts,
            &after,
            &[] as &[Action],
            &Controls::default(),
            true,
            Some(&before)
        )
        .await
        .is_err());
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let meta = |i: usize| {
        serde_json::from_str::<Value>(
            requests[i]["messages"][1]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(meta(0)["crop"], true);
    assert!(meta(0)["width"].as_u64().unwrap() < 480);
    assert_eq!(meta(1)["crop"], false);
    after.target_pid = Some(2);
    assert!(delta::changed_region(&before, &after).is_none());
}

#[tokio::test]
async fn free_form_search_sends_only_the_original_goal_and_accepts_a_validated_query() {
    let cases = [
        (
            "Could you look up the latest AI news for me?",
            "latest AI news",
        ),
        ("帮我查查最近的 AI 新闻", "最近的 AI 新闻"),
        ("最近のAIニュースを調べてくれますか？", "最近のAIニュース"),
        ("打开Google然后搜索Rust + 语言", "Rust + 语言"),
    ];
    let (port, requests) = host(vec![
        r#"{"action":"search","query":"latest AI news"}"#,
        r#"{"action":"search","query":"最近的 AI 新闻"}"#,
        r#"{"action":"search","query":"最近のAIニュース"}"#,
        r#"{"action":"search","query":"Rust + 语言"}"#,
    ])
    .await;
    for (goal, expected) in cases {
        let opts = Options {
            port: Some(port),
            window: None,
            goal: goal.into(),
            execute: false,
            ..options()
        };
        assert_eq!(search_query(&opts).await.unwrap().1, expected);
    }
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), cases.len());
    for ((goal, _), request) in cases.into_iter().zip(calls.iter()) {
        assert_eq!(request["model"], format!("magpie/{MODEL}"));
        assert_eq!(request["stream"], false);
        assert_eq!(request["reasoning_effort"], "none");
        assert!(request.get("tools").is_none());
        assert!(request.get("bamboo_require_vision").is_none());
        assert_eq!(request["messages"].as_array().unwrap().len(), 2);
        assert_eq!(request["messages"][0], calls[0]["messages"][0]);
        assert_eq!(
            request["messages"][1],
            json!({"role":"user","content":goal})
        );
    }
}

#[tokio::test]
async fn plans_cannot_cross_scopes_or_smuggle_a_second_action() {
    let search = r#"{"action":"search","query":"Rust"}"#;
    let (port, requests) = host(vec![
        CLICK,
        r#"{"action":"stop"}"#,
        r#"{"action":"done"}"#,
        r#"{"action":"search","query":"Rust","url":"https://example.org"}"#,
        r#"{"action":"search","query":"one\ntwo"}"#,
        r#"{"action":"search","query":"  "}"#,
        r#"{"action":"search","query":"text\u202e"}"#,
        r#"[{"action":"search","query":"x"},{"action":"click","x":0,"y":0}]"#,
        search,
    ])
    .await;
    let opts = Options {
        port: Some(port),
        window: None,
        goal: "please look up Rust".into(),
        execute: false,
        ..options()
    };
    for _ in 0..8 {
        assert!(search_query(&opts).await.is_err());
    }
    let opts = Options {
        port: Some(port),
        goal: "Go to the next page".into(),
        ..options()
    };
    let mut window = Fake::default();
    assert!(session(&opts, &mut window, &b"yes\n"[..]).await.is_err());
    assert_eq!(window.inputs, 0);
    assert_eq!(requests.lock().unwrap().len(), 9);
}

#[tokio::test]
async fn literal_search_is_model_free_and_stays_separate_from_local_windows() {
    use crate::{Cli, Commands};
    use clap::Parser;
    let Some(Commands::Live { task: Some(opts) }) =
        Cli::try_parse_from(["nova", "live", "--search", "--port", "1", "C++ & Rust 語言"])
            .unwrap()
            .command
    else {
        panic!()
    };
    assert!(!opts.execute);
    assert_eq!(search_query(&opts).await.unwrap().1, "C++ & Rust 語言");
    let mut opts = opts;
    opts.goal = "a".repeat(161);
    assert!(search_query(&opts).await.is_err());
    for flags in [
        vec!["--local-only"],
        vec!["--expect", "success"],
        vec!["--search", "--model", "m"],
        vec!["--search", "--window", "Test"],
    ] {
        assert!(
            Cli::try_parse_from(["nova", "live"].into_iter().chain(flags).chain(["test"])).is_err()
        );
    }
}

#[tokio::test]
async fn exact_commands_need_no_host_and_preview_without_capturing() {
    for goal in ["Click Next", "点击“Next”", "press Next"] {
        let mut window = Fake::default();
        let mut opts = Options {
            goal: goal.into(),
            port: Some(1),
            execute: false,
            ..options()
        };
        session(&opts, &mut window, &b""[..]).await.unwrap();
        assert_eq!((window.observations, window.inputs), (0, 0));
        opts.execute = true;
        session(&opts, &mut window, &b"yes\n"[..]).await.unwrap();
        assert_eq!((window.observations, window.inputs), (2, 1));
    }
}

#[tokio::test]
async fn native_text_and_local_plans_take_no_frames_and_require_each_approval() {
    let (port, calls) = host(vec!["[1]"]).await;
    let mut fake = Fake {
        native: true,
        ..Default::default()
    };
    let opts = Options {
        port: Some(port),
        ..options()
    };
    session(&opts, &mut fake, &b"yes\n"[..]).await.unwrap();
    assert_eq!((fake.observations, fake.inputs), (0, 1));
    assert_eq!(calls.lock().unwrap().len(), 1);
    for (answer, count) in [("yes\nyes\n", 2), ("yes\nno\n", 1), ("no\n", 0)] {
        let mut fake = Fake {
            native: true,
            ..Default::default()
        };
        let opts = Options {
            goal: "click Next then click Finish".into(),
            max_steps: 2,
            expect: Some("Success".into()),
            local_only: true,
            ..options()
        };
        let result = session(&opts, &mut fake, answer.as_bytes()).await;
        assert_eq!(result.is_ok(), count == 2);
        assert_eq!((fake.observations, fake.inputs), (0, count));
    }
}

#[tokio::test]
async fn semantic_match_uses_only_labels_and_shared_approval_guards() {
    for (preview, stale, changed_label, answer, expected_inputs) in [
        (true, false, false, "yes\n", 0),
        (false, false, false, "yes\n", 1),
        (false, true, false, "yes\n", 0),
        (false, false, true, "yes\n", 0),
        (false, false, false, "no\n", 0),
    ] {
        let (port, requests) = host(vec!["[1]"]).await;
        let mut window = Fake {
            stale,
            changed_label,
            ..Default::default()
        };
        let opts = Options {
            port: Some(port),
            goal: "次に進んでください".into(),
            window: Some("private".into()),
            execute: !preview,
            ..options()
        };
        let result = session(&opts, &mut window, answer.as_bytes()).await;
        assert_eq!(result.is_ok(), preview || expected_inputs == 1);
        assert_eq!(window.inputs, expected_inputs);
        if preview {
            assert_eq!(window.observations, 0);
        }
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0]["bamboo_require_vision"].is_null());
        assert_eq!(calls[0]["reasoning_effort"], "none");
        let body: Value =
            serde_json::from_str(calls[0]["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"goal":opts.goal,"buttons":{"1":"Next"},"max_buttons":1})
        );
    }
}

#[tokio::test]
async fn invalid_text_decisions_never_trigger_vision_or_input() {
    for reply in [
        CLICK,
        r#"{"action":"plan","buttons":["Other"]}"#,
        "[]",
        "[0]",
        "[2]",
        "[1,1]",
        "[-1]",
        r#"{"action":"plan","buttons":["Next","Next"]}"#,
        r#"{"action":"vision","click":true}"#,
        r#"{"action":"stop"}"#,
        "not JSON",
    ] {
        let (port, requests) = host(vec![reply]).await;
        let mut window = Fake::default();
        let opts = Options {
            port: Some(port),
            execute: false,
            max_steps: 2,
            goal: "Do not click Next".into(),
            ..options()
        };
        assert!(session(&opts, &mut window, &b"yes\n"[..]).await.is_err());
        assert_eq!((window.observations, window.inputs), (0, 0));
        assert_eq!(requests.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn unavailable_controls_skip_text_while_local_only_never_falls_back() {
    let (port, requests) = host(vec![CLICK]).await;
    let mut window = Fake {
        no_controls: true,
        ..Default::default()
    };
    let mut opts = Options {
        port: Some(port),
        local_only: true,
        execute: false,
        ..options()
    };
    assert!(session(&opts, &mut window, &b""[..]).await.is_err());
    assert!(requests.lock().unwrap().is_empty());
    opts.local_only = false;
    session(&opts, &mut window, &b""[..]).await.unwrap();
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["bamboo_require_vision"], true);
}

#[test]
fn engines_honor_explicit_choice_and_use_region_only_as_a_default() {
    use SearchEngine::*;
    for region in [
        "en_CN",
        "zh_CN.UTF-8",
        "zh-Hans-CN",
        "zh_CN@calendar=gregorian",
    ] {
        assert_eq!(region_default(region), Baidu);
    }
    for region in ["zh_Hant_HK", "zh_US", "zh", "en_US", ""] {
        assert_eq!(region_default(region), Google);
    }
    assert_eq!(select_engine(None, None, Some("BING")).unwrap(), Bing);
    assert_eq!(
        select_engine(Some(Bing), None, Some("baidu")).unwrap(),
        Bing
    );
    assert_eq!(
        select_engine(None, Some(Google), Some("bing")).unwrap(),
        Google
    );
    assert!(select_engine(Some(Google), Some(Bing), None).is_err());
    assert!(select_engine(None, None, Some("unknown")).is_err());
}

#[tokio::test]
async fn search_engine_is_an_allowlisted_choice_and_missing_context_stops_before_launch() {
    use crate::{Cli, Commands};
    use clap::Parser;
    let (port, _) = host(vec![
        r#"{"action":"search","engine":"bing","query":"Rust"}"#,
        r#"{"action":"search","engine":"baidu","query":"Rust"}"#,
        r#"{"action":"search","engine":"https://example.org/","query":"Rust"}"#,
        r#"{"action":"clarify","question":"哪座城市？"}"#,
        r#"{"action":"stop"}"#,
    ])
    .await;
    let mut opts = Options {
        port: Some(port),
        window: None,
        goal: "请用必应搜索 Rust".into(),
        ..options()
    };
    assert_eq!(
        search_query(&opts).await.unwrap(),
        (SearchEngine::Bing, "Rust".to_string())
    );
    opts.goal = "用百度查 Rust".into();
    assert_eq!(
        search_query(&opts).await.unwrap(),
        (SearchEngine::Baidu, "Rust".to_string())
    );
    assert!(search_query(&opts).await.is_err());
    opts.goal = "今天天气怎么样".into();
    assert!(search_query(&opts)
        .await
        .unwrap_err()
        .to_string()
        .contains("哪座城市"));
    opts.goal = "Read my calendar".into();
    assert!(search_query(&opts).await.is_err());
    let Some(Commands::Live { task: Some(opts) }) =
        Cli::try_parse_from(["nova", "live", "--engine", "Bing", "--search", "百度"])
            .unwrap()
            .command
    else {
        panic!()
    };
    assert_eq!(
        search_query(&opts).await.unwrap(),
        (SearchEngine::Bing, "百度".into())
    );
    assert!(
        Cli::try_parse_from(["nova", "live", "--engine", "bing", "--window", "App", "next"])
            .is_err()
    );
}

#[tokio::test]
async fn named_actions_can_fall_back_to_visual_verification_but_never_more_input() {
    for (local_only, reply, ok) in [
        (false, r#"{"action":"done"}"#, true),
        (false, CLICK, false),
        (true, r#"{"action":"done"}"#, false),
    ] {
        let (port, requests) = host(vec![reply]).await;
        let opts = Options {
            port: Some(port),
            goal: "Click Next".into(),
            expect: Some("Canvas status".into()),
            local_only,
            ..options()
        };
        let mut window = Fake {
            native: true,
            ..Default::default()
        };
        assert_eq!(
            session(&opts, &mut window, &b"yes\nyes\n"[..])
                .await
                .is_ok(),
            ok
        );
        assert_eq!(window.inputs, 1);
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), usize::from(!local_only));
        if !local_only {
            let task: Value = serde_json::from_str(
                calls[0]["messages"][1]["content"][0]["text"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(task["verify_only"], true);
            assert_eq!(task["attempts"].as_array().unwrap().len(), 1);
        }
    }
}

#[test]
fn text_candidates_are_bounded_unique_nonempty_and_complete() {
    let mut controls = Controls {
        complete: true,
        buttons: vec![
            ("".into(), 0, 0),
            ("OK".into(), 1, 1),
            ("OK".into(), 2, 2),
            ("Cancel".into(), 3, 3),
            ("no\n".into(), 4, 4),
        ],
        ..Default::default()
    };
    assert_eq!(controls.labels(), vec!["Cancel"]);
    controls
        .buttons
        .extend((0..80).map(|i| (i.to_string(), i, i)));
    assert_eq!(controls.labels().len(), 48);
    controls.complete = false;
    assert!(controls.labels().is_empty());
}

#[tokio::test]
async fn explicit_vision_uses_one_request_and_rechecks_selected_button() {
    for (execute, changed_label, stale, answer, ok) in [
        (false, false, false, "", true),
        (true, false, false, "no\n", false),
        (true, true, false, "yes\n", false),
        (true, false, true, "yes\n", false),
        (true, false, false, "yes\n", true),
    ] {
        let (port, requests) = host(vec![CLICK, r#"{"action":"done"}"#]).await;
        let mut window = Fake {
            changed_label,
            stale,
            ..Default::default()
        };
        let opts = Options {
            vision: true,
            execute,
            port: Some(port),
            ..options()
        };
        let result = session(&opts, &mut window, answer.as_bytes()).await;
        assert_eq!(result.is_ok(), ok);
        assert_eq!(window.inputs, usize::from(ok && execute));
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), 1 + window.inputs);
        assert!(calls
            .iter()
            .all(|call| call["bamboo_require_vision"] == true));
        let task: Value = serde_json::from_str(
            calls[0]["messages"][1]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(task["button_centers"], json!([[25, 10]]));
        assert!(task.get("buttons").is_none());
    }
}

#[test]
fn visual_centers_do_not_snap_or_resolve_ambiguous_buttons() {
    let mut controls = Controls {
        complete: true,
        buttons: vec![("Next".into(), 25, 10)],
        ..Default::default()
    };
    assert_eq!(controls.button_at(24, 10).unwrap(), None);
    assert_eq!(controls.button_at(25, 10).unwrap(), Some("Next"));
    controls.buttons.push(("Other".into(), 25, 10));
    assert!(controls.button_at(25, 10).is_err());
    controls.buttons[1] = ("Next".into(), 40, 10);
    assert!(controls.button_at(25, 10).is_err());
}

#[tokio::test]
async fn rejected_execution_never_uploads_prefetched_frame() {
    let (port, requests) = host(vec![r#"{"action":"stop"}"#]).await;
    let mut window = Fake::default();
    assert!(session(
        &Options {
            port: Some(port),
            ..options()
        },
        &mut window,
        &b"yes\n"[..]
    )
    .await
    .is_err());
    assert_eq!(window.inputs, 0);
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert!(calls[0]["messages"][1]["content"].is_string());
}

fn on_device_options(flags: &[&str]) -> Result<Options> {
    use clap::Parser;
    let cli = crate::Cli::try_parse_from(
        ["nova", "live"]
            .into_iter()
            .chain(flags.iter().copied())
            .chain(["task"]),
    )
    .unwrap();
    let Some(crate::Commands::Live {
        task: Some(mut opts),
    }) = cli.command
    else {
        unreachable!()
    };
    opts.configure_backend(Backend::OnDevice {
        model: "qwen".into(),
    })?;
    assert!(opts.local_only);
    assert_eq!(opts.shared_port()?, None);
    Ok(opts)
}

#[tokio::test]
async fn on_device_disables_shared_matching_and_remote_planning() {
    let (port, calls) = host(vec![]).await;
    let mut opts = on_device_options(&["--window", "Demo", "--stream"]).unwrap();
    opts.port = Some(port);
    let mut window = Fake::default();
    assert!(session(&opts, &mut window, tokio::io::empty())
        .await
        .is_err());
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(window.inputs, 0);
    for flags in [
        &[][..],
        &["--window", "Demo", "--match", "--shared"],
        &["--window", "Demo", "--model", MODEL],
        &["--window", "Demo", "--port", "9562"],
        &["--window", "Demo", "--vision", "--execute"],
    ] {
        assert!(on_device_options(flags).is_err());
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn on_device_model_defaults_to_preview_and_respects_explicit_offline_modes() {
    for (flags, expected) in [
        (&[][..], Some("qwen")),
        (&["--vision"], Some("qwen")),
        (&["--local-model", "dexter"], Some("dexter")),
        (&["--execute"], None),
        (&["--ocr"], None),
        (&["--match"], None),
        (&["--expect", "Done"], None),
    ] {
        let args = [&["--window", "Demo"][..], flags].concat();
        let opts = on_device_options(&args).unwrap();
        assert_eq!(opts.local_model.as_deref(), expected);
    }
}

#[test]
fn direct_vision_requires_a_window_and_respects_local_only() {
    use crate::Cli;
    use clap::Parser;
    assert!(Cli::try_parse_from(["nova", "live", "--vision", "--window", "Demo", "goal"]).is_ok());
    assert!(Cli::try_parse_from(["nova", "live", "--vision", "goal"]).is_err());
    assert!(Cli::try_parse_from([
        "nova",
        "live",
        "--vision",
        "--local-only",
        "--window",
        "Demo",
        "goal"
    ])
    .is_err());
}

#[tokio::test]
async fn target_matching_stays_local_and_honors_confirmation() {
    let (port, calls) = host(vec![]).await;
    for (ocr, no_controls) in [(false, false), (true, false), (false, true)] {
        for (execute, answer, stale, changed_label, ok) in [
            (false, "", false, false, true),
            (true, "yes\n", false, false, true),
            (true, "no\n", false, false, false),
            (true, "yes\n", true, false, false),
            (true, "yes\n", false, true, false),
        ] {
            let mut win = Fake {
                no_controls,
                stale,
                changed_label,
                ..Default::default()
            };
            let opts = Options {
                port: Some(port),
                execute,
                local_match: true,
                ocr,
                goal: "Next".into(),
                ..options()
            };
            let result = session(&opts, &mut win, answer.as_bytes()).await;
            assert_eq!(result.is_ok(), ok, "{ocr} {no_controls} {result:?}");
            assert_eq!(win.inputs, usize::from(ok && execute));
            if !execute {
                assert_eq!(win.observations, usize::from(ocr || no_controls));
            }
        }
    }
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ocr_rejects_unreliable_duplicate_and_missing_text_without_sending_images() {
    let (port, calls) = host(vec![]).await;
    for (bad_ocr, duplicate_ocr, goal) in [
        (true, false, "Next"),
        (false, true, "Next"),
        (false, false, "Back"),
    ] {
        let mut win = Fake {
            bad_ocr,
            no_controls: true,
            duplicate_ocr,
            ..Default::default()
        };
        let opts = Options {
            port: Some(port),
            ocr: true,
            goal: goal.into(),
            ..options()
        };
        assert!(session(&opts, &mut win, &b"yes\n"[..]).await.is_err());
        assert_eq!(win.inputs, 0);
    }
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn local_targets_require_a_window_and_cannot_request_cloud_vision() {
    use clap::Parser;
    for flag in ["--ocr", "--match"] {
        assert!(crate::Cli::try_parse_from(["nova", "live", flag, "Next"]).is_err());
        assert!(crate::Cli::try_parse_from([
            "nova", "live", "--window", "Demo", flag, "--vision", "Next"
        ])
        .is_err());
        assert!(crate::Cli::try_parse_from([
            "nova",
            "live",
            "--window",
            "Demo",
            flag,
            "--local-only",
            "Next"
        ])
        .is_ok());
    }
}

#[test]
fn fast_ocr_must_agree_on_unique_text_and_position() {
    let weak = nova::platform::OcrLine {
        text: "Next".into(),
        center: (25., 10.),
        confidence: 0.31,
    };
    let strong = nova::platform::OcrLine {
        confidence: 0.98,
        ..weak.clone()
    };
    let score = |fast: &[nova::platform::OcrLine]| {
        corroborate_english(vec![weak.clone()], fast)[0].confidence
    };
    assert_eq!(score(std::slice::from_ref(&strong)), 0.98);
    assert_eq!(score(&[strong.clone(), strong.clone()]), 0.31);
    assert_eq!(
        score(&[nova::platform::OcrLine {
            center: (10., 40.),
            ..strong.clone()
        }]),
        0.31
    );
    assert_eq!(
        score(&[nova::platform::OcrLine {
            text: "Back".into(),
            ..strong
        }]),
        0.31
    );
}

#[tokio::test]
async fn weak_text_only_uses_an_independently_verified_button() {
    for changed_label in [false, true] {
        let mut win = Fake {
            bad_ocr: true,
            changed_label,
            ..Default::default()
        };
        let opts = Options {
            ocr: true,
            goal: "Next".into(),
            ..options()
        };
        let result = session(&opts, &mut win, &b"yes\n"[..]).await;
        assert_eq!(result.is_ok(), !changed_label);
        assert_eq!(win.inputs, usize::from(!changed_label));
    }
}

#[test]
fn shared_requires_explicit_semantic_matching_and_allows_local_ocr() {
    use crate::Cli;
    use clap::Parser;
    let cli = |flags: &[&str]| {
        Cli::try_parse_from(
            ["nova", "live", "--window", "Demo", "--shared"]
                .into_iter()
                .chain(flags.iter().copied())
                .chain(["安排会议"]),
        )
    };
    assert!(cli(&["--match"]).is_ok());
    assert!(cli(&["--match", "--ocr"]).is_ok());
    assert!(cli(&[]).is_err());
    assert!(cli(&["--match", "--local-only"]).is_err());
    assert!(cli(&["--match", "--vision"]).is_err());
}

#[test]
fn shared_session_routes_only_semantic_requests_to_bamboo() {
    let port = Some(std::ffi::OsStr::new("8123"));
    let mut opts = options();
    assert_eq!(opts.resolve_shared_port(port, true).unwrap(), None);
    opts.local_match = true;
    assert_eq!(opts.resolve_shared_port(None, false).unwrap(), None);
    assert_eq!(opts.resolve_shared_port(None, true).unwrap(), Some(9562));
    assert_eq!(opts.resolve_shared_port(port, true).unwrap(), Some(8123));
    assert!(opts
        .resolve_shared_port(Some(std::ffi::OsStr::new("0")), true)
        .is_err());
    opts.port = Some(9562);
    assert_eq!(opts.resolve_shared_port(port, true).unwrap(), Some(9562));
    opts.local_only = true;
    assert_eq!(opts.resolve_shared_port(port, true).unwrap(), None);
}

mod jiandu;
mod streaming;
