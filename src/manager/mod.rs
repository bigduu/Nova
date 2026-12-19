//! Nova's model center runs on a native NSH desktop surface. Only model
//! providers and explicit downloads use the network.
mod connections;
mod controller;
mod downloads;
mod launch;
mod ui;

pub(crate) use launch::open;

#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(windows)]
use nsh_platform_windows as platform;

use nsh_core::{desktop::WindowAttributes, element::desktop, prelude::*};
use std::sync::OnceLock;
use tokio::runtime::{Handle, Runtime};

// NSH creates its Rust root on the engine thread. The standalone settings
// process owns one runtime for the lifetime of its desktop event loop.
static BACKGROUND: OnceLock<Handle> = OnceLock::new();

#[component]
fn ModelCenter() -> impl IntoElement {
    // The floating panel owns the resident process. This separate runner
    // must also exit on macOS so a subsequent settings action can reopen it.
    desktop::set_quit_mode(nsh_core::desktop::QuitMode::LastWindowClosed);
    let zh = signal(crate::overlay::zh());
    let mut attributes = WindowAttributes::default();
    attributes.min_size = Some(Some(size(px(710.), px(500.))));
    desktop::window()
        .id("main")
        .title(move || {
            if zh.get() {
                "Nova · 模型中心".to_owned()
            } else {
                "Nova · Model Center".to_owned()
            }
        })
        .default_size(size(px(888.), px(710.)))
        .attributes(attributes)
        .content(move || {
            // A tray action or a nonactivating Live panel can open a visible
            // window while macOS leaves keyboard focus in the previous app.
            desktop::current_window().focus();
            ui::center(
                controller::Controller::new(BACKGROUND.get().expect("Nova runtime").clone()),
                zh,
            )
        })
}

pub(crate) fn run(runtime: &Runtime) -> anyhow::Result<()> {
    anyhow::ensure!(
        BACKGROUND.set(runtime.handle().clone()).is_ok(),
        "model center already running"
    );
    let options = platform::AppOptions {
        app_id: "com.bigduu.nova.settings".into(),
        title: "Nova".into(),
        size: (888, 710),
        ..Default::default()
    };
    let code = platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<ModelCenter>()),
        options,
    );
    anyhow::ensure!(
        code == std::process::ExitCode::SUCCESS,
        "could not open Nova model center"
    );
    Ok(())
}
