//! Stream into an unpublished directory on the destination filesystem.
use super::*;
use reqwest::{header, Client, StatusCode};
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    net::{Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
};

const HUB: &str = "https://huggingface.co";

async fn client(doh: bool) -> Result<Client> {
    let builder = || {
        Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(90))
            .referer(false)
    };
    if doh {
        let mut response = builder()
            .build()?
            .get("https://cloudflare-dns.com/dns-query?name=huggingface.co&type=A")
            .header(header::ACCEPT, "application/dns-json")
            .timeout(Duration::from_secs(15))
            .send()
            .await?
            .error_for_status()?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(data.len() + chunk.len() <= 65536, "invalid DNS response");
            data.extend_from_slice(&chunk);
        }
        let result: serde_json::Value = serde_json::from_slice(&data)?;
        let addresses: Vec<_> = result["Answer"]
            .as_array()
            .context("DNS returned no answers")?
            .iter()
            .filter_map(|a| a["data"].as_str()?.parse::<Ipv4Addr>().ok())
            .map(|a| SocketAddr::from((a, 443)))
            .collect();
        ensure!(!addresses.is_empty(), "no address for huggingface.co");
        return Ok(builder()
            .resolve_to_addrs("huggingface.co", &addresses)
            .build()?);
    }
    Ok(builder().build()?)
}

pub(super) async fn pull(
    model: &Snapshot,
    root: &Path,
    doh: bool,
    progress: &Progress,
) -> Result<()> {
    let client = client(doh).await?;
    let base = format!("{HUB}/{}/resolve/{}", model.repo, model.revision);
    install(model, root, &client, &base, progress).await
}

pub(super) async fn install(
    model: &Snapshot,
    root: &Path,
    client: &Client,
    base: &str,
    progress: &Progress,
) -> Result<()> {
    let model_dir = child_dir(root, &model.id, true)?;
    let lock_name = model_dir.join(".pull.lock");
    regular(&lock_name, false)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_name)?;
    lock.try_lock().context(Failure::Locked)?;
    let (dir, stage) = model.paths(root)?;
    ensure!(!model.exists(&dir)?, "snapshot already exists");
    let left = model.remaining(&stage)?;
    let free = fs2::available_space(root)?;
    ensure!(free >= left + 64 * 1024 * 1024, Failure::Space(left, free));
    if !stage.try_exists()? {
        fs::create_dir(&stage)?;
    }
    eprintln!(
        "{}: {} bytes remaining in {}",
        model.repo,
        left,
        stage.display()
    );
    for (i, asset) in model.files.iter().enumerate() {
        eprintln!(
            "[{}/{}] {} ({} bytes)",
            i + 1,
            model.files.len(),
            asset.path,
            asset.bytes
        );
        let path = asset.local_path(&stage, true)?;
        progress.check()?;
        fetch(
            asset,
            &path,
            client,
            &format!("{base}/{}", asset.path),
            progress,
        )
        .await
        .with_context(|| {
            format!(
                "failed to fetch {}. Run the same command to resume",
                asset.path
            )
        })?;
    }
    check_contents(&stage, &stage, model)?;
    progress.check()?;
    if model.id == "whisper" {
        let name = &model.files[0].path;
        fs::rename(stage.join(name), dir.join(name))?;
        let _ = fs::remove_dir(&stage);
    } else {
        fs::rename(&stage, &dir)?;
    }
    Ok(())
}

// Do not publish stale files (including executable code) from a previous partial.
fn check_contents(root: &Path, dir: &Path, model: &Snapshot) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(root)?;
        let kind = entry.file_type()?;
        if kind.is_dir()
            && model
                .files
                .iter()
                .any(|a| Path::new(&a.path).starts_with(relative))
        {
            check_contents(root, &path, model)?;
        } else {
            ensure!(
                kind.is_file() && model.files.iter().any(|a| Path::new(&a.path) == relative),
                "unexpected file {}",
                path.display()
            );
        }
    }
    Ok(())
}

pub(super) async fn fetch(
    asset: &Asset,
    path: &Path,
    client: &Client,
    url: &str,
    progress: &Progress,
) -> Result<()> {
    let existing = regular(path, false)?;
    #[cfg(unix)]
    if let Some(m) = &existing {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.nlink() == 1, "unexpected hard link in staging");
    }
    let mut offset = existing.as_ref().map_or(0, |m| m.len());
    ensure!(offset <= asset.bytes, "oversized partial file");
    let mut hash = Sha256::new();
    if offset > 0 {
        ensure!(
            progress.hash(path, offset, &mut hash)? == offset,
            "partial file changed"
        );
    }
    // A multi-GB transfer to slow storage can outlive the CDN connection.
    // Retain the prefix hash across retries and never retransmit validated bytes.
    let mut retries = 0;
    // Count stalls, not every reset over hours of sustained progress.
    // A high-water mark prevents an ignored Range from resetting the budget.
    let mut checkpoint = offset;
    loop {
        progress.check()?;
        match transfer(asset, path, client, url, offset, hash.clone(), progress).await {
            Ok(Transfer::Complete) => return Ok(()),
            Ok(Transfer::Interrupted(position, prefix, error)) => {
                if position.saturating_sub(checkpoint) >= 16 * 1024 * 1024 {
                    retries = 0;
                    checkpoint = position;
                }
                offset = position;
                hash = prefix;
                if retries >= 8 {
                    return Err(error.into());
                }
            }
            Err(e) if retries < 8 && e.is::<reqwest::Error>() => {}
            Err(e) => return Err(e),
        }
        retries += 1;
        eprintln!("Transfer interrupted. Retrying at byte {offset} ({retries}/8)");
        tokio::time::sleep(Duration::from_secs(retries)).await;
    }
}

enum Transfer {
    Complete,
    Interrupted(u64, Sha256, reqwest::Error),
}

async fn transfer(
    asset: &Asset,
    path: &Path,
    client: &Client,
    url: &str,
    mut offset: u64,
    mut hash: Sha256,
    progress: &Progress,
) -> Result<Transfer> {
    let existing = regular(path, false)?;
    ensure!(
        existing.as_ref().map_or(0, |m| m.len()) == offset,
        "partial file changed"
    );
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header(header::RANGE, format!("bytes={offset}-"));
    }
    let response = if offset < asset.bytes {
        let reply = request
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("cannot reach model host. If DNS fails, try --doh")?;
        match reply.status() {
            StatusCode::PARTIAL_CONTENT => {
                let expected = format!("bytes {offset}-{}/{}", asset.bytes - 1, asset.bytes);
                ensure!(
                    reply
                        .headers()
                        .get(header::CONTENT_RANGE)
                        .and_then(|v| v.to_str().ok())
                        == Some(&expected),
                    "unexpected Content-Range"
                );
            }
            StatusCode::OK => {
                // Some servers ignore Range. Never append a full response.
                progress.bytes.fetch_sub(offset, Ordering::Relaxed);
                offset = 0;
                hash = Sha256::new();
            }
            status => bail!("model host returned {status}"),
        }
        if let Some(bytes) = reply.content_length() {
            ensure!(bytes == asset.bytes - offset, "wrong response length");
        }
        Some(reply)
    } else {
        None
    };
    let mut options = OpenOptions::new();
    if offset > 0 {
        options.append(true);
    } else {
        if existing.is_some() {
            fs::remove_file(path)?;
        }
        options.create_new(true).write(true);
    }
    let mut file = BufWriter::with_capacity(1024 * 1024, options.open(path)?);
    if let Some(mut response) = response {
        let mut last = Instant::now();
        loop {
            let chunk = match response.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(e) => {
                    file.flush()?;
                    return Ok(Transfer::Interrupted(offset, hash, e.without_url()));
                }
            };
            ensure!(
                chunk.len() as u64 <= asset.bytes - offset,
                "response too long"
            );
            progress.check()?;
            file.write_all(&chunk)?;
            progress
                .bytes
                .fetch_add(chunk.len() as u64, Ordering::Relaxed);
            hash.update(&chunk);
            offset += chunk.len() as u64;
            if last.elapsed() >= Duration::from_secs(3) {
                eprintln!(
                    "{} {offset}/{} bytes ({:.1}%)",
                    asset.path,
                    asset.bytes,
                    100.0 * offset as f64 / asset.bytes as f64
                );
                last = Instant::now();
            }
        }
    }
    file.flush()?;
    file.get_ref().sync_all()?;
    ensure!(
        offset == asset.bytes && file.get_ref().metadata()?.len() == asset.bytes,
        "incomplete file"
    );
    if format!("{:x}", hash.finalize()) != asset.sha256 {
        drop(file);
        fs::remove_file(path)?;
        bail!(Failure::Checksum(asset.path.clone()));
    }
    Ok(Transfer::Complete)
}
