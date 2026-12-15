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

#[cfg(any(test, target_os = "windows"))]
fn result_url(engine: SearchEngine, query: &str) -> anyhow::Result<reqwest::Url> {
    let (path, key) = engine.result();
    let mut url = reqwest::Url::parse(engine.home())?;
    url.set_path(path);
    url.query_pairs_mut().append_pair(key, query);
    Ok(url)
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
