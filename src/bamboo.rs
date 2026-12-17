//! A loopback-only, stateless client. Provider credentials stay with Bamboo.
mod stream;

use anyhow::{bail, ensure, Context, Result};
use reqwest::{Client, RequestBuilder};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(crate) struct Bamboo {
    host: Host,
    model: String,
}

#[derive(Clone)]
pub(crate) struct Host {
    client: Client,
    url: String,
}

async fn response(request: RequestBuilder, limit: usize) -> Result<Value> {
    read_json(send(request).await?, limit).await
}

async fn send(request: RequestBuilder) -> Result<reqwest::Response> {
    let response = request.send().await.context("Bamboo request failed")?;
    ensure!(
        response.status().is_success(),
        "Bamboo returned HTTP {}",
        response.status()
    );
    Ok(response)
}

async fn read_json<T: DeserializeOwned>(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<T> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= limit,
            "Bamboo response too large"
        );
        body.extend_from_slice(&chunk);
    }
    // Typed decoding errors may quote text supplied by the provider.
    serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("invalid Bamboo response"))
}

// Match the catalog selection, never pick an account or a newer model
// from the list. Preserve nested gateway IDs on every step.
fn deepseek_flash(name: &str) -> bool {
    let leaf = name.rsplit('/').next().unwrap_or_default();
    matches!(leaf, "deepseek-flash" | "deepseek-v4.1-flash")
        || leaf
            .strip_prefix("dashscope.deepseek-v4.1-flash-")
            .is_some_and(|version| {
                version.len() == 4 && version.bytes().all(|b| b.is_ascii_digit())
            })
}

impl Host {
    pub(crate) fn new(port: u16) -> Result<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(45))
            .build()?;
        let url = format!("http://127.0.0.1:{port}");
        Ok(Self { client, url })
    }

    pub(crate) async fn tools(&self) -> Result<Value> {
        response(
            self.client.get(format!("{}/api/v1/mcp/tools", self.url)),
            4 * 1024 * 1024,
        )
        .await
    }

    pub(crate) async fn execute(
        &self,
        alias: &str,
        args: &serde_json::Map<String, Value>,
    ) -> Result<String> {
        let parameters: Vec<_> = args
            .iter()
            .map(|(name, value)| json!({"name":name,"value":value.to_string()}))
            .collect();
        let body = json!({"tool_name":alias,"parameters":parameters});
        let response = response(
            self.client
                .post(format!("{}/api/v1/tools/execute", self.url))
                .header("X-Bamboo-MCP-Alias", alias)
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(&body)?),
            256 * 1024,
        )
        .await?;
        let payload: Value =
            serde_json::from_str(response["result"].as_str().context("missing tool result")?)?;
        ensure!(
            payload["tool_name"] == alias && payload["success"] == true,
            "Bamboo tool failed or returned a different identity"
        );
        let text = payload["result"].as_str().context("invalid tool result")?;
        // Older hosts may omit the images field and leave only MCP's
        // placeholder. Neither form is a complete result for this text agent.
        let text_only = match payload.get("images") {
            None | Some(Value::Null) => true,
            Some(Value::Array(images)) => images.is_empty(),
            Some(_) => false,
        };
        ensure!(
            text_only && !text.contains("[image returned:"),
            "Nova Agent does not support MCP image results. Check the tool before retrying."
        );
        Ok(text.to_owned())
    }
}

impl Bamboo {
    pub(crate) async fn connect(port: u16, expected: Option<&str>) -> Result<Self> {
        let host = Host::new(port)?;
        let url = format!("{}/openai/v1", host.url);
        let catalog = response(host.client.get(format!("{url}/models")), 4 * 1024 * 1024).await?;
        let model = catalog["bamboo_vision_model"].as_str().context(
            "No admitted Bamboo Vision model. Configure DeepSeek V4.1 Flash in Bamboo and use a host with Vision discovery."
        )?;
        let Some((account, name)) = model.split_once('/') else {
            bail!("invalid Vision identity")
        };
        ensure!(
            !account.is_empty()
                && !name.is_empty()
                && !model.chars().any(char::is_control)
                && expected.map_or_else(|| deepseek_flash(name), |id| id == model || id == name)
                && catalog["data"].as_array().is_some_and(|entries| entries
                    .iter()
                    .any(|m| m["id"] == model && m["owned_by"] == account)),
            "Bamboo Vision does not match the requested model or is unavailable"
        );
        eprintln!("Bamboo model {model:?} selected.");
        Ok(Self {
            host,
            model: model.into(),
        })
    }

    fn chat_request(
        &self,
        instructions: &str,
        content: Value,
        vision: bool,
        stream: bool,
    ) -> Result<RequestBuilder> {
        let mut body = json!({
            "model":self.model, "stream":stream,
            "messages":[
                {"role":"system","content":instructions},
                {"role":"user","content":content}
            ]
        });
        if vision {
            body["bamboo_require_vision"] = json!(true);
        }
        if deepseek_flash(&self.model) {
            body["reasoning_effort"] = json!("none");
        }
        Ok(self
            .host
            .client
            .post(format!("{}/openai/v1/chat/completions", self.host.url))
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&body)?))
    }

    pub(crate) async fn complete<T: DeserializeOwned>(
        &self,
        instructions: &str,
        content: Value,
        vision: bool,
    ) -> Result<T> {
        let started = Instant::now();
        let request = self.chat_request(instructions, content, vision, false)?;
        let result = response(request, 64 * 1024).await?;
        eprintln!(
            "Bamboo model round trip {} ms (requested reasoning_effort={}).",
            started.elapsed().as_millis(),
            if deepseek_flash(&self.model) {
                "none"
            } else {
                "default"
            }
        );
        let choice = &result["choices"][0];
        ensure!(
            result["model"] == self.model
                && choice["finish_reason"] == "stop"
                && choice["message"]["tool_calls"].is_null(),
            "unexpected or incomplete Bamboo model response"
        );
        let raw = choice["message"]["content"]
            .as_str()
            .context("missing decision")?;
        serde_json::from_str(raw).map_err(|_| anyhow::anyhow!("invalid action from Bamboo model"))
    }
}

#[cfg(test)]
mod tests {
    use super::deepseek_flash;
    #[test]
    fn default_accepts_ds41_and_dated_magpie_routes_only() {
        for id in [
            "deepseek-flash",
            "deepseek-v4.1-flash",
            "remote-magpie/auto/dashscope.deepseek-v4.1-flash-1017",
            "remote-magpie/auto/dashscope.deepseek-v4.1-flash-1214",
        ] {
            assert!(deepseek_flash(id));
        }
        for id in [
            "deepseek-v4-pro",
            "other",
            "fake-deepseek-flash",
            "dashscope.deepseek-v4.1-flash-1214-other",
            "deepseek-flash/other",
        ] {
            assert!(!deepseek_flash(id));
        }
    }
}
