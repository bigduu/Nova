//! Exercise the real argument parser without launching a GUI on CI.
use std::{
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{process::Command, time::timeout};

async fn invoke(args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_nova"));
    command
        .args(args)
        .env("NOVA_CONFIG", home.path().join("missing.toml"))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    timeout(Duration::from_secs(15), command.output())
        .await
        .expect("CLI parser started a long-running command")
        .unwrap()
}

#[tokio::test]
async fn settings_is_a_native_desktop_command() {
    let output = invoke(&["settings", "--help"]).await;
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    let usage = format!("nova{} settings", std::env::consts::EXE_SUFFIX);
    assert!(help.contains("native") && help.contains(&usage), "{help}");
    assert!(!help.contains("http") && !help.contains("browser"));
}

#[cfg(not(nova_desktop))]
#[tokio::test]
async fn desktop_commands_report_the_headless_build_without_starting_mcp() {
    for command in ["settings", "live", "overlay"] {
        let output = invoke(&[command]).await;
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("headless nova build"));
    }
}

#[tokio::test]
async fn settings_rejects_web_launch_and_transport_options() {
    for args in [
        ["settings", "--no-open"],
        ["settings", "--http"],
        ["--http", "settings"],
        ["--connect", "settings"],
    ] {
        let output = invoke(&args).await;
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
}

#[cfg(nova_desktop)]
#[tokio::test]
async fn live_task_previews_and_missing_goals_do_not_start_the_panel() {
    for goal in ["打开 Chrome", "Open Google Chrome"] {
        let output = invoke(&["live", goal]).await;
        assert!(output.status.success(), "{output:?}");
        let preview = String::from_utf8(output.stderr).unwrap();
        assert!(preview.contains("Chrome") && preview.contains("Preview only"));
    }
    let blocked = invoke(&["live", "--execute", "打开 Chrome"]).await;
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("interactive terminal"));

    let search = invoke(&["live", "--engine", "bing", "--search", "打开 Chrome"]).await;
    assert!(search.status.success());
    let preview = String::from_utf8(search.stderr).unwrap();
    assert!(preview.contains("Bing") && preview.contains("打开 Chrome"));
    for args in [
        &["live", "--execute"][..],
        &["live", "--search"],
        &["live", "--window", "Demo"],
    ] {
        let output = invoke(args).await;
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
}
