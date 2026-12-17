//! One text turn against a trusted, user-configured ACP v1 executable.
//! No screen, MCP server, terminal, or filesystem capability is delegated.
//! A child process still has its own OS permissions. This is not a sandbox.

use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    sync::mpsc,
    time::timeout,
};

const MAX_FRAME: usize = 128 * 1024;
const MAX_TEXT: usize = 32 * 1024;

pub(crate) async fn run(
    command: &str,
    args: &[String],
    goal: &str,
    update: impl Fn(String) + Send + Sync,
) -> Result<String> {
    ensure!(
        !goal.trim().is_empty() && goal.len() <= MAX_TEXT,
        "ACP requires a short text prompt"
    );
    let mut peer = Peer::start(command, args)?;
    let goal = goal.to_owned();
    let (tx, mut rx) = mpsc::channel(8);
    // Stop or a replaced task drops rx. The process owner stays alive just
    // long enough to cancel the outstanding turn and reap the child.
    let task = tokio::spawn(async move {
        let result = tokio::select! {
            biased;
            _ = tx.closed() => Err(anyhow::anyhow!("ACP cancelled")),
            turn = timeout(Duration::from_secs(120), peer.turn(&goal, &tx)) =>
                turn.context("ACP turn timed out").and_then(|r| r),
        };
        peer.close().await;
        result
    });
    while let Some(text) = rx.recv().await {
        update(text);
    }
    task.await.context("ACP worker stopped")?
}

struct Peer {
    child: Child,
    reader: BufReader<ChildStdout>,
    cwd: tempfile::TempDir,
    active: Option<String>,
    answer: String,
    bytes: usize,
}

impl Peer {
    fn start(command: &str, args: &[String]) -> Result<Self> {
        let path = Path::new(command);
        ensure!(path.is_absolute(), "ACP executable path must be absolute");
        #[cfg(windows)]
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe")),
            "ACP on Windows requires an .exe"
        );
        let mut builder = tempfile::Builder::new();
        builder.prefix("nova-acp-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let cwd = builder.tempdir().context("cannot create ACP workspace")?;
        ensure!(
            cwd.path().is_absolute(),
            "ACP requires an absolute workspace"
        );
        let mut cmd = Command::new(path);
        cmd.args(args)
            .current_dir(cwd.path())
            .env_clear()
            .env("HOME", cwd.path())
            .env("USERPROFILE", cwd.path())
            .env("TMPDIR", cwd.path())
            .env("TMP", cwd.path())
            .env("TEMP", cwd.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ["PATH", "SystemRoot"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        #[cfg(windows)]
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().context("cannot start configured ACP agent")?;
        let reader = BufReader::new(child.stdout.take().context("missing ACP stdout")?);
        Ok(Self {
            child,
            reader,
            cwd,
            active: None,
            answer: String::new(),
            bytes: 0,
        })
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        let mut frame = serde_json::to_vec(&message)?;
        ensure!(frame.len() < MAX_FRAME, "ACP request too large");
        frame.push(b'\n');
        let stdin = self.child.stdin.as_mut().context("missing ACP stdin")?;
        stdin.write_all(&frame).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn close(&mut self) {
        let grace = Duration::from_millis(400);
        if timeout(grace, async {
            if let Some(id) = self.active.take() {
                let _ = self
                    .send(json!({
                        "jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": id}
                    }))
                    .await;
            }
            self.child.stdin.take();
            self.child.wait().await
        })
        .await
        .is_err()
        {
            let _ = timeout(grace, self.child.kill()).await;
        }
    }

    async fn turn(&mut self, goal: &str, tx: &mpsc::Sender<String>) -> Result<String> {
        let init = self
            .request(
                1,
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {},
                    "clientInfo": {"name": "nova", "version": env!("CARGO_PKG_VERSION")}
                }),
                tx,
            )
            .await?;
        ensure!(init["protocolVersion"] == 1, "ACP v1 required");
        let session = self
            .request(
                2,
                "session/new",
                json!({
                    "cwd": self.cwd.path().to_str().context("invalid ACP workspace path")?,
                    "mcpServers": []
                }),
                tx,
            )
            .await?;
        let id = session["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .context("missing ACP session ID")?;
        self.active = Some(id.to_owned());
        let result = self
            .request(
                3,
                "session/prompt",
                json!({
                    "sessionId": id, "prompt": [{"type": "text", "text": goal}]
                }),
                tx,
            )
            .await?;
        self.active = None;
        ensure!(result["stopReason"] == "end_turn", "ACP turn incomplete");
        ensure!(!self.answer.trim().is_empty(), "ACP returned no answer");
        Ok(std::mem::take(&mut self.answer))
    }

    async fn request(
        &mut self,
        id: u8,
        method: &str,
        params: Value,
        tx: &mpsc::Sender<String>,
    ) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await?;
        for _ in 0..4096 {
            let mut frame = Vec::new();
            (&mut self.reader)
                .take(MAX_FRAME as u64)
                .read_until(b'\n', &mut frame)
                .await?;
            ensure!(
                frame.last() == Some(&b'\n'),
                "oversized or incomplete ACP frame"
            );
            self.bytes += frame.len();
            ensure!(self.bytes <= 2 * 1024 * 1024, "ACP turn too large");
            let mut message: Value =
                serde_json::from_slice(&frame).map_err(|_| anyhow::anyhow!("invalid ACP frame"))?;
            ensure!(message["jsonrpc"] == "2.0", "invalid ACP envelope");
            if let Some(method) = message.get("method") {
                ensure!(method.is_string(), "invalid ACP method");
                if let Some(request_id) = message.get("id") {
                    ensure!(
                        request_id.is_number() || request_id.is_string(),
                        "invalid ACP request ID"
                    );
                    // Deny even when the agent supplies only allow options.
                    let reply = if method == "session/request_permission" {
                        json!({"jsonrpc":"2.0","id":request_id,"result":{"outcome":{"outcome":"cancelled"}}})
                    } else {
                        json!({"jsonrpc":"2.0","id":request_id,"error":{"code":-32601,"message":"Method not found"}})
                    };
                    self.send(reply).await?;
                } else if method == "session/update" {
                    if let Some(display) = self.update(&message["params"])? {
                        tx.send(display).await.context("ACP cancelled")?;
                    }
                }
                continue;
            }
            ensure!(message["id"] == id, "mismatched ACP response");
            if let Some(err) = message.get("error") {
                if err["code"] == -32000 {
                    bail!("ACP agent requires authentication")
                }
                bail!("ACP agent rejected {method}")
            }
            ensure!(message["result"].is_object(), "missing ACP result");
            return Ok(message["result"].take());
        }
        bail!("too many ACP events")
    }

    fn update(&mut self, params: &Value) -> Result<Option<String>> {
        let Some(id) = self.active.as_deref() else {
            return Ok(None);
        };
        ensure!(params["sessionId"] == id, "unexpected ACP session");
        let update = &params["update"];
        let content = &update["content"];
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") if content["type"] == "text" => {
                let chunk = content["text"].as_str().context("missing ACP text")?;
                ensure!(
                    self.answer.len() + chunk.len() <= MAX_TEXT,
                    "ACP answer too large"
                );
                self.answer.extend(chunk.chars().filter(visible));
                Ok(Some(self.answer.clone()))
            }
            Some("plan") => {
                let plan = update["entries"]
                    .as_array()
                    .context("missing ACP checklist")?
                    .iter()
                    .take(12)
                    .filter_map(|entry| {
                        let mark = match entry["status"].as_str()? {
                            "pending" => "○",
                            "in_progress" => "◉",
                            "completed" => "✓",
                            _ => return None,
                        };
                        let text: String = entry["content"]
                            .as_str()?
                            .chars()
                            .filter(visible)
                            .take(160)
                            .collect();
                        Some(format!("{mark} {text}"))
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok((!plan.is_empty()).then_some(plan))
            }
            // Never render agent_thought_chunk, tool arguments, or raw JSON.
            _ => Ok(None),
        }
    }
}

fn visible(c: &char) -> bool {
    *c == '\n'
        || (!c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

#[cfg(test)]
mod tests;
