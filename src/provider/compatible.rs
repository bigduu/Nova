use super::*;
use axum::{http::HeaderMap, response::Redirect, routing::post, Json, Router};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use tokio::sync::mpsc;

fn provider(base_url: String, vision: bool) -> Backend {
    Backend::OpenaiCompatible {
        base_url,
        model: "alias".into(),
        api_key_env: None,
        endpoint: false,
        transport: Transport::Auto,
        vision,
    }
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://localhost:{}/proxy/v1/", addr.port())
}

#[test]
fn validates_endpoint_and_redacts_bearer() {
    for bad in [
        "http://example.com/v1",
        "http://localhost.example.com/v1",
        "http://[::2]:9780/v1",
        "http://user:password@127.0.0.1/v1",
        "https://example.com/v1?token=secret",
        "https://example.com/v1#secret",
        "ftp://localhost/v1",
        "http://127.0.0.1:0/v1",
    ] {
        let error = completions_url(bad).unwrap_err();
        assert!(!format!("{error:#}").contains("secret"));
    }
    for base in [
        "https://host.example/v1",
        "http://127.0.0.1:8080/custom/v1",
        "http://[::1]:9000",
    ] {
        assert_eq!(
            completions_url(base).unwrap().as_str(),
            format!("{base}/chat/completions")
        );
    }
    for key in ["", "\n", "abc\r\nInjected: header", "one two"] {
        assert!(bearer(key).is_err());
    }
    let auth = bearer("sensitive-value").unwrap();
    assert_eq!(auth.to_str().unwrap(), "Bearer sensitive-value");
    assert!(auth.is_sensitive());
    assert!(!format!("{auth:?}").contains("sensitive-value"));
}

#[tokio::test]
async fn text_only_backend_blocks_image_parts_and_model_override() {
    let base = "https://example.com/v1";
    assert!(
        ModelClient::from_backend(provider(base.into(), false), 9562, Some("other"))
            .await
            .is_err()
    );
    let m = ModelClient::from_backend(provider(base.into(), false), 9562, Some("alias"))
        .await
        .unwrap();
    assert!(!m.supports_vision());
    assert!(m
        .chat_request("plan", json!([]), true, false)
        .await
        .is_err());
    assert!(m
        .chat_request("plan", json!([]), false, false)
        .await
        .is_err());
    assert!(ModelClient::from_backend(Backend::Local {}, 9562, None)
        .await
        .is_err());
}

#[tokio::test]
async fn opt_in_vision_uses_configured_completion_url_without_discovery_or_private_fields() {
    let app = Router::new().route("/proxy/v1/chat/completions",post(|headers: HeaderMap, Json(body): Json<Value>|async move{
        assert!(headers.get(AUTHORIZATION).is_none());
        assert_eq!(body, json!({
            "model":"alias","stream":false,
            "messages":[{"role":"system","content":"plan"},{"role":"user","content":[{"type":"image_url"}]}]
        }));
        Json(json!({"model":"alias-2026-10-05","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"{\"action\":\"done\"}"}}]}))
    }));
    let m = ModelClient::from_backend(provider(serve(app).await, true), 9562, None)
        .await
        .unwrap();
    let answer: Value = m
        .complete("plan", json!([{"type":"image_url"}]), true)
        .await
        .unwrap();
    assert_eq!(answer, json!({"action":"done"}));
}

#[tokio::test]
async fn redirect_is_never_followed_and_url_is_not_reported() {
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let app = Router::new()
        .route(
            "/proxy/v1/chat/completions",
            post(|| async { Redirect::temporary("/secret") }),
        )
        .route(
            "/secret",
            post(move || async move {
                count.fetch_add(1, Ordering::Relaxed);
                "unexpected"
            }),
        );
    let m = ModelClient::from_backend(provider(serve(app).await, false), 9562, None)
        .await
        .unwrap();
    let result = m
        .complete::<Value>("plan", json!("test"), false)
        .await
        .unwrap_err();
    assert_eq!(result.to_string(), "Server returned HTTP 307");
    assert_eq!(requests.load(Ordering::Relaxed), 0);
}

fn frame(model: &str, text: &str, finish: Option<&str>) -> String {
    let data = json!({"model":model,"choices":[{"index":0,"delta":{"content":text,"reasoning_content":"private"},"finish_reason":finish}]});
    format!("data: {data}\n\n")
}

async fn stream(body: String) -> ModelClient {
    let app = Router::new().route(
        "/proxy/v1/chat/completions",
        post(move |Json(req): Json<Value>| async move {
            assert_eq!(req["stream"], true);
            assert_eq!(req["model"], "alias");
            assert!(req.get("reasoning_effort").is_none());
            assert!(req.get("bamboo_require_vision").is_none());
            ([("Content-Type", "text/event-stream")], body)
        }),
    );
    ModelClient::from_backend(provider(serve(app).await, false), 9562, None)
        .await
        .unwrap()
}

#[tokio::test]
async fn accepts_a_pinned_dated_stream_but_rejects_changed_model() {
    let id = "alias-2026-04-20";
    for other in [id, "alias", "alias-2026-02-21", "wrong-model"] {
        let reply = frame(id, "{}", None) + &frame(other, "", Some("stop")) + "data: [DONE]\n\n";
        let m = stream(reply).await;
        let (tx, mut rx) = mpsc::channel(2);
        let result = m.stream_lines("plan", json!("goal"), tx).await;
        assert_eq!(result.is_ok(), other == id);
        assert_eq!(rx.try_recv().ok().as_deref(), (other == id).then_some("{}"));
    }
}

#[tokio::test]
async fn chat_reports_only_cumulative_public_content() {
    let reply = frame("alias", "你\x00好", None)
        + &frame("alias", "\nWorld", Some("stop"))
        + "data: [DONE]\n\n";
    let m = stream(reply).await;
    let seen = Mutex::new(Vec::new());
    let answer = m
        .chat("hello", |s| seen.lock().unwrap().push(s))
        .await
        .unwrap();
    assert_eq!(answer, "你好\nWorld");
    assert_eq!(*seen.lock().unwrap(), ["你好", "你好\nWorld"]);
}

async fn custom(transport: Transport, base_url: String) -> ModelClient {
    let backend = Backend::OpenaiCompatible {
        base_url,
        model: "alias".into(),
        api_key_env: None,
        endpoint: true,
        transport,
        vision: true,
    };
    ModelClient::from_backend(backend, 9562, None)
        .await
        .unwrap()
}

#[tokio::test]
async fn explicit_transport_covers_probe_chat_plans_and_image_decisions_on_the_exact_path() {
    for transport in [Transport::Sse, Transport::Json] {
        let stream = transport == Transport::Sse;
        let kind = if stream {
            "text/event-stream"
        } else {
            "application/json"
        };
        let app = Router::new().route(
            "/proxy/v1/",
            post(move |headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(body["stream"], stream);
                assert_eq!(body["model"], "alias");
                assert_eq!(headers["accept"], kind);
                assert!(body.get("bamboo_require_vision").is_none());
                let content = &body["messages"][1]["content"];
                if content == "ping" {
                    assert_eq!(headers[AUTHORIZATION], "Bearer ephemeral");
                } else {
                    assert!(!headers.contains_key(AUTHORIZATION));
                }
                let (first, second) = match content.as_str() {
                    Some("ping") => ("O", "K"),
                    Some("hello") => ("你", "好"),
                    Some("goal") => ("{}\n", "{}"),
                    None if content.is_array() => ("{\"ok\":", "true}"),
                    _ => panic!("unexpected message"),
                };
                let reply = if stream {
                    frame("alias", first, None)
                        + &frame("alias", second, Some("stop"))
                        + "data: [DONE]\n\n"
                } else {
                    json!({"model":"alias","choices":[{
                        "message":{"content":format!("{first}{second}"),"reasoning_content":"private"},
                        "finish_reason":"stop"
                    }]}).to_string()
                };
                ([("Content-Type", format!("{kind}; charset=utf-8"))], reply)
            }),
        );
        let model = custom(transport, serve(app).await).await;
        model.probe(Some("ephemeral")).await.unwrap();
        let seen = Mutex::new(Vec::new());
        let answer = model
            .chat("hello", |s| seen.lock().unwrap().push(s))
            .await
            .unwrap();
        assert_eq!(answer, "你好");
        let updates = seen.into_inner().unwrap();
        if stream {
            assert_eq!(updates, ["你", "你好"]);
        } else {
            assert_eq!(updates, ["你好"]);
        }
        let (tx, mut rx) = mpsc::channel(2);
        model.stream_lines("plan", json!("goal"), tx).await.unwrap();
        assert_eq!(rx.try_recv().unwrap(), "{}");
        assert_eq!(rx.try_recv().unwrap(), "{}");
        let decision: Value = model
            .complete("check", json!([{"type":"image_url"}]), true)
            .await
            .unwrap();
        assert_eq!(decision, json!({"ok":true}));
    }
}

#[tokio::test]
async fn explicit_transport_rejects_mismatched_replies_without_retries() {
    for transport in [Transport::Sse, Transport::Json] {
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let app = Router::new().route(
            "/proxy/v1/",
            post(move || async move {
                count.fetch_add(1, Ordering::Relaxed);
                let (kind, data) = if transport == Transport::Sse {
                    (
                        "application/json",
                        json!({"model":"alias","choices":[{
                            "message":{"content":"OK"},"finish_reason":"stop"
                        }]})
                        .to_string(),
                    )
                } else {
                    (
                        "text/event-stream",
                        frame("alias", "OK", Some("stop")) + "data: [DONE]\n\n",
                    )
                };
                ([("Content-Type", kind)], data)
            }),
        );
        let model = custom(transport, serve(app).await).await;
        assert!(model.probe(None).await.is_err());
        assert!(model
            .chat("test", |_| panic!("unexpected output"))
            .await
            .is_err());
        assert_eq!(requests.load(Ordering::Relaxed), 2);
    }
}

#[tokio::test]
async fn explicit_sse_finishes_on_done_without_waiting_for_the_gateway_to_close() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/custom", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 4096];
        assert_ne!(socket.read(&mut buffer).await.unwrap(), 0);
        let data = frame("alias", "ok", Some("stop")) + "data: [DONE]\n\n";
        let headers = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n";
        let reply = format!("{headers}{:x}\r\n{data}\r\n", data.len());
        socket.write_all(reply.as_bytes()).await.unwrap();
        std::future::pending::<()>().await;
    });
    let model = custom(Transport::Sse, url).await;
    let result = tokio::time::timeout(Duration::from_secs(3), model.probe(None)).await;
    server.abort();
    result.unwrap().unwrap();
}
