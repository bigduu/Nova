/// Only these providers may receive a confirmed search. Model output cannot
/// specify a URL or executable.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    Google,
    Baidu,
    Bing,
}

impl SearchEngine {
    pub fn home(self) -> &'static str {
        match self {
            Self::Google => "https://www.google.com/",
            Self::Baidu => "https://www.baidu.com/",
            Self::Bing => "https://www.bing.com/",
        }
    }

    pub(crate) fn result(self) -> (&'static str, &'static str) {
        match self {
            Self::Baidu => ("/s", "wd"),
            Self::Google | Self::Bing => ("/search", "q"),
        }
    }
}

fn result_url(engine: SearchEngine, query: &str) -> anyhow::Result<reqwest::Url> {
    let (path, key) = engine.result();
    let mut url = reqwest::Url::parse(engine.home())?;
    url.set_path(path);
    url.query_pairs_mut().append_pair(key, query);
    Ok(url)
}

/// Hand a confirmed search to the regular Chrome profile. The destination and
/// application are fixed here. A successful handoff does not verify results.
#[cfg(target_os = "macos")]
pub fn open_chrome(engine: SearchEngine, query: &str) -> anyhow::Result<()> {
    use anyhow::Context;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{NSArray, NSString, NSURL};

    let url = result_url(engine, query)?;
    let url =
        NSURL::URLWithString(&NSString::from_str(url.as_str())).context("invalid search URL")?;
    let workspace = NSWorkspace::sharedWorkspace();
    let app = workspace
        .URLForApplicationWithBundleIdentifier(&NSString::from_str("com.google.Chrome"))
        .context("Chrome not installed")?;
    let (tx, rx) = std::sync::mpsc::channel();
    let done = block2::RcBlock::new(
        move |app: *mut objc2_app_kit::NSRunningApplication,
              error: *mut objc2_foundation::NSError| {
            let _ = tx.send(!app.is_null() && error.is_null());
        },
    );
    workspace.openURLs_withApplicationAtURL_configuration_completionHandler(
        &NSArray::from_slice(&[&*url]),
        &app,
        &NSWorkspaceOpenConfiguration::configuration(),
        Some(&done),
    );
    // Called on a blocking worker, leaving AppKit's main loop free.
    anyhow::ensure!(
        rx.recv_timeout(std::time::Duration::from_secs(8))?,
        "Chrome did not accept the search"
    );
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn open_chrome(engine: SearchEngine, query: &str) -> anyhow::Result<()> {
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };
    let url = result_url(engine, query)?;
    let wide: Vec<_> = url.as_str().encode_utf16().chain([0]).collect();
    // SAFETY: fixed executable, single percent-encoded HTTPS argument, no shell.
    let opened = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("chrome.exe"),
            PCWSTR(wide.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    anyhow::ensure!(opened.0 as isize > 32, "could not open Chrome");
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn open_default_browser(engine: SearchEngine, query: &str) -> anyhow::Result<()> {
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };
    let url = result_url(engine, query)?;
    let wide: Vec<_> = url.as_str().encode_utf16().chain([0]).collect();
    // SAFETY: fixed HTTPS origin, encoded query, live NUL-terminated buffer.
    // Never start a command interpreter or pass the query as parameters.
    let opened = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    anyhow::ensure!(opened.0 as isize > 32, "could not open the default browser");
    eprintln!("Search URL handed to your browser. Results have not been verified.");
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
pub fn open_chrome(engine: SearchEngine, query: &str) -> anyhow::Result<()> {
    use gtk4::gio::{self, prelude::*};
    let url = result_url(engine, query)?;
    chrome_app()?.launch_uris(&[url.as_str()], None::<&gio::AppLaunchContext>)?;
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
pub fn launch_chrome() -> anyhow::Result<()> {
    use gtk4::gio::{self, prelude::*};
    chrome_app()?.launch(&[], None::<&gio::AppLaunchContext>)?;
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
fn chrome_app() -> anyhow::Result<gtk4::gio::AppInfo> {
    use anyhow::Context;
    use gtk4::gio::{self, prelude::*};
    let apps = gio::AppInfo::all();
    let chrome = [
        "google-chrome.desktop",
        "com.google.Chrome.desktop",
        "chromium.desktop",
        "chromium-browser.desktop",
        "org.chromium.Chromium.desktop",
    ]
    .iter()
    .find_map(|id| apps.iter().find(|app| app.id().as_deref() == Some(*id)))
    .context("Chrome or Chromium is not registered in this desktop session")?;
    Ok(chrome.clone())
}

#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
pub fn open_default_browser(engine: SearchEngine, query: &str) -> anyhow::Result<()> {
    use gtk4::gio;
    let url = result_url(engine, query)?;
    gio::AppInfo::launch_default_for_uri(url.as_str(), None::<&gio::AppLaunchContext>)?;
    Ok(())
}

#[cfg(test)]
#[test]
fn query_stays_one_encoded_parameter_on_the_selected_origin() {
    let query = "上海 & next=https://other.test/ + % # Rust";
    for engine in [
        SearchEngine::Google,
        SearchEngine::Baidu,
        SearchEngine::Bing,
    ] {
        let url = result_url(engine, query).unwrap();
        assert!(url.as_str().starts_with(engine.home()));
        assert_eq!(url.path(), engine.result().0);
        assert_eq!(
            url.query_pairs().collect::<Vec<_>>(),
            vec![(engine.result().1.into(), query.into())]
        );
        assert!(url.fragment().is_none());
    }
}
