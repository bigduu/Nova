//! Exercise the embedded page and its API in an isolated Nova process.
//! No browser, desktop permission, credential store or network provider required.
use reqwest::{Client, StatusCode, Url};
use serde_json::{json, Value};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

#[tokio::test]
async fn settings_is_local_authenticated_and_persists_the_selected_model() {
    let root = tempfile::tempdir().unwrap();
    let cfg = root.path().join("config.toml");
    std::fs::write(&cfg, "[backend]\ntype='local'\n[semantic]\nmode='auto'\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_nova"))
        .args(["settings", "--no-open"])
        .env("NOVA_CONFIG", &cfg)
        .env("NOVA_MODELS_DIR", root.path())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let mut address = Url::parse(&line).unwrap();
    assert_eq!(address.host_str(), Some("127.0.0.1"));
    let session = address.fragment().unwrap().to_owned();
    address.set_fragment(None);
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let page = client.get(address.clone()).send().await.unwrap();
    assert_eq!(page.headers()["cache-control"], "no-store");
    let html = page.text().await.unwrap();
    assert!(html.contains("nova.js") && !html.contains(&session));
    let post = |name: &str, body: Value| {
        client
            .post(address.join(name).unwrap())
            .header("content-type", "application/json")
            .header("origin", address.origin().ascii_serialization())
            .body(body.to_string())
    };
    let request = |name: &str, body: Value| post(name, body).header("x-nova-session", &session);
    let select = json!({"action":"save","kind":"openai-compatible","base_url":"http://127.0.0.1:1234/v1","model":"fixture","vision":false});
    let denied = post("/api/connection", select.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let value = |response: reqwest::Response| async move {
        serde_json::from_slice::<Value>(
            &response.error_for_status().unwrap().bytes().await.unwrap(),
        )
        .unwrap()
    };
    let before = value(request("/api/current", json!({})).send().await.unwrap()).await;
    assert_eq!(before["kind"], "local");
    let saved = value(request("/api/connection", select).send().await.unwrap()).await;
    assert_eq!(saved["model"], "fixture");
    assert_eq!(saved["status"], "configured");
    assert_eq!(saved["vision"], false);
    assert_eq!(saved["transport"], "auto");
    assert_eq!(saved["endpoint"], false);
    let custom = json!({"action":"save","kind":"openai-compatible","base_url":"http://127.0.0.1:1234/fixture/","model":"fixture","endpoint":true,"transport":"sse"});
    let result = value(
        request("/api/connection", custom.clone())
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(result["endpoint"], true);
    assert_eq!(result["base_url"], custom["base_url"]);
    assert_eq!(result["transport"], "sse");
    let mut list = custom;
    list["action"] = json!("list");
    for bad in [
        list,
        json!({"kind":"on-device","action":"save","model":"qwen"}),
        json!({"kind":"on-device","action":"list","model":"vlx"}),
    ] {
        assert_eq!(
            request("/api/connection", bad)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        value(request("/api/current", json!({})).send().await.unwrap()).await,
        result
    );
    let file = std::fs::read_to_string(&cfg).unwrap();
    assert!(file.contains("[semantic]") && file.contains("fixture"));
    let catalog = value(request("/api/catalog", json!({})).send().await.unwrap()).await;
    let rows = catalog["models"].as_array().unwrap();
    assert!(rows.iter().any(|m| m["id"] == "whisper"));
    assert!(rows.iter().all(|m| m["status"] == "absent"));
    assert!(rows.iter().all(|m| m["selectable"] == false));
    child.kill().await.unwrap();
}
