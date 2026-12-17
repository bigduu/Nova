//! HTTP planning with a pinned provider and optional, loopback-only Bamboo tools.
//! Provider credentials are attached only to the selected completion endpoint.
mod stream;

use crate::config::{self, Backend};
use anyhow::{bail, ensure, Context, Result};
use reqwest::{
    header::{HeaderValue, AUTHORIZATION},
    Client, RequestBuilder, Url,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(crate) struct ModelClient {
    client: Client,
    endpoint: Url,
    provider: Provider,
    model: String,
}

#[derive(Clone)]
enum Provider {
    Bamboo,
    Compatible {
        base_url: String,
        api_key_env: Option<String>,
        vision: bool,
    },
}

pub(crate) struct Host {
    client: Client,
    url: String,
}

async fn response(request: RequestBuilder, limit: usize) -> Result<Value> {
    read_json(send(request).await?, limit).await
}

async fn send(request: RequestBuilder) -> Result<reqwest::Response> {
    let response = request
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("HTTP request failed"))?;
    ensure!(
        response.status().is_success(),
        "Server returned HTTP {}",
        response.status().as_u16()
    );
    Ok(response)
}

async fn read_json<T: DeserializeOwned>(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<T> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("HTTP response interrupted"))?
    {
        ensure!(body.len() + chunk.len() <= limit, "HTTP response too large");
        body.extend_from_slice(&chunk);
    }
    // Typed decoding errors may quote text supplied by the provider.
    serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("invalid JSON response"))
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

fn client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(45))
        .resolve("localhost", std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .build()?)
}

fn completions_url(base: &str) -> Result<Url> {
    ensure!(
        !base.contains(['\\', '@']) && !base.chars().any(|c| c.is_whitespace() || c.is_control()),
        "invalid provider base_url"
    );
    let mut url = Url::parse(base).context("invalid provider base_url")?;
    let loopback = url.host_str().is_some_and(|name| {
        matches!(name, "localhost" | "[::1]")
            || name
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    ensure!(
        (url.scheme() == "https" || (loopback && url.scheme() == "http"))
            && url.host().is_some()
            && url.port() != Some(0)
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "use an HTTPS or loopback HTTP base_url without credentials, query or fragment"
    );
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("invalid provider base_url"))?
        .pop_if_empty()
        .extend(["chat", "completions"]);
    Ok(url)
}

fn bearer(key: &str) -> Result<HeaderValue> {
    ensure!(
        !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic()),
        "invalid provider key"
    );
    let mut value = HeaderValue::from_str(&format!("Bearer {key}"))?;
    value.set_sensitive(true);
    Ok(value)
}

impl Host {
    pub(crate) fn new(port: u16) -> Result<Self> {
        let client = client()?;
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

impl ModelClient {
    pub(crate) async fn connect(port: u16, expected: Option<&str>) -> Result<Self> {
        Self::from_backend(config::load()?.backend, port, expected).await
    }

    pub(crate) async fn from_backend(
        backend: Backend,
        port: u16,
        expected: Option<&str>,
    ) -> Result<Self> {
        match backend {
            Backend::Bamboo {} => Self::discover(port, expected).await,
            Backend::OpenaiCompatible {
                base_url,
                model,
                api_key_env,
                vision,
            } => {
                ensure!(
                    !model.trim().is_empty()
                        && !model.chars().any(char::is_control)
                        && expected.is_none_or(|id| id == model),
                    "configured provider model is invalid or does not match --model"
                );
                Ok(Self {
                    client: client()?,
                    endpoint: completions_url(&base_url)?,
                    provider: Provider::Compatible {
                        base_url,
                        api_key_env,
                        vision,
                    },
                    model,
                })
            }
            Backend::Local {} => bail!("local mode has no model provider"),
            Backend::Acp { .. } => bail!("ACP sessions cannot be used for HTTP model requests"),
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        match self.provider {
            Provider::Bamboo => "Bamboo",
            Provider::Compatible { .. } => "OpenAI-compatible provider",
        }
    }

    pub(crate) fn supports_vision(&self) -> bool {
        match self.provider {
            Provider::Bamboo => true,
            Provider::Compatible { vision, .. } => vision,
        }
    }

    fn disable_reasoning(&self) -> bool {
        matches!(self.provider, Provider::Bamboo) && deepseek_flash(&self.model)
    }

    async fn discover(port: u16, expected: Option<&str>) -> Result<Self> {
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
            client: host.client,
            endpoint: completions_url(&url)?,
            provider: Provider::Bamboo,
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
        ensure!(
            !vision || self.supports_vision(),
            "image sharing disabled for this provider"
        );
        ensure!(
            content.is_string() || vision,
            "text-only requests cannot contain image parts"
        );
        let mut body = json!({
            "model":self.model, "stream":stream,
            "messages":[
                {"role":"system","content":instructions},
                {"role":"user","content":content}
            ]
        });
        if vision && matches!(self.provider, Provider::Bamboo) {
            body["bamboo_require_vision"] = json!(true);
        }
        if self.disable_reasoning() {
            body["reasoning_effort"] = json!("none");
        }
        let mut request = self.client.post(self.endpoint.clone());
        // Planner setup may be speculative. Read credentials only for real requests.
        if let Provider::Compatible {
            base_url,
            api_key_env,
            ..
        } = &self.provider
        {
            if let Some(key) = config::secret(api_key_env.as_deref(), base_url)? {
                request = request.header(AUTHORIZATION, bearer(&key)?);
            }
        }
        Ok(request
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
        let result: stream::Envelope = read_json(send(request).await?, 64 * 1024).await?;
        eprintln!(
            "{} model round trip {} ms (requested reasoning_effort={}).",
            self.name(),
            started.elapsed().as_millis(),
            if self.disable_reasoning() {
                "none"
            } else {
                "default"
            }
        );
        let raw = result
            .buffered(self.response_model())?
            .content
            .context("missing decision")?;
        serde_json::from_str(&raw).map_err(|_| anyhow::anyhow!("invalid model decision"))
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

#[cfg(test)]
mod compatible;
