//! A panel owns one supervised turn. UI approval is bound to one proposal,
//! and cannot be sent through the model, the MCP transport or a chat response.
mod controls;
#[cfg(windows)]
mod cursor;
mod layout;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod windows;

use crate::{
    acp,
    config::{self, Backend, Language},
    live,
    provider::ModelClient,
};
use anyhow::{ensure, Context, Result};
use controls::tr;
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, watch},
};
use tokio_util::sync::CancellationToken;

fn zh() -> bool {
    static ZH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ZH.get_or_init(|| {
        if let Some(lang) = config::load().ok().and_then(|c| c.desktop.language) {
            return matches!(lang, Language::Zh);
        }
        #[cfg(target_os = "macos")]
        {
            let langs = objc2_foundation::NSLocale::preferredLanguages();
            if !langs.is_empty() {
                return langs.objectAtIndex(0).to_string().starts_with("zh");
            }
        }
        #[cfg(windows)]
        {
            // SAFETY: no parameters or ownership involved.
            unsafe { ::windows::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 4 }
        }
        #[cfg(not(windows))]
        std::env::var("LANG").is_ok_and(|lang| lang.starts_with("zh"))
    })
}

#[derive(Clone)]
struct View {
    message: String,
    approval: Option<u64>,
    running: bool,
}
impl View {
    fn idle(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            approval: None,
            running: false,
        }
    }
}
enum Command {
    Start { goal: String },
    Approve(u64),
    Stop,
}
struct Active {
    cancel: CancellationToken,
    approvals: mpsc::Sender<u64>,
}
impl Drop for Active {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Foreground {
    pid: i32,
    id: u64,
}
impl Foreground {
    fn current(previous: Option<Self>) -> Option<Self> {
        #[cfg(target_os = "macos")]
        {
            let pid = objc2_app_kit::NSWorkspace::sharedWorkspace()
                .frontmostApplication()?
                .processIdentifier();
            if pid <= 0 {
                return None;
            }
            if pid == std::process::id() as i32 {
                return previous;
            }
            let id = nova::platform::mac::elements::active_window_id(pid)?;
            Some(Self { pid, id })
        }
        #[cfg(windows)]
        {
            use ::windows::Win32::UI::WindowsAndMessaging::{
                GetForegroundWindow, GetWindowThreadProcessId,
            };
            // SAFETY: this reads the current window and its owner, no input is sent.
            unsafe {
                let hwnd = GetForegroundWindow();
                let mut pid = 0;
                if hwnd.0.is_null()
                    || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0
                    || pid == 0
                {
                    return None;
                }
                if pid == std::process::id() {
                    return previous;
                }
                Some(Self {
                    pid: pid as i32,
                    id: hwnd.0 as usize as u64,
                })
            }
        }
    }
}
struct Ui {
    target: std::cell::Cell<Option<Foreground>>,
    handle: tokio::runtime::Handle,
    active: RefCell<Option<Active>>,
    views: RefCell<watch::Receiver<View>>,
}
impl Ui {
    fn new(runtime: &Runtime) -> Self {
        let (_, mut views) = watch::channel(View::idle(""));
        views.mark_changed();
        Self {
            handle: runtime.handle().clone(),
            target: Default::default(),
            active: RefCell::new(None),
            views: RefCell::new(views),
        }
    }
    fn capture_target(&self) {
        self.target.set(Foreground::current(self.target.get()));
    }
    fn latest(&self) -> Option<View> {
        let mut views = self.views.borrow_mut();
        let current = views.borrow_and_update();
        current.has_changed().then(|| current.clone())
    }
    fn send(&self, command: Command) {
        let mut active = self.active.borrow_mut();
        match command {
            Command::Stop => {
                if let Some(a) = active.as_ref() {
                    a.cancel.cancel();
                }
            }
            Command::Approve(id) => {
                if let Some(a) = active.as_ref() {
                    let _ = a.approvals.try_send(id);
                }
            }
            Command::Start { goal } => {
                if self.views.borrow().borrow().running {
                    return;
                }
                let cancel = CancellationToken::new();
                let (tx, rx) = mpsc::channel(1);
                let (out, views) = watch::channel(View {
                    running: true,
                    ..View::idle("")
                });
                *self.views.borrow_mut() = views;
                *active = Some(Active {
                    cancel: cancel.clone(),
                    approvals: tx,
                });
                self.capture_target();
                let target = self.target.get();
                self.handle.spawn(async move {
                    let mut turn = Turn {
                        cancel: cancel.clone(),
                        out: out.clone(),
                        approvals: rx,
                    };
                    let goal = goal.trim();
                    let view = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => View::idle(tr(
                            "Stopped. Earlier input is not undone.",
                            "已停止，已执行的操作会保留。"
                        )),
                        result = turn.run(target, goal) => match result {
                            Ok(answer) => View::idle(answer),
                            Err(e) => {
                                tracing::warn!("Nova Live: {e}");
                                View::idle(failure_message(target,goal,&e))
                            }
                        }
                    };
                    out.send_replace(view);
                });
            }
        }
    }
}

fn failure_message(target: Option<Foreground>, goal: &str, error: &anyhow::Error) -> &'static str {
    use crate::provider::Setup;
    if let Some(setup) = error.downcast_ref::<Setup>() {
        return match setup {
            Setup::Connection => tr(
                "Can't reach Bamboo. Start Bamboo or set up a different backend.",
                "未能连接 Bamboo。请启动 Bamboo 或为 Nova 指定其他后端。",
            ),
            Setup::Chat => tr(
                "Select a default chat model in Bamboo.",
                "请在 Bamboo 里选择可用的默认聊天模型。",
            ),
            Setup::Vision => tr(
                "This step needs a Vision model. Select one in Bamboo.",
                "这一步需要看图，请在 Bamboo 里选择可用的视觉模型。",
            ),
        };
    }
    if goal.len() > 8192 {
        tr("Please shorten your request.", "请把要求写短一些。")
    } else if target.is_none() && live::direct_request(goal) {
        tr(
            "Switch to the app first, then ask again.",
            "请先切到要操作的应用，再告诉我需要做什么。",
        )
    } else if live::direct_request(goal) {
        tr(
            "I couldn't verify the control. Try its exact name.",
            "没能核实控件，请试试按钮的完整名称。",
        )
    } else {
        tr(
            "I couldn’t complete that. Check the connection or try rephrasing.",
            "未能完成，请检查连接或换一种说法。",
        )
    }
}

// Match only a complete direct request. Neither model output nor free-form
// arguments may select a program, URL, or shell command.
fn open_chrome_request(goal: &str) -> bool {
    let goal = goal
        .trim()
        .trim_end_matches(['。', '.', '!', '！'])
        .to_ascii_lowercase();
    [
        "打开",
        "请打开",
        "启动",
        "请启动",
        "open ",
        "launch ",
        "please open ",
    ]
    .iter()
    .filter_map(|verb| goal.strip_prefix(verb))
    .any(|name| matches!(name.trim(), "chrome" | "google chrome" | "谷歌浏览器"))
}

pub(crate) struct Turn {
    out: watch::Sender<View>,
    approvals: mpsc::Receiver<u64>,
    cancel: CancellationToken,
}
impl Turn {
    fn progress(&self, message: impl Into<String>) {
        self.out.send_replace(View {
            running: true,
            ..View::idle(message)
        });
    }
    pub async fn confirm(&mut self, message: String) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.out.send_replace(View {
            running: true,
            approval: Some(id),
            ..View::idle(message)
        });
        loop {
            let answer = tokio::select! {
                biased;
                _=self.cancel.cancelled()=>anyhow::bail!("cancelled"),
                a=self.approvals.recv()=>a.context("panel closed")?
            };
            if answer == id {
                break;
            }
        }
        self.progress("");
        Ok(())
    }
    async fn open_chrome(&mut self) -> Result<String> {
        self.confirm(
            tr(
                "Open or focus Google Chrome?",
                "打开或切换到 Google Chrome？",
            )
            .into(),
        )
        .await?;
        let cancel = self.cancel.clone();
        let result = tokio::task::spawn_blocking(move || {
            ensure!(!cancel.is_cancelled(), "cancelled");
            let name = if cfg!(windows) {
                "chrome.exe"
            } else {
                "Google Chrome"
            };
            nova::tools::application::open_application(name).map_err(anyhow::Error::from)
        })
        .await?;
        Ok(if result.is_ok() {
            tr(
                "Asked the system to open Google Chrome.",
                "已请求系统打开 Google Chrome。",
            )
        } else {
            tr(
                "Could not launch Google Chrome. Check that it is installed.",
                "系统未能启动 Google Chrome，请检查是否已安装。",
            )
        }
        .into())
    }

    async fn run(&mut self, target: Option<Foreground>, goal: &str) -> Result<String> {
        ensure!(!goal.is_empty() && goal.len() <= 8192, "invalid task");
        let backend = config::load()?.backend;
        let update = |text| self.progress(text);
        let local = matches!(backend, Backend::Local {});
        if let Backend::Acp { command, args } = backend {
            return acp::run(&command, &args, goal, update).await;
        }
        if open_chrome_request(goal) {
            return self.open_chrome().await;
        }
        if !local && !live::direct_request(goal) {
            let model = ModelClient::from_backend(backend, 9562, None).await?;
            const ACTION: &str = "[[NOVA_DESKTOP]]";
            let answer = model
                .chat(goal, |text| {
                    if !ACTION.starts_with(text.trim()) && !text.trim().starts_with(ACTION) {
                        update(text)
                    }
                })
                .await?;
            if answer.trim() != ACTION {
                return Ok(answer);
            }
        }
        if local && !live::direct_request(goal) {
            return Ok(tr(
                "I can click a named button locally. Set up a model for questions.",
                "我可以在本机点击指定按钮。回答问题需要先配置模型。",
            )
            .into());
        }
        let target = target.context(tr(
            "Switch to the app first, then ask again.",
            "请先切到要操作的应用，再告诉我需要做什么。",
        ))?;
        live::panel(
            target.pid,
            target.id,
            goal,
            local,
            self.cancel.clone(),
            self,
        )
        .await
    }
}

pub fn run(runtime: &Runtime) -> Result<()> {
    let ui = Ui::new(runtime);
    #[cfg(target_os = "macos")]
    return mac::run(ui);
    #[cfg(windows)]
    return windows::run(ui);
}

#[cfg(target_os = "macos")]
pub fn run_resident(runtime: &Runtime) -> Result<()> {
    let mut open = config::load().is_ok_and(|c| c.desktop.floating_ball);
    let mut panel = None;
    nova::platform::mac::status_menu::run(runtime, |mtm, toggle| {
        if toggle {
            open = !open;
        }
        if open && panel.is_none() {
            match mac::Panel::new(Ui::new(runtime), mtm) {
                Ok(p) => panel = Some(p),
                Err(e) => {
                    tracing::error!(%e,"Cannot open Nova Live");
                    open = false;
                }
            }
        }
        if !open || panel.as_ref().is_some_and(|p| !p.tick()) {
            panel = None;
            open = false;
        }
    })
}

pub(crate) use controls::tr as translate;

/// Tied to the pending native proposal; cancellation or a failed recheck
/// clears the mark. Its screen-space point never becomes an input authority.
pub(crate) struct Cue(Option<(f64, f64)>);
impl Cue {
    pub fn new(point: Option<(f64, f64)>) -> Self {
        if let Some(p) = point {
            #[cfg(target_os = "macos")]
            nova::platform::mac::cursor_overlay::proposal(Some(p));
            #[cfg(windows)]
            cursor::show(p, false);
        }
        Self(point)
    }
    pub fn dispatched(mut self, scroll: Option<i32>) {
        if let Some(p) = self.0.take() {
            #[cfg(target_os = "macos")]
            {
                nova::platform::mac::cursor_overlay::proposal(None);
                nova::platform::mac::cursor_overlay::confirmed(p, scroll);
            }
            #[cfg(windows)]
            {
                let _ = scroll;
                cursor::show(p, true);
            }
        }
    }
}
impl Drop for Cue {
    fn drop(&mut self) {
        if self.0.is_some() {
            #[cfg(target_os = "macos")]
            nova::platform::mac::cursor_overlay::proposal(None);
            #[cfg(windows)]
            cursor::clear();
        }
    }
}

/// The terminal remains the sole approval source when using nova live.
pub fn terminal(runtime: &Runtime, options: live::Options) -> Result<()> {
    if !options.executing_window() {
        return crate::run_desktop_service(runtime, live::run(options));
    }
    let task = runtime.spawn(live::run(options));
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        let mtm = objc2::MainThreadMarker::new().context("expected main thread")?;
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        let cursor = nova::platform::mac::cursor_overlay::CursorOverlay::new(mtm);
        while !task.is_finished() {
            cursor.tick();
            nova::platform::mac::event_loop::pump_application(&app);
        }
        cursor.stop();
    }
    #[cfg(windows)]
    {
        use ::windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
        };
        while !task.is_finished() {
            cursor::tick();
            // SAFETY: process only messages owned by this UI thread.
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    runtime.block_on(task)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_launch_only_matches_direct_requests() {
        for goal in [
            "打开chrome",
            "打开 Chrome",
            "请打开谷歌浏览器。",
            "Open Google Chrome!",
            "Launch Chrome",
        ] {
            assert!(open_chrome_request(goal), "{goal}");
        }
        for goal in [
            "不要打开 Chrome",
            "怎么打开 Chrome",
            "打开 Chrome？",
            "打开 Chrome 搜索天气",
            "open chrome --new-window",
            "Open https://example.org",
            "openchrome",
            "Chrome",
        ] {
            assert!(!open_chrome_request(goal), "{goal}");
        }
    }

    #[tokio::test]
    async fn chrome_waits_for_confirmation_and_can_be_stopped() {
        let (out, mut views) = watch::channel(View::idle(""));
        let (_tx, approvals) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        let mut turn = Turn {
            out,
            approvals,
            cancel: cancel.clone(),
        };
        let task = tokio::spawn(async move { turn.open_chrome().await });
        views.changed().await.unwrap();
        assert!(views.borrow().approval.is_some());
        cancel.cancel();
        assert!(task.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn stale_approval_cannot_authorize_another_step_and_stop_takes_priority() {
        let (out, mut views) = watch::channel(View::idle(""));
        let (tx, approvals) = mpsc::channel(2);
        let cancel = CancellationToken::new();
        let mut turn = Turn {
            out,
            approvals,
            cancel: cancel.clone(),
        };
        let step = tokio::spawn(async move {
            turn.confirm("Search".into()).await.unwrap();
            turn.confirm("Save".into()).await
        });
        views.changed().await.unwrap();
        let id = views.borrow_and_update().approval.unwrap();
        tx.send(id).await.unwrap();
        let next = loop {
            views.changed().await.unwrap();
            if let Some(id) = views.borrow_and_update().approval {
                break id;
            }
        };
        assert_ne!(next, id);
        tx.send(id).await.unwrap();
        tokio::task::yield_now().await;
        assert_eq!(views.borrow().approval, Some(next));
        tx.try_send(next).unwrap();
        cancel.cancel();
        assert!(step.await.unwrap().is_err());
    }
}
