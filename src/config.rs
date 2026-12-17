//! Per-user settings, never read from an application-controlled working directory.
//! Pin settings and the credential source before starting any desktop workers.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    #[serde(default)]
    pub backend: Backend,
    #[serde(default)]
    pub semantic: Semantic,
    #[serde(default)]
    pub desktop: Desktop,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Backend {
    Bamboo {},
    #[serde(rename = "openai-compatible")]
    OpenaiCompatible {
        base_url: String,
        model: String,
        api_key_env: Option<String>,
        #[serde(default)]
        vision: bool,
    },
    Acp {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Local {},
}

impl Default for Backend {
    fn default() -> Self {
        Self::Bamboo {}
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Desktop {
    #[serde(default)]
    #[cfg_attr(windows, allow(dead_code))] // launch setting for Nova.app only
    pub floating_ball: bool,
    #[serde(default)]
    pub language: Option<Language>,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Language {
    Zh,
    En,
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Semantic {
    #[serde(default)]
    pub mode: Mode,
}
#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Auto,
    Local,
    Shared,
}

struct Settings {
    config: Option<Config>,
    token: Option<String>,
}

static SETTINGS: OnceLock<Result<Settings>> = OnceLock::new();

fn parse(text: &str) -> Result<Config> {
    // Do not render the offending line, which could contain a pasted secret.
    let cfg: Config = toml::from_str(text).map_err(|_| {
        anyhow::anyhow!("invalid Nova config.toml (check backend type and options)")
    })?;
    if let Backend::OpenaiCompatible {
        api_key_env: Some(name),
        ..
    } = &cfg.backend
    {
        ensure!(
            name == "keychain"
                || (name.len() <= 128
                    && name.starts_with(|c: char| c.is_ascii_uppercase())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                    && (name.ends_with("_KEY") || name.ends_with("_TOKEN"))
                    && name != "BAMBOO_MINILM_KEY"),
            "use keychain or the name of an API key variable ending in _KEY or _TOKEN"
        );
    }
    Ok(cfg)
}

fn read() -> Result<Settings> {
    let path = std::env::var_os("NOVA_CONFIG").map(PathBuf::from);
    let explicit = path.is_some();
    let path = path
        .or_else(|| std::env::home_dir().map(|p| p.join(".nova/config.toml")))
        .context("missing Nova home")?;
    ensure!(path.is_absolute(), "NOVA_CONFIG must be absolute");
    let config = match std::fs::read_to_string(path) {
        Ok(text) => Some(parse(&text)?),
        Err(e) if !explicit && e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => anyhow::bail!("unable to read Nova config.toml"),
    };
    let token = match config.as_ref().map(|c| &c.backend) {
        Some(Backend::OpenaiCompatible {
            api_key_env: Some(name),
            ..
        }) if name != "keychain" => std::env::var(name).ok(),
        _ => None,
    };
    Ok(Settings { config, token })
}

/// Called once at executable startup, before logging or any worker threads.
pub(crate) fn initialize() {
    if let Ok(Settings {
        config:
            Some(Config {
                backend:
                    Backend::OpenaiCompatible {
                        api_key_env: Some(name),
                        ..
                    },
                ..
            }),
        ..
    }) = SETTINGS.get_or_init(read)
    {
        if name != "keychain" {
            std::env::remove_var(name);
        }
    }
}

fn settings() -> Result<&'static Settings> {
    #[cfg(test)]
    let result = SETTINGS.get_or_init(|| {
        Ok(Settings {
            config: None,
            token: None,
        })
    });
    #[cfg(not(test))]
    let result = SETTINGS.get_or_init(read);
    result.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}

pub(crate) fn load() -> Result<Config> {
    Ok(settings()?.config.clone().unwrap_or_default())
}

pub(crate) fn secret(env: Option<&str>, base_url: &str) -> Result<Option<String>> {
    let Some(name) = env else { return Ok(None) };
    let token = if name == "keychain" {
        os_secret(base_url.trim_end_matches('/'))?
    } else {
        settings()?
            .token
            .clone()
            .context("missing configured Nova API key")?
    };
    ensure!(
        !token.is_empty() && token.len() <= 8192 && token.bytes().all(|b| b.is_ascii_graphic()),
        "invalid Nova API key"
    );
    Ok(Some(token))
}

#[cfg(target_os = "macos")]
fn os_secret(url: &str) -> Result<String> {
    let bytes = security_framework::passwords::get_generic_password("Nova Live", url)
        .map_err(|_| anyhow::anyhow!("no matching Nova Live keychain entry"))?;
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("invalid keychain entry"))
}

#[cfg(windows)]
fn os_secret(url: &str) -> Result<String> {
    use windows::{
        core::PCWSTR,
        Win32::Security::Credentials::{CredFree, CredReadW, CRED_TYPE_GENERIC},
    };
    let name: Vec<u16> = format!("Nova Live/{url}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut pointer = std::ptr::null_mut();
    // SAFETY: name is nul-terminated, and CredReadW returns one allocation
    // including its blob. Copy the UTF-16 data before releasing the allocation.
    unsafe {
        CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, 0, &mut pointer)
            .map_err(|_| anyhow::anyhow!("no matching Nova Live Windows credential"))?;
        let item = &*pointer;
        let size = item.CredentialBlobSize as usize;
        let result = if item.CredentialBlob.is_null() || size == 0 || !size.is_multiple_of(2) {
            None
        } else {
            let words = std::slice::from_raw_parts(item.CredentialBlob, size)
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>();
            String::from_utf16(&words).ok()
        };
        CredFree(pointer.cast());
        result.context("invalid Windows credential")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_provider_never_enables_vision_implicitly() {
        let data="[backend]\ntype='openai-compatible'\nbase_url='https://example.com/v1'\nmodel='demo'\n";
        let cfg = parse(data).unwrap();
        assert!(matches!(
            cfg.backend,
            Backend::OpenaiCompatible { vision: false, .. }
        ));
        for line in [
            "api_key='secret_value'",
            "api_key_env='PATH'",
            "vison=true",
            "api_key_env='BAMBOO_MINILM_KEY'",
        ] {
            assert!(!parse(&format!("{data}{line}"))
                .err()
                .unwrap()
                .to_string()
                .contains("secret_value"));
        }
        assert!(parse(&format!("{data}api_key_env='NOVA_API_KEY'")).is_ok());
    }
    #[test]
    fn panel_and_cli_discover_bamboo_unless_explicitly_overridden() {
        assert!(matches!(
            parse("[desktop]\nfloating_ball=true").unwrap().backend,
            Backend::Bamboo {}
        ));
        assert!(matches!(
            parse("[backend]\ntype='local'").unwrap().backend,
            Backend::Local {}
        ));
        assert!(matches!(load().unwrap().backend, Backend::Bamboo {}));
        assert!(parse("[backend]\ntype='local'\nbase_url='oops'").is_err());
    }
}
