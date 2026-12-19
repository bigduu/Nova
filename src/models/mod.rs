//! Pinned model snapshots and optional offline inference. No desktop access.
mod download;

#[cfg(any(target_os = "macos", windows))]
#[cfg_attr(
    not(all(target_os = "macos", target_arch = "aarch64")),
    allow(dead_code)
)]
#[derive(Debug, PartialEq)]
pub(crate) enum ChatUpdate {
    Layer(u16, u16),
    Answer(String),
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) mod inference;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod session;
#[cfg(any(windows, all(target_os = "macos", not(target_arch = "aarch64"))))]
mod session {
    use anyhow::{bail, Result};
    pub(crate) fn ready(_: &str) -> Result<()> {
        bail!("local inference requires Apple silicon macOS")
    }
    pub(crate) async fn chat(_: &str, _: impl FnMut(super::ChatUpdate) + Send) -> Result<String> {
        bail!("local inference requires Apple silicon macOS")
    }
    pub(crate) async fn predict(_: &str, _: &str, _: &[u8]) -> Result<serde_json::Value> {
        bail!("local inference requires Apple silicon macOS")
    }
}
#[cfg(any(target_os = "macos", windows))]
pub(crate) use session::{chat, predict, ready};
#[cfg(test)]
mod tests;

use anyhow::{bail, ensure, Context, Result};
use clap::Subcommand;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run a local model on a screenshot without desktop input (Apple silicon).
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    Infer(inference::Request),
    /// Show pinned versions, sizes and local paths without using the network.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Download or resume a snapshot. Never runs model code.
    #[command(alias = "download")]
    Pull {
        /// dexter, vlx, qwen or whisper
        model: String,
        /// Resolve huggingface.co via Cloudflare DNS over HTTPS for this pull only.
        #[arg(long)]
        doh: bool,
        /// Show storage requirements without writing files or contacting the network.
        #[arg(long)]
        dry_run: bool,
    },
    /// Check every installed file against Nova's pinned SHA-256 checksums offline.
    Verify {
        /// dexter, vlx, qwen or whisper
        model: String,
    },
}

#[derive(Deserialize)]
struct Snapshot {
    id: String,
    repo: String,
    revision: String,
    files: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Default)]
pub(crate) struct Progress {
    bytes: AtomicU64,
    cancel: tokio_util::sync::CancellationToken,
}

impl Progress {
    #[cfg(any(target_os = "macos", windows, test))]
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
    #[cfg(any(target_os = "macos", windows, test))]
    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "cancelled");
        Ok(())
    }
    fn hash(&self, path: &Path, max: u64, hash: &mut Sha256) -> Result<u64> {
        let mut input = File::open(path)?.take(max);
        let mut buffer = vec![0; 256 * 1024];
        let mut count = 0;
        loop {
            self.check()?;
            let n = input.read(&mut buffer)?;
            if n == 0 {
                return Ok(count);
            }
            hash.update(&buffer[..n]);
            count += n as u64;
            self.bytes.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error("insufficient disk space: {0} bytes remaining plus 64 MiB reserve, {1} available")]
    Space(u64, u64),
    #[error("another pull may already be running")]
    Locked,
    #[cfg(any(target_os = "macos", windows))]
    #[error("model storage unavailable")]
    Storage,
    #[error("SHA-256 mismatch: {0}")]
    Checksum(String),
}

fn catalog() -> Result<Vec<Snapshot>> {
    Ok(serde_json::from_str(include_str!("catalog.json"))?)
}

fn root(create: bool) -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("NOVA_MODELS_DIR") {
        let dir = PathBuf::from(dir);
        ensure!(dir.is_absolute(), "NOVA_MODELS_DIR must be absolute");
        return resolve_root(dir, false, false);
    }
    resolve_root(
        std::env::home_dir()
            .context("no home directory")?
            .join(".nova/models"),
        true,
        create,
    )
}

// A broken storage link must never turn into a new cache on the system drive.
fn resolve_root(path: PathBuf, default: bool, create: bool) -> Result<PathBuf> {
    if default && matches!(path.symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound) {
        if !create {
            return Ok(path);
        }
        fs::create_dir_all(&path)?;
    }
    let dir = path.canonicalize().with_context(|| {
        format!(
            "model storage unavailable at {}. Mount the drive or check the directory",
            path.display()
        )
    })?;
    ensure!(dir.is_dir(), "model storage is not a directory");
    Ok(dir)
}

fn regular(path: &Path, directory: bool) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(
                if directory { m.is_dir() } else { m.is_file() },
                "unexpected link or file type at {}",
                path.display()
            );
            Ok(Some(m))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn child_dir(parent: &Path, name: &str, create: bool) -> Result<PathBuf> {
    let dir = parent.join(name);
    if regular(&dir, true)?.is_none() && create {
        fs::create_dir(&dir)?;
    }
    Ok(dir)
}

impl Asset {
    fn local_path(&self, base: &Path, create: bool) -> Result<PathBuf> {
        let mut dir = base.to_owned();
        if let Some((dirs, _)) = self.path.rsplit_once('/') {
            for name in dirs.split('/') {
                dir = child_dir(&dir, name, create)?;
            }
        }
        Ok(base.join(&self.path))
    }

    fn verify(&self, path: &Path, progress: &Progress) -> Result<()> {
        ensure!(
            regular(path, false)?.is_some_and(|m| m.len() == self.bytes),
            "missing or wrong size: {}",
            self.path
        );
        let mut hash = Sha256::new();
        progress.hash(path, self.bytes + 1, &mut hash)?;
        ensure!(
            format!("{:x}", hash.finalize()) == self.sha256,
            Failure::Checksum(self.path.clone())
        );
        Ok(())
    }
}

impl Snapshot {
    fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }

    fn paths(&self, root: &Path) -> Result<(PathBuf, PathBuf)> {
        let model = child_dir(root, &self.id, false)?;
        // Voice weights have a stable, single-file path shared with Nova Live.
        let installed = if self.id == "whisper" {
            model.clone()
        } else {
            child_dir(&model, &self.revision, false)?
        };
        let staging = child_dir(&model, &format!(".{}.partial", self.revision), false)?;
        Ok((installed, staging))
    }

    fn exists(&self, dir: &Path) -> Result<bool> {
        if self.id == "whisper" {
            Ok(regular(&self.files[0].local_path(dir, false)?, false)?.is_some())
        } else {
            Ok(dir.try_exists()?)
        }
    }

    fn complete(&self, dir: &Path) -> Result<bool> {
        for asset in &self.files {
            let path = asset.local_path(dir, false)?;
            if !regular(&path, false)?.is_some_and(|m| m.len() == asset.bytes) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn verify(&self, dir: &Path, progress: &Progress) -> Result<()> {
        for f in &self.files {
            f.verify(&f.local_path(dir, false)?, progress)?;
        }
        Ok(())
    }

    fn remaining(&self, stage: &Path) -> Result<u64> {
        let mut left = self.bytes();
        for asset in &self.files {
            if let Some(m) = regular(&asset.local_path(stage, false)?, false)? {
                ensure!(
                    m.len() <= asset.bytes,
                    "oversized partial file {}",
                    asset.path
                );
                left -= m.len();
            }
        }
        Ok(left)
    }
}

#[cfg(all(target_os = "macos", feature = "local-speech"))]
pub(crate) fn whisper_file() -> Result<PathBuf> {
    let model = snapshot("whisper")?;
    let (dir, _) = model.paths(&root(false)?)?;
    let file = model.files[0].local_path(&dir, false)?;
    regular(&file, false)?;
    Ok(file)
}

#[cfg(any(target_os = "macos", windows))]
fn snapshot(id: &str) -> Result<Snapshot> {
    catalog()?
        .into_iter()
        .find(|s| s.id == id)
        .context("unknown model")
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn bytes(id: &str) -> Result<u64> {
    Ok(snapshot(id)?.bytes())
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn manage(id: &str, verify_only: bool, progress: &Progress) -> Result<()> {
    progress.check()?;
    let model = snapshot(id)?;
    let root = root(!verify_only).context(Failure::Storage)?;
    let (dir, _) = model.paths(&root)?;
    progress.check()?;
    if verify_only || model.exists(&dir)? {
        return model.verify(&dir, progress);
    }
    pull(&model, &root, false, progress)
}

fn pull(model: &Snapshot, root: &Path, doh: bool, progress: &Progress) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::select! {
                biased;
                _ = progress.cancel.cancelled() => bail!("cancelled"),
                result = download::pull(model, root, doh, progress) => result,
            }
        })
}

/// One pinned snapshot. CLI output always describes files and sizes only.
/// The native model center also checks whether the local runtime can run it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Model {
    pub id: String,
    pub repo: String,
    pub revision: String,
    pub bytes: u64,
    pub status: String,
    pub downloaded: u64,
    pub path: String,
    #[cfg(any(target_os = "macos", windows))]
    #[serde(skip)]
    pub selectable: bool,
}

fn rows(models: &[Snapshot], root: &Path) -> Result<Vec<Model>> {
    models
        .iter()
        .map(|model| {
            let (dir, stage) = model.paths(root)?;
            let (status, downloaded) = if model.exists(&dir)? {
                if model.complete(&dir)? {
                    ("installed", model.bytes())
                } else {
                    ("incomplete", 0)
                }
            } else if stage.try_exists()? {
                ("partial", model.bytes() - model.remaining(&stage)?)
            } else {
                ("absent", 0)
            };
            Ok(Model {
                id: model.id.clone(),
                repo: model.repo.clone(),
                revision: model.revision.clone(),
                bytes: model.bytes(),
                status: status.into(),
                downloaded,
                path: dir.display().to_string(),
                #[cfg(any(target_os = "macos", windows))]
                selectable: false,
            })
        })
        .collect()
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn inventory() -> Result<(String, Vec<Model>)> {
    let root = root(false)?;
    let mut models = rows(&catalog()?, &root)?;
    for model in &mut models {
        model.selectable =
            model.status == "installed" && model.id != "whisper" && ready(&model.id).is_ok();
    }
    Ok((root.display().to_string(), models))
}

fn list(models: &[Snapshot], root: &Path, json: bool) -> Result<()> {
    let rows = rows(models, root)?;
    if json {
        println!("{}", serde_json::to_string(&rows)?);
    } else {
        for row in rows {
            println!(
                "{:<7} {:<30} {:.2} GB  {:<10} {}",
                row.id,
                row.repo,
                row.bytes as f64 / 1e9,
                row.status,
                row.path
            );
        }
    }
    Ok(())
}

pub fn run(command: &Command) -> Result<()> {
    let models = catalog()?;

    let name = match command {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        Command::Infer(request) => return inference::run(request),
        Command::List { json } => return list(&models, &root(false)?, *json),
        Command::Pull { model, .. } | Command::Verify { model } => model,
    };
    let Some(model) = models
        .iter()
        .find(|m| m.id == *name || m.repo.eq_ignore_ascii_case(name))
    else {
        bail!("unknown model. Run 'nova models list' for supported IDs");
    };
    let root = root(matches!(command, Command::Pull { dry_run: false, .. }))?;
    let (dir, stage) = model.paths(&root)?;
    if let Command::Pull { doh, dry_run, .. } = command {
        if *dry_run {
            let left = if model.exists(&dir)? {
                ensure!(
                    model.complete(&dir)?,
                    "incomplete installation at {}",
                    dir.display()
                );
                0
            } else {
                model.remaining(&stage)?
            };
            let parent = root
                .ancestors()
                .find(|p| p.is_dir())
                .context("missing storage")?;
            println!(
                "{}\n{} bytes total, {} remaining, {} available",
                dir.display(),
                model.bytes(),
                left,
                fs2::available_space(parent)?
            );
            return Ok(());
        }
        if !model.exists(&dir)? {
            pull(model, &root, *doh, &Progress::default())?;
            println!("Verified and installed {}", dir.display());
            return Ok(());
        }
    }
    model
        .verify(&dir, &Progress::default())
        .with_context(|| format!("cannot verify {}", dir.display()))?;
    println!("Verified {}", dir.display());
    Ok(())
}
