//! Decode one data field per SSE event, using a single pinned model and choice.
//! Only assistant content is forwarded. Reasoning fields are never displayed.
use super::{read_json, send, ModelClient, Provider, Transport};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

const CAPTION: &str = r#"Reply concisely in the user's language for an on-screen caption. Give only the answer. No desktop state is visible. Never claim you acted. Never reveal planning or control markers in prose.
For an explicit, unconditional instruction to perform one public web search, including opening Chrome to search, return only [[NOVA_SEARCH]]{"query":"exact search terms copied from the user"}. Keep the original language. Include "engine":"google", "engine":"baidu" or "engine":"bing" only when explicitly chosen. Chrome is a browser, not an engine. Never output a URL, command or extra fields.
For example, 打开 Chrome 然后搜索上海天气 returns [[NOVA_SEARCH]]{"query":"上海天气"}. Open Chrome and search Bing for rust tutorials returns [[NOVA_SEARCH]]{"engine":"bing","query":"rust tutorials"}.
Conversational lookups count too: 帮我用必应查一下杭州天气 returns [[NOVA_SEARCH]]{"engine":"bing","query":"杭州天气"}. Could you look up Rust & C++? returns [[NOVA_SEARCH]]{"query":"Rust & C++"}. Omit the final question mark. Preserve the complete terms verbatim.
Ask for missing details such as the city for local weather. Do not propose a search for private data, a negation, hypothetical, conflicting engines, a different browser or additional actions. Do not turn a web search into a window action.
For explicit unconditional instructions to operate controls in the current app, return only [[NOVA_DESKTOP]] for approval. Answer ordinary questions normally."#;

const MAX_WIRE: usize = 1024 * 1024;
const MAX_EVENT: usize = 64 * 1024;
const MAX_PLAN: usize = 64 * 1024;
const MAX_LINE: usize = 4096;

#[derive(Clone, Copy)]
struct ResponseModel<'a> {
    expected: &'a str,
    allow_dated: bool,
}

impl ResponseModel<'_> {
    fn accepts(self, received: &str) -> bool {
        if received == self.expected {
            return true;
        }
        // OpenAI can resolve an alias to a dated snapshot. Never relax
        // Bamboo's exact account/model check or allow arbitrary suffixes.
        self.allow_dated
            && received.strip_prefix(self.expected).is_some_and(|suffix| {
                suffix.len() == 11
                    && suffix.starts_with('-')
                    && chrono::NaiveDate::parse_from_str(&suffix[1..], "%Y-%m-%d").is_ok()
            })
    }
}

pub(super) enum Sink<'a> {
    /// Keep a probe or decision private until every frame has been validated.
    Complete,
    Plan(Sender<String>),
    Chat(&'a (dyn Fn(String) + Send + Sync)),
}

impl ModelClient {
    fn response_model(&self, vision: bool) -> ResponseModel<'_> {
        ResponseModel {
            expected: self.model_id(vision),
            allow_dated: matches!(self.provider, Provider::Compatible { .. }),
        }
    }

    pub(crate) async fn chat(
        &self,
        goal: &str,
        update: impl Fn(String) + Send + Sync,
    ) -> Result<String> {
        ensure!(
            !goal.trim().is_empty() && goal.len() <= 8192,
            "invalid chat input"
        );
        self.read_stream(CAPTION, Value::String(goal.to_owned()), Sink::Chat(&update))
            .await
    }

    /// Send complete action lines as they arrive. A closed channel alone
    /// does not indicate success: the caller must also check this result.
    pub(crate) async fn stream_lines(
        &self,
        instructions: &str,
        content: Value,
        tx: Sender<String>,
    ) -> Result<()> {
        self.read_stream(instructions, content, Sink::Plan(tx))
            .await?;
        Ok(())
    }

    async fn read_stream(
        &self,
        instructions: &str,
        content: Value,
        sink: Sink<'_>,
    ) -> Result<String> {
        // Only complete() may request a decision based on an image.
        ensure!(content.is_string(), "streamed plans require text");
        let request = self
            .chat_request(instructions, content, false, true)
            .await?;
        self.read_reply(request, false, sink).await
    }

    pub(super) async fn read_reply(
        &self,
        request: reqwest::RequestBuilder,
        vision: bool,
        sink: Sink<'_>,
    ) -> Result<String> {
        let mut response = send(request).await?;
        let kind = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.split(';').next())
            .unwrap_or_default()
            .trim();
        // Auto keeps the old contract: probes and decisions require a complete
        // JSON reply; text streams may receive a buffered reply to the same
        // request. Never retry a request whose first action may have run.
        let stream = match (self.transport(), &sink) {
            (Transport::Auto, Sink::Complete) => false,
            (Transport::Auto | Transport::Sse, _)
                if kind.eq_ignore_ascii_case("text/event-stream") =>
            {
                true
            }
            (Transport::Auto | Transport::Json, _)
                if kind.eq_ignore_ascii_case("application/json") =>
            {
                false
            }
            _ => bail!("unexpected model response content type"),
        };
        let mut decoder = Decoder::new(self.response_model(vision), sink);
        if stream {
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| anyhow::anyhow!("model stream interrupted"))?
            {
                decoder.push(&chunk).await?;
                // An SSE gateway can leave the body open after a validated
                // stop and [DONE]. Do not wait for an idle timeout.
                if self.transport() == Transport::Sse && decoder.done {
                    break;
                }
            }
        } else {
            decoder
                .buffered(read_json(response, MAX_EVENT).await?)
                .await?;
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

impl Envelope {
    fn buffered(self, model: ResponseModel<'_>) -> Result<Message> {
        let [choice] = self.choices;
        ensure!(
            model.accepts(&self.model)
                && choice.index.unwrap_or(0) == 0
                && choice.delta.is_none()
                && choice.finish_reason.as_deref() == Some("stop"),
            "unexpected or incomplete model response"
        );
        let message = choice.message.context("missing model message")?;
        message.check_role()?;
        Ok(message)
    }
}

impl Message {
    fn check_role(&self) -> Result<()> {
        ensure!(
            matches!(self.role.as_deref(), None | Some("assistant")),
            "invalid assistant role"
        );
        Ok(())
    }
}

struct Decoder<'a> {
    model: ResponseModel<'a>,
    actual: Option<String>,
    sink: Sink<'a>,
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
    fn new(model: ResponseModel<'a>, sink: Sink<'a>) -> Self {
        Self {
            model,
            sink,
            actual: None,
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
        ensure!(self.bytes <= MAX_WIRE, "model stream too large");
        // Split bytes, not strings: TCP can split a UTF-8 scalar or CRLF.
        for part in chunk.split_inclusive(|&b| b == b'\n') {
            ensure!(
                self.field.len() + part.len() <= MAX_EVENT,
                "SSE event too large"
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
                ensure!(self.event.is_none() && !self.done, "ambiguous SSE event");
                let data = line
                    .strip_prefix(b"data:")
                    .context("unexpected SSE field")?;
                self.event = Some(data.strip_prefix(b" ").unwrap_or(data).to_vec());
            }
            self.field.clear();
        }
        Ok(())
    }

    async fn dispatch(&mut self, data: &[u8]) -> Result<()> {
        if data == b"[DONE]" {
            ensure!(self.stopped, "model stream ended without stop");
            self.done = true;
            return Ok(());
        }
        ensure!(!self.stopped, "SSE data after stop");
        let frame: Envelope = serde_json::from_slice(data)
            .map_err(|_| anyhow::anyhow!("invalid model stream event"))?;
        let [choice] = frame.choices;
        ensure!(
            self.model.accepts(&frame.model)
                && self.actual.as_ref().is_none_or(|id| id == &frame.model)
                && choice.index == Some(0)
                && choice.message.is_none(),
            "unexpected model stream identity or choice"
        );
        self.actual.get_or_insert(frame.model);
        self.stopped = match choice.finish_reason.as_deref() {
            None => false,
            Some("stop") => true,
            _ => bail!("incomplete model stream"),
        };
        self.content(choice.delta.context("missing model delta")?)
            .await
    }

    async fn buffered(&mut self, envelope: Envelope) -> Result<()> {
        self.done = true;
        self.content(envelope.buffered(self.model)?).await
    }

    async fn content(&mut self, message: Message) -> Result<()> {
        message.check_role()?;
        if let Some(text) = message.content {
            self.decoded += text.len();
            ensure!(self.decoded <= MAX_PLAN, "model plan too large");
            if matches!(self.sink, Sink::Complete) {
                self.action.push_str(&text);
                return Ok(());
            }
            if let Sink::Chat(update) = &self.sink {
                self.action
                    .extend(text.chars().filter(|c| !c.is_control() || *c == '\n'));
                ensure!(self.action.len() <= 16 * 1024, "chat answer too long");
                if !text.is_empty() {
                    update(self.action.clone());
                }
                return Ok(());
            }
            for part in text.split_inclusive('\n') {
                ensure!(
                    self.action.len() + part.len() <= MAX_LINE,
                    "model action too long"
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
            let Sink::Plan(tx) = &self.sink else {
                bail!("unexpected chat output")
            };
            tx.send(self.action.trim().to_owned())
                .await
                .map_err(|_| anyhow::anyhow!("model plan cancelled"))?;
            self.sent = true;
        }
        self.action.clear();
        Ok(())
    }

    async fn finish(mut self) -> Result<String> {
        ensure!(
            self.done && self.field.is_empty() && self.event.is_none(),
            "truncated model stream"
        );
        if !matches!(self.sink, Sink::Plan(_)) {
            ensure!(!self.action.trim().is_empty(), "empty model reply");
            return Ok(self.action);
        }
        // The last line may lack a newline. Never release it on truncation.
        self.emit().await?;
        ensure!(self.sent, "empty plan");
        Ok(self.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::sync::mpsc;

    const MODEL: &str = "magpie/auto/dashscope.deepseek-v4.1-flash-1214";
    fn decoder_for(tx: Sender<String>) -> Decoder<'static> {
        Decoder::new(
            ResponseModel {
                expected: MODEL,
                allow_dated: false,
            },
            Sink::Plan(tx),
        )
    }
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
        let mut decoder = decoder_for(tx);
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
            let mut decoder = decoder_for(tx);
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
            let mut decoder = decoder_for(tx);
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
        let mut decoder = decoder_for(tx.clone());
        decoder
            .push(&event(frame(&"x".repeat(MAX_LINE), None)))
            .await
            .unwrap();
        assert!(decoder.push(&event(frame("y", None))).await.is_err());
        let mut decoder = decoder_for(tx.clone());
        assert!(decoder.push(&vec![b'x'; MAX_EVENT + 1]).await.is_err());
        drop(rx);
        let mut decoder = decoder_for(tx);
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
        let client = ModelClient {
            client: super::super::client().unwrap(),
            provider: Provider::Bamboo { vision: None },
            endpoint: super::super::completions_url(&format!("http://127.0.0.1:{port}/openai/v1"))
                .unwrap(),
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
