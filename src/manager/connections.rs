//! Connection settings expose only endpoint metadata and API-key presence.
//! No user-supplied commands, arbitrary environment names or provider errors.
use crate::{
    config::{self, Backend, Config, Transport},
    provider::{self, ModelClient},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

const BAMBOO: &str = "http://127.0.0.1:9562/openai/v1";

fn describe(client: &ModelClient) -> Value {
    json!({"model":client.model_id(false),
        "vision_model":client.supports_vision().then(||client.model_id(true))})
}

pub(super) async fn current() -> Result<Value> {
    let cfg = config::load().map_err(|_| anyhow!("config"))?;
    let mut state = json!({"base_url":"","model":"","vision":false,"vision_model":null,
        "auth":"none","status":"configured","acp_available":cfg.acp().is_some()});
    match cfg.backend {
        Backend::Bamboo { model } => {
            state["pinned"] = json!(&model);
            if let Some(id) = &model {
                state["model"] = json!(id);
            }
            state["kind"] = json!("bamboo");
            state["base_url"] = json!(BAMBOO);
            match ModelClient::from_backend(Backend::Bamboo { model }, 9562, None).await {
                Ok(client) => {
                    let route = describe(&client);
                    state["model"] = route["model"].clone();
                    state["vision_model"] = route["vision_model"].clone();
                    state["vision"] = json!(client.supports_vision());
                    state["status"] = json!("ready");
                }
                Err(_) => state["status"] = json!("unavailable"),
            }
        }
        Backend::OnDevice { model } => {
            state["kind"] = json!("on-device");
            state["model"] = json!(model);
            state["status"] = json!(if local_available(model).await {
                "ready"
            } else {
                "unavailable"
            });
        }
        Backend::Local {} => {
            state["kind"] = json!("local");
            state["status"] = json!("ready");
        }
        Backend::Acp { .. } => state["kind"] = json!("acp"),
        Backend::OpenaiCompatible {
            base_url,
            model,
            api_key_env,
            vision,
            endpoint,
            transport,
        } => {
            provider::completions_url(&base_url).map_err(|_| anyhow!("config"))?;
            state["kind"] = json!("openai-compatible");
            state["base_url"] = json!(base_url);
            state["model"] = json!(model);
            state["vision"] = json!(vision);
            state["endpoint"] = json!(endpoint);
            state["transport"] = json!(transport);
            if vision {
                state["vision_model"] = json!(model);
            }
            state["auth"] = json!(match api_key_env.as_deref() {
                Some("keychain") => "keychain",
                Some(_) => "env",
                None => "none",
            });
        }
    }
    Ok(state)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    action: String,
    kind: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    vision: bool,
    #[serde(default)]
    transport: Transport,
    #[serde(default)]
    endpoint: bool,
    #[serde(default)]
    key: String,
    auth: Option<String>,
}

impl Input {
    fn backend(&self, cfg: &Config) -> Result<Backend> {
        let auth = self.auth.as_deref().unwrap_or("none");
        ensure!(matches!(auth, "none" | "env" | "keychain"), "invalid");
        if self.kind != "openai-compatible" {
            ensure!(self.key.is_empty() && auth == "none", "credential");
            return match self.kind.as_str() {
                "bamboo" => {
                    ensure!(
                        self.model.len() <= 512 && !self.model.chars().any(char::is_control),
                        "invalid"
                    );
                    Ok(Backend::Bamboo {
                        model: (!self.model.is_empty()).then(|| self.model.clone()),
                    })
                }
                "on-device"
                    if self.action == "save"
                        && matches!(self.model.as_str(), "qwen" | "vlx" | "dexter") =>
                {
                    Ok(Backend::OnDevice {
                        model: self.model.clone(),
                    })
                }
                "local" => Ok(Backend::Local {}),
                "acp" => cfg.acp().cloned().context("acp"),
                _ => bail!("invalid"),
            };
        }
        ensure!(!self.endpoint || self.action != "list", "invalid");
        let url = self.base_url.trim();
        let url = if self.endpoint {
            url
        } else {
            url.trim_end_matches('/')
        };
        let model = self.model.trim();
        ensure!(
            url.len() <= 2048 && provider::completions_url(url).is_ok(),
            "invalid"
        );
        ensure!(
            (self.action == "list" || !model.is_empty())
                && model.len() <= 512
                && !model.chars().any(char::is_control),
            "invalid"
        );
        let api_key_env = if !self.key.is_empty() {
            ensure!(
                self.key.len() <= 8192
                    && self.key.bytes().all(|c| c.is_ascii_graphic())
                    && !url.contains(&self.key)
                    && !model.contains(&self.key),
                "credential"
            );
            Some("keychain".to_owned())
        } else if auth != "none" {
            let Backend::OpenaiCompatible {
                base_url,
                api_key_env: Some(name),
                endpoint,
                ..
            } = &cfg.backend
            else {
                bail!("credential")
            };
            ensure!(
                self.endpoint == *endpoint
                    && (if *endpoint {
                        base_url.as_str()
                    } else {
                        base_url.trim_end_matches('/')
                    }) == url
                    && (name == "keychain") == (auth == "keychain"),
                "credential"
            );
            Some(name.clone())
        } else {
            None
        };
        Ok(Backend::OpenaiCompatible {
            base_url: url.into(),
            model: model.into(),
            vision: self.vision,
            endpoint: self.endpoint,
            transport: self.transport,
            api_key_env,
        })
    }
}

async fn local_available(id: String) -> bool {
    tokio::task::spawn_blocking(move || crate::models::ready(&id).is_ok())
        .await
        .unwrap_or(false)
}

pub(super) async fn apply(input: Value) -> Result<Value> {
    let input: Input = serde_json::from_value(input).map_err(|_| anyhow!("invalid"))?;
    ensure!(
        matches!(input.action.as_str(), "list" | "test" | "save"),
        "invalid"
    );
    let cfg = config::load().map_err(|_| anyhow!("config"))?;
    let mut backend = input.backend(&cfg)?;
    if let Backend::OnDevice { model } = &backend {
        ensure!(local_available(model.clone()).await, "local_unavailable");
    }
    let supplied = (!input.key.is_empty()).then_some(input.key);
    if matches!(&backend, Backend::Bamboo { model: Some(_) }) && input.action == "save" {
        ModelClient::from_backend(backend.clone(), 9562, None)
            .await
            .map_err(|_| anyhow!("connection"))?;
    }
    if input.action == "save" {
        tokio::task::spawn_blocking(move || config::save(&backend, supplied.as_deref()))
            .await
            .map_err(|_| anyhow!("save"))?
            .map_err(|e| {
                if e.to_string() == "credential" {
                    anyhow!("credential")
                } else {
                    anyhow!("save")
                }
            })?;
        return current().await;
    }
    let mut key = supplied;
    if let Backend::OpenaiCompatible {
        base_url,
        api_key_env,
        endpoint,
        ..
    } = &mut backend
    {
        if key.is_none() {
            key = config::secret(api_key_env.as_deref(), base_url, *endpoint)
                .map_err(|_| anyhow!("credential"))?;
        }
        // The probe resolves an existing credential or uses a transient API
        // key. Never fall back to a second credential source inside the client.
        *api_key_env = None;
    } else if matches!(backend, Backend::Acp { .. } | Backend::Local {}) {
        bail!("invalid");
    }
    tokio::time::timeout(
        Duration::from_secs(20),
        request(backend, key.as_deref(), input.action == "list"),
    )
    .await
    .map_err(|_| anyhow!("connection"))?
    .map_err(|_| anyhow!("connection"))
}

async fn request(backend: Backend, key: Option<&str>, list: bool) -> Result<Value> {
    if let (true, Backend::OpenaiCompatible { base_url, .. }) = (list, &backend) {
        return Ok(json!({"models":provider::compatible_models(base_url,key).await?}));
    }
    if list {
        return Ok(json!({"models":ModelClient::bamboo_models(9562).await?}));
    }
    let client = ModelClient::from_backend(backend, 9562, None).await?;
    client.probe(key).await?;
    Ok(describe(&client))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::HeaderMap,
        routing::{get, post},
        Json, Router,
    };

    #[test]
    fn local_selection_is_limited_to_installed_model_types_and_never_lists_remotes() {
        for (id, action, ok) in [
            ("qwen", "save", true),
            ("dexter", "save", true),
            ("vlx", "save", true),
            ("qwen", "list", false),
            ("whisper", "save", false),
            ("../path", "save", false),
        ] {
            let input: Input =
                serde_json::from_value(json!({"action":action,"kind":"on-device","model":id}))
                    .unwrap();
            assert_eq!(input.backend(&Config::default()).is_ok(), ok);
        }
    }

    #[test]
    fn no_new_commands_or_credential_destinations() {
        let cfg = Config::default();
        assert!(serde_json::from_value::<Input>(
            json!({"action":"save","kind":"acp","command":"test"})
        )
        .is_err());
        let input: Input = serde_json::from_value(json!({"action":"save","kind":"acp"})).unwrap();
        assert!(input.backend(&cfg).is_err());
        for name in ["keychain", "NOVA_API_KEY"] {
            let mut cfg = Config::default();
            cfg.backend = Backend::OpenaiCompatible {
                base_url: "https://example.org/v1/".into(),
                model: "id".into(),
                api_key_env: Some(name.into()),
                transport: Transport::Auto,
                endpoint: false,
                vision: false,
            };
            let auth = if name == "keychain" {
                "keychain"
            } else {
                "env"
            };
            for (url, ok) in [
                ("https://example.org/v1", true),
                ("https://example.org/other", false),
                ("https://example.org.evil.test/v1", false),
                ("https://user@example.org/v1", false),
            ] {
                let input: Input = serde_json::from_value(json!({
                    "action":"test","kind":"openai-compatible","base_url":url,
                    "model":"id","auth":auth,
                }))
                .unwrap();
                assert_eq!(input.backend(&cfg).is_ok(), ok);
            }
        }
    }

    #[tokio::test]
    async fn provider_list_and_test_use_transient_key_without_echoing_it() {
        let router=Router::new()
            .route("/proxy/v1/models", get(|headers:HeaderMap|async move {
                assert_eq!(headers["authorization"],"Bearer fixture-value");
                Json(json!({"data":[{"id":"demo"},{"id":"demo"},{"id":"fixture-value"}]}))
            }))
            .route("/proxy/v1/chat/completions",post(|headers:HeaderMap,Json(body):Json<Value>|async move{
                assert_eq!(headers["authorization"],"Bearer fixture-value");
                assert_eq!(body["messages"][1]["content"],"ping");
                assert_eq!(body["stream"],false);
                Json(json!({"model":"demo","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"fixture-value"}}]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/proxy/v1/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut input = json!({"action":"list","kind":"openai-compatible","base_url":url,"key":"fixture-value"});
        assert_eq!(
            apply(input.clone()).await.unwrap(),
            json!({"models":["demo"]})
        );
        input["action"] = json!("test");
        input["model"] = json!("demo");
        assert_eq!(
            apply(input.clone()).await.unwrap(),
            json!({"model":"demo","vision_model":null})
        );
        input["model"] = json!("different");
        assert_eq!(apply(input).await.unwrap_err().to_string(), "connection");
    }
}
