use super::*;
use reqwest::Client;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fixture() -> Snapshot {
    Snapshot {
        id: "fixture".into(),
        repo: "org/model".into(),
        revision: "v1".into(),
        files: vec![Asset {
            path: "nested/data.bin".into(),
            bytes: 6,
            sha256: format!("{:x}", Sha256::digest(b"abcdef")),
        }],
    }
}

#[test]
fn pins_are_complete_and_portable() {
    let models = catalog().unwrap();
    assert_eq!(models.len(), 4);
    for (m, (id, count, bytes)) in models.iter().zip([
        ("dexter", 16, 4456386883),
        ("vlx", 34, 4456024640),
        ("qwen", 14, 9342907469),
        ("whisper", 1, 59707625),
    ]) {
        assert_eq!(m.id, id);
        assert_eq!(m.revision.len(), 40);
        assert!(m.revision.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(m.files.len(), count);
        assert_eq!(m.bytes(), bytes);
        let mut seen = std::collections::HashSet::new();
        for a in &m.files {
            assert!(seen.insert(a.path.to_ascii_lowercase()));
            assert!(a.path.split('/').all(|s| !matches!(s, "" | "." | "..")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))));
            assert_eq!(a.sha256.len(), 64);
            assert!(a.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
}

#[test]
fn explicit_root_must_exist_and_list_does_not_create_default() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("models");
    assert!(resolve_root(root.clone(), false, false).is_err());
    assert_eq!(resolve_root(root.clone(), true, false).unwrap(), root);
    assert!(!root.exists());
}

#[cfg(unix)]
#[test]
fn storage_link_is_followed_but_never_replaced_or_recreated() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let root = dir.path().join("models");
    let storage = dir.path().join("storage");
    symlink(&storage, &root).unwrap();
    assert!(resolve_root(root.clone(), true, true).is_err());
    assert!(root.is_symlink() && !storage.exists());
    fs::create_dir(&storage).unwrap();
    assert_eq!(
        resolve_root(root, true, true).unwrap(),
        storage.canonicalize().unwrap()
    );
    symlink(dir.path(), storage.join("fixture")).unwrap();
    assert!(fixture().paths(&storage).is_err());
}

// Exercise real HTTP framing and requests over a single loopback connection.
async fn server(reply: &'static str) -> (String, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        while !buf.ends_with(b"\r\n\r\n") {
            assert!(buf.len() < 8192 && conn.read_buf(&mut buf).await.unwrap() > 0);
        }
        conn.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8(buf).unwrap().to_lowercase()
    });
    (url, task)
}

#[tokio::test]
async fn resume_publish_and_verify_offline() {
    let dir = tempdir().unwrap();
    let m = fixture();
    let (installed, stage) = m.paths(dir.path()).unwrap();
    fs::create_dir_all(stage.join("nested")).unwrap();
    fs::write(stage.join("nested/data.bin"), b"abc").unwrap();
    assert_eq!(m.remaining(&stage).unwrap(), 3);
    let (url,request)=server("HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\n\r\ndef").await;
    download::install(&m, dir.path(), &Client::new(), &url, &Progress::default())
        .await
        .unwrap();
    let request = request.await.unwrap();
    assert!(request.contains("range: bytes=3-"));
    assert!(!stage.exists());
    assert!(m.complete(&installed).unwrap());
    m.verify(&installed, &Progress::default()).unwrap();
    fs::write(installed.join("nested/data.bin"), b"tamper").unwrap();
    assert!(m.verify(&installed, &Progress::default()).is_err());
}

#[tokio::test]
async fn ignores_bad_range_and_restarts_on_full_response() {
    let dir = tempdir().unwrap();
    let m = fixture();
    let path = dir.path().join("part");
    fs::write(&path, b"xyz").unwrap();
    let (url,_)=server("HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 0-2/6\r\n\r\ndef").await;
    assert!(download::fetch(
        &m.files[0],
        &path,
        &Client::new(),
        &url,
        &Progress::default()
    )
    .await
    .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"xyz");
    let (url, _) = server("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabcdef").await;
    download::fetch(
        &m.files[0],
        &path,
        &Client::new(),
        &url,
        &Progress::default(),
    )
    .await
    .unwrap();
    m.files[0].verify(&path, &Progress::default()).unwrap();
}

#[tokio::test]
async fn corrupt_or_truncated_response_is_not_published() {
    for (reply, partial) in [
        ("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabcdeX", false),
        ("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabc", true),
        ("HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\nabcdefg", false),
    ] {
        let dir = tempdir().unwrap();
        let m = fixture();
        let (url, _) = server(reply).await;
        let (installed, stage) = m.paths(dir.path()).unwrap();
        assert!(
            download::install(&m, dir.path(), &Client::new(), &url, &Progress::default())
                .await
                .is_err()
        );
        assert!(!installed.exists());
        assert_eq!(stage.join("nested/data.bin").exists(), partial);
    }
}

#[tokio::test]
async fn offline_resume_refuses_untracked_files_and_concurrent_writes() {
    let dir = tempdir().unwrap();
    let m = fixture();
    let (installed, stage) = m.paths(dir.path()).unwrap();
    fs::create_dir_all(stage.join("nested")).unwrap();
    fs::write(stage.join("nested/data.bin"), b"abcdef").unwrap();
    let lock = File::create(stage.parent().unwrap().join(".pull.lock")).unwrap();
    lock.try_lock().unwrap();
    let client = Client::new();
    assert!(
        download::install(&m, dir.path(), &client, "invalid", &Progress::default())
            .await
            .is_err()
    );
    drop(lock);
    fs::write(stage.join("extra.py"), b"untrusted").unwrap();
    assert!(
        download::install(&m, dir.path(), &client, "invalid", &Progress::default())
            .await
            .is_err()
    );
    assert!(!installed.exists());
    fs::remove_file(stage.join("extra.py")).unwrap();
    download::install(&m, dir.path(), &client, "invalid", &Progress::default())
        .await
        .unwrap();
    m.verify(&installed, &Progress::default()).unwrap();
}

#[tokio::test]
async fn reconnects_to_hub_with_the_exact_received_range() {
    let dir = tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for (i,reply) in [
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabc",
            "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\n\r\ndef"
        ].iter().enumerate(){
            let (mut socket,_)=listener.accept().await.unwrap();
            let mut data=vec![];
            while !data.ends_with(b"\r\n\r\n") {
                assert!(data.len()<8192 && socket.read_buf(&mut data).await.unwrap()>0);
            }
            if i==1 {assert!(String::from_utf8(data).unwrap().to_lowercase().contains("range: bytes=3-"));}
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let path = dir.path().join("partial");
    let asset = &fixture().files[0];
    download::fetch(asset, &path, &Client::new(), &url, &Progress::default())
        .await
        .unwrap();
    server.await.unwrap();
    asset.verify(&path, &Progress::default()).unwrap();
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn local_inference_preview_is_isolated_from_bamboo_and_input() {
    use clap::Parser;
    let base = [
        "nova",
        "live",
        "--window",
        "Demo",
        "--local-model",
        "qwen",
        "Locate Save",
    ];
    assert!(crate::Cli::try_parse_from(base).is_ok());
    for extra in [
        &["--execute"][..],
        &["--model", "remote"],
        &["--stream"],
        &["--port", "9562"],
    ] {
        assert!(crate::Cli::try_parse_from(base.iter().chain(extra)).is_err());
    }
    assert!(crate::Cli::try_parse_from(["nova", "models", "infer", "vlx", "--stdio"]).is_ok());
    assert!(crate::Cli::try_parse_from(["nova", "models", "infer", "vlx"]).is_err());
}

#[tokio::test]
async fn voice_file_uses_the_live_path_and_counts_resumed_bytes_once() {
    let dir = tempdir().unwrap();
    let mut model = fixture();
    model.id = "whisper".into();
    model.files[0].path = "ggml-base-q5_1.bin".into();
    let inventory = || {
        rows(std::slice::from_ref(&model), dir.path())
            .unwrap()
            .remove(0)
    };
    let (installed, stage) = model.paths(dir.path()).unwrap();
    assert_eq!(installed, dir.path().join("whisper"));
    fs::create_dir(&installed).unwrap();
    let cli_row = serde_json::to_value(inventory()).unwrap();
    assert!(cli_row.get("selectable").is_none());
    assert_eq!(cli_row["status"], "absent");
    fs::create_dir(&stage).unwrap();
    let name = &model.files[0].path;
    fs::write(stage.join(name), b"abc").unwrap();
    assert_eq!(inventory().status, "partial");
    assert_eq!(inventory().downloaded, 3);
    let (url, request) = server(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\n\r\ndef"
    ).await;
    let progress = Progress::default();
    download::install(&model, dir.path(), &Client::new(), &url, &progress)
        .await
        .unwrap();
    assert!(request.await.unwrap().contains("range: bytes=3-"));
    assert_eq!(progress.bytes(), 6);
    assert!(!stage.exists());
    assert_eq!(fs::read(installed.join(name)).unwrap(), b"abcdef");
    assert_eq!(inventory().status, "installed");
    assert_eq!(inventory().downloaded, 6);
    let verify = Progress::default();
    model.verify(&installed, &verify).unwrap();
    assert_eq!(verify.bytes(), 6);
    fs::write(installed.join(name), b"short").unwrap();
    assert_eq!(inventory().status, "incomplete");
}

#[tokio::test]
async fn cancelling_preserves_staged_data_without_publishing_it() {
    let dir = tempdir().unwrap();
    let m = fixture();
    let (installed, stage) = m.paths(dir.path()).unwrap();
    fs::create_dir_all(stage.join("nested")).unwrap();
    let asset = stage.join("nested/data.bin");
    fs::write(&asset, b"abcdef").unwrap();
    let progress = Progress::default();
    progress.cancel();
    assert!(
        download::install(&m, dir.path(), &Client::new(), "invalid", &progress)
            .await
            .is_err()
    );
    assert!(!installed.exists());
    assert_eq!(fs::read(&asset).unwrap(), b"abcdef");
    assert!(m.verify(&stage, &progress).is_err());
    assert_eq!(progress.bytes(), 0);
}
