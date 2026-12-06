use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::geometry::CGRect;
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowListExcludeDesktopElements,
    kCGWindowListOptionOnScreenOnly,
};
use screencapturekit::shareable_content::{SCShareableContent, SCWindow};
use screencapturekit::stream::content_filter::SCContentFilter;

use crate::capture::screenshot::step;

type Bounds = [f64; 4];

pub(super) struct SelectedWindow {
    pub(super) id: u32,
    pub(super) pid: Option<i32>,
    pub(super) bounds: Bounds,
    pub(super) filter: SCContentFilter,
}

struct ShareableWindow {
    window: SCWindow,
    id: u32,
    pid: Option<i32>,
    title: String,
    app: String,
    bounds: Bounds,
}

impl ShareableWindow {
    fn on_screen(window: SCWindow) -> Option<Self> {
        let frame = window.frame();
        if !(window.is_on_screen() && frame.size.width > 0.0 && frame.size.height > 0.0) {
            return None;
        }
        let owner = window.owning_application();
        Some(Self {
            id: window.window_id(),
            title: window.title().unwrap_or_default(),
            pid: owner.as_ref().map(|app| app.process_id()),
            app: owner.map(|app| app.application_name()).unwrap_or_default(),
            bounds: [
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
            ],
            window,
        })
    }

    fn matches(&self, query: &str) -> bool {
        !self.title.is_empty()
            && (self.title.to_lowercase().contains(query)
                || self.app.to_lowercase().contains(query))
    }

    fn area(&self) -> f64 {
        self.bounds[2] * self.bounds[3]
    }

    fn select(&self) -> SelectedWindow {
        SelectedWindow {
            id: self.id,
            pid: self.pid,
            bounds: self.bounds,
            filter: SCContentFilter::create().with_window(&self.window).build(),
        }
    }
}

#[derive(Debug, PartialEq)]
struct WindowInfo {
    id: u32,
    pid: i32,
    title: String,
    owner: String,
    bounds: Bounds,
    layer: i64,
    sharing: i64,
    alpha: f64,
}

/// WindowServer metadata used to validate a previous ScreenCaptureKit result.
/// ScreenCaptureKit owns selection and filter creation.
#[derive(Debug, PartialEq)]
struct WindowSnapshot(Vec<WindowInfo>);

impl WindowSnapshot {
    fn read() -> Option<Self> {
        let rows = copy_window_info(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID,
        )?;
        // SAFETY: CGWindowListCopyWindowInfo returns an array of dictionaries.
        let rows = unsafe {
            CFArray::<CFDictionary<CFString, CFType>>::wrap_under_get_rule(
                rows.as_concrete_TypeRef(),
            )
        };
        let [id, pid, title, owner, bounds, layer, sharing, alpha] = [
            "kCGWindowNumber",
            "kCGWindowOwnerPID",
            "kCGWindowName",
            "kCGWindowOwnerName",
            "kCGWindowBounds",
            "kCGWindowLayer",
            "kCGWindowSharingState",
            "kCGWindowAlpha",
        ]
        .map(CFString::new);

        let mut windows = Vec::with_capacity(rows.len() as usize);
        for row in rows.iter() {
            let number = |key: &CFString| row.find(key)?.downcast::<CFNumber>()?.to_i64();
            let string = |key: &CFString| match row.find(key) {
                Some(value) => Some(value.downcast::<CFString>()?.to_string()),
                None => Some(String::new()),
            };
            let dict = row.find(&bounds)?.downcast::<CFDictionary>()?;
            let rect = CGRect::from_dict_representation(&dict)?;
            windows.push(WindowInfo {
                id: u32::try_from(number(&id)?).ok()?,
                pid: i32::try_from(number(&pid)?).ok()?,
                title: string(&title)?,
                owner: string(&owner)?,
                bounds: [
                    rect.origin.x,
                    rect.origin.y,
                    rect.size.width,
                    rect.size.height,
                ],
                layer: number(&layer)?,
                sharing: number(&sharing)?,
                alpha: row.find(&alpha)?.downcast::<CFNumber>()?.to_f64()?,
            });
        }
        windows.sort_unstable_by_key(|window| window.id);
        Some(Self(windows))
    }

    fn describes(&self, id: u32, pid: Option<i32>, title: &str, bounds: Bounds) -> bool {
        self.0
            .binary_search_by_key(&id, |info| info.id)
            .is_ok_and(|index| {
                let info = &self.0[index];
                Some(info.pid) == pid && info.title == title && info.bounds == bounds
            })
    }
}

struct CachedWindows {
    snapshot: WindowSnapshot,
    windows: Vec<ShareableWindow>,
}

#[derive(Default)]
pub(super) struct WindowLocator {
    cached: Option<CachedWindows>,
}

impl WindowLocator {
    pub(super) fn clear(&mut self) {
        self.cached = None;
    }

    pub(super) fn resolve(&mut self, query: &str) -> Result<SelectedWindow, String> {
        let normalized = query.to_lowercase();
        let snapshot = WindowSnapshot::read();
        if let Some(cached) = &self.cached {
            if snapshot.as_ref() == Some(&cached.snapshot) {
                if let Some((window, true)) = largest_match(&cached.windows, &normalized) {
                    return Ok(window.select());
                }
            }
        }
        self.clear();

        step(&format!(
            "stream: resolve window:{query:?} (SCShareableContent::get)"
        ));
        let content = SCShareableContent::create()
            .with_on_screen_windows_only(true)
            .with_exclude_desktop_windows(true)
            .get()
            .map_err(|e| format!("SCShareableContent::get: {e}"))?;
        let windows: Vec<_> = content
            .windows()
            .into_iter()
            .filter_map(ShareableWindow::on_screen)
            .collect();
        let (picked, _) = largest_match(&windows, &normalized)
            .ok_or_else(|| no_matching_window(query, &windows))?;
        let selected = picked.select();

        if let Some(snapshot) = snapshot {
            // Bracket the authoritative lookup. A concurrently opened, moved
            // or renamed window must not seed the cache.
            if windows.iter().all(|window| {
                snapshot.describes(window.id, window.pid, &window.title, window.bounds)
            }) && WindowSnapshot::read().as_ref() == Some(&snapshot)
            {
                self.cached = Some(CachedWindows { snapshot, windows });
            }
        }
        Ok(selected)
    }
}

fn largest_match<'a>(
    windows: &'a [ShareableWindow],
    query: &str,
) -> Option<(&'a ShareableWindow, bool)> {
    let matching = windows.iter().filter(|window| window.matches(query));
    let picked = matching.clone().max_by(|a, b| {
        a.area()
            .partial_cmp(&b.area())
            .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    // Ties depend on the authoritative enumeration order. A WindowServer
    // snapshot is sufficient only when there is a unique largest match.
    let unique = matching
        .filter(|window| window.area() == picked.area())
        .nth(1)
        .is_none();
    Some((picked, unique))
}

fn no_matching_window(query: &str, windows: &[ShareableWindow]) -> String {
    let mut available: Vec<_> = windows
        .iter()
        .filter(|window| !window.title.is_empty())
        .map(|window| {
            if window.app.is_empty() {
                window.title.clone()
            } else {
                format!("{} — {}", window.app, window.title)
            }
        })
        .collect();
    available.sort();
    available.dedup();
    let more = available.len().saturating_sub(25);
    available.truncate(25);
    let shown = available.join("; ");
    let suffix = if more > 0 {
        format!(" (+{more} more)")
    } else {
        String::new()
    };
    format!(
        "no on-screen window matching {query:?} (matched against on-screen \
         windows' title or app name, case-insensitive). On-screen windows: \
         {shown}{suffix}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u32, title: &str, width: f64) -> WindowInfo {
        WindowInfo {
            id,
            pid: 112,
            title: title.to_string(),
            owner: "Sample app".to_string(),
            bounds: [10.0, 20.0, width, 400.0],
            sharing: 1,
            layer: 0,
            alpha: 1.0,
        }
    }

    #[test]
    fn a_shareable_window_requires_agreement_on_id_owner_title_and_bounds() {
        let snapshot = WindowSnapshot(vec![window(1, "Notes", 600.0)]);
        let bounds = [10.0, 20.0, 600.0, 400.0];
        assert!(snapshot.describes(1, Some(112), "Notes", bounds));
        assert!(!snapshot.describes(2, Some(112), "Notes", bounds));
        assert!(!snapshot.describes(1, Some(113), "Notes", bounds));
        assert!(!snapshot.describes(1, Some(112), "Renamed", bounds));
        assert!(!snapshot.describes(1, Some(112), "Notes", [11.0, 20.0, 600.0, 400.0]));
    }

    #[test]
    fn a_competing_window_invalidates_the_previous_inventory() {
        let snapshot = WindowSnapshot(vec![window(1, "Notes", 600.0), window(2, "Other", 800.0)]);
        assert_ne!(
            snapshot,
            WindowSnapshot(vec![window(1, "Notes", 600.0), window(2, "Notes", 800.0)])
        );
        assert_ne!(
            snapshot,
            WindowSnapshot(vec![window(1, "Notes", 600.0), window(2, "Other", 900.0)])
        );
        assert_ne!(snapshot, WindowSnapshot(vec![window(1, "Notes", 600.0)]));
    }
}
