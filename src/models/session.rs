//! Nova Live keeps a single interpreter warm for text and image requests.
//! Only return it to the cache after reading a complete response. Cancelling
//! or timing out drops the in-flight child, including any unread output.
use super::inference;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout},
    sync::Mutex,
    time::{sleep, timeout, Instant},
};

const IDLE: Duration = Duration::from_secs(10 * 60);
// A 9 GB snapshot on an external volume can take tens of minutes to load.
const COLD_TIMEOUT: Duration = Duration::from_secs(45 * 60);
const WARM_TIMEOUT: Duration = Duration::from_secs(180);
static SESSION: Mutex<Option<Worker>> = Mutex::const_new(None);

struct Worker {
    model: String,
    child: Child,
    output: BufReader<ChildStdout>,
    last_use: Instant,
}

impl Worker {
    async fn start(model: String) -> Result<Self> {
        let id = model.clone();
        let mut child = tokio::task::spawn_blocking(move || inference::command(&id))
            .await??
            .arg("--live")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = BufReader::new(child.stdout.take().context("missing local output")?);
        Ok(Self {
            model,
            child,
            output,
            last_use: Instant::now(),
        })
    }
}

pub(crate) fn ready(model: &str) -> Result<()> {
    inference::command(model).map(|_| ())
}

pub(crate) async fn chat(
    goal: &str,
    update: impl FnMut(super::ChatUpdate) + Send,
) -> Result<String> {
    ensure!(
        !goal.trim().is_empty() && goal.len() <= 8192,
        "invalid chat prompt"
    );
    let result = request("qwen", json!({"chat":goal}), update).await?;
    Ok(result.as_str().context("missing local answer")?.to_owned())
}

pub(crate) async fn predict(model: &str, goal: &str, jpeg: &[u8]) -> Result<Value> {
    ensure!(
        !goal.trim().is_empty() && goal.chars().count() <= 2048,
        "invalid instruction"
    );
    let input = json!({"instruction":goal, "jpeg_base64":STANDARD.encode(jpeg)});
    request(model, input, |_| {}).await
}

async fn request(
    model: &str,
    input: Value,
    update: impl FnMut(super::ChatUpdate),
) -> Result<Value> {
    let mut slot = SESSION.lock().await;
    let mut cached = slot.take();
    if let Some(old) = &mut cached {
        if old.model != model {
            old.child.kill().await?;
            cached = None;
        } else if old.child.try_wait()?.is_some() {
            cached = None;
        }
    }
    let (mut worker, limit) = match cached {
        Some(old) => (old, WARM_TIMEOUT),
        None => (Worker::start(model.to_owned()).await?, COLD_TIMEOUT),
    };
    let answer = timeout(limit, async {
        let mut line = serde_json::to_vec(&input)?;
        line.push(b'\n');
        worker
            .child
            .stdin
            .as_mut()
            .context("missing local input")?
            .write_all(&line)
            .await?;
        response(&mut worker.output, input.get("chat").is_some(), update).await
    })
    .await
    .context("local inference timed out")??;
    let last_use = Instant::now();
    worker.last_use = last_use;
    *slot = Some(worker);
    tokio::spawn(async move {
        sleep(IDLE).await;
        let mut slot = SESSION.lock().await;
        if slot
            .as_ref()
            .is_some_and(|worker| worker.last_use == last_use)
        {
            *slot = None;
        }
    });
    Ok(answer)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Event {
    Layer { layer: u16, total: u16 },
    Delta { delta: String },
    Done { done: bool },
    Image { results: [Value; 1] },
}

async fn response(
    output: &mut (impl AsyncBufRead + Unpin),
    chat: bool,
    mut update: impl FnMut(super::ChatUpdate),
) -> Result<Value> {
    let mut text = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        output.take(64 * 1024).read_line(&mut line).await?;
        ensure!(line.ends_with('\n'), "incomplete local response");
        match serde_json::from_str(&line).context("local inference failed")? {
            Event::Layer { layer, total } if layer > 0 && layer <= total && text.is_empty() => {
                if chat {
                    update(super::ChatUpdate::Layer(layer, total));
                }
            }
            Event::Delta { delta } if chat => {
                text.push_str(&delta);
                ensure!(text.len() <= 64 * 1024, "local response too long");
                update(super::ChatUpdate::Answer(text.clone()));
            }
            Event::Done { done: true } if chat && !text.trim().is_empty() => {
                return Ok(Value::String(text))
            }
            Event::Image { results: [result] } if !chat && result.is_object() => return Ok(result),
            _ => anyhow::bail!("invalid local response"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn deltas_and_images_share_a_worker_without_crossing_turns() {
        let mut output = "{\"layer\":1,\"total\":2}\n{\"delta\":\"你\"}\n{\"delta\":\"好\"}\n{\"done\":true}\n{\"results\":[{\"found\":false}]}\n".as_bytes();
        let mut updates = Vec::new();
        let result = response(&mut output, true, |s| updates.push(s))
            .await
            .unwrap();
        assert_eq!(result, "你好");
        use super::super::ChatUpdate::{Answer, Layer};
        assert_eq!(
            updates,
            [Layer(1, 2), Answer("你".into()), Answer("你好".into())]
        );
        assert_eq!(
            response(&mut output, false, |_| panic!()).await.unwrap(),
            json!({"found":false})
        );
    }
    #[tokio::test]
    async fn no_partial_empty_or_wrong_mode_completion() {
        for line in [
            "{\"delta\":\"answer\"}\n",
            "{\"done\":true}\n",
            "{\"results\":[{}]}\n",
            "{\"error\":\"failed\"}\n",
        ] {
            assert!(response(&mut line.as_bytes(), true, |_| {}).await.is_err());
        }
    }
}
