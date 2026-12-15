//! Engine-specific search in a disposable browser we own. Never target the frontmost app.
use super::attrs::{
    ax_bool, ax_document_url, ax_pid, ax_role, ax_subrole, ax_value_string, ax_window_id,
    element_array, element_attribute,
};
use crate::{browser::SearchEngine, platform, tools::input::InputTarget};
use accessibility::{AXAttribute, AXUIElement};
use anyhow::{bail, ensure, Context, Result};
use core_foundation::{
    base::{CFType, TCFType},
    string::CFString,
};
use reqwest::Url;
use std::time::{Duration, Instant};

fn same_site(url: &Url, home: &Url) -> bool {
    // Bing redirects its international homepage to the mainland host.
    let bing_cn = home.as_str() == SearchEngine::Bing.home()
        && url.scheme() == "https"
        && url.host_str() == Some("cn.bing.com")
        && url.port().is_none();
    (url.origin() == home.origin() || bing_cn)
        && url.username().is_empty()
        && url.password().is_none()
}

fn matches_search(engine: SearchEngine, url: &Url, home: &Url, query: &str) -> bool {
    let (path, key) = engine.result();
    same_site(url, home)
        && url.path() == path
        && url
            .query_pairs()
            .filter(|(name, _)| name == key)
            .map(|(_, value)| value)
            .eq([query])
}

fn is_search_field(engine: SearchEngine, role: &str, id: &str, search_landmark: bool) -> bool {
    match engine {
        SearchEngine::Google => role == "AXTextArea" && search_landmark,
        SearchEngine::Baidu => {
            matches!(role, "AXTextArea" | "AXTextField") && matches!(id, "kw" | "chat-textarea")
        }
        SearchEngine::Bing => matches!(role, "AXTextArea" | "AXTextField") && id == "sb_form_q",
    }
}

fn focused_page(pid: i32) -> Option<(AXUIElement, AXUIElement, Url, bool)> {
    let app = AXUIElement::application(pid);
    app.set_messaging_timeout(0.4).ok()?;
    let focus = element_attribute(&app, "AXFocusedUIElement")?;
    if ax_pid(&focus) != Some(pid) {
        return None;
    }
    let mut current = focus.clone();
    let mut search = false;
    for _ in 0..24 {
        if ax_role(&current) == "AXWebArea" {
            let url = Url::parse(&ax_document_url(&current)?).ok()?;
            return Some((focus, current, url, search));
        }
        search |= ax_subrole(&current) == "AXLandmarkSearch";
        current = element_attribute(&current, "AXParent")?;
    }
    None
}

fn is_result_url(engine: SearchEngine, url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let path = url.path().trim_end_matches('/');
    match engine {
        SearchEngine::Google => {
            (host != "google.com" && !host.ends_with(".google.com"))
                || (host == "www.google.com" && matches!(path, "/url" | "/goto"))
        }
        SearchEngine::Baidu => !matches!(host, "baidu.com" | "www.baidu.com") || path == "/link",
        SearchEngine::Bing => {
            !matches!(host, "bing.com" | "www.bing.com" | "cn.bing.com") || path == "/ck/a"
        }
    }
}

fn has_result_link(engine: SearchEngine, pid: i32, page: AXUIElement) -> bool {
    // Chromium can expose a loading skeleton through AXChildren even while
    // rendering the results. Hit testing is read-only and reaches lazy links.
    let app = AXUIElement::application(pid);
    let deadline = Instant::now() + Duration::from_millis(950);
    if let Some((x, y, w, h)) = super::attrs::element_rect(&page) {
        for offset in (0..(h as usize).min(1800)).step_by(16) {
            if Instant::now() >= deadline {
                break;
            }
            let Some(mut node) = super::hittest::element_at_position(
                &app,
                x + (w * 0.2).min(160.),
                y + h - offset as f64,
            ) else {
                continue;
            };
            let (mut heading, mut link) = (false, false);
            for _ in 0..5 {
                match ax_role(&node).as_str() {
                    "AXHeading" => heading = true,
                    "AXLink" => link = result_link(engine, &node),
                    "AXWebArea" => break,
                    _ => {}
                }
                if heading && link && same_page(&node, &page) {
                    return true;
                }
                let Some(parent) = element_attribute(&node, "AXParent") else {
                    break;
                };
                node = parent;
            }
        }
    }
    let mut stack = vec![(page, false, false)];
    for _ in 0..900 {
        let Some((element, mut linked, mut heading)) = stack.pop() else {
            break;
        };
        if Instant::now() >= deadline {
            break;
        }
        match ax_role(&element).as_str() {
            "AXLink" => linked = result_link(engine, &element),
            "AXHeading" => heading = true,
            "AXWebArea" if linked || heading => continue,
            _ => {}
        }
        if linked && heading {
            return true;
        }
        stack.extend(
            element_array(&element, "AXChildren")
                .into_iter()
                .rev()
                .map(|el| (el, linked, heading)),
        );
    }
    false
}

fn result_link(engine: SearchEngine, node: &AXUIElement) -> bool {
    ax_document_url(node)
        .and_then(|value| Url::parse(&value).ok())
        .as_ref()
        .is_some_and(|url| is_result_url(engine, url))
}

fn same_page(link: &AXUIElement, page: &AXUIElement) -> bool {
    let mut node = link.clone();
    for _ in 0..40 {
        let Some(parent) = element_attribute(&node, "AXParent") else {
            return false;
        };
        if ax_role(&parent) == "AXWebArea" {
            return ax_document_url(&parent) == ax_document_url(page);
        }
        node = parent;
    }
    false
}

pub(crate) enum Search {
    Loading,
    Filled(u32),
    Submitted,
    QueryVerified,
    Results,
}

impl Search {
    pub(crate) fn advance(
        &mut self,
        pid: i32,
        engine: SearchEngine,
        home: &Url,
        query: &str,
        pointer: (f64, f64),
    ) -> Result<()> {
        let Some((field, page, url, search)) = focused_page(pid) else {
            return Ok(());
        };
        ensure!(
            url.scheme() != "chrome-error",
            "Chrome reported a connection error while loading the search page"
        );
        if matches!(self, Self::Submitted | Self::QueryVerified) {
            if matches_search(engine, &url, home, query) {
                *self = if has_result_link(engine, pid, page) {
                    Self::Results
                } else {
                    Self::QueryVerified
                };
            } else if matches!(self, Self::QueryVerified) {
                bail!("left the verified search page")
            }
            return Ok(());
        }
        if !same_site(&url, home)
            || url.path() != "/"
            || !is_search_field(
                engine,
                &ax_role(&field),
                &super::attrs::ax_string(&field, "AXDOMIdentifier"),
                search,
            )
            || ax_bool(&field, "AXFocused") != Some(true)
            || ax_bool(&field, "AXProtectedContent") == Some(true)
        {
            if matches!(self, Self::Loading) {
                return Ok(());
            }
            bail!("search field lost focus")
        }
        let window = element_attribute(&field, "AXWindow")
            .and_then(|w| ax_window_id(&w))
            .context("cannot identify search window")?;
        let value = ax_value_string(&field);
        ensure!(
            platform::input().cursor_position()? == pointer,
            "mouse takeover, stopped"
        );
        match self {
            Self::Loading => {
                ensure!(value.is_empty(), "search field is not empty");
                let attr = AXAttribute::<CFType>::new(&CFString::from_static_string("AXValue"));
                field
                    .set_attribute(&attr, CFString::new(query).as_CFType())
                    .map_err(|_| anyhow::anyhow!("cannot fill search field"))?;
                *self = Self::Filled(window);
            }
            Self::Filled(original) => {
                ensure!(window == *original, "search window changed");
                if value.is_empty() {
                    return Ok(());
                }
                ensure!(value == query, "search query changed");
                platform::input().key_combo("enter", InputTarget::Pid(pid))?;
                *self = Self::Submitted;
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_proof_requires_exact_origin_path_and_one_matching_decoded_query() {
        let url = |s: &str| Url::parse(s).unwrap();
        let home = url("https://www.google.com/");
        assert!(is_result_url(
            SearchEngine::Google,
            &url("https://www.google.com/url?q=https%3A%2F%2Fexample.org")
        ));
        assert!(is_result_url(
            SearchEngine::Google,
            &url("https://www.google.com/goto?url=https%3A%2F%2Fexample.org")
        ));
        assert!(!is_result_url(
            SearchEngine::Google,
            &url("https://www.google.com/search?q=a")
        ));
        assert!(!is_result_url(
            SearchEngine::Google,
            &url("https://accounts.google.com/")
        ));
        assert!(matches_search(
            SearchEngine::Google,
            &url("https://www.google.com/search?q=Rust+%E7%BC%96%E7%A8%8B&hl=zh"),
            &home,
            "Rust 编程"
        ));
        for u in [
            "https://www.google.com.evil.test/search?q=a",
            "http://www.google.com/search?q=a",
            "https://www.google.com/sorry/?q=a",
            "https://www.google.com/search?q=a&q=b",
            "https://www.google.com/search?q=b",
            "https://www.google.com:4433/search?q=a",
        ] {
            assert!(!matches_search(SearchEngine::Google, &url(u), &home, "a"));
        }
    }

    #[test]
    fn regional_redirects_and_form_names_are_bound_to_the_selected_provider() {
        use SearchEngine::*;
        let check = |engine: SearchEngine, s: &str| {
            matches_search(
                engine,
                &Url::parse(s).unwrap(),
                &Url::parse(engine.home()).unwrap(),
                "Rust 中文",
            )
        };
        assert!(check(
            Bing,
            "https://cn.bing.com/search?q=Rust+中文&form=abc"
        ));
        assert!(check(Bing, "https://www.bing.com/search?q=Rust%20中文"));
        assert!(check(Baidu, "https://www.baidu.com/s?wd=Rust+中文"));
        assert!(!check(
            Baidu,
            "https://www.baidu.com/s?wd=Rust+中文&wd=Other"
        ));
        assert!(!check(Baidu, "https://www.baidu.com/search?q=Rust+中文"));
        for bad in [
            "https://cn.bing.com.evil.test/search?q=Rust+中文",
            "http://cn.bing.com/search?q=Rust+中文",
            "https://user@cn.bing.com/search?q=Rust+中文",
            "https://www.google.com/search?q=Rust+中文",
            "https://cn.bing.com:445/search?q=Rust+中文",
        ] {
            assert!(!check(Bing, bad));
        }
        assert!(is_search_field(Bing, "AXTextField", "sb_form_q", false));
        assert!(is_search_field(Baidu, "AXTextArea", "chat-textarea", false));
        assert!(!is_search_field(Bing, "AXTextArea", "chat-textarea", true));
        assert!(!is_search_field(Baidu, "AXTextField", "other", true));
    }
}
