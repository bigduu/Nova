use super::{Action, Controls, Frame, Window};
use anyhow::{bail, ensure, Context, Result};
use nova::{
    capture::screenshot::encode_raw_capture,
    platform::{self, WindowHandle},
};
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) struct Pointer((f64, f64));

impl Pointer {
    fn check(self) -> Result<()> {
        ensure!(
            platform::input().cursor_position()? == self.0,
            "mouse takeover, stopped"
        );
        Ok(())
    }

    pub async fn watch(self) -> Result<()> {
        loop {
            self.check()?;
            tokio::time::sleep(Duration::from_millis(35)).await;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Target {
    id: u64,
    pid: i32,
    origin: (f64, f64),
    size: (f64, f64),
}

fn select(query: &str, windows: &[WindowHandle]) -> Result<Target> {
    let query = query.to_lowercase();
    let visible = windows
        .iter()
        .filter(|w| w.is_visible && !w.title.is_empty());
    let mut matches = visible.filter(|w| {
        w.title.to_lowercase().contains(&query) || w.app_name.to_lowercase().contains(&query)
    });
    let w = matches.next().context("no matching visible window")?;
    ensure!(
        matches.next().is_none() && w.id != 0 && w.pid > 0,
        "ambiguous window"
    );
    Ok(Target {
        id: w.id,
        pid: w.pid,
        origin: (w.x, w.y),
        size: (w.width, w.height),
    })
}

fn locate(query: &str) -> Result<Target> {
    locate_with(query, || platform::window_manager().list_windows())
}

fn locate_with<E>(
    query: &str,
    mut list: impl FnMut() -> Result<Vec<WindowHandle>, E>,
) -> Result<Target> {
    // ScreenCaptureKit can fail a single enumeration after an idle period.
    // Retry a read error only. Missing or ambiguous targets stop immediately.
    let windows = list()
        .or_else(|_| {
            std::thread::sleep(Duration::from_millis(35));
            list()
        })
        .map_err(|_| anyhow::anyhow!("cannot list windows"))?;
    select(query, &windows)
}

pub(super) struct Desktop {
    query: String,
    target: Target,
    pub pointer: Option<Pointer>,
    panel_cancel: Option<tokio_util::sync::CancellationToken>,
    guarding_input: bool,
    #[cfg(target_os = "macos")]
    first_observation: bool,
}

impl Desktop {
    #[cfg(target_os = "macos")]
    fn check_receiver(&self, x: f64, y: f64) -> Result<()> {
        // macOS can show a separate sharing indicator owned by the
        // same process. Only reject an overlapping input destination.
        let windows = platform::window_manager()
            .list_windows()
            .map_err(|_| anyhow::anyhow!("cannot recheck target"))?;
        ensure!(
            select(&self.query, &windows)? == self.target
                && !windows.iter().any(|w| w.is_visible
                    && w.pid == self.target.pid
                    && w.id != self.target.id
                    && x >= w.x
                    && x < w.x + w.width
                    && y >= w.y
                    && y < w.y + w.height),
            "another window may receive this action"
        );

        Ok(())
    }

    pub async fn new(query: String) -> Result<Self> {
        let (query, target) =
            tokio::task::spawn_blocking(move || locate(&query).map(|target| (query, target)))
                .await??;
        Self::selected(query, target)
    }

    fn selected(query: String, target: Target) -> Result<Self> {
        eprintln!("Selected window {} (PID {})", target.id, target.pid);
        #[cfg(target_os = "linux")]
        let semantic = platform::linux::is_wayland();
        #[cfg(not(target_os = "linux"))]
        let semantic = false;
        Ok(Self {
            query,
            target,
            pointer: if semantic {
                None
            } else {
                Some(Pointer(platform::input().cursor_position()?))
            },
            panel_cancel: None,
            guarding_input: !semantic,
            #[cfg(target_os = "macos")]
            first_observation: true,
        })
    }

    pub fn title(&self) -> &str {
        &self.query
    }
    pub async fn panel(
        pid: i32,
        id: u64,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<Self> {
        ensure!(
            pid > 0 && id > 0 && pid != std::process::id() as i32,
            "invalid desktop selection"
        );
        let (title, target) = tokio::task::spawn_blocking(move || {
            let windows = platform::window_manager()
                .list_windows()
                .map_err(anyhow::Error::msg)?;
            let selected = windows
                .iter()
                .find(|w| w.is_visible && w.pid == pid && w.id == id && !w.title.trim().is_empty())
                .context("the previous window is no longer available")?;
            let target = select(&selected.title, &windows)?;
            Ok::<_, anyhow::Error>((selected.title.clone(), target))
        })
        .await??;
        let mut desktop = Self::selected(title, target)?;
        ensure!(
            desktop.target.id == id && desktop.target.pid == pid,
            "desktop selection changed"
        );
        desktop.panel_cancel = Some(cancel);
        desktop.guarding_input = false;
        Ok(desktop)
    }

    async fn capture(&self) -> Result<Frame> {
        ensure!(!self.semantic_only(), "Wayland Live requires accessible buttons. Use MCP screenshot without window for visual control.");
        let query = self.query.clone();
        let target = self.target;
        tokio::task::spawn_blocking(move || {
            ensure!(locate(&query)? == target, "window changed");
            #[cfg(target_os = "windows")]
            let raw = platform::windows::capture::capture_live_window(target.id, target.pid)
                .map_err(anyhow::Error::msg)?;
            #[cfg(target_os = "macos")]
            let raw = platform::screen_capture()
                .capture_window(&query)
                .map_err(|_| {
                    anyhow::anyhow!("cannot capture window, check Screen Recording permission")
                })?;
            #[cfg(target_os = "linux")]
            let raw = platform::linux::capture_live_window(target.pid, target.id)
                .map_err(anyhow::Error::msg)?;
            #[cfg(not(windows))]
            ensure!(
                raw.view.origin == target.origin && raw.view.region == target.size,
                "capture geometry changed"
            );
            ensure!(
                raw.window_pid == Some(target.pid) && locate(&query)? == target,
                "capture does not match selected window"
            );
            encode_raw_capture(raw).map_err(anyhow::Error::msg)
        })
        .await?
    }
}

impl Window for Desktop {
    fn semantic_only(&self) -> bool {
        self.pointer.is_none()
    }

    fn native_buttons(&self) -> bool {
        cfg!(target_os = "macos") || self.semantic_only()
    }

    #[cfg(target_os = "macos")]
    async fn activate_button(
        &mut self,
        name: &str,
        approved: Controls,
        current: Controls,
    ) -> Result<()> {
        let approved = approved
            .scene
            .context("no approved AX scene")?
            .into_inner()
            .ok()
            .context("AX scene unavailable")?;
        let current = current
            .scene
            .context("no current AX scene")?
            .into_inner()
            .ok()
            .context("AX scene unavailable")?;
        let (x, y) = current
            .button_bounds(name)
            .context("no unique AX button")?
            .center();
        self.check_receiver(x, y)?;
        self.check_pointer()?;
        current
            .press(&approved, self.target.pid, self.target.id, name, || {
                self.check_pointer().is_ok()
            })
            .map_err(anyhow::Error::msg)
    }

    #[cfg(target_os = "linux")]
    async fn activate_button(
        &mut self,
        name: &str,
        approved: Controls,
        current: Controls,
    ) -> Result<()> {
        ensure!(
            approved.buttons == current.buttons,
            "accessible controls changed, stopped"
        );
        let query = self.query.clone();
        let expected = self.target;
        let name = name.to_owned();
        let cancel = self.panel_cancel.clone();
        tokio::task::spawn_blocking(move || {
            ensure!(locate(&query)? == expected, "selected window changed");
            ensure!(!cancel.is_some_and(|c| c.is_cancelled()), "cancelled");
            platform::linux::activate_wayland_button(expected.pid, expected.id, &name)
                .map_err(anyhow::Error::msg)
        })
        .await?
    }

    fn routine_scope(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        let path = platform::mac::geometry::proc_path(self.target.pid)?;
        #[cfg(target_os = "windows")]
        let path = platform::windows::window::proc_path(self.target.pid)?;
        #[cfg(target_os = "linux")]
        let path = std::fs::read_link(format!("/proc/{}/exe", self.target.pid)).ok()?;
        serde_json::to_string(&(std::env::consts::OS, path, &self.query)).ok()
    }

    async fn preview(&mut self) -> Result<Frame> {
        self.capture().await
    }

    async fn observe(&mut self) -> Result<Frame> {
        let frame = self.capture().await?;
        // ScreenCaptureKit may briefly change window chrome on startup.
        // Stop settling at the first matching pair. Dynamic views get the
        // latest frame after a bounded wait. Approval always captures again.
        #[cfg(target_os = "macos")]
        if std::mem::take(&mut self.first_observation) {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(750);
            let mut previous = frame;
            loop {
                self.check_pointer()?;
                tokio::time::sleep(Duration::from_millis(35)).await;
                let current = self.capture().await?;
                if current.jpeg == previous.jpeg && current.view == previous.view
                    || tokio::time::Instant::now() >= deadline
                {
                    return Ok(current);
                }
                previous = current;
            }
        }
        Ok(frame)
    }

    // Before capture use window-relative points for discovery only. Input
    // always resolves the label again against the actual captured view.
    async fn controls(&self, frame: Option<&Frame>, expected: Option<&str>) -> Controls {
        let expected = expected.map(str::to_owned);
        let target = self.target;
        #[cfg(target_os = "macos")]
        let native = frame.is_none();
        let view = frame
            .map(|frame| frame.view)
            .unwrap_or(nova::display::view::ViewFrame {
                origin: target.origin,
                region: target.size,
                screenshot: target.size,
            });
        let include_content = expected.is_some() || (cfg!(target_os = "macos") && frame.is_none());
        tokio::task::spawn_blocking(move || {
            use platform::{UiBounds, UiReadMode, UiSnapshotOptions, UiTarget};
            let window = UiTarget {
                pid: target.pid,
                window_id: Some(target.id),
                bounds: Some(UiBounds {
                    x: target.origin.0,
                    y: target.origin.1,
                    width: target.size.0,
                    height: target.size.1,
                }),
                app_name: String::new(),
                window_title: String::new(),
                document_url: None,
            };
            let options = UiSnapshotOptions {
                mode: if include_content {
                    UiReadMode::All
                } else {
                    UiReadMode::Interactive
                },
                max_nodes: 128,
                max_chars: 8192,
                deadline: std::time::Instant::now() + Duration::from_millis(350),
            };
            #[cfg(target_os = "macos")]
            let snapshot = if native {
                platform::mac::elements::read_live_scene(&window, options)
                    .map(|(snapshot, scene)| (snapshot, Some(std::sync::Mutex::new(scene))))
            } else {
                platform::mac::elements::read_live_snapshot(&window, options)
                    .map(|snapshot| (snapshot, None))
            };
            #[cfg(not(target_os = "macos"))]
            let snapshot = platform::ui_tree().read_snapshot(&window, options);
            let Ok(snapshot) = snapshot else {
                return Controls::default();
            };
            #[cfg(target_os = "macos")]
            let (snapshot, scene) = snapshot;
            let mut controls = Controls {
                #[cfg(target_os = "macos")]
                scene,
                complete: snapshot.coverage == platform::UiReadCoverage::Complete,
                ..Controls::default()
            };
            for item in snapshot.nodes {
                let node = item.node;
                let Some(bounds) = node.bounds else { continue };
                if bounds.width <= 0. || bounds.height <= 0. || node.value.is_redacted() {
                    continue;
                }
                let (x, y) = bounds.center();
                let (x, y) = view.to_screenshot(x, y);
                let (x, y) = (x.round(), y.round());
                if !(x >= 0. && y >= 0. && x < view.screenshot.0 && y < view.screenshot.1) {
                    continue;
                }
                if matches!(node.role.as_str(), "AXButton" | "Button")
                    && node.actionable
                    && node.states.enabled != Some(false)
                {
                    controls.buttons.push((node.name, x as u32, y as u32));
                } else if matches!(node.role.as_str(), "AXStaticText" | "Text")
                    && expected.as_deref().is_some_and(|label| {
                        let value = node.value.as_filter_text();
                        label == if value.is_empty() { &node.name } else { value }
                    })
                {
                    controls.expected_visible = true;
                }
            }
            controls
        })
        .await
        .unwrap_or_default()
    }

    fn check_pointer(&self) -> Result<()> {
        ensure!(
            !self.panel_cancel.as_ref().is_some_and(|c| c.is_cancelled()),
            "cancelled"
        );
        if self.guarding_input {
            self.pointer.context("no pointer guard")?.check()?;
        }
        Ok(())
    }

    // Allow the user to reach the panel. A new guard starts on explicit
    // approval, before the mandatory frame, control and ownership rechecks.
    fn approved(&mut self) -> Result<()> {
        if self.semantic_only() {
            return self.check_pointer();
        }
        self.pointer = Some(Pointer(platform::input().cursor_position()?));
        self.guarding_input = true;
        self.check_pointer()
    }
    fn dispatched(&mut self) {
        // AT-SPI actions on Wayland have no global pointer to monitor.
        self.guarding_input = self.panel_cancel.is_none() && !self.semantic_only();
    }

    #[cfg(target_os = "linux")]
    fn apply(&mut self, frame: &Frame, action: &Action, _label: Option<&str>) -> Result<()> {
        use platform::linux;
        let Target { pid, id, .. } = self.target;
        let owner = Some((pid, id));
        let target = nova::tools::input::InputTarget::Pid(pid);
        self.check_pointer()?;
        ensure!(locate(&self.query)? == self.target, "window changed");
        // XTEST delivers global events. Even a second window of the same
        // process is an invalid receiver for a window-scoped approval.
        linux::focus_window(pid, id).map_err(anyhow::Error::msg)?;
        ensure!(
            locate(&self.query)? == self.target && linux::active_window() == owner,
            "focus or window geometry changed"
        );
        let input = platform::input();
        match action {
            Action::Click { x, y } | Action::Scroll { x, y, .. } => {
                let (x, y, _, _) = frame
                    .view
                    .resolve_strict_region((*x).into(), (*y).into(), 1., 1.)
                    .map_err(anyhow::Error::msg)?;
                ensure!(
                    linux::window_at(x as i32, y as i32) == owner,
                    "another window may receive this action"
                );
                self.check_pointer()?;
                if let Action::Scroll { lines, .. } = action {
                    input.scroll_at(x, y, *lines, target)?;
                } else {
                    input.left_click_at(x, y, target)?;
                }
            }
            Action::Type { text } => {
                ensure!(
                    linux::focused_editable(pid, id),
                    "no verified editable field in this window"
                );
                self.check_pointer()?;
                ensure!(linux::active_window() == owner, "focus changed");
                input.type_text(text, target)?;
            }
            _ => bail!("expected an input action"),
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn apply(&mut self, frame: &Frame, action: &Action, label: Option<&str>) -> Result<()> {
        use platform::windows::elements::live::{perform, Input};
        let input = match action {
            Action::Click { x, y } | Action::Scroll { x, y, .. } => {
                let (x, y, _, _) = frame
                    .view
                    .resolve_strict_region((*x).into(), (*y).into(), 1., 1.)
                    .map_err(anyhow::Error::msg)?;
                match action {
                    Action::Scroll { lines, .. } => Input::Scroll(x as i32, y as i32, *lines),
                    _ => Input::Click(x as i32, y as i32, label),
                }
            }
            Action::Type { text } => Input::Type(text),
            _ => bail!("expected an input action"),
        };
        self.check_pointer()?;
        perform(self.target.id, self.target.pid, input, || {
            self.check_pointer().is_ok() && locate(&self.query).ok() == Some(self.target)
        })
        .map_err(anyhow::Error::msg)
    }

    #[cfg(target_os = "macos")]
    fn apply(&mut self, frame: &Frame, action: &Action, label: Option<&str>) -> Result<()> {
        let target = nova::tools::input::InputTarget::Pid(self.target.pid);
        let input = platform::input();
        match action {
            Action::Click { x, y } | Action::Scroll { x, y, .. } => {
                let (x, y, _, _) = frame
                    .view
                    .resolve_strict_region((*x).into(), (*y).into(), 1., 1.)
                    .map_err(anyhow::Error::msg)?;
                self.check_receiver(x, y)?;
                self.check_pointer()?;
                if let Action::Scroll { lines, .. } = action {
                    input.scroll_at(x, y, *lines, target)?;
                } else if !nova::platform::mac::elements::press_window_button(
                    self.target.pid,
                    self.target.id,
                    x,
                    y,
                    label,
                    || self.check_pointer().is_ok(),
                )
                .map_err(anyhow::Error::msg)?
                {
                    self.check_pointer()?;
                    ensure!(label.is_none(), "cannot verify named button");
                    input.left_click_at(x, y, target)?;
                }
            }
            Action::Type { text } => {
                ensure!(
                    nova::platform::mac::elements::focused_text_window(self.target.pid)
                        == Some(self.target.id),
                    "no verified editable field in this window"
                );
                for c in text.chars() {
                    self.check_pointer()?;
                    input.type_text(c.encode_utf8(&mut [0; 4]), target)?;
                }
            }
            _ => bail!("expected an input action"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64, title: &str) -> WindowHandle {
        WindowHandle {
            id,
            pid: 10,
            title: title.into(),
            app_name: "Example".into(),
            x: 0.,
            y: 0.,
            width: 500.,
            height: 200.,
            is_visible: true,
        }
    }

    #[test]
    fn semantic_dispatch_keeps_verification_pointer_free_and_cancellable() {
        let mut desktop = Desktop {
            query: "Demo".into(),
            target: select("Demo", &[window(1, "Demo")]).unwrap(),
            pointer: None,
            panel_cancel: None,
            guarding_input: false,
            #[cfg(target_os = "macos")]
            first_observation: true,
        };
        desktop.approved().unwrap();
        desktop.dispatched();
        desktop.check_pointer().unwrap();

        let cancel = tokio_util::sync::CancellationToken::new();
        desktop.panel_cancel = Some(cancel.clone());
        cancel.cancel();
        assert!(desktop.check_pointer().is_err());

        desktop.panel_cancel = None;
        desktop.pointer = Some(Pointer((0., 0.)));
        desktop.dispatched();
        assert!(desktop.guarding_input);
    }

    #[test]
    fn exact_target_survives_a_sharing_indicator_but_ambiguous_queries_fail() {
        let original = select("demo", &[window(1, "Demo")]).unwrap();
        let shared = [window(1, "Demo"), window(2, "Window")];
        assert_eq!(select("demo", &shared).unwrap(), original);
        assert!(select("Example", &shared).is_err());
        assert!(select("Demo", &[window(1, "Demo"), window(3, "Demo 2")]).is_err());
        assert_ne!(select("Demo", &[window(2, "Demo")]).unwrap(), original);
        assert!(select("Demo", &[window(0, "Demo")]).is_err());
    }

    #[test]
    fn only_enumeration_errors_are_retried_once() {
        let mut calls = 0;
        let result = locate_with("Demo", || {
            calls += 1;
            if calls == 1 {
                Err(())
            } else {
                Ok(vec![window(1, "Demo")])
            }
        })
        .unwrap();
        assert_eq!((calls, result.id), (2, 1));
        calls = 0;
        assert!(locate_with("Demo", || {
            calls += 1;
            Err(())
        })
        .is_err());
        assert_eq!(calls, 2);
        calls = 0;
        assert!(locate_with("Demo", || {
            calls += 1;
            Ok::<_, ()>(vec![window(1, "Demo"), window(2, "Demo")])
        })
        .is_err());
        assert_eq!(calls, 1);
    }
}
