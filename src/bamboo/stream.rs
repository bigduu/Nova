//! Bamboo chat emits one data field per SSE event. Its chunk IDs change
//! between tokens; model identity and the single choice are the invariants.
use super::{read_json, send, Bamboo};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

const MAX_WIRE: usize = 1024 * 1024;
const MAX_EVENT: usize = 64 * 1024;
const MAX_PLAN: usize = 64 * 1024;
const MAX_LINE: usize = 4096;

impl Bamboo {
    /// Send complete action lines as they arrive. A closed channel alone
    /// does not indicate success: the caller must also check this result.
    pub(crate) async fn stream_lines(
        &self,
        instructions: &str,
        content: Value,
        tx: Sender<String>,
    ) -> Result<()> {
        // Bamboo requires a guarded, non-streaming request for images.
        ensure!(content.is_string(), "streamed plans require text");
        let request = self.chat_request(instructions, content, false, true)?;
        let mut response = send(request).await?;
        let kind = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.split(';').next())
            .unwrap_or_default()
            .trim();
        let mut decoder = Decoder::new(&self.model, tx);
        if kind.eq_ignore_ascii_case("text/event-stream") {
            while let Some(chunk) = response.chunk().await? {
                decoder.push(&chunk).await?;
            }
        } else if kind.eq_ignore_ascii_case("application/json") {
            // Older hosts may return a complete response to the same request.
            // Never retry a request whose first action may have run.
            eprintln!("Bamboo returned a buffered plan.");
            decoder
                .buffered(read_json(response, MAX_EVENT).await?)
                .await?;
        } else {
            bail!("unexpected Bamboo stream content type");
        }
        decoder.finish().await
    }
}

// Typed decoding also rejects duplicate model/choices/content fields.
// The unit fields can only be absent or null.
#[derive(Deserialize)]
struct Envelope {
    model: String,
    choices: [Choice; 1],
    #[serde(rename = "error", default)]
    _error: (),
}

#[derive(Deserialize)]
struct Choice {
    index: Option<u32>,
    delta: Option<Message>,
    message: Option<Message>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    role: Option<String>,
    content: Option<String>,
    #[serde(rename = "tool_calls", default)]
    _tool_calls: (),
    #[serde(rename = "function_call", default)]
    _function_call: (),
    #[serde(rename = "refusal", default)]
    _refusal: (),
}

struct Decoder<'a> {
    model: &'a str,
    tx: Sender<String>,
    bytes: usize,
    decoded: usize,
    field: Vec<u8>,
    event: Option<Vec<u8>>,
    action: String,
    stopped: bool,
    done: bool,
    sent: bool,
}

impl<'a> Decoder<'a> {
    fn new(model: &'a str, tx: Sender<String>) -> Self {
        Self {
            model,
            tx,
            bytes: 0,
            decoded: 0,
            field: Vec::new(),
            event: None,
            action: String::new(),
            stopped: false,
            done: false,
            sent: false,
        }
    }

    async fn push(&mut self, chunk: &[u8]) -> Result<()> {
        self.bytes += chunk.len();
        ensure!(self.bytes <= MAX_WIRE, "Bamboo stream too large");
        // Split bytes, not strings: TCP can split a UTF-8 scalar or CRLF.
        for part in chunk.split_inclusive(|&b| b == b'\n') {
            ensure!(
                self.field.len() + part.len() <= MAX_EVENT,
                "Bamboo event too large"
            );
            self.field.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            self.field.pop();
            let line = self.field.strip_suffix(b"\r").unwrap_or(&self.field);
            if line.is_empty() {
                if let Some(data) = self.event.take() {
                    self.dispatch(&data).await?;
                }
            } else if !line.starts_with(b":") {
                ensure!(self.event.is_none() && !self.done, "ambiguous Bamboo event");
                let data = line
                    .strip_prefix(b"data:")
                    .context("unexpected Bamboo field")?;
                self.event = Some(data.strip_prefix(b" ").unwrap_or(data).to_vec());
            }
            self.field.clear();
        }
        Ok(())
    }

    async fn dispatch(&mut self, data: &[u8]) -> Result<()> {
        if data == b"[DONE]" {
            ensure!(self.stopped, "Bamboo stream ended without stop");
            self.done = true;
            return Ok(());
        }
        ensure!(!self.stopped, "Bamboo data after stop");
        let frame: Envelope = serde_json::from_slice(data)
            .map_err(|_| anyhow::anyhow!("invalid Bamboo stream event"))?;
        let [choice] = frame.choices;
        ensure!(
            frame.model == self.model && choice.index == Some(0) && choice.message.is_none(),
            "unexpected Bamboo stream identity or choice"
        );
        self.stopped = match choice.finish_reason.as_deref() {
            None => false,
            Some("stop") => true,
            _ => bail!("incomplete Bamboo stream"),
        };
        self.content(choice.delta.context("missing Bamboo delta")?)
            .await
    }

    async fn buffered(&mut self, envelope: Envelope) -> Result<()> {
        let [choice] = envelope.choices;
        ensure!(
            envelope.model == self.model
                && choice.index.unwrap_or(0) == 0
                && choice.delta.is_none()
                && choice.finish_reason.as_deref() == Some("stop"),
            "unexpected or incomplete Bamboo response"
        );
        self.done = true;
        self.content(choice.message.context("missing Bamboo message")?)
            .await
    }

    async fn content(&mut self, message: Message) -> Result<()> {
        ensure!(
            matches!(message.role.as_deref(), None | Some("assistant")),
            "invalid Bamboo role"
        );
        if let Some(text) = message.content {
            self.decoded += text.len();
            ensure!(self.decoded <= MAX_PLAN, "Bamboo plan too large");
            for part in text.split_inclusive('\n') {
                ensure!(
                    self.action.len() + part.len() <= MAX_LINE,
                    "Bamboo action too long"
                );
                self.action.push_str(part);
                if part.ends_with('\n') {
                    self.emit().await?;
                }
            }
        }
        Ok(())
    }

    async fn emit(&mut self) -> Result<()> {
        if !self.action.trim().is_empty() {
            self.tx
                .send(self.action.trim().to_owned())
                .await
                .map_err(|_| anyhow::anyhow!("Bamboo plan cancelled"))?;
            self.sent = true;
        }
        self.action.clear();
        Ok(())
    }

    async fn finish(mut self) -> Result<()> {
        ensure!(
            self.done && self.field.is_empty() && self.event.is_none(),
            "truncated Bamboo stream"
        );
        // The last line may lack a newline. Never release it on truncation.
        self.emit().await?;
        ensure!(self.sent, "empty Bamboo plan");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::sync::mpsc;

    const MODEL: &str = "magpie/auto/dashscope.deepseek-v4.1-flash-1214";
    const DONE: &[u8] = b"data: [DONE]\n\n";

    fn frame(text: &str, finish: Option<&str>) -> Value {
        json!({"model": MODEL, "choices": [{
            "index": 0, "delta": {"content": text}, "finish_reason": finish
        }]})
    }

    fn event(value: Value) -> Vec<u8> {
        format!("data: {value}\r\n\r\n").into_bytes()
    }

    #[tokio::test]
    async fn delivers_complete_lines_across_bytes_and_deltas_before_stop() {
        let (tx, mut rx) = mpsc::channel(3);
        let mut decoder = Decoder::new(MODEL, tx);
        decoder.push(b": keepalive\n\n").await.unwrap();
        for byte in event(frame("{\"label\":\"搜", None)) {
            decoder.push(&[byte]).await.unwrap();
        }
        assert!(rx.try_recv().is_err());
        decoder
            .push(&event(frame("索\"}\r\n{\"id\":2}\n{\"id\":3}", None)))
            .await
            .unwrap();
        assert_eq!(rx.try_recv().unwrap(), r#"{"label":"搜索"}"#);
        assert_eq!(rx.try_recv().unwrap(), r#"{"id":2}"#);
        decoder.push(&event(frame("", Some("stop")))).await.unwrap();
        assert!(rx.try_recv().is_err());
        decoder.push(DONE).await.unwrap();
        decoder.finish().await.unwrap();
        assert_eq!(rx.try_recv().unwrap(), r#"{"id":3}"#);
    }

    #[tokio::test]
    async fn rejects_ambiguous_or_failed_frames_before_forwarding() {
        let good = frame("{}\n", None);
        for (key, bad) in [
            ("/model", json!("changed")),
            ("/choices/0/index", json!(1)),
            (
                "/choices/0/delta",
                json!({"content":"{}\n","tool_calls":[]}),
            ),
            ("/choices/0/finish_reason", json!("length")),
            ("/choices", json!([good["choices"][0], good["choices"][0]])),
        ] {
            let mut value = good.clone();
            *value.pointer_mut(key).unwrap() = bad;
            let (tx, mut rx) = mpsc::channel(1);
            let mut decoder = Decoder::new(MODEL, tx);
            assert!(decoder.push(&event(value)).await.is_err(), "{key}");
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn incomplete_or_interrupted_plan_cannot_flush_tail() {
        let stop = event(frame("", Some("stop")));
        for suffix in [
            vec![],
            DONE.to_vec(),
            stop.clone(),
            event(json!({"error":{"message":"partial"}})),
            [stop.as_slice(), DONE, DONE].concat(),
            [stop.as_slice(), DONE, b"data:"].concat(),
        ] {
            let (tx, mut rx) = mpsc::channel(1);
            let mut decoder = Decoder::new(MODEL, tx);
            decoder.push(&event(frame("{}", None))).await.unwrap();
            if decoder.push(&suffix).await.is_ok() {
                assert!(decoder.finish().await.is_err());
            }
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn limits_cover_fragmented_lines_and_cancelled_consumers() {
        let (tx, rx) = mpsc::channel(1);
        let mut decoder = Decoder::new(MODEL, tx.clone());
        decoder
            .push(&event(frame(&"x".repeat(MAX_LINE), None)))
            .await
            .unwrap();
        assert!(decoder.push(&event(frame("y", None))).await.is_err());
        let mut decoder = Decoder::new(MODEL, tx.clone());
        assert!(decoder.push(&vec![b'x'; MAX_EVENT + 1]).await.is_err());
        drop(rx);
        let mut decoder = Decoder::new(MODEL, tx);
        assert!(decoder.push(&event(frame("{}\n", None))).await.is_err());
    }

    #[tokio::test]
    async fn same_request_accepts_a_buffered_reply() {
        use axum::{routing::post, Json, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Router::new().route("/openai/v1/chat/completions", post(|Json(body): Json<Value>| async move {
            assert_eq!(body["model"], MODEL);
            assert_eq!(body["stream"], true);
            assert_eq!(body["reasoning_effort"], "none");
            assert!(body.get("bamboo_require_vision").is_none());
            Json(json!({"model":MODEL, "choices":[{"message":{"content":"{}\n{}"},"finish_reason":"stop"}]}))
        }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Bamboo {
            host: super::super::Host::new(port).unwrap(),
            model: MODEL.into(),
        };
        let (tx, mut rx) = mpsc::channel(2);
        assert!(client
            .stream_lines("plan", json!([]), tx.clone())
            .await
            .is_err());
        client
            .stream_lines("plan", json!("goal"), tx)
            .await
            .unwrap();
        assert_eq!(rx.try_recv().unwrap(), "{}");
        assert_eq!(rx.try_recv().unwrap(), "{}");
    }
}
