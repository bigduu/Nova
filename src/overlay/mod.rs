//! A panel owns one supervised turn. UI approval is bound to one proposal,
//! and cannot be sent through the model, the MCP transport or a chat response.
mod activity;
pub(crate) use activity::Phase;
mod browser;
mod controls;
#[cfg(windows)]
mod cursor;
mod layout;
#[cfg(target_os = "linux")]
mod linux;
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
pub(crate) use browser::{launch_chrome, open_chrome_request};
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

pub(crate) fn zh() -> bool {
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
    phase: Phase,
}
impl View {
    fn idle(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            approval: None,
            phase: Phase::Idle,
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
        #[cfg(target_os = "linux")]
        {
            let (pid, id) = nova::platform::linux::active_window()?;
            if pid == std::process::id() as i32 {
                return previous;
            }
            (pid > 0 && id > 0).then_some(Self { pid, id })
        }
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
    target: std::rc::Rc<std::cell::Cell<Option<Foreground>>>,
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
        #[cfg(target_os = "linux")]
        if nova::platform::linux::is_wayland() {
            // GTK samples before focus moves into the input field.
            return;
        }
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
                if self.views.borrow().borrow().running() {
                    return;
                }
                let cancel = CancellationToken::new();
                let (tx, rx) = mpsc::channel(1);
                let (out, views) = watch::channel(View::busy(Phase::Analyzing));
                *self.views.borrow_mut() = views;
                *active = Some(Active {
                    cancel: cancel.clone(),
                    approvals: tx,
                });
                self.capture_target();
                let target = self.target.get();
                self.handle.spawn(async move {
                    let mut turn = Turn {
                        dispatched: 0,
                        last_button: None,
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

#[derive(Debug)]
struct LocalInference;
impl std::fmt::Display for LocalInference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("local model unavailable")
    }
}

fn local_preview_request(model: &str, goal: &str) -> bool {
    // Dedicated vision models are read-only. Qwen only receives an image
    // for explicit localization, never for an ordinary conversation.
    let goal = goal.trim_start().to_ascii_lowercase();
    model != "qwen"
        || [
            "定位",
            "请定位",
            "帮我定位",
            "locate ",
            "find on screen ",
            "find on screen:",
        ]
        .iter()
        .any(|s| goal.starts_with(s))
}

fn failure_message(target: Option<Foreground>, goal: &str, error: &anyhow::Error) -> &'static str {
    use crate::provider::Setup;
    if error.is::<LocalInference>() {
        return tr(
            "Local inference failed. Check the model drive and runtime in Models & Connections.",
            "本地推理失败。请在「模型与连接」检查模型磁盘和推理环境。",
        );
    }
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
        #[cfg(target_os = "linux")]
        if nova::platform::linux::is_wayland() {
            return tr(
                "No active accessible window. Try nova live --window with its title.",
                "未识别到活动窗口。请用 nova live --window 指定窗口标题。",
            );
        }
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
            "I couldn’t complete this step. Try one action at a time.",
            "这一步没能完成，请试试一次只做一个操作。",
        )
    }
}

pub(crate) struct Turn {
    out: watch::Sender<View>,
    approvals: mpsc::Receiver<u64>,
    cancel: CancellationToken,
    dispatched: usize,
    last_button: Option<String>,
}
impl Turn {
    // Report only a successfully dispatched input. Never echo typed data
    // or claim that an unverified application-side outcome succeeded.
    pub(crate) fn dispatched(&mut self, button: Option<&str>) {
        self.dispatched += 1;
        self.last_button = button.map(str::to_owned);
    }

    pub(crate) fn completion(&self) -> String {
        match (self.dispatched, &self.last_button) {
            (0, _) => tr("No input was needed.", "无需执行操作。").into(),
            (1, Some(button)) => format!("{} {button:?}", tr("Clicked", "已点击")),
            (1, None) => tr("Sent one input.", "已发送一次操作。").into(),
            (n, _) if zh() => format!("已执行 {n} 步操作。"),
            (n, _) => format!("Dispatched {n} actions."),
        }
    }

    pub(crate) fn phase(&self, phase: Phase) {
        self.out.send_if_modified(|v| {
            if v.phase == phase {
                return false;
            }
            *v = View::busy(phase);
            true
        });
    }

    fn progress(&self, message: impl Into<String>) {
        let message = message.into();
        if !message.trim().is_empty() {
            self.out.send_replace(View {
                phase: Phase::Streaming,
                ..View::idle(message)
            });
        }
    }
    pub async fn confirm(&mut self, message: String) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.out.send_replace(View {
            phase: Phase::Approval,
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
        self.phase(Phase::Checking);
        Ok(())
    }
    async fn run(&mut self, target: Option<Foreground>, goal: &str) -> Result<String> {
        ensure!(!goal.is_empty() && goal.len() <= 8192, "invalid task");
        let backend = config::load()?.backend;
        let update = |text| self.progress(text);
        let local = matches!(backend, Backend::Local {} | Backend::OnDevice { .. });
        if let Backend::OnDevice { model } = &backend {
            if local_preview_request(model, goal) {
                let Some(target) = target else {
                    return Ok(tr(
                        "Switch to the app first, then ask again.",
                        "请先切到要查看的应用，再试一次。",
                    )
                    .into());
                };
                self.progress(tr("Checking this window locally…", "正在本机分析当前窗口…"));
                return live::local_preview(
                    target.pid,
                    target.id,
                    goal,
                    model,
                    self.cancel.clone(),
                )
                .await
                .context(LocalInference);
            }
        }
        if let Backend::Acp { command, args } = backend {
            self.phase(Phase::Waiting);
            return acp::run(&command, &args, goal, update).await;
        }
        if open_chrome_request(goal) {
            return self.open_chrome().await;
        }
        if let Some(request) = browser::direct_search(goal) {
            return self.search(Some(request), false).await;
        }
        if matches!(&backend, Backend::OnDevice { .. }) && !live::direct_request(goal) {
            self.progress(tr(
                "Running Qwen locally. The first load may take a while…",
                "正在本机运行 Qwen，首次加载可能需要一些时间…",
            ));
            use crate::models::ChatUpdate;
            return crate::models::chat(goal, |event| match event {
                ChatUpdate::Layer(n, count) => self.progress(format!(
                    "{} {n}/{count}…",
                    tr("Loading Qwen locally · layer", "正在本机加载 Qwen · 模型层")
                )),
                ChatUpdate::Answer(answer) => update(answer),
            })
            .await
            .context(LocalInference);
        }
        if !local && !live::direct_request(goal) {
            self.phase(Phase::Waiting);
            let model = ModelClient::from_backend(backend, 9562, None).await?;
            let answer = model
                .chat(goal, |text| {
                    if !browser::is_control_message(&text) {
                        update(text)
                    }
                })
                .await?;
            if let Some(payload) = answer.trim().strip_prefix(browser::SEARCH) {
                return self
                    .search(browser::parse_search(goal, payload), true)
                    .await;
            }
            if answer.trim() != browser::DESKTOP {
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
        self.phase(Phase::Inspecting);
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

#[test]
fn local_chat_only_captures_for_explicit_localization() {
    assert!(local_preview_request("dexter", "Find search"));
    assert!(local_preview_request("vlx", "Did it finish?"));
    for task in [
        "定位输入框",
        "请定位设置",
        "Locate the button",
        "Find on screen: OK",
    ] {
        assert!(local_preview_request("qwen", task));
    }
    for task in [
        "Find a solution",
        "Explain screen capture",
        "你好",
        "点击取消",
    ] {
        assert!(!local_preview_request("qwen", task));
    }
}

pub fn run(runtime: &Runtime) -> Result<()> {
    let ui = Ui::new(runtime);
    #[cfg(target_os = "linux")]
    return linux::run(ui);
    #[cfg(target_os = "macos")]
    return mac::run(ui);
    #[cfg(windows)]
    return windows::run(ui);
}

#[cfg(target_os = "macos")]
pub fn run_resident(runtime: &Runtime) -> Result<()> {
    let mut open = config::load().is_ok_and(|c| c.desktop.floating_ball);
    let mut panel = None;
    nova::platform::mac::status_menu::run(runtime, |mtm, toggle, settings| {
        if settings {
            crate::manager::open(runtime.handle());
        }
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
    pub fn describe(&self, message: String) -> String {
        // Overlaying the target itself would change X11 verification captures.
        #[cfg(target_os = "linux")]
        if let Some((x, y)) = self.0 {
            return format!("{message}  ({x:.0}, {y:.0})");
        }
        message
    }

    #[cfg(target_os = "macos")]
    pub fn button(bounds: nova::platform::UiBounds) -> Self {
        nova::platform::mac::cursor_overlay::propose_button(bounds);
        Self(Some(bounds.center()))
    }

    #[cfg(target_os = "macos")]
    pub fn button_dispatched(mut self, bounds: nova::platform::UiBounds) {
        self.0 = None;
        nova::platform::mac::cursor_overlay::confirmed_button(bounds);
    }

    pub fn new(point: Option<(f64, f64)>) -> Self {
        if let Some(p) = point {
            #[cfg(target_os = "linux")]
            let _ = p;
            #[cfg(target_os = "macos")]
            nova::platform::mac::cursor_overlay::proposal(Some(p));
            #[cfg(windows)]
            cursor::show(p, false);
        }
        Self(point)
    }
    pub fn dispatched(mut self, scroll: Option<i32>) {
        if let Some(p) = self.0.take() {
            #[cfg(target_os = "linux")]
            {
                let _ = (p, scroll);
            }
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

/// A Live task with a goal keeps approvals in the terminal.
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
    async fn stale_approval_cannot_authorize_another_step_and_stop_takes_priority() {
        let (out, mut views) = watch::channel(View::idle(""));
        let (tx, approvals) = mpsc::channel(2);
        let cancel = CancellationToken::new();
        let mut turn = Turn {
            dispatched: 0,
            last_button: None,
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
