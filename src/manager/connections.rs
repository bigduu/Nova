//! Convert the model center form to a validated backend. A connection snapshot
//! never contains credentials, environment variable names or ACP command lines.
use super::controller::{Auth, Connection, Error, Input, Kind, Status};
use crate::{
    config::{self, Backend, Config},
    provider::{self, ModelClient},
};
use std::time::Duration;
use tokio::{task::spawn_blocking, time::timeout};

const BAMBOO_PORT: u16 = 9562;
const TIMEOUT: Duration = Duration::from_secs(20);

impl Connection {
    fn describe(&mut self, client: &ModelClient) {
        self.model = client.model_id(false).into();
        self.vision = client.supports_vision();
        self.vision_model = self.vision.then(|| client.model_id(true).into());
        self.status = Status::Ready;
    }

    fn from_backend(backend: &Backend, acp_available: bool) -> Result<Self, Error> {
        let mut state = Self {
            acp_available,
            ..Default::default()
        };
        match backend {
            Backend::Bamboo { model } => {
                state.pinned = model.clone();
                state.model = model.clone().unwrap_or_default();
                state.base_url = format!("http://127.0.0.1:{BAMBOO_PORT}/openai/v1");
            }
            Backend::OnDevice { model } => {
                state.kind = Kind::OnDevice;
                state.model = model.clone();
            }
            Backend::Local {} => {
                state.kind = Kind::Local;
                state.status = Status::Ready;
            }
            Backend::Acp { .. } => state.kind = Kind::Acp,
            Backend::OpenaiCompatible {
                base_url,
                model,
                api_key_env,
                vision,
                endpoint,
                transport,
            } => {
                provider::completions_url(base_url).map_err(|_| Error::Config)?;
                state.kind = Kind::Compatible;
                state.base_url = base_url.clone();
                state.model = model.clone();
                state.vision = *vision;
                state.endpoint = *endpoint;
                state.transport = *transport;
                state.vision_model = vision.then(|| model.clone());
                state.auth = Auth::from_name(api_key_env.as_deref());
            }
        }
        Ok(state)
    }
}

impl Auth {
    fn from_name(name: Option<&str>) -> Self {
        match name {
            Some("keychain") => Self::Keychain,
            Some(_) => Self::Env,
            None => Self::None,
        }
    }
}

async fn load() -> Result<Config, Error> {
    spawn_blocking(config::load)
        .await
        .map_err(|_| Error::Config)?
        .map_err(|_| Error::Config)
}

pub(super) async fn current() -> Result<Connection, Error> {
    let cfg = load().await?;
    let mut state = Connection::from_backend(&cfg.backend, cfg.acp().is_some())?;
    match cfg.backend {
        backend @ Backend::Bamboo { .. } => {
            match ModelClient::from_backend(backend, BAMBOO_PORT, None).await {
                Ok(client) => state.describe(&client),
                Err(_) => state.status = Status::Unavailable,
            }
        }
        Backend::OnDevice { model } => {
            state.status = if local_available(model).await {
                Status::Ready
            } else {
                Status::Unavailable
            };
        }
        _ => {}
    }
    Ok(state)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    List,
    Test,
    Save,
}

impl Input {
    fn backend(&self, cfg: &Config, operation: Operation) -> Result<Backend, Error> {
        if self.kind != Kind::Compatible && (!self.key.is_empty() || self.auth != Auth::None) {
            return Err(Error::Credential);
        }
        if self.model.len() > 512 || self.model.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        match self.kind {
            Kind::Bamboo => Ok(Backend::Bamboo {
                model: (!self.model.is_empty()).then(|| self.model.clone()),
            }),
            Kind::OnDevice
                if operation == Operation::Save
                    && matches!(self.model.as_str(), "qwen" | "vlx" | "dexter") =>
            {
                Ok(Backend::OnDevice {
                    model: self.model.clone(),
                })
            }
            Kind::Local if operation == Operation::Save => Ok(Backend::Local {}),
            Kind::Acp if operation == Operation::Save => cfg.acp().cloned().ok_or(Error::Acp),
            Kind::Compatible => self.compatible(cfg, operation),
            _ => Err(Error::Invalid),
        }
    }

    fn compatible(&self, cfg: &Config, operation: Operation) -> Result<Backend, Error> {
        let url = self.base_url.trim();
        let url = if self.endpoint {
            url
        } else {
            url.trim_end_matches('/')
        };
        let model = self.model.trim();
        if (self.endpoint && operation == Operation::List)
            || url.len() > 2048
            || provider::completions_url(url).is_err()
            || (operation != Operation::List && model.is_empty())
        {
            return Err(Error::Invalid);
        }
        let api_key_env = if !self.key.is_empty() {
            if self.key.len() > 8192
                || !self.key.bytes().all(|c| c.is_ascii_graphic())
                || url.contains(&self.key)
                || model.contains(&self.key)
            {
                return Err(Error::Credential);
            }
            Some("keychain".into())
        } else if self.auth != Auth::None {
            let Backend::OpenaiCompatible {
                base_url,
                api_key_env: Some(name),
                endpoint,
                ..
            } = &cfg.backend
            else {
                return Err(Error::Credential);
            };
            let original = if *endpoint {
                base_url.as_str()
            } else {
                base_url.trim_end_matches('/')
            };
            if self.endpoint != *endpoint
                || original != url
                || self.auth != Auth::from_name(Some(name))
            {
                return Err(Error::Credential);
            }
            Some(name.clone())
        } else {
            None
        };
        // Keep an existing URL verbatim when merely switching response mode.
        let unchanged = matches!(&cfg.backend, Backend::OpenaiCompatible{base_url,endpoint,..}
            if *endpoint==self.endpoint && base_url==&self.base_url);
        Ok(Backend::OpenaiCompatible {
            base_url: if unchanged {
                self.base_url.clone()
            } else {
                url.into()
            },
            model: model.into(),
            vision: self.vision,
            endpoint: self.endpoint,
            transport: self.transport,
            api_key_env,
        })
    }
}

async fn local_available(id: String) -> bool {
    spawn_blocking(move || crate::models::ready(&id).is_ok())
        .await
        .unwrap_or(false)
}

pub(super) async fn save(input: Input) -> Result<Connection, Error> {
    let cfg = load().await?;
    let backend = input.backend(&cfg, Operation::Save)?;
    match &backend {
        Backend::OnDevice { model } if !local_available(model.clone()).await => {
            return Err(Error::LocalUnavailable)
        }
        Backend::Bamboo { model: Some(_) } => {
            ModelClient::from_backend(backend.clone(), BAMBOO_PORT, None)
                .await
                .map_err(|_| Error::Connection)?;
        }
        _ => {}
    }
    let supplied = (!input.key.is_empty()).then_some(input.key);
    spawn_blocking(move || config::save(&backend, supplied.as_deref()))
        .await
        .map_err(|_| Error::Save)?
        .map_err(|e| {
            if e.to_string() == "credential" {
                Error::Credential
            } else {
                Error::Save
            }
        })?;
    current().await
}

// Consume any existing credential exactly once. A key supplied for a list or
// probe request stays transient, with no fallback to the previous provider.
async fn prepare(input: Input, op: Operation) -> Result<(Backend, Option<String>, bool), Error> {
    spawn_blocking(move || {
        let cfg = config::load().map_err(|_| Error::Config)?;
        let mut backend = input.backend(&cfg, op)?;
        let mut key = (!input.key.is_empty()).then_some(input.key);
        if let Backend::OpenaiCompatible {
            base_url,
            api_key_env,
            endpoint,
            ..
        } = &mut backend
        {
            if key.is_none() {
                key = config::secret(api_key_env.as_deref(), base_url, *endpoint)
                    .map_err(|_| Error::Credential)?;
            }
            *api_key_env = None;
        }
        Ok((backend, key, cfg.acp().is_some()))
    })
    .await
    .map_err(|_| Error::Config)?
}

pub(super) async fn list(input: Input) -> Result<Vec<String>, Error> {
    let (backend, key, _) = prepare(input, Operation::List).await?;
    timeout(TIMEOUT, async {
        match backend {
            Backend::OpenaiCompatible { base_url, .. } => {
                provider::compatible_models(&base_url, key.as_deref()).await
            }
            Backend::Bamboo { .. } => ModelClient::bamboo_models(BAMBOO_PORT).await,
            _ => unreachable!("only HTTP backends allow discovery"),
        }
    })
    .await
    .map_err(|_| Error::Connection)?
    .map_err(|_| Error::Connection)
}

pub(super) async fn test(input: Input) -> Result<Connection, Error> {
    let auth = if input.key.is_empty() {
        input.auth
    } else {
        Auth::None
    };
    let (backend, key, acp_available) = prepare(input, Operation::Test).await?;
    let mut state = Connection::from_backend(&backend, acp_available)?;
    state.auth = auth;
    let client = timeout(TIMEOUT, async {
        let client = ModelClient::from_backend(backend, BAMBOO_PORT, None).await?;
        client.probe(key.as_deref()).await?;
        Ok::<_, anyhow::Error>(client)
    })
    .await
    .map_err(|_| Error::Connection)?
    .map_err(|_| Error::Connection)?;
    state.describe(&client);
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::HeaderMap,
        routing::{get, post},
        Json, Router,
    };
    use serde_json::{json, Value};

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn linux_keeps_downloaded_models_separate_from_http_inference() {
        for id in ["qwen", "dexter", "vlx"] {
            let input = Input {
                kind: Kind::OnDevice,
                model: id.into(),
                ..Default::default()
            };
            assert_eq!(save(input).await.unwrap_err(), Error::LocalUnavailable);
        }
        let cfg = Config::default();
        let input = Input {
            kind: Kind::Compatible,
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "qwen".into(),
            ..Default::default()
        };
        assert!(matches!(
            input.backend(&cfg, Operation::Save),
            Ok(Backend::OpenaiCompatible { .. })
        ));
    }

    #[test]
    fn local_selection_is_limited_to_model_types_and_never_lists_remotes() {
        let cfg = Config::default();
        for (id, ok) in [
            ("qwen", true),
            ("dexter", true),
            ("vlx", true),
            ("whisper", false),
            ("../path", false),
        ] {
            let input = Input {
                kind: Kind::OnDevice,
                model: id.into(),
                ..Default::default()
            };
            assert_eq!(input.backend(&cfg, Operation::Save).is_ok(), ok);
            assert!(input.backend(&cfg, Operation::List).is_err());
            assert!(input.backend(&cfg, Operation::Test).is_err());
        }
    }

    #[test]
    fn no_new_commands_or_credential_destinations() {
        let input = Input {
            kind: Kind::Acp,
            ..Default::default()
        };
        assert!(matches!(
            input.backend(&Config::default(), Operation::Save),
            Err(Error::Acp)
        ));
        for (name, auth) in [("keychain", Auth::Keychain), ("NOVA_API_KEY", Auth::Env)] {
            let mut cfg = Config::default();
            cfg.backend = Backend::OpenaiCompatible {
                base_url: "https://example.org/v1/".into(),
                model: "id".into(),
                api_key_env: Some(name.into()),
                transport: crate::config::Transport::Sse,
                endpoint: false,
                vision: false,
            };
            let conn = Connection::from_backend(&cfg.backend, false).unwrap();
            assert_eq!(conn.auth, auth);
            assert!(conn.input().key.is_empty());
            assert!(conn.input().backend(&cfg, Operation::Save).unwrap() == cfg.backend);
            for (url, endpoint, ok) in [
                ("https://example.org/v1", false, true),
                ("https://example.org/v1/", true, false),
                ("https://example.org/other", false, false),
                ("https://example.org.evil.test/v1", false, false),
                ("https://user@example.org/v1", false, false),
            ] {
                let input = Input {
                    base_url: url.into(),
                    endpoint,
                    ..conn.input()
                };
                assert_eq!(input.backend(&cfg, Operation::Test).is_ok(), ok);
            }
        }
    }

    #[test]
    fn custom_post_path_is_preserved_and_never_used_for_discovery() {
        let input = Input {
            kind: Kind::Compatible,
            base_url: "http://127.0.0.1:4321/exact/".into(),
            model: "id".into(),
            endpoint: true,
            transport: crate::config::Transport::Sse,
            ..Default::default()
        };
        let cfg = Config::default();
        let backend = input.backend(&cfg, Operation::Save).unwrap();
        let conn = Connection::from_backend(&backend, false).unwrap();
        assert_eq!(conn.base_url, input.base_url);
        assert!(conn.endpoint);
        assert_eq!(conn.transport, input.transport);
        assert!(matches!(
            input.backend(&cfg, Operation::List),
            Err(Error::Invalid)
        ));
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
        let mut input = Input {
            kind: Kind::Compatible,
            base_url: url,
            key: "fixture-value".into(),
            ..Default::default()
        };
        assert_eq!(list(input.clone()).await.unwrap(), ["demo"]);
        input.model = "demo".into();
        let result = test(input.clone()).await.unwrap();
        assert_eq!(result.model, "demo");
        assert_eq!(result.status, Status::Ready);
        assert_eq!(result.auth, Auth::None);
        assert!(!format!("{result:?}").contains("fixture-value"));
        input.model = "different".into();
        assert_eq!(test(input).await.unwrap_err(), Error::Connection);
    }
}
