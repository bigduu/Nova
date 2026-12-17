//! Opt-in, application-scoped hints via Jiandu's private host-v1 pipe.
//! A hint never authorizes input. Live resolves each named button again and
//! retains all per-step approval and postcondition checks.
use super::{plan::valid_label, semantic::Embedding};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

const REPLY_LIMIT: usize = 16 * 1024;

pub(super) struct Store {
    binary: PathBuf,
    root: PathBuf,
    group: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Routine {
    key: String,
    buttons: Vec<String>,
    embedding: Option<Embedding>,
    group: String,
}

fn validate(buttons: &[String]) -> Result<()> {
    ensure!(
        (1..=4).contains(&buttons.len())
            && buttons
                .iter()
                .enumerate()
                .all(|(i, label)| { valid_label(label) && !buttons[..i].contains(label) }),
        "invalid routine buttons"
    );
    Ok(())
}

impl Store {
    pub(super) fn new(
        binary: &Path,
        dir: &Path,
        scope: &str,
        goal: &str,
        expect: &str,
    ) -> Result<Self> {
        ensure!(
            binary.is_absolute() && dir.is_absolute() && dir.file_name().is_some(),
            "provide absolute Jiandu binary and routines directory paths"
        );
        // Never launch a Windows batch file (it would invoke cmd.exe).
        #[cfg(windows)]
        ensure!(
            binary
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
            "Jiandu must be a native .exe"
        );
        ensure!(
            [scope, goal, expect].iter().all(|s| !s.trim().is_empty()),
            "routines require a scope, goal and expected status"
        );
        // Lengths are unambiguous even for goals containing delimiters. Neither
        // the original goal nor the app/status text is sent to the child.
        let digest = Sha256::digest(serde_json::to_vec(&(scope, goal, expect))?);
        let group = Sha256::digest(serde_json::to_vec(&(scope, expect))?);
        Ok(Self {
            group: format!("nova-v1-{group:x}"),
            binary: binary.into(),
            root: dir.join("nova-routines-v1"),
            // Jiandu topics are limited to 50 characters.
            key: format!("{digest:x}")[..48].to_owned(),
        })
    }

    fn decode(&self, text: &str) -> Result<Vec<String>> {
        let routine: Routine =
            serde_json::from_str(text).map_err(|_| anyhow::anyhow!("invalid Jiandu routine"))?;
        ensure!(
            routine.group == self.group && routine.key == self.key,
            "routine identity mismatch"
        );
        validate(&routine.buttons)?;
        Ok(routine.buttons)
    }

    pub(super) async fn lookup(&self) -> Result<Option<Vec<String>>> {
        let frame = json!({"method":"read_session_topic","args":[self.group,self.key]});
        self.exchange::<String>(frame, false)
            .await?
            .map(|text| self.decode(&text))
            .transpose()
    }

    pub(super) async fn candidates(&self) -> Result<Vec<(Embedding, Vec<String>)>> {
        let frame = json!({"method":"read_session_topics_with_content","args":[self.group]});
        let rows = self
            .exchange::<Vec<(String, String)>>(frame, false)
            .await?
            .unwrap_or_default();
        let mut choices = Vec::new();
        for (topic, text) in rows {
            let entry: Routine =
                serde_json::from_str(&text).map_err(|_| anyhow::anyhow!("invalid routine"))?;
            ensure!(
                entry.group == self.group && entry.key == topic,
                "wrong routine identity"
            );
            if let Some(embedding) = entry.embedding {
                validate(&entry.buttons)?;
                choices.push((embedding, entry.buttons));
            }
        }
        Ok(choices)
    }

    pub(super) async fn save(
        &self,
        buttons: &[String],
        embedding: Option<&Embedding>,
    ) -> Result<()> {
        validate(buttons)?;
        let text =
            json!({"group":self.group,"key":self.key,"buttons":buttons,"embedding":embedding})
                .to_string();
        let frame = json!({"method":"write_session_topic","args":[self.group,self.key,text]});
        let path = self
            .exchange::<String>(frame, true)
            .await?
            .context("missing Jiandu receipt")?;
        ensure!(
            Path::new(&path).starts_with(&self.root),
            "unexpected Jiandu receipt"
        );
        Ok(())
    }

    async fn exchange<T: serde::de::DeserializeOwned>(
        &self,
        frame: Value,
        write: bool,
    ) -> Result<Option<T>> {
        let limit = if frame["method"] == "read_session_topics_with_content" {
            512 * 1024
        } else {
            REPLY_LIMIT
        };
        timeout(Duration::from_millis(750), async {
            if write {
                let mut builder = tokio::fs::DirBuilder::new();
                #[cfg(unix)]
                builder.mode(0o700);
                builder.recursive(true).create(&self.root).await?;
            }
            match tokio::fs::symlink_metadata(&self.root).await {
                Ok(meta) => {
                    ensure!(meta.is_dir(), "expected a private Jiandu directory");
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        // SAFETY: geteuid takes no arguments and has no preconditions.
                        let uid = unsafe { libc::geteuid() };
                        ensure!(
                            meta.uid() == uid && meta.mode() & 0o077 == 0,
                            "Jiandu directory must be private and owned by the current user"
                        );
                    }
                }
                Err(e) if !write && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            }
            let mut child = Command::new(&self.binary)
                .args(["host-v1", "--data-dir"])
                .arg(&self.root)
                .env_clear()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .context("cannot start Jiandu")?;
            let mut request = serde_json::to_vec(&frame)?;
            request.push(b'\n');
            let mut stdin = child.stdin.take().context("missing Jiandu stdin")?;
            stdin.write_all(&request).await?;
            drop(stdin);
            let mut bytes = Vec::new();
            child
                .stdout
                .take()
                .context("missing Jiandu stdout")?
                .take((limit + 1) as u64)
                .read_to_end(&mut bytes)
                .await?;
            ensure!(bytes.len() <= limit, "oversized Jiandu reply");
            ensure!(child.wait().await?.success(), "Jiandu failed");
            parse_reply(&bytes)
        })
        .await
        .context("Jiandu timed out")?
    }
}

fn parse_reply<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<Option<T>> {
    // An externally tagged enum requires exactly one key, even for ok:null.
    #[derive(Deserialize)]
    enum Reply<T> {
        #[serde(rename = "ok")]
        Success(Option<T>),
    }
    let line = bytes
        .strip_suffix(b"\n")
        .context("truncated Jiandu reply")?;
    ensure!(!line.contains(&b'\n'), "extra Jiandu reply");
    let Reply::Success(text) = serde_json::from_slice(line)
        .map_err(|_| anyhow::anyhow!("Jiandu rejected the request or returned an invalid reply"))?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(scope: &str, goal: &str, expect: &str) -> Store {
        let dir = std::env::temp_dir();
        Store::new(
            &dir.join("jiandu.exe"),
            &dir.join("test"),
            scope,
            goal,
            expect,
        )
        .unwrap()
    }

    #[test]
    fn identity_is_exact_and_labels_are_the_only_steps() {
        let store = fixture("App", "看日程", "Done");
        let text =
            json!({"group":store.group, "key": store.key, "buttons":["Next","完成"]}).to_string();
        assert_eq!(store.decode(&text).unwrap(), ["Next", "完成"]);
        for other in [
            fixture("App", "看日程", "Other"),
            fixture("app", "看日程", "Done"),
            fixture("App", "不要看日程", "Done"),
            fixture("App看", "日程", "Done"),
        ] {
            assert!(other.decode(&text).is_err());
        }
        for buttons in [
            json!([]),
            json!(["A", "A"]),
            json!(["A", "B", "C", "D", "E"]),
            json!(["\nClick"]),
            json!([{"x":10,"y":20}]),
            json!([""]),
        ] {
            assert!(store
                .decode(
                    &json!({"group":store.group, "key":store.key,"buttons":buttons}).to_string()
                )
                .is_err());
        }
        let injected =
            json!({"group":store.group, "key":store.key,"buttons":["OK"],"execute":true});
        assert!(store.decode(&injected.to_string()).is_err());
    }

    #[test]
    fn only_one_complete_success_frame_is_accepted() {
        assert_eq!(parse_reply::<String>(b"{\"ok\":null}\n").unwrap(), None);
        for bad in [
            "{\"ok\":null}",
            "{}\n",
            "{\"error\":\"private\"}\n",
            "{\"ok\":null,\"error\":\"private\"}\n",
            "{\"ok\":null,\"ok\":null}\n",
            "{\"ok\":null}\n{\"ok\":null}\n",
        ] {
            assert!(!parse_reply::<String>(bad.as_bytes())
                .unwrap_err()
                .to_string()
                .contains("private"));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn refuse_shared_or_redirected_storage() -> Result<()> {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir()?;
        let store = Store::new(
            Path::new("/usr/bin/true"),
            dir.path(),
            "app",
            "Open",
            "Ready",
        )?;
        std::fs::create_dir(&store.root)?;
        std::fs::set_permissions(&store.root, std::fs::Permissions::from_mode(0o755))?;
        assert!(store
            .lookup()
            .await
            .unwrap_err()
            .to_string()
            .contains("private"));
        std::fs::remove_dir(&store.root)?;
        symlink(dir.path(), &store.root)?;
        assert!(store
            .save(&["Next".into()], None)
            .await
            .unwrap_err()
            .to_string()
            .contains("private"));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "set NOVA_TEST_JIANDU to a trusted absolute path to Jiandu 0.9+"]
    async fn real_jiandu() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let binary =
            PathBuf::from(std::env::var_os("NOVA_TEST_JIANDU").context("NOVA_TEST_JIANDU")?);
        let store = Store::new(&binary, dir.path(), "app", "看日程", "Ready")?;
        assert!(store.lookup().await?.is_none());
        assert!(!store.root.exists());
        let labels = vec!["Calendar".into(), "今天".into()];
        store.save(&labels, None).await?;
        assert_eq!(store.lookup().await?, Some(labels));
        let other = Store::new(&binary, dir.path(), "app", "看日程", "Done")?;
        assert!(other.lookup().await?.is_none());
        Ok(())
    }
}
