//! Resolve the same provider instance Bamboo uses for an ordinary chat.
//! A vision grant is independent of the text route, even on a single-model host.
use super::{completions_url, read_json, Host, ModelClient, Provider};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct Defaults {
    provider: String,
    // Explicit null means the provider has no saved model. A missing field
    // indicates an incompatible response and must not enable auto-selection.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    model: Option<String>,
    model_error: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
    data: Vec<Entry>,
    bamboo_vision_model: Option<String>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    owned_by: String,
}

impl Entry {
    fn identity(&self) -> Option<(&str, &str)> {
        let (owner, name) = self.id.split_once('/')?;
        (!owner.trim().is_empty()
            && owner == self.owned_by
            && !name.trim().is_empty()
            && !self.id.chars().any(char::is_control))
        .then_some((owner, name))
    }
}

impl Catalog {
    fn exact(&self, id: &str) -> Option<&Entry> {
        let mut matches = self.data.iter().filter(|m| m.id == id);
        let entry = matches.next()?;
        entry.identity()?;
        matches.next().is_none().then_some(entry)
    }

    fn select(
        &self,
        defaults: Option<Defaults>,
        expected: Option<&str>,
    ) -> Result<(&str, Option<&str>)> {
        let vision = self
            .bamboo_vision_model
            .as_deref()
            .and_then(|id| self.exact(id));
        let text = if let Some(defaults) = defaults {
            ensure!(
                defaults.model_error.is_none(),
                "Bamboo rejected the configured chat model"
            );
            let owner = defaults.provider;
            ensure!(
                !owner.is_empty() && !owner.contains('/'),
                "invalid Bamboo provider"
            );
            if let Some(name) = defaults.model {
                self.exact(&format!("{owner}/{name}"))
                    .context("Bamboo chat model is missing from the catalog")?
            } else {
                let mut entries = self.data.iter().filter(|entry| entry.owned_by == owner);
                let first = entries
                    .next()
                    .context("no models for the default Bamboo account")?;
                ensure!(
                    entries.next().is_none(),
                    "select a default chat model in Bamboo"
                );
                self.exact(&first.id).context("invalid catalog entry")?
            }
        } else {
            // Older versions exposed only a pinned Vision selection.
            vision.context("Bamboo does not advertise a default model")?
        };
        let matches = |entry: &Entry| {
            expected.is_none_or(|id| {
                id == entry.id || entry.identity().is_some_and(|(_, name)| name == id)
            })
        };
        let text = if matches(text) {
            text
        } else {
            vision
                .filter(|entry| matches(entry))
                .context("Bamboo model does not match --model")?
        };
        // Do not let an explicit CLI pin switch to a different account for images.
        let vision = vision.filter(|entry| expected.is_none() || text.id == entry.id);
        Ok((&text.id, vision.map(|entry| entry.id.as_str())))
    }
}

#[derive(Debug)]
pub(crate) enum Setup {
    Connection,
    Chat,
    Vision,
}
impl std::fmt::Display for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Connection => "Cannot reach Bamboo on loopback",
            Self::Chat => "Check the default chat model in Bamboo",
            Self::Vision => "Choose an available Vision model in Bamboo",
        })
    }
}

impl Host {
    async fn metadata(&self, path: &str) -> Result<reqwest::Response> {
        self.client
            .get(format!("{}{path}", self.url))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Bamboo metadata unavailable"))
    }
    async fn defaults(&self) -> Result<Option<Defaults>> {
        let response = self.metadata("/api/v1/execute/defaults").await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        ensure!(
            response.status().is_success(),
            "Bamboo defaults unavailable"
        );
        // Ignore all other fields, including prompts and workspace information.
        read_json(response, 2 * 1024 * 1024).await.map(Some)
    }
    async fn catalog(&self) -> Result<Catalog> {
        let response = self.metadata("/openai/v1/models").await?;
        ensure!(response.status().is_success(), "Bamboo catalog unavailable");
        read_json(response, 4 * 1024 * 1024).await
    }
}

impl ModelClient {
    pub(crate) async fn bamboo_models(port: u16) -> Result<Vec<String>> {
        let catalog = Host::new(port)?.catalog().await?;
        let mut ids: Vec<_> = catalog
            .data
            .iter()
            .filter(|e| e.identity().is_some() && e.id.len() <= 512)
            .map(|e| e.id.clone())
            .collect();
        ids.sort();
        // Ambiguous catalog entries cannot be selected, even with a full ID.
        Ok(ids
            .chunk_by(|a, b| a == b)
            .filter(|group| group.len() == 1)
            .map(|group| group[0].clone())
            .collect())
    }

    pub(super) async fn discover(
        port: u16,
        expected: Option<&str>,
        pinned: Option<&str>,
    ) -> Result<Self> {
        let host = Host::new(port)?;
        let (catalog, defaults) = if pinned.is_some() {
            (host.catalog().await.context(Setup::Connection)?, None)
        } else {
            tokio::try_join!(host.catalog(), host.defaults()).context(Setup::Connection)?
        };
        let (model, vision) = if let Some(pin) = pinned {
            let entry = catalog.exact(pin).context(Setup::Chat)?;
            ensure!(
                expected.is_none_or(
                    |id| id == pin || entry.identity().is_some_and(|(_, name)| name == id)
                ),
                "model conflicts with the configured Bamboo selection"
            );
            let vision = catalog
                .bamboo_vision_model
                .as_deref()
                .filter(|id| catalog.exact(id).is_some() && (expected.is_none() || *id == pin));
            (entry.id.as_str(), vision)
        } else {
            catalog.select(defaults, expected).context(Setup::Chat)?
        };
        Ok(Self {
            client: host.client,
            endpoint: completions_url(&format!("{}/openai/v1", host.url))?,
            provider: Provider::Bamboo {
                vision: vision.map(str::to_owned),
            },
            model: model.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        routing::{get, post},
        Json, Router,
    };
    use serde_json::{json, Value};

    const CHAT: &str = "a/remote-magpie/auto/deepseek-flash";
    const VISION: &str = "b/vision";
    fn catalog() -> Catalog {
        serde_json::from_value(
            json!({"data":[{"id":CHAT,"owned_by":"a"},{"id":VISION,"owned_by":"b"}]}),
        )
        .unwrap()
    }
    fn defaults(model: Option<&str>) -> Option<Defaults> {
        Some(Defaults {
            provider: "a".into(),
            model: model.map(str::to_string),
            model_error: None,
        })
    }
    #[test]
    fn single_model_fallback_is_scoped_to_the_account_and_never_grants_vision() {
        let mut c = catalog();
        assert_eq!(c.select(defaults(None), None).unwrap(), (CHAT, None));
        assert!(c.select(defaults(Some("missing")), None).is_err());
        assert!(c.select(None, None).is_err());
        c.bamboo_vision_model = Some("a/missing".into());
        assert_eq!(c.select(defaults(None), None).unwrap(), (CHAT, None));
        c.data[0].owned_by = "b".into();
        assert!(c.select(defaults(None), None).is_err());
        assert!(c
            .select(defaults(Some("remote-magpie/auto/deepseek-flash")), None)
            .is_err());
    }
    #[test]
    fn ambiguous_or_rejected_defaults_never_fall_back_to_another_account() {
        let mut c = catalog();
        c.bamboo_vision_model = Some(VISION.into());
        c.data.push(Entry {
            id: "a/chat".into(),
            owned_by: "a".into(),
        });
        assert!(c.select(defaults(None), None).is_err());
        assert_eq!(
            c.select(defaults(Some("chat")), None).unwrap(),
            ("a/chat", Some(VISION))
        );
        assert_eq!(
            c.select(defaults(Some("chat")), Some("chat")).unwrap(),
            ("a/chat", None)
        );
        assert!(c.select(defaults(Some("chat")), Some("wrong")).is_err());
        let mut rejected = defaults(Some("chat")).unwrap();
        rejected.model_error = Some("rejected".into());
        assert!(c.select(Some(rejected), None).is_err());
        assert!(serde_json::from_value::<Defaults>(json!({"provider":"a"})).is_err());
    }
    #[tokio::test]
    async fn text_and_image_requests_have_separate_pins_and_response_checks() {
        let app=Router::new()
            .route("/api/v1/execute/defaults",get(||async{Json(json!({
                "provider":"a","model":null,"system_prompt":"never forward this"
            }))}))
            .route("/openai/v1/models",get(||async{Json(json!({
                "bamboo_vision_model":VISION,
                "data":[{"id":CHAT,"owned_by":"a"},{"id":VISION,"owned_by":"b"}]
            }))}))
            .route("/openai/v1/chat/completions",post(|Json(body):Json<Value>|async move {
                assert!(!body.to_string().contains("never forward"));
                let (id,answer)=if body["messages"][1]["content"].is_string(){
                    assert_eq!(body["reasoning_effort"],"none");
                    assert!(body.get("bamboo_require_vision").is_none());
                    (CHAT,"Hello")
                }else{
                    assert_eq!(body["bamboo_require_vision"],true);
                    assert!(body.get("reasoning_effort").is_none());
                    (VISION,"{}")
                };
                assert_eq!(body["model"],id);
                Json(json!({"model":id,"choices":[{"finish_reason":"stop","message":{"content":answer}}]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let m = ModelClient::discover(port, None, None).await.unwrap();
        let custom = ModelClient::discover(port, None, Some(CHAT)).await.unwrap();
        assert_eq!(custom.model_id(false), CHAT);
        assert_eq!(custom.model_id(true), VISION);
        assert!(ModelClient::discover(port, None, Some("missing"))
            .await
            .is_err());
        assert!(ModelClient::discover(port, Some(VISION), Some(CHAT))
            .await
            .is_err());
        assert_eq!(m.chat("hi", |_| {}).await.unwrap(), "Hello");
        let _: Value = m
            .complete("check", json!([{"type":"image_url"}]), true)
            .await
            .unwrap();
        let pinned = ModelClient::discover(port, Some(CHAT), None).await.unwrap();
        assert!(!pinned.supports_vision());
        assert!(pinned
            .chat_request("check", json!([]), true, false)
            .await
            .is_err());
    }
}
