//! HTTP planning with a pinned provider and optional, loopback-only Bamboo tools.
//! Credentials are sent only to the configured completion endpoint or a user-requested catalog on the same base URL.
mod bamboo;
mod stream;
pub(crate) use bamboo::Setup;

use crate::config::{self, Backend, Transport};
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
    Bamboo {
        vision: Option<String>,
    },
    Compatible {
        base_url: String,
        api_key_env: Option<String>,
        endpoint: bool,
        transport: Transport,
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

fn provider_url(base: &str) -> Result<Url> {
    ensure!(
        !base.contains(['\\', '@']) && !base.chars().any(|c| c.is_whitespace() || c.is_control()),
        "invalid provider base_url"
    );
    let url = Url::parse(base).context("invalid provider base_url")?;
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
    Ok(url)
}

pub(crate) fn completions_url(base: &str) -> Result<Url> {
    let mut url = provider_url(base)?;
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

/// Query only the fixed OpenAI-compatible catalog path. Never follow a
/// redirect, even for unauthenticated loopback providers.
pub(crate) async fn compatible_models(base: &str, key: Option<&str>) -> Result<Vec<String>> {
    let mut url = completions_url(base)?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("invalid base URL"))?
        .pop()
        .pop()
        .push("models");
    let mut request = client()?.get(url);
    if let Some(key) = key {
        request = request.header(AUTHORIZATION, bearer(key)?);
    }
    let payload = response(request, 4 * 1024 * 1024).await?;
    let data = payload["data"].as_array().context("missing catalog")?;
    let mut ids: Vec<_> = data
        .iter()
        .filter_map(|m| m["id"].as_str())
        .filter(|id| !id.trim().is_empty() && id.len() <= 512 && !id.chars().any(char::is_control))
        .filter(|id| key.is_none_or(|key| !id.contains(key)))
        .map(str::to_owned)
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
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
            Backend::Bamboo { model } => Self::discover(port, expected, model.as_deref()).await,
            Backend::OpenaiCompatible {
                base_url,
                model,
                api_key_env,
                endpoint,
                transport,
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
                    endpoint: if endpoint {
                        provider_url(&base_url)?
                    } else {
                        completions_url(&base_url)?
                    },
                    provider: Provider::Compatible {
                        base_url,
                        api_key_env,
                        endpoint,
                        transport,
                        vision,
                    },
                    model,
                })
            }
            Backend::Local {} | Backend::OnDevice { .. } => {
                bail!("local mode has no HTTP model provider")
            }
            Backend::Acp { .. } => bail!("ACP sessions cannot be used for HTTP model requests"),
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        match self.provider {
            Provider::Bamboo { .. } => "Bamboo",
            Provider::Compatible { .. } => "OpenAI-compatible provider",
        }
    }

    pub(crate) fn supports_vision(&self) -> bool {
        match &self.provider {
            Provider::Bamboo { vision } => vision.is_some(),
            Provider::Compatible { vision, .. } => *vision,
        }
    }

    pub(crate) fn require_vision(&self) -> Result<()> {
        match self.provider {
            Provider::Bamboo { vision: None } => {
                Err(anyhow::anyhow!("No admitted Bamboo Vision model")).context(Setup::Vision)
            }
            Provider::Compatible { vision: false, .. } => {
                bail!("image sharing disabled for this provider")
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn model_id(&self, image: bool) -> &str {
        if image {
            if let Provider::Bamboo { vision: Some(id) } = &self.provider {
                return id;
            }
        }
        &self.model
    }

    fn disable_reasoning(&self, image: bool) -> bool {
        matches!(self.provider, Provider::Bamboo { .. }) && deepseek_flash(self.model_id(image))
    }

    fn transport(&self) -> Transport {
        match self.provider {
            Provider::Bamboo { .. } => Transport::Auto,
            Provider::Compatible { transport, .. } => transport,
        }
    }

    async fn chat_request(
        &self,
        instructions: &str,
        content: Value,
        vision: bool,
        prefer_stream: bool,
    ) -> Result<RequestBuilder> {
        if vision {
            self.require_vision()?;
        }
        ensure!(
            content.is_string() || vision,
            "text-only requests cannot contain image parts"
        );
        let stream = match self.transport() {
            Transport::Auto => prefer_stream,
            Transport::Sse => true,
            Transport::Json => false,
        };
        let mut body = json!({
            "model":self.model_id(vision), "stream":stream,
            "messages":[
                {"role":"system","content":instructions},
                {"role":"user","content":content}
            ]
        });
        if vision && matches!(self.provider, Provider::Bamboo { .. }) {
            body["bamboo_require_vision"] = json!(true);
        }
        if self.disable_reasoning(vision) {
            body["reasoning_effort"] = json!("none");
        }
        let mut request = self.client.post(self.endpoint.clone());
        if self.transport() != Transport::Auto {
            request = request.header(
                reqwest::header::ACCEPT,
                if stream {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            );
        }
        // Planner setup may be speculative. Read credentials only for real requests.
        if let Provider::Compatible {
            base_url,
            api_key_env,
            endpoint,
            ..
        } = &self.provider
        {
            let key = if api_key_env.as_deref() == Some("keychain") {
                // Unlocking the system keyring can open a dialog. Keep the
                // runtime available for streaming and cancellation while it waits.
                let (url, endpoint) = (base_url.clone(), *endpoint);
                tokio::task::spawn_blocking(move || {
                    config::secret(Some("keychain"), &url, endpoint)
                })
                .await??
            } else {
                config::secret(api_key_env.as_deref(), base_url, *endpoint)?
            };
            if let Some(key) = key {
                request = request.header(AUTHORIZATION, bearer(&key)?);
            }
        }
        Ok(request
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&body)?))
    }

    /// A fixed text-only probe. Do not include user input, app details,
    /// desktop captures or the assistant response in the settings UI.
    pub(crate) async fn probe(&self, key: Option<&str>) -> Result<()> {
        let mut request = self
            .chat_request("Reply only OK.", json!("ping"), false, false)
            .await?;
        if let Some(key) = key {
            ensure!(
                matches!(
                    self.provider,
                    Provider::Compatible {
                        api_key_env: None,
                        ..
                    }
                ),
                "unexpected credential"
            );
            request = request.header(AUTHORIZATION, bearer(key)?);
        }
        self.read_reply(request, false, stream::Sink::Complete)
            .await?;
        Ok(())
    }

    pub(crate) async fn complete<T: DeserializeOwned>(
        &self,
        instructions: &str,
        content: Value,
        vision: bool,
    ) -> Result<T> {
        let started = Instant::now();
        let request = self
            .chat_request(instructions, content, vision, false)
            .await?;
        let raw = self
            .read_reply(request, vision, stream::Sink::Complete)
            .await?;
        eprintln!(
            "{} model round trip {} ms (requested reasoning_effort={}).",
            self.name(),
            started.elapsed().as_millis(),
            if self.disable_reasoning(vision) {
                "none"
            } else {
                "default"
            }
        );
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
