//! The page is embedded in Nova. Its API is separate from MCP, bound to an
//! ephemeral loopback port and only accessible from the page opened by Nova.
mod connections;
mod downloads;

use anyhow::{Context, Result};
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::{net::TcpListener, runtime::Handle, sync::OnceCell};

static PAGE: OnceCell<String> = OnceCell::const_new();

struct Manager {
    host: String,
    token: String,
    downloads: downloads::Downloads,
}

async fn start() -> Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let host = listener.local_addr()?.to_string();
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("missing system randomness"))?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    // A fragment is not sent in HTTP requests. The page removes it immediately.
    let url = format!("http://{host}/#{token}");
    let state = Arc::new(Manager {
        host,
        token,
        downloads: Default::default(),
    });
    let app = router(state);
    tokio::spawn(async move {
        if axum::serve(listener, app).await.is_err() {
            tracing::warn!("Nova model manager stopped");
        }
    });
    Ok(url)
}

fn router(state: Arc<Manager>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("index.html")) }))
        .route(
            "/nova.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("nova.css"),
                )
            }),
        )
        .route(
            "/nova.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("nova.js"),
                )
            }),
        )
        .route("/api/{name}", post(api))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), protect))
        .with_state(state)
}

impl Manager {
    fn authorized(&self, headers: &HeaderMap, api: bool) -> bool {
        let value = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        value("host") == Some(self.host.as_str())
            && (!api
                || (value("origin") == Some(format!("http://{}", self.host).as_str())
                    && value("x-nova-session") == Some(self.token.as_str())
                    && value("sec-fetch-site").is_none_or(|v| v == "same-origin")))
    }
}

async fn protect(
    State(state): State<Arc<Manager>>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if !state.authorized(request.headers(), request.uri().path().starts_with("/api/")) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut res = next.run(request).await;
    let headers = res.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; style-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
    res
}

async fn api(
    State(state): State<Arc<Manager>>,
    Path(name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let result = match name.as_str() {
        "current" => connections::current().await,
        "connection" => connections::apply(body).await,
        "catalog" => tokio::task::spawn_blocking(move || state.downloads.catalog())
            .await
            .context("storage_unavailable")
            .and_then(|r| r.context("storage_unavailable")),
        "job" => state
            .downloads
            .start(
                body["id"].as_str().unwrap_or(""),
                body["action"].as_str().unwrap_or(""),
            )
            .map(|_| json!({"ok":true}))
            .context("job"),
        "info" => Ok(
            json!({"version":env!("CARGO_PKG_VERSION"), "platform":std::env::consts::OS,
            "local_speech":cfg!(all(target_os="macos",feature="local-speech")),
            "preview":cfg!(all(target_os="macos",target_arch="aarch64")), "zh":crate::overlay::zh()}),
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match result {
        Ok(data) => Json(data).into_response(),
        Err(e) => {
            // Never surface a raw server response, credential, path or user input.
            let code = e.to_string();
            let code = match code.as_str() {
                "invalid"
                | "config"
                | "credential"
                | "connection"
                | "save"
                | "acp"
                | "local_unavailable"
                | "storage_unavailable"
                | "job" => code.as_str(),
                _ => "failed",
            };
            (StatusCode::BAD_REQUEST, Json(json!({"error":code}))).into_response()
        }
    }
}

pub(crate) fn open(handle: &Handle) {
    handle.spawn(async {
        if let Err(e) = show(false).await {
            tracing::warn!("Could not open Nova settings: {e}");
        }
    });
}

pub(crate) async fn run(no_open: bool) -> Result<()> {
    show(no_open).await?;
    tokio::signal::ctrl_c().await?;
    Ok(())
}

async fn show(no_open: bool) -> Result<()> {
    let url = PAGE.get_or_try_init(start).await?;
    if no_open {
        println!("{url}");
        return Ok(());
    }
    // Pass the private URL to the OS directly, never as a shell command.
    #[cfg(target_os = "macos")]
    objc2::rc::autoreleasepool(|_| -> Result<()> {
        use objc2_foundation::{NSString, NSURL};
        let address =
            NSURL::URLWithString(&NSString::from_str(url)).context("invalid local URL")?;
        anyhow::ensure!(
            objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&address),
            "cannot open default browser"
        );
        Ok(())
    })?;
    #[cfg(windows)]
    {
        use windows::{
            core::{w, PCWSTR},
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        };
        let address: Vec<_> = url.encode_utf16().chain([0]).collect();
        // SAFETY: the only target is the internally generated HTTP loopback URL.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(address.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        anyhow::ensure!(result.0 as isize > 32, "cannot open default browser");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn management_requires_the_local_origin_host_and_session() {
        let manager = Manager {
            host: "127.0.0.1:3987".into(),
            token: "session".into(),
            downloads: Default::default(),
        };
        let mut h = HeaderMap::new();
        h.insert("host", manager.host.parse().unwrap());
        assert!(manager.authorized(&h, false));
        assert!(!manager.authorized(&h, true));
        h.insert("origin", "http://127.0.0.1:3987".parse().unwrap());
        assert!(!manager.authorized(&h, true));
        h.insert("x-nova-session", "session".parse().unwrap());
        assert!(manager.authorized(&h, true));
        for (key, value) in [
            ("host", "localhost:3987"),
            ("origin", "https://other.test"),
            ("sec-fetch-site", "cross-site"),
            ("x-nova-session", "wrong"),
        ] {
            let mut other = h.clone();
            other.insert(key, value.parse().unwrap());
            assert!(!manager.authorized(&other, true));
        }
    }
}
