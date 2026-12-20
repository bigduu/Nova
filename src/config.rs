//! Per-user settings, never read from an application-controlled working directory.
//! Reload the selected backend while pinning environment credentials and ACP commands at startup.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(nova_desktop), allow(dead_code))]
pub(crate) struct Config {
    #[serde(default)]
    pub backend: Backend,
    saved_acp: Option<Backend>,
    #[serde(default)]
    pub semantic: Semantic,
    #[serde(default)]
    pub desktop: Desktop,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Transport {
    #[default]
    Auto,
    Sse,
    Json,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Backend {
    Bamboo {
        model: Option<String>,
    },
    #[serde(rename = "openai-compatible")]
    OpenaiCompatible {
        base_url: String,
        model: String,
        api_key_env: Option<String>,
        #[serde(default)]
        vision: bool,
        #[serde(default)]
        endpoint: bool,
        #[serde(default)]
        transport: Transport,
    },
    OnDevice {
        model: String,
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
        Self::Bamboo { model: None }
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(nova_desktop), allow(dead_code))]
pub(crate) struct Desktop {
    #[serde(default)]
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))] // launch setting for Nova.app only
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
#[cfg_attr(not(nova_desktop), allow(dead_code))]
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

impl Config {
    pub(crate) fn acp(&self) -> Option<&Backend> {
        match &self.backend {
            backend @ Backend::Acp { .. } => Some(backend),
            _ => self.saved_acp.as_ref(),
        }
    }
}

struct Settings {
    source: Option<(PathBuf, bool)>,
    config: Option<Config>,
    #[cfg_attr(not(any(nova_desktop, test)), allow(dead_code))]
    token: Option<String>,
}

static SETTINGS: OnceLock<Result<Settings>> = OnceLock::new();

fn parse(text: &str) -> Result<Config> {
    // Do not render the offending line, which could contain a pasted secret.
    let cfg: Config = toml::from_str(text).map_err(|_| {
        anyhow::anyhow!("invalid Nova config.toml (check backend type and options)")
    })?;
    if let Backend::OnDevice { model } = &cfg.backend {
        ensure!(
            matches!(model.as_str(), "qwen" | "vlx" | "dexter"),
            "unknown on-device model"
        );
    }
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
    ensure!(
        matches!(cfg.saved_acp, None | Some(Backend::Acp { .. })),
        "invalid saved ACP"
    );
    Ok(cfg)
}

fn read() -> Result<Settings> {
    let path = std::env::var_os("NOVA_CONFIG").map(PathBuf::from);
    let explicit = path.is_some();
    let path = path
        .or_else(|| std::env::home_dir().map(|p| p.join(".nova/config.toml")))
        .context("missing Nova home")?;
    ensure!(path.is_absolute(), "NOVA_CONFIG must be absolute");
    let config = read_config(&path, explicit)?;
    let token = match config.as_ref().map(|c| &c.backend) {
        Some(Backend::OpenaiCompatible {
            api_key_env: Some(name),
            ..
        }) if name != "keychain" => std::env::var(name).ok(),
        _ => None,
    };
    Ok(Settings {
        source: Some((path, explicit)),
        config,
        token,
    })
}

fn read_config(path: &std::path::Path, explicit: bool) -> Result<Option<Config>> {
    Ok(match std::fs::read_to_string(path) {
        Ok(text) => Some(parse(&text)?),
        Err(e) if !explicit && e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => anyhow::bail!("unable to read Nova config.toml"),
    })
}

// Live consumes its configured key before spawning anything. Only its own
// settings child receives that key, via a one-shot stdin pipe. The child
// validates the original destination again in case the file changed on disk.
pub(crate) const SETTINGS_PIPE: &str = "NOVA_SETTINGS_KEY_PIPE";

#[cfg(nova_desktop)]
pub(crate) fn settings_key() -> Option<Vec<u8>> {
    let Backend::OpenaiCompatible {
        base_url,
        endpoint,
        api_key_env: Some(name),
        ..
    } = load().ok()?.backend
    else {
        return None;
    };
    if name == "keychain" {
        return None;
    }
    let key = secret(Some(&name), &base_url, endpoint).ok()??;
    serde_json::to_vec(&(name, credential_id(&base_url, endpoint), key)).ok()
}

fn receive_key(config: Option<&Config>, input: impl std::io::Read) -> Option<String> {
    let Backend::OpenaiCompatible {
        base_url,
        endpoint,
        api_key_env: Some(name),
        ..
    } = &config?.backend
    else {
        return None;
    };
    let (bound, scope, token): (String, String, String) =
        serde_json::from_reader(input.take(64 * 1024)).ok()?;
    (name != "keychain" && *name == bound && scope == credential_id(base_url, *endpoint))
        .then_some(token)
}

/// Called once at executable startup, before logging or any worker threads.
pub(crate) fn initialize() {
    let from_live = cfg!(nova_desktop)
        && std::env::var_os(SETTINGS_PIPE).is_some()
        && std::env::args_os()
            .skip(1)
            .eq([std::ffi::OsString::from("settings")]);
    std::env::remove_var(SETTINGS_PIPE);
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
    }) = SETTINGS.get_or_init(|| {
        let mut startup = read()?;
        if from_live {
            startup.token = receive_key(startup.config.as_ref(), std::io::stdin().lock());
        }
        Ok(startup)
    }) {
        if name != "keychain" {
            std::env::remove_var(name);
        }
    }
}

fn settings() -> Result<&'static Settings> {
    #[cfg(test)]
    let result = SETTINGS.get_or_init(|| {
        Ok(Settings {
            source: None,
            config: None,
            token: None,
        })
    });
    #[cfg(not(test))]
    let result = SETTINGS.get_or_init(read);
    result.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}

pub(crate) fn load() -> Result<Config> {
    settings()?.current()
}

impl Settings {
    fn current(&self) -> Result<Config> {
        let Some((path, explicit)) = &self.source else {
            return Ok(self.config.clone().unwrap_or_default());
        };
        let cfg = read_config(path, *explicit)?.unwrap_or_default();
        if let Some(acp) = cfg.acp() {
            ensure!(
                self.config.as_ref().and_then(Config::acp) == Some(acp),
                "restart Nova after changing ACP commands"
            );
        }
        Ok(cfg)
    }

    #[cfg(any(nova_desktop, test))]
    fn env_secret(&self, name: &str, url: &str, endpoint: bool) -> Result<String> {
        ensure!(
            matches!(self.config.as_ref().map(|c| &c.backend),
            Some(Backend::OpenaiCompatible { base_url, endpoint: custom, api_key_env: Some(bound), .. })
            if bound == name && *custom == endpoint && credential_id(base_url,endpoint) == credential_id(url,endpoint)),
            "credential does not match the original endpoint"
        );
        self.token
            .clone()
            .context("missing configured Nova API key")
    }
}

// Preserve legacy keychain accounts. A full POST URL is a different
// authorization scope even if it has the same spelling as an API base.
fn credential_id(url: &str, endpoint: bool) -> String {
    if endpoint {
        format!("POST {url}")
    } else {
        url.trim_end_matches('/').into()
    }
}

#[cfg(nova_desktop)]
pub(crate) fn secret(env: Option<&str>, base_url: &str, endpoint: bool) -> Result<Option<String>> {
    let Some(name) = env else { return Ok(None) };
    let token = if name == "keychain" {
        os_secret(&credential_id(base_url, endpoint))?
    } else {
        settings()?.env_secret(name, base_url, endpoint)?
    };
    ensure!(
        !token.is_empty() && token.len() <= 8192 && token.bytes().all(|b| b.is_ascii_graphic()),
        "invalid Nova API key"
    );
    Ok(Some(token))
}

/// Update only the selected backend. A saved command can be restored but the
/// settings window never receives its path or arguments.
#[cfg(nova_desktop)]
pub(crate) fn save(backend: &Backend, key: Option<&str>) -> Result<()> {
    static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = WRITE.lock().map_err(|_| anyhow::anyhow!("save"))?;
    let settings = settings()?;
    let (path, explicit) = settings.source.as_ref().context("config")?;
    let cfg = settings.current()?;
    write_config(path, *explicit, &cfg, backend, key)
}

#[cfg(any(nova_desktop, test))]
fn write_config(
    path: &std::path::Path,
    explicit: bool,
    cfg: &Config,
    backend: &Backend,
    key: Option<&str>,
) -> Result<()> {
    use std::{fs, io::Write};
    use toml_edit::{value, DocumentMut, Item, Table};
    let original = match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(metadata.is_file(), "config");
            fs::read_to_string(path)?
        }
        Err(e) if !explicit && e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let original_cfg = parse(&original)?;
    ensure!(
        original_cfg.backend == cfg.backend && original_cfg.acp() == cfg.acp(),
        "config"
    );
    let mut document: DocumentMut = original.parse().map_err(|_| anyhow::anyhow!("config"))?;
    if matches!(cfg.backend, Backend::Acp { .. }) {
        document["saved_acp"] = document["backend"].clone();
    }
    let mut table = Table::new();
    match backend {
        Backend::Bamboo { model } => {
            table["type"] = value("bamboo");
            if let Some(id) = model {
                table["model"] = value(id);
            }
        }
        Backend::OnDevice { model } => {
            table["type"] = value("on-device");
            table["model"] = value(model);
        }
        Backend::Local {} => table["type"] = value("local"),
        Backend::Acp { .. } => ensure!(cfg.acp() == Some(backend), "acp"),
        Backend::OpenaiCompatible {
            base_url,
            model,
            api_key_env,
            vision,
            transport,
            endpoint,
        } => {
            if *endpoint {
                table["endpoint"] = value(true);
            }
            if *transport != Transport::Auto {
                table["transport"] = value(match transport {
                    Transport::Sse => "sse",
                    Transport::Json => "json",
                    Transport::Auto => unreachable!(),
                });
            }
            table["type"] = value("openai-compatible");
            table["base_url"] = value(base_url);
            table["model"] = value(model);
            table["vision"] = value(*vision);
            if let Some(auth) = api_key_env {
                table["api_key_env"] = value(auth);
            }
        }
    }
    document["backend"] = if matches!(backend, Backend::Acp { .. }) {
        document.remove("saved_acp").context("acp")?
    } else {
        Item::Table(table)
    };
    let text = document.to_string();
    ensure!(&parse(&text)?.backend == backend, "config");
    let dir = path.parent().context("config")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    if let Some(key) = key {
        let Backend::OpenaiCompatible {
            base_url,
            api_key_env: Some(auth),
            endpoint,
            ..
        } = backend
        else {
            anyhow::bail!("credential");
        };
        ensure!(auth == "keychain", "credential");
        store_secret(&credential_id(base_url, *endpoint), key).context("credential")?;
    }
    tmp.persist(path).map_err(|_| anyhow::anyhow!("save"))?;
    Ok(())
}

#[cfg(all(test, not(nova_desktop)))]
fn store_secret(_: &str, _: &str) -> Result<()> {
    anyhow::bail!("credential store unavailable on a headless build")
}

#[cfg(all(nova_desktop, target_os = "linux"))]
fn store_secret(url: &str, key: &str) -> Result<()> {
    linux_secret::request(url, Some(key)).map(|_| ())
}

#[cfg(all(nova_desktop, target_os = "linux"))]
fn os_secret(url: &str) -> Result<String> {
    linux_secret::request(url, None)
        .context("Nova Live requires secret-tool and an unlocked Secret Service keyring")
}

#[cfg(all(nova_desktop, target_os = "linux"))]
mod linux_secret {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    pub(super) fn request(scope: &str, key: Option<&str>) -> Result<String> {
        // A locked keyring can wait for a prompt indefinitely. Do not search
        // the caller's PATH for a binary that receives a provider credential.
        let mut cmd = Command::new("/usr/bin/timeout");
        cmd.args(["--kill-after=1s", "15s", "/usr/bin/secret-tool"]);
        run(cmd, scope, key)
    }

    fn run(mut cmd: Command, scope: &str, key: Option<&str>) -> Result<String> {
        if key.is_some() {
            cmd.args(["store", "--label=Nova Live"])
                .stdin(Stdio::piped());
        } else {
            cmd.arg("lookup").stdin(Stdio::null());
        }
        // Secret Service attributes and process arguments are visible outside
        // the keyring. Keep both the URL and token out of them.
        let account = format!("{:x}", Sha256::digest(scope.as_bytes()));
        let mut child = cmd
            .args(["application", "com.bigduu.nova", "account", &account])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let sent = match key {
            Some(key) => child
                .stdin
                .take()
                .expect("piped stdin")
                .write_all(key.as_bytes()),
            None => Ok(()),
        };
        let output = child.wait_with_output()?;
        sent?;
        ensure!(output.status.success(), "credential");
        let mut value =
            String::from_utf8(output.stdout).map_err(|_| anyhow::anyhow!("credential"))?;
        if value.ends_with('\n') {
            value.pop();
        }
        Ok(value)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn keyring_scope_and_token_are_private_and_failures_are_propagated() {
            let scope = "https://example.net/v1";
            let fixture = || {
                let mut cmd = Command::new("/bin/sh");
                // Echo stdin and argv to distinguish them without a real keyring.
                cmd.args(["-c", r#"cat; printf '\n%s\n' "$*""#, "fixture"]);
                cmd
            };
            let written = run(fixture(), scope, Some("test-only")).unwrap();
            let (input, args) = written.split_once('\n').unwrap();
            assert_eq!(input, "test-only");
            assert!(
                args.starts_with("store ") && !args.contains("test-only") && !args.contains(scope)
            );
            let lookup = run(fixture(), scope, None).unwrap();
            assert_eq!(
                args.split_whitespace().last(),
                lookup.split_whitespace().last()
            );
            assert_ne!(
                lookup,
                run(fixture(), &format!("POST {scope}"), None).unwrap()
            );
            assert!(run(Command::new("/bin/false"), scope, Some("test-only")).is_err());
        }
    }
}

#[cfg(target_os = "macos")]
fn store_secret(url: &str, key: &str) -> Result<()> {
    security_framework::passwords::set_generic_password("Nova Live", url, key.as_bytes())
        .map_err(|_| anyhow::anyhow!("credential"))
}

#[cfg(windows)]
fn store_secret(url: &str, key: &str) -> Result<()> {
    use windows::{
        core::PWSTR,
        Win32::Security::Credentials::{
            CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        },
    };
    let mut name: Vec<_> = format!("Nova Live/{url}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut secret: Vec<_> = key.encode_utf16().collect();
    let item = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlobSize: (secret.len() * 2) as u32,
        CredentialBlob: secret.as_mut_ptr().cast(),
        ..Default::default()
    };
    // SAFETY: both backing buffers outlive the synchronous write and the
    // generic credential format matches the UTF-16 reader below.
    unsafe { CredWriteW(&item, 0) }.map_err(|_| anyhow::anyhow!("credential"))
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
            Backend::Bamboo { model: None }
        ));
        assert!(matches!(
            parse("[backend]\ntype='local'").unwrap().backend,
            Backend::Local {}
        ));
        assert!(matches!(
            load().unwrap().backend,
            Backend::Bamboo { model: None }
        ));
        assert!(parse("[backend]\ntype='local'\nbase_url='oops'").is_err());
    }

    #[test]
    fn saved_backend_is_visible_without_restart_preserving_desktop_semantic_and_acp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text="# retained\n[desktop]\nfloating_ball=true\n[semantic]\nmode='shared'\n[backend]\ntype='acp'\ncommand='example'\nargs=['--stdio']\n";
        std::fs::write(&path, text).unwrap();
        let settings = Settings {
            source: Some((path.clone(), true)),
            config: Some(parse(text).unwrap()),
            token: None,
        };
        let first = settings.current().unwrap();
        let compatible = Backend::OpenaiCompatible {
            base_url: "http://127.0.0.1:4321/v1".into(),
            model: "assign/me".into(),
            api_key_env: None,
            vision: true,
            endpoint: true,
            transport: Transport::Sse,
        };
        write_config(&path, true, &first, &compatible, None).unwrap();
        let second = settings.current().unwrap();
        assert!(second.backend == compatible && second.desktop.floating_ball);
        assert!(second.semantic.mode == Mode::Shared && second.acp() == Some(&first.backend));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("# retained"));
        let local = Backend::OnDevice {
            model: "qwen".into(),
        };
        write_config(&path, true, &second, &local, None).unwrap();
        let third = settings.current().unwrap();
        assert!(third.backend == local && third.acp() == Some(&first.backend));
        write_config(&path, true, &third, &first.backend, None).unwrap();
        assert!(settings.current().unwrap().backend == first.backend);
        std::fs::write(&path, text.replace("example", "changed")).unwrap();
        assert!(settings.current().is_err());
    }

    #[test]
    fn live_settings_pipe_accepts_only_the_original_dedicated_credential() {
        let original = "[backend]\ntype='openai-compatible'\nbase_url='https://example.com/v1'\nmodel='demo'\napi_key_env='NOVA_API_KEY'";
        let data = br#"["NOVA_API_KEY","https://example.com/v1","fixture"]"#;
        let get = |text: &str| receive_key(Some(&parse(text).unwrap()), data.as_slice());
        assert_eq!(get(original).as_deref(), Some("fixture"));
        assert!(get(&original.replace("example.com", "example.org")).is_none());
        assert!(get(&original.replace("NOVA_API_KEY", "OTHER_KEY")).is_none());
        assert!(get(&original.replace("NOVA_API_KEY", "keychain")).is_none());
        assert!(get(&format!("{original}\nendpoint=true")).is_none());
        assert!(get("[backend]\ntype='local'").is_none());
        assert!(receive_key(Some(&parse(original).unwrap()), b"malformed".as_slice()).is_none());
    }

    #[test]
    fn startup_env_value_is_bound_to_original_url_and_name() {
        let text="[backend]\ntype='openai-compatible'\nbase_url='https://example.com/v1'\nmodel='demo'\napi_key_env='NOVA_API_KEY'";
        let settings = Settings {
            source: None,
            config: Some(parse(text).unwrap()),
            token: Some("fixture".into()),
        };
        assert_eq!(
            settings
                .env_secret("NOVA_API_KEY", "https://example.com/v1", false)
                .unwrap(),
            "fixture"
        );
        assert!(settings
            .env_secret("NOVA_API_KEY", "https://example.com/v1", true)
            .is_err());
        assert_ne!(
            credential_id("https://example.com/foo/", true),
            credential_id("https://example.com/foo", true)
        );
        assert!(settings
            .env_secret("OTHER_KEY", "https://example.com/v1", false)
            .is_err());
        assert!(settings
            .env_secret("NOVA_API_KEY", "https://example.net/v1", false)
            .is_err());
    }
}
