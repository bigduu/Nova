//! Explicit Apple-silicon inference. The child receives data, never desktop tools.
//! One Python interpreter per session allows an agent to reuse the loaded weights.
use super::{catalog, root};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use clap::Args;
use std::{path::PathBuf, process::Stdio};
use tokio::{io::AsyncWriteExt, process::Command};

#[derive(Debug, Args)]
pub struct Request {
    /// dexter (cursor), vlx (verification), or qwen (point).
    model: String,
    /// Local PNG/JPEG of the current window.
    #[arg(long, required_unless_present = "stdio")]
    image: Option<PathBuf>,
    /// Previous screenshot for VLX change verification.
    #[arg(long, requires = "image")]
    before: Option<PathBuf>,
    /// Reuse weights across JSON lines on stdin. Exit on EOF.
    #[arg(long, conflicts_with_all = ["image", "instruction", "repeat"])]
    stdio: bool,
    /// Include the first call and subsequent warm calls in the same report.
    #[arg(long, default_value_t=1, value_parser=clap::value_parser!(u8).range(1..=20))]
    repeat: u8,
    /// A short, concrete instruction or verification question.
    #[arg(required_unless_present = "stdio")]
    instruction: Option<String>,
}

// All backend source is embedded at build time. Never import scripts from a snapshot.
fn source(model: &str) -> Result<&'static str> {
    macro_rules! worker {
        ($file:literal) => {
            concat!(
                include_str!(concat!("../../inference/", $file)),
                "\n",
                include_str!("../../inference/worker.py")
            )
        };
    }
    Ok(match model {
        "dexter" => worker!("dexter.py"),
        "vlx" => worker!("vlx.py"),
        "qwen" => worker!("qwen.py"),
        _ => bail!("expected dexter, vlx or qwen"),
    })
}

pub fn run(request: &Request) -> Result<()> {
    ensure!(
        request.before.is_none() || request.model == "vlx",
        "--before requires vlx"
    );
    let input = (!request.stdio).then(|| {
        serde_json::json!({
            "image": request.image, "before": request.before,
            "instruction": request.instruction, "repeat": request.repeat,
        })
    });
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(invoke(&request.model, input))
}

pub async fn preview(model: &str, goal: &str, jpeg: &[u8]) -> Result<()> {
    invoke(
        model,
        Some(serde_json::json!({
            "jpeg_base64": STANDARD.encode(jpeg), "instruction":goal,
        })),
    )
    .await
}

fn executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

pub(super) fn command(name: &str) -> Result<Command> {
    let script = source(name)?;
    let snapshot = catalog()?
        .into_iter()
        .find(|m| m.id == name)
        .context("unknown snapshot")?;
    let (dir, _) = snapshot.paths(&root(false)?)?;
    ensure!(
        snapshot.complete(&dir)?,
        "missing snapshot. Run nova models pull {name}"
    );
    let runtime = if name == "dexter" { "dexter" } else { "venv" };
    let python = std::env::home_dir()
        .context("missing home")?
        .join(".nova/inference")
        .join(runtime)
        .join("bin/python");
    ensure!(
        executable(&python),
        "missing {}. Run inference/setup-macos.sh from the Nova source tree",
        python.display()
    );
    let mut command = Command::new(python);
    command
        .args(["-I", "-B", "-u", "-c", script, name])
        .arg(dir)
        .env("HF_HUB_OFFLINE", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .env("TOKENIZERS_PARALLELISM", "false")
        .env("PYTORCH_ENABLE_MPS_FALLBACK", "1")
        .kill_on_drop(true);
    Ok(command)
}

async fn invoke(name: &str, input: Option<serde_json::Value>) -> Result<()> {
    let mut child = command(name)?
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .spawn()?;
    if let Some(input) = input {
        let mut stdin = child.stdin.take().context("missing inference input")?;
        let mut line = serde_json::to_vec(&input)?;
        line.push(b'\n');
        stdin.write_all(&line).await?;
    }
    ensure!(child.wait().await?.success(), "Nova local inference failed");
    Ok(())
}
