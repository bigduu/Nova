//! Window/application enumeration, activation, and launching (macOS).
//!
//! Window listing goes through the shared capture daemon
//! (`crate::platform::mac::capture::broker::shared_client`) rather than calling
//! `SCShareableContent` directly — two same-binary replayd clients evict each
//! other's XPC identity in a connect/cancel storm that wedges stream starts
//! (see `capture::broker`'s module doc for the full story). ALL
//! ScreenCaptureKit traffic, including metadata-only window enumeration, goes
//! through that one daemon. This module does not own the daemon/socket
//! plumbing itself (that belongs to the `ScreenCapture` subsystem, i.e.
//! `crate::platform::mac::capture::broker`) — it only calls it, exactly as `tools::window`
//! used to before this move.
//!
//! Application listing/launching shells out to `mdfind` (Spotlight) and
//! `open`, unchanged in substance from the old `tools::application`.
use crate::platform::mac::capture::broker::shared_client;
use crate::platform::WindowHandle;
use crate::tools::application::ApplicationInfo;
use std::process::Command;

/// On-screen windows, frontmost first, via the shared capture daemon. Raw and
/// unfiltered (includes untitled/desktop windows) — callers that want the
/// MCP-facing "titled windows only" view filter on top of this, same as
/// before the move.
pub fn list_windows() -> Result<Vec<WindowHandle>, String> {
    Ok(shared_client()
        .windows()?
        .into_iter()
        .map(|w| WindowHandle {
            id: w.window_id as u64,
            pid: w.pid,
            title: w.title,
            app_name: w.app_name,
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
            is_visible: w.is_visible,
        })
        .collect())
}

/// List installed applications using mdfind (Spotlight).
pub fn list_applications() -> crate::error::Result<Vec<ApplicationInfo>> {
    let output = Command::new("mdfind")
        .arg("kMDItemContentType == 'com.apple.application-bundle'")
        .output()
        .map_err(|e| crate::error::NovaError::Application(format!("mdfind failed: {e}")))?;

    let paths: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        // The `application-bundle` content type also matches non-`.app`
        // directories Spotlight has tagged (e.g. CocoaPods test fixtures), which
        // are not launchable apps. Keep only real `.app` bundles.
        .filter(|l| l.ends_with(".app"))
        .map(|l| l.to_string())
        .collect();

    let mut apps: Vec<ApplicationInfo> = paths
        .into_iter()
        .filter_map(|path| {
            let name = std::path::Path::new(&path)
                .file_stem()?
                .to_str()?
                .to_string();
            Some(ApplicationInfo {
                name,
                path,
                bundle_id: None, // TODO: read Info.plist for bundle ID
            })
        })
        .collect();

    // Stable, de-duplicated ordering so the agent gets a predictable list.
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| a.name == b.name && a.path == b.path);

    Ok(apps)
}

/// `open -a` does not always resolve the localized name seen on screen.
/// For a plain localized label, bind to one installed bundle, never a partial
/// Spotlight match, user-provided path, or arbitrary indexed test fixture.
pub(crate) fn localized_bundle(name: &str) -> anyhow::Result<Option<String>> {
    if name.is_ascii()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
    {
        return Ok(None);
    }
    // Request metadata for the allowed directories in one batch. Searching
    // the entire Spotlight index first adds avoidable latency on every
    // localized launch and again when verifying the resumed window.
    if let Some(matches) = installed_matches(name) {
        return unique_bundle(&matches);
    }
    let query=format!("kMDItemContentType == 'com.apple.application-bundle' && kMDItemDisplayName == '{name}.app'c");
    let output = Command::new("/usr/bin/mdfind")
        .arg("-0")
        .arg(query)
        .output()?;
    anyhow::ensure!(output.status.success(), "application lookup failed");
    unique_bundle(&String::from_utf8(output.stdout)?)
}

const INSTALL_DIRS: [&str; 4] = [
    "/System/Applications",
    "/Applications",
    "/System/Applications/Utilities",
    "/Applications/Utilities",
];

// Partial output cannot establish uniqueness. Fall back to the indexed
// query on missing metadata or when the directory changes during lookup.
fn installed_matches(name: &str) -> Option<String> {
    let mut paths = Vec::new();
    for dir in INSTALL_DIRS {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let path = entry.ok()?.path();
            if path.extension().is_some_and(|e| e == "app") {
                paths.push(path);
            }
        }
    }
    if paths.is_empty() {
        return None;
    }
    let output = Command::new("/usr/bin/mdls")
        .args([
            "-raw",
            "-name",
            "kMDItemContentType",
            "-name",
            "kMDItemDisplayName",
            "-name",
            "kMDItemPath",
        ])
        .args(&paths)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    metadata_matches(name, &paths, std::str::from_utf8(&output.stdout).ok()?)
}

fn metadata_matches(name: &str, paths: &[std::path::PathBuf], data: &str) -> Option<String> {
    let mut fields = data.split_terminator('\0');
    let label = format!("{name}.app").to_lowercase();
    let mut matches = String::new();
    for path in paths {
        let kind = fields.next()?;
        let display = fields.next()?;
        let item = fields.next()?;
        // Spotlight can return a Data or Cryptex mount path for the
        // very same bundle. Never pass that reported path to open.
        if item != path.to_str()? {
            use std::os::unix::fs::MetadataExt;
            let expected = path.metadata().ok()?;
            let observed = std::fs::metadata(item).ok()?;
            if (expected.dev(), expected.ino()) != (observed.dev(), observed.ino()) {
                return None;
            }
        }
        if kind != "com.apple.application-bundle" || display == "(null)" {
            return None;
        }
        if display.to_lowercase() == label {
            matches.push_str(path.to_str()?);
            matches.push('\0');
        }
    }
    (fields.next().is_none() && !matches.is_empty()).then_some(matches)
}

fn unique_bundle(paths: &str) -> anyhow::Result<Option<String>> {
    let mut matches = paths.split_terminator('\0').filter(|path| {
        let p = std::path::Path::new(path);
        p.extension().is_some_and(|e| e == "app")
            && INSTALL_DIRS
                .iter()
                .any(|dir| p.parent() == Some(std::path::Path::new(dir)))
    });
    let selected = matches.next();
    anyhow::ensure!(matches.next().is_none(), "ambiguous localized application");
    Ok(selected.map(String::from))
}

/// Launch or focus an application by name.
pub fn open_application(name: &str) -> crate::error::Result<()> {
    let status = Command::new("open")
        .arg("-a")
        .arg(name)
        .status()
        .map_err(|e| crate::error::NovaError::Application(format!("open failed: {e}")))?;

    if !status.success() {
        return Err(crate::error::NovaError::Application(format!(
            "failed to open: {name}"
        )));
    }
    Ok(())
}

/// The macOS [`crate::platform::WindowManager`]: shared-daemon window
/// enumeration plus `mdfind`/`open`-backed application listing/launching, via
/// the free functions above.
pub struct MacWindowManager;

impl crate::platform::WindowManager for MacWindowManager {
    fn list_windows(&self) -> Result<Vec<WindowHandle>, String> {
        list_windows()
    }

    fn list_applications(&self) -> crate::error::Result<Vec<ApplicationInfo>> {
        list_applications()
    }

    fn open_application(&self, name: &str) -> crate::error::Result<()> {
        open_application(name)
    }
}

#[cfg(test)]
mod localized_tests {
    use super::{metadata_matches, unique_bundle};

    #[test]
    fn localized_metadata_requires_complete_unambiguous_results() {
        let paths = [
            "/Applications/A.app".into(),
            "/System/Applications/B.app".into(),
        ];
        let a = "com.apple.application-bundle\0示例.app\0/Applications/A.app";
        let b = "com.apple.application-bundle\0示例.app\0/System/Applications/B.app";
        assert!(metadata_matches("示例", &paths, a).is_none());
        assert!(metadata_matches("示例", &paths, &format!("{b}\0{a}")).is_none());
        assert!(
            unique_bundle(&metadata_matches("示例", &paths, &format!("{a}\0{b}")).unwrap())
                .is_err()
        );
        assert_eq!(
            unique_bundle(&metadata_matches("示例", &paths[..1], a).unwrap())
                .unwrap()
                .as_deref(),
            Some("/Applications/A.app")
        );
    }
    #[test]
    fn refuses_duplicate_names_and_ignores_nested_fixtures() {
        assert!(unique_bundle("/Applications/A.app\0/System/Applications/B.app\0").is_err());
        assert_eq!(
            unique_bundle("/tmp/Project/A.app\0/Applications/A.app/Contents/B.app\0").unwrap(),
            None
        );
        assert_eq!(
            unique_bundle("/System/Applications/Utilities/A.app\0")
                .unwrap()
                .as_deref(),
            Some("/System/Applications/Utilities/A.app")
        );
    }
}
