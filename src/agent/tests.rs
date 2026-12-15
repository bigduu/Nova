use super::*;
use axum::{
    http::HeaderMap,
    routing::{get, post},
    Json, Router,
};
use std::sync::{Arc, Mutex};

const MODEL: &str = "magpie/remote-magpie/auto/dashscope.deepseek-v4.1-flash-1214";
const ALIAS: &str = "mcp__v1_i26ngfmbsmqbyel6bbvpymxzgv_jseatlpb6ur63nhlcoimxniw7k";
const SERVER: &str = "new-service";
#[derive(Default)]
struct Trace {
    discoveries: usize,
    plans: Vec<Value>,
    calls: Vec<Value>,
    tool_payload: Option<Value>,
}

fn call() -> Value {
    json!({"action":"call","tool":0,"arguments":{"day":"true","options":[1,false]}})
}
fn done() -> Value {
    json!({"action":"done","answer":"Room 72"})
}

async fn fixture(
    replies: Vec<Value>,
    changed: bool,
    success: bool,
) -> (Options, Arc<Mutex<Trace>>) {
    let trace = Arc::new(Mutex::new(Trace::default()));
    let discovery = trace.clone();
    let model = trace.clone();
    let invoke = trace.clone();
    let app=Router::new()
        .route("/api/v1/mcp/tools",get(move ||async move {
            let mut log=discovery.lock().unwrap();
            log.discoveries+=1;
            let description=if changed && log.discoveries>1 {"different"}else{"Read a day"};
            Json(json!({"tools":[{
                "alias":ALIAS,"original_name":"custom_agenda","server_id":SERVER,
                "description":description,"parameters":{"type":"object","properties":{"day":{"type":"string"},"options":{"type":"array"}}}
            }]}))
        }))
        .route("/openai/v1/models",get(||async{
            Json(json!({"bamboo_vision_model":MODEL,"data":[{"id":MODEL,"owned_by":"magpie"}]}))
        }))
        .route("/openai/v1/chat/completions",post(move|Json(body):Json<Value>|async move{
            assert_eq!(body["model"], MODEL);
            assert_eq!(body["reasoning_effort"], "none");
            let mut log=model.lock().unwrap();
            let content=replies[log.plans.len()].to_string();
            log.plans.push(serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap());
            Json(json!({"model":MODEL,"choices":[{"message":{"content":content},"finish_reason":"stop"}]}))
        }))
        .route("/api/v1/tools/execute",post(move|headers:HeaderMap,Json(body):Json<Value>|async move{
            assert_eq!(headers["x-bamboo-mcp-alias"],ALIAS);
            let mut trace=invoke.lock().unwrap();
            trace.calls.push(body);
            let payload=trace.tool_payload.take().unwrap_or_else(||json!({"tool_name":ALIAS,"success":success,"result":"Room 72"}));
            Json(json!({"result":payload.to_string()}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        Options {
            port,
            model: None,
            list_tools: false,
            mcp_server: Some(SERVER.into()),
            execute: true,
            max_steps: 1,
            goal: Some("明天的 meeting 在哪？".into()),
        },
        trace,
    )
}

#[tokio::test]
async fn new_service_discovered_and_confirmed_result_reaches_model() {
    let (opts, trace) = fixture(vec![call(), done()], false, true).await;
    session(&opts, &b"yes\n"[..]).await.unwrap();
    let log = trace.lock().unwrap();
    assert_eq!(log.calls.len(), 1);
    assert_eq!(log.calls[0]["tool_name"], ALIAS);
    assert_eq!(
        log.calls[0]["parameters"],
        json!([{"name":"day","value":"\"true\""},{"name":"options","value":"[1,false]"}])
    );
    assert_eq!(log.plans.len(), 2);
    assert_eq!(log.plans[0]["platform"], std::env::consts::OS);
    assert_eq!(log.plans[0]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(
        log.plans[0]["tools"][0]["definition"]["original_name"],
        "custom_agenda"
    );
    assert!(!log.plans[0].to_string().contains(ALIAS));
    assert_eq!(log.plans[1]["history"][0]["result"], "Room 72");
    assert_eq!(log.plans[1]["remaining_calls"], 0);
}

#[tokio::test]
async fn image_results_stop_before_another_model_turn_or_tool_call() {
    let image = json!({"mime_type":"image/png", "data":"AA=="});
    for mut payload in [
        json!({"result":"Room 72","images":[image]}),
        json!({"result":"","images":[image]}),
        json!({"result":"[image returned: image/png]"}),
    ] {
        let (mut opts, trace) = fixture(vec![call(), done()], false, true).await;
        opts.max_steps = 2;
        payload["tool_name"] = json!(ALIAS);
        payload["success"] = json!(true);
        trace.lock().unwrap().tool_payload = Some(payload);
        let err = session(&opts, &b"yes\nyes\n"[..]).await.unwrap_err();
        assert!(err
            .to_string()
            .contains("does not support MCP image results"));
        let log = trace.lock().unwrap();
        assert_eq!(log.calls.len(), 1);
        assert_eq!(log.plans.len(), 1);
    }
}

#[tokio::test]
async fn preview_denial_changed_schema_or_invalid_decision_never_executes() {
    for (reply, execute, input, changed, ok) in [
        (call(), false, "yes\n", false, true),
        (call(), true, "no\n", false, false),
        (call(), true, "yes\n", true, false),
        (done(), true, "yes\n", false, false),
        (
            json!({"action":"call","tool":1,"arguments":{}}),
            true,
            "yes\n",
            false,
            false,
        ),
        (
            json!({"action":"call","tool":0,"arguments":{},"alias":"shell"}),
            true,
            "yes\n",
            false,
            false,
        ),
    ] {
        let (mut opts, trace) = fixture(vec![reply], changed, true).await;
        opts.execute = execute;
        assert_eq!(session(&opts, input.as_bytes()).await.is_ok(), ok);
        assert!(trace.lock().unwrap().calls.is_empty());
    }
}

#[tokio::test]
async fn failed_calls_repeats_and_step_limit_never_trigger_a_second_dispatch() {
    for (success, limit) in [(false, 2), (true, 1), (true, 2)] {
        let (mut opts, trace) = fixture(vec![call(), call()], false, success).await;
        opts.max_steps = limit;
        assert!(session(&opts, &b"yes\nyes\n"[..]).await.is_err());
        let log = trace.lock().unwrap();
        assert_eq!(log.calls.len(), 1);
        assert_eq!(log.plans.len(), if success { 2 } else { 1 });
    }
}

#[tokio::test]
async fn native_catalog_comes_from_the_running_server_and_is_scoped() {
    let (opts, trace) = fixture(vec![], false, true).await;
    let tools = Tools::new(opts.port).await.unwrap();
    let catalog = tools.discover(None).await.unwrap();
    let names: Vec<_> = catalog
        .iter()
        .filter(|t| t.native())
        .map(|t| t.original_name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "ax_activate",
            "ax_read",
            "cursor_position",
            "list_applications",
            "list_windows"
        ]
    );
    assert!(tools.discover(Some("absent")).await.unwrap().is_empty());
    assert!(trace.lock().unwrap().plans.is_empty());
}

#[test]
fn cli_defaults_to_preview_and_separates_listing_from_execution() {
    use crate::{Cli, Commands};
    use clap::Parser;
    let cli = Cli::try_parse_from(["nova", "agent", "show today's events"]).unwrap();
    assert!(matches!(
        cli.command,
        Some(Commands::Agent(Options { execute: false, .. }))
    ));
    assert!(Cli::try_parse_from(["nova", "agent", "--list-tools"]).is_ok());
    assert!(Cli::try_parse_from(["nova", "agent", "--list-tools", "--execute"]).is_err());
    assert!(Cli::try_parse_from(["nova", "agent", "--max-steps", "0", "goal"]).is_err());
}

#[test]
fn approval_shows_only_the_exact_actionable_control_and_escapes_untrusted_text() {
    let snapshot = "[n12 mark=1] Other\n[n1 mark=2] Start\n[n2] Label";
    assert_eq!(selected_node(snapshot, "n1").unwrap(), "[n1 mark=2] Start");
    assert!(selected_node(snapshot, "n2").is_err());
    assert!(selected_node(snapshot, "n").is_err());
    assert_eq!(display_text("测试\n\u{1b}[2J"), "测试\\n\\u{1b}[2J");
}
