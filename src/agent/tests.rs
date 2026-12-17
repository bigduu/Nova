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
            port: Some(port),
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

fn snapshot(generation: u32, pid: u32, title: &str) -> String {
    format!(
        "capability=ax:read snapshot_id=\"ax-1-{generation}\" mode=interactive coverage=complete truncated=false \
         target={{pid={pid},window_id=7,app=\"My App\",window=\"{title}\"}} shown=1/1\n[n1 mark=1] Next"
    )
}

#[tokio::test]
async fn activation_prepares_but_never_authorizes_the_same_limited_read() {
    let limited = json!({
        "window":"My App", "target":"native", "mode":"interactive", "filter":"Next",
        "max":8, "max_chars":4096
    });
    let read = json!({"action":"call","tool":1,"arguments":limited});
    let activate =
        json!({"action":"call","tool":0,"arguments":{"snapshot_id":"ax-1-1","node_id":"n1"}});
    for (limit, input, fail, generation, pid, expected, ok) in [
        (3, "yes\nyes\nyes\n", false, 2, 42, 3, true),
        (2, "yes\nyes\nyes\n", false, 2, 42, 1, false),
        (3, "yes\nno\n", false, 2, 42, 1, false),
        (3, "yes\nyes\nno\n", false, 2, 42, 2, false),
        (3, "yes\nyes\nyes\n", true, 2, 42, 2, false),
        (3, "yes\nyes\nyes\n", false, 1, 42, 3, false),
        (3, "yes\nyes\nyes\n", false, 2, 99, 3, false),
    ] {
        let (mut opts, trace) =
            fixture(vec![read.clone(), activate.clone(), done()], false, true).await;
        opts.mcp_server = None;
        opts.max_steps = limit;
        let mut calls = Vec::new();
        let result = session_with(&opts, input.as_bytes(), async |_, tool, args| {
            assert!(tool.native());
            calls.push(tool.original_name.clone());
            match calls.len() {
                1 | 3 => {
                    assert_eq!(tool.original_name, "ax_read");
                    assert_eq!(Value::Object(args), limited);
                    if calls.len() == 1 {
                        Ok(snapshot(1, 42, "Before"))
                    } else {
                        Ok(snapshot(generation, pid, "After"))
                    }
                }
                2 => {
                    assert_eq!(tool.original_name, "ax_activate");
                    ensure!(!fail, "activation failed");
                    Ok("dispatched".into())
                }
                _ => panic!("unexpected dispatch"),
            }
        })
        .await;
        assert_eq!(calls.len(), expected);
        assert_eq!(result.is_ok(), ok, "{result:?}");
        let log = trace.lock().unwrap();
        // No model call between activation and the verification read. Withhold
        // stale or retargeted output before constructing another model request.
        assert_eq!(log.plans.len(), if ok { 3 } else { 2 });
        if ok {
            assert_eq!(log.plans[2]["remaining_calls"], 0);
            assert_eq!(log.plans[2]["history"][1]["result"], "dispatched");
            assert_eq!(
                log.plans[2]["history"][2]["result"],
                snapshot(2, 42, "After")
            );
        }
    }
}

#[tokio::test]
async fn verification_remaps_only_the_unchanged_native_tool_and_matching_generation() {
    let (opts, _) = fixture(vec![], false, true).await;
    let tools = Tools::new(opts.port).await.unwrap();
    let mut catalog = tools.discover(None).await.unwrap();
    let tool = catalog[1].clone();
    let mut read = json!({"arguments":{"window":"My App"}, "result":snapshot(1,42,"Before")});
    let mut args = json!({"snapshot_id":"ax-1-1","node_id":"n1"});
    let plan = Verification::prepare(tool.clone(), &read, args.as_object().unwrap()).unwrap();
    let after = snapshot(2, 42, "After");
    plan.check(&after).unwrap();
    for changed in ["window_id=8,", "window_id=0,", ""] {
        assert!(plan.check(&after.replace("window_id=7,", changed)).is_err());
    }
    catalog.swap(0, 1);
    assert!(matches!(
        plan.proposal(&catalog),
        Ok(Decision::Call { tool: 0, .. })
    ));
    catalog[0].server_id = "different".into();
    assert!(plan.proposal(&catalog).is_err());
    assert!(plan.proposal(&[]).is_err());
    assert!(plan.proposal(&[tool.clone(), tool.clone()]).is_err());
    args["snapshot_id"] = json!("old");
    assert!(Verification::prepare(tool.clone(), &read, args.as_object().unwrap()).is_err());
    args["snapshot_id"] = json!("ax-1-1");
    read["arguments"]["window"] = json!("   ");
    assert!(Verification::prepare(tool, &read, args.as_object().unwrap()).is_err());
}

#[tokio::test]
async fn standalone_sessions_expose_only_native_tools() {
    let tools = Tools::new(None).await.unwrap();
    let native = tools.discover(None).await.unwrap();
    assert!(!native.is_empty() && native.iter().all(Tool::native));
    assert!(tools.discover(Some(SERVER)).await.unwrap().is_empty());
}
