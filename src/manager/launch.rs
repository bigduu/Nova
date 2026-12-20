//! Launch an independent NSH event loop from the floating panel or status menu.
//! One async supervisor per host owns the child handle, never a cached PID.
use crate::config;
use std::{process::Stdio, sync::OnceLock};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    runtime::Handle,
    sync::mpsc,
};

pub(crate) fn open(handle: &Handle) {
    static OPEN: OnceLock<mpsc::Sender<()>> = OnceLock::new();
    let sender = OPEN.get_or_init(|| {
        let (tx, mut clicks) = mpsc::channel(1);
        handle.spawn(async move {
            while clicks.recv().await.is_some() {
                match launch().await {
                    Ok(child) => watch(child, &mut clicks, activate).await,
                    Err(error) => tracing::warn!(%error, "Could not open Nova settings"),
                }
            }
        });
        tx
    });
    // Coalesce repeated clicks while the native window is starting.
    let _ = sender.try_send(());
}

async fn launch() -> std::io::Result<Child> {
    let key = config::settings_key();
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("settings")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Avoid inheriting the MCP transport and unrelated environment credentials.
    for name in [
        "HOME",
        "PATH",
        "USER",
        "LANG",
        "LC_ALL",
        "LC_MESSAGES",
        "LC_CTYPE",
        "TZ",
        "TMPDIR",
        "TMP",
        "TEMP",
        "SystemRoot",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "NOVA_CONFIG",
        "NOVA_MODELS_DIR",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    #[cfg(target_os = "linux")]
    for name in LINUX_SESSION {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW suppresses the console.
    if key.is_some() {
        cmd.stdin(Stdio::piped()).env(config::SETTINGS_PIPE, "1");
    }
    let mut child = cmd.spawn()?;
    if let (Some(key), Some(mut pipe)) = (key, child.stdin.take()) {
        // Failure here must not leave an unmanaged window. The settings UI
        // can still switch models or configure a different connection.
        if pipe.write_all(&key).await.is_err() {
            tracing::warn!("Nova settings could not receive the configured credential");
        }
    }
    Ok(child)
}

async fn watch(mut child: Child, clicks: &mut mpsc::Receiver<()>, focus: impl Fn(u32)) {
    loop {
        tokio::select! {
            biased;
            status = child.wait() => {
                match status {
                    Ok(status) if !status.success() => tracing::warn!(%status, "Nova settings exited"),
                    Err(error) => tracing::warn!(%error, "Could not wait for Nova settings"),
                    _ => (),
                }
                break;
            }
            click = clicks.recv() => {
                if click.is_none() { break; }
                if let Some(pid) = child.id() { focus(pid); }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn activate(pid: u32) {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    objc2::rc::autoreleasepool(|_| {
        if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)
        {
            app.unhide();
            app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
        }
    });
}

#[cfg(windows)]
fn activate(pid: u32) {
    nova::platform::windows::window::raise_pid(pid as i32);
}

// GTK needs both the active display and the session bus (also used for
// credentials). Keep the environment allowlist when launching from Live.
#[cfg(target_os = "linux")]
const LINUX_SESSION: &[&str] = &[
    "DISPLAY",
    "XAUTHORITY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "GDK_BACKEND",
    "GDK_SCALE",
    "GDK_DPI_SCALE",
    "GTK_THEME",
];

#[cfg(target_os = "linux")]
fn activate(pid: u32) {
    use nsh_platform_linux::gtk4::{
        gio,
        glib::{prelude::ToVariant, VariantDict},
    };
    // Ask GTK to present its own window. This works without enumerating
    // another application's windows on Wayland. X11 can run without D-Bus.
    let result =
        gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).and_then(|bus| {
            bus.call_sync(
                Some(super::APP_ID),
                &format!("/{}", super::APP_ID.replace('.', "/")),
                "org.freedesktop.Application",
                "Activate",
                Some(&(VariantDict::new(None),).to_variant()),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                1000,
                None::<&gio::Cancellable>,
            )
        });
    if result.is_err() {
        nova::platform::ui_tree().raise_app(pid as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A blocked fixture process lets this test run without opening a window.
    #[test]
    fn child_fixture() {
        if std::env::var_os("NOVA_TEST_SETTINGS_CHILD").is_some() {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).unwrap();
        }
    }

    #[tokio::test]
    async fn repeated_click_focuses_live_child_and_close_allows_relaunch() {
        use tokio::time::{timeout, Duration};
        let (tx, mut clicks) = mpsc::channel(1);
        for _ in 0..2 {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "manager::launch::tests::child_fixture"])
                .env("NOVA_TEST_SETTINGS_CHILD", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = child.id().unwrap();
            let pipe = child.stdin.take().unwrap();
            let (focused, mut seen) = mpsc::channel(1);
            tx.try_send(()).unwrap();
            let window = watch(child, &mut clicks, |id| focused.try_send(id).unwrap());
            let click = async {
                assert_eq!(seen.recv().await, Some(pid));
                drop(pipe);
            };
            timeout(Duration::from_secs(15), async {
                tokio::join!(window, click);
            })
            .await
            .unwrap();
        }
    }
}
