//! Launch the packaged semantic extension in a temporary Chromium profile.

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::signal::unix::{signal, SignalKind};
use tokio::time::{sleep, timeout, Instant};

const NATIVE_HOST: &str = "com.zenith.nova.chrome";
// This public key gives packaged launches a stable Chrome extension ID.
// The source manifest retains its existing identity for manual installations.
const EXTENSION_KEY: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAmWIEbBlqqhLkjNrxIDljOIo2HOlbW0WnzVku/L2nm/u3/87gyVf07BHaoKav2JFpzEmpNMlmzxOBi19AtlYULlvCH9DntYr0DJ8QykMiljcXhkSrGFHMDXZHjsUIZXaYfwwLsYIxTAnRL6WzE62ZVF2/5VK4GlheDXRAxwcUaU5rXa8/wl1Kcm3IuXpsF8RX3t6U6uX1IZrGBoCBecc+7vUwUd/UFyXSrXF4O8xp5TaRgrSWmo/8nQH27fn1O56Mx7uQMNFq50gt7l0uG4ymOg2dfmeQ7FLQ/MUsRPFBaD4Lgg4iLiYDvfxv94MPZyQLugoKjBjo1TGjXgbaBVkQDQIDAQAB";
const EXTENSION_ORIGIN: &str = "chrome-extension://mgodkookibabpbnediaiajmpjabkmkan/";
const SOURCE_MANIFEST: &str = include_str!("../chrome/extension/manifest.json");

macro_rules! extension_assets {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_bytes!(concat!("../chrome/extension/", $path)))),+]
    };
}

const EXTENSION_ASSETS: &[(&str, &[u8])] = extension_assets![
    "service-worker.js",
    "content-script.js",
    "lib/protocol.js",
    "lib/router-state.js",
    "lib/semantic-runtime.js",
    "popup.html",
    "popup.js",
    "popup.css",
    "icons/nova-16.png",
    "icons/nova-24.png",
    "icons/nova-32.png",
    "icons/nova-48.png",
    "icons/nova-128.png",
];

#[derive(Debug, Subcommand)]
pub enum BrowserCommand {
    /// Open an isolated Chromium window with Nova already installed.
    Open(OpenBrowserArgs),
}

#[derive(Debug, Args)]
pub struct OpenBrowserArgs {
    /// Executable of Chrome for Testing or Chromium, if outside Applications.
    #[arg(long, value_name = "PATH")]
    executable: Option<PathBuf>,
}

/// Chrome starts native hosts with the extension origin as their first
/// argument. The packaged binary doubles as the host only for this origin.
pub fn is_native_host_origin(argument: &OsStr) -> bool {
    argument == OsStr::new(EXTENSION_ORIGIN)
}

pub fn run(command: &BrowserCommand) -> Result<()> {
    let BrowserCommand::Open(options) = command;
    let executable = match &options.executable {
        Some(path) => path
            .canonicalize()
            .context("locate the Chromium executable")?,
        None => installed_browser().context(
            "install Chrome for Testing or Chromium in Applications, or specify --executable",
        )?,
    };
    let nova_binary = std::env::current_exe()?.canonicalize()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("create browser launch runtime")?;
    runtime.block_on(open(&executable, &nova_binary))
}

fn installed_browser() -> Option<PathBuf> {
    let user_apps = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
    user_apps
        .into_iter()
        .chain([PathBuf::from("/Applications")])
        .flat_map(|directory| {
            ["Google Chrome for Testing", "Chromium"]
                .map(|name| directory.join(format!("{name}.app/Contents/MacOS/{name}")))
        })
        .find(|path| path.is_file())
}

async fn check_browser(executable: &Path, minimum_major: u32) -> Result<()> {
    let result = timeout(
        Duration::from_secs(5),
        Command::new(executable)
            .arg("--version")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("Chromium version check timed out")?
    .with_context(|| format!("run {} --version", executable.display()))?;
    if !result.status.success() {
        bail!("Chromium version check exited with {}", result.status);
    }
    let output = String::from_utf8_lossy(&result.stdout);
    let major: u32 = output
        .trim()
        .strip_prefix("Google Chrome for Testing ")
        .or_else(|| output.trim().strip_prefix("Chromium "))
        .and_then(|version| version.split('.').next())
        .and_then(|version| version.parse().ok())
        .context("use Chrome for Testing or Chromium for automatic extension loading")?;
    if major < minimum_major {
        bail!("Nova's extension requires Chromium {minimum_major} or newer (found {major})");
    }
    Ok(())
}

fn prepare_profile(profile: &Path, nova_binary: &Path, mut manifest: Value) -> Result<PathBuf> {
    let extension = profile.join("nova-extension");
    fs::create_dir(&extension)?;
    fs::create_dir(extension.join("lib"))?;
    fs::create_dir(extension.join("icons"))?;
    manifest["key"] = json!(EXTENSION_KEY);
    fs::write(
        extension.join("manifest.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    for (name, bytes) in EXTENSION_ASSETS {
        fs::write(extension.join(name), bytes)?;
    }

    // On macOS Chromium resolves user native hosts under --user-data-dir.
    let hosts = profile.join("NativeMessagingHosts");
    fs::create_dir(&hosts)?;
    let registration = json!({
        "name": NATIVE_HOST,
        "description": "Nova packaged Chromium bridge",
        "path": nova_binary,
        "type": "stdio",
        "allowed_origins": [EXTENSION_ORIGIN],
    });
    fs::write(
        hosts.join(format!("{NATIVE_HOST}.json")),
        serde_json::to_vec(&registration)?,
    )?;
    Ok(extension)
}

fn path_flag(flag: &str, path: &Path) -> OsString {
    let mut argument = OsString::from(flag);
    argument.push(path);
    argument
}

async fn open(executable: &Path, nova_binary: &Path) -> Result<()> {
    let manifest: Value = serde_json::from_str(SOURCE_MANIFEST)?;
    let minimum_major = manifest["minimum_chrome_version"]
        .as_str()
        .and_then(|version| version.parse().ok())
        .context("invalid minimum Chrome version in Nova's extension manifest")?;
    check_browser(executable, minimum_major).await?;

    let profile = tempfile::Builder::new()
        .prefix("nova-chromium-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let profile_path = profile.path().canonicalize()?;
    if profile_path.as_os_str().as_encoded_bytes().contains(&b',') {
        bail!("the temporary directory path contains a comma, which Chromium uses to separate extension paths");
    }
    let extension = prepare_profile(&profile_path, nova_binary, manifest)
        .context("install the Nova extension in the temporary Chromium profile")?;

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut child = Command::new(executable)
        .arg(path_flag("--user-data-dir=", &profile_path))
        .arg(path_flag("--load-extension=", &extension))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-mode",
            "about:blank",
        ])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("launch {}", executable.display()))?;
    eprintln!(
        "Nova opened a temporary Chromium profile. Use the Nova toolbar extension to pair a page."
    );

    let exit = tokio::select! {
        result = child.wait() => Some(result.context("wait for Chromium")?),
        _ = interrupt.recv() => None,
        _ = terminate.recv() => None,
        _ = hangup.recv() => None,
    };
    if exit.is_none() {
        stop_browser(&mut child).await?;
    }
    remove_profile(profile.path()).await?;
    if let Some(status) = exit.filter(|status| !status.success()) {
        bail!("Chromium exited with {status}");
    }
    Ok(())
}

async fn remove_profile(profile: &Path) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match fs::remove_dir_all(profile) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            // Chromium helpers can finish writing after the browser process
            // exits. Give just those concurrent writes time to settle.
            Err(error)
                if error.kind() == ErrorKind::DirectoryNotEmpty && Instant::now() < deadline =>
            {
                sleep(Duration::from_millis(50)).await;
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("remove temporary Chromium profile {}", profile.display())
                });
            }
        }
    }
}

async fn stop_browser(child: &mut Child) -> Result<()> {
    if let Some(pid) = child.id() {
        // This is the unreaped browser child of this launcher.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    }
    match timeout(Duration::from_secs(5), child.wait()).await {
        Ok(result) => result.context("wait for Chromium shutdown").map(|_| ()),
        Err(_) => child
            .kill()
            .await
            .context("stop the owned Chromium process"),
    }
}

pub use crate::search::SearchEngine;

/// One supervised search. The search text is never part of the command line
/// of the browser. Keep the temporary profile alive for the user to read.
pub async fn web_search(engine: SearchEngine, query: &str) -> Result<()> {
    let home = reqwest::Url::parse(engine.home())?;
    search_in_chrome(engine, query, &home, true).await
}

async fn search_in_chrome(
    engine: SearchEngine,
    query: &str,
    home: &reqwest::Url,
    keep_open: bool,
) -> Result<()> {
    use crate::platform::{
        self,
        mac::elements::{process_is_trusted, Search},
    };
    anyhow::ensure!(
        process_is_trusted(),
        "Accessibility permission required for browser search"
    );
    let executable = Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
    let profile = tempfile::Builder::new()
        .prefix("nova-search-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let pointer = platform::input().cursor_position()?;
    let start = Instant::now();
    let mut child = Command::new(executable)
        .arg(path_flag(
            "--user-data-dir=",
            &profile.path().canonicalize()?,
        ))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-mode",
            "--force-renderer-accessibility",
            home.as_str(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("launch an isolated Google Chrome window")?;
    let pid = child.id().context("Chrome exited before search")? as i32;
    let mut state = Search::Loading;
    let mut submitted = false;
    let result = loop {
        let verified = matches!(state, Search::Results);
        tokio::select! {
            _=interrupt.recv()=>break if verified {Ok(())} else {Err(anyhow::anyhow!("search cancelled"))},
            _=terminate.recv()=>break Err(anyhow::anyhow!("search terminated")),
            _=hangup.recv()=>break Err(anyhow::anyhow!("terminal closed")),
            status=child.wait()=>break match status {
                Ok(code) if verified && code.success()=>Ok(()),
                _=>Err(anyhow::anyhow!("Chrome closed before normal completion"))
            },
            _=sleep(Duration::from_millis(75)), if !verified => {}
        }
        if start.elapsed() >= Duration::from_secs(15) {
            break if matches!(state, Search::QueryVerified) {
                Err(anyhow::anyhow!(
                    "query verified, but no result link was confirmed"
                ))
            } else {
                Err(anyhow::anyhow!(
                    "could not verify search, check connectivity or browser prompts"
                ))
            };
        }
        if !submitted && platform::input().cursor_position()? != pointer {
            break Err(anyhow::anyhow!("mouse takeover, stopped"));
        }
        if let Err(error) = state.advance(pid, engine, home, query, pointer) {
            break Err(error);
        }
        if !submitted && matches!(state, Search::Submitted) {
            submitted = true;
            eprintln!("Search submitted in {} ms.", start.elapsed().as_millis());
        }
        if matches!(state, Search::Results) {
            eprintln!(
                "Verified query and result link in {} ms.",
                start.elapsed().as_millis()
            );
            if !keep_open {
                break Ok(());
            }
            eprintln!("Quit the temporary Chrome instance or press Ctrl-C to finish.");
        }
    };
    stop_browser(&mut child).await?;
    remove_profile(profile.path()).await?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use sha2::{Digest, Sha256};

    #[test]
    fn packaged_identity_matches_native_host_allowlist() {
        let key = STANDARD.decode(EXTENSION_KEY).unwrap();
        let id: String = Sha256::digest(key)[..16]
            .iter()
            .flat_map(|byte| [b'a' + (byte >> 4), b'a' + (byte & 15)])
            .map(char::from)
            .collect();
        assert_eq!(EXTENSION_ORIGIN, format!("chrome-extension://{id}/"));
        assert!(is_native_host_origin(OsStr::new(EXTENSION_ORIGIN)));
        assert!(!is_native_host_origin(OsStr::new(
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
        )));
    }

    #[tokio::test]
    #[ignore = "opens a temporary Chrome window and submits a local search form via macOS Accessibility"]
    async fn supervised_search_in_isolated_chrome() {
        use axum::{response::Html, routing::get, Router};
        let app=Router::new().route("/",get(||async{Html(r#"<form role="search" action="/search">
          <textarea name="q" aria-label="Search" autofocus onkeydown="if(event.key==='Enter'){event.preventDefault();this.form.requestSubmit()}"></textarea>
        </form>"#)})).route("/search",get(||async{Html(r#"<main><a href="https://example.org/"><h3>Fixture result</h3></a></main>"#)}));
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let home =
            reqwest::Url::parse(&format!("http://{}/", socket.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        let result =
            search_in_chrome(SearchEngine::Google, "Rust + 编程 & 语言", &home, false).await;
        server.abort();
        result.unwrap();
    }
}
