//! Supervised, window-scoped control. The model has no direct tool access.
mod delta;
mod desktop;
mod history;
mod native;
mod plan;
mod planning;
mod preview;
mod routines;
mod semantic;
mod stream;
mod target;
use plan::{Controls, Plan};
pub(crate) use preview::local_preview;
use target::Target;
#[cfg(test)]
mod tests;

use crate::{
    config::{self, Backend, Mode},
    overlay::{self, translate as tr, Phase},
    provider::ModelClient,
};
use anyhow::{bail, ensure, Context, Result};
use clap::{Args, ValueEnum};
use desktop::Desktop;
use nova::capture::screenshot::EncodedCapture as Frame;
use nova::search::SearchEngine;
use serde::{Deserialize, Serialize};
use std::{io::IsTerminal, time::Duration};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::task::AbortOnDropHandle;

// A bare invocation opens the panel. Any explicit task flag requires a goal.
#[derive(Debug, Args)]
#[group(requires = "goal")]
pub struct Options {
    /// Unique visible title or app substring. May share button labels or screenshots unless --local-only.
    #[arg(long)]
    window: Option<String>,
    /// Bamboo HTTP port on 127.0.0.1 (default 9562).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    port: Option<u16>,
    /// Preview a local model on a window without network planning or input dispatch.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[arg(long, requires="window", value_parser=["dexter","vlx","qwen"], conflicts_with_all=["port","model","execute","expect","vision","stream","local_match","ocr","jiandu","max_steps","shared","prewarm"])]
    local_model: Option<String>,
    /// Pin an exact model or account/model. Defaults to Bamboo's selected chat model.
    #[arg(long)]
    model: Option<String>,
    /// Allow native input after individual terminal confirmations.
    #[arg(long)]
    execute: bool,
    /// Maximum actions including waits. Use --expect for a final status check.
    #[arg(long, default_value_t = 6, value_parser = clap::value_parser!(u8).range(1..=20))]
    max_steps: u8,
    /// Choose a search engine. Defaults to NOVA_SEARCH_ENGINE, then the system region.
    #[arg(
        long,
        alias = "search-engine",
        value_enum,
        ignore_case = true,
        conflicts_with = "window"
    )]
    engine: Option<SearchEngine>,
    /// Use the goal verbatim as a web query. Skip model planning.
    #[arg(long, conflicts_with_all = ["window", "model", "local_only", "expect"])]
    search: bool,
    /// Require Bamboo on --port. A configured MiniLM session shares automatically.
    #[arg(long, requires = "local_match", conflicts_with = "local_only")]
    shared: bool,
    /// Match a single target label using MiniLM. Supply a short label, not instructions.
    #[arg(long="match", requires="window", conflicts_with_all=["vision","model"])]
    local_match: bool,
    /// Locate one line of visible text locally. Exact unless combined with --match.
    #[arg(long, requires="window", conflicts_with_all=["vision","model"])]
    ocr: bool,
    /// Never contact any provider. By default only allow exact native buttons and status checks.
    #[arg(long, requires = "window", conflicts_with = "model")]
    local_only: bool,
    /// After local matching, go straight to the window image. Preview also sends the image.
    #[arg(long, requires = "window", conflicts_with = "local_only")]
    vision: bool,
    /// Stream search intent or, with --window, plan button presses as they arrive.
    #[arg(long, conflicts_with_all=["search","local_only","vision","ocr","local_match"])]
    stream: bool,
    /// Warm the shared MiniLM encoder during window selection with a fixed test string.
    #[arg(long, requires = "shared")]
    prewarm: bool,
    /// Trusted absolute Jiandu executable for verified native button routines.
    #[arg(long, requires_all=["routines_dir","expect"], conflicts_with_all=["ocr","local_match","vision"])]
    jiandu: Option<std::path::PathBuf>,
    /// Dedicated local directory for Jiandu routines. Button labels are stored in clear text.
    #[arg(long, requires = "jiandu")]
    routines_dir: Option<std::path::PathBuf>,
    /// Index short goals as MiniLM vectors and suggest similar routines with extra confirmation.
    #[arg(long, requires = "jiandu")]
    similar_routines: bool,
    /// Finish when this exact status text appears in the selected window.
    #[arg(long, requires = "window")]
    expect: Option<String>,
    /// Open Chrome, describe a search, or give a task for --window. Preview may use the configured model.
    #[arg(required = false)]
    goal: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Clarify {
        question: String,
    },
    Search {
        engine: Option<SearchEngine>,
        query: String,
    },
    Plan {
        buttons: Vec<String>,
    },
    Full {},
    Click {
        x: u32,
        y: u32,
    },
    Scroll {
        x: u32,
        y: u32,
        lines: i32,
    },
    Type {
        text: String,
    },
    Wait {},
    Done {},
    Stop {},
}

impl Action {
    fn point(&self, frame: &Frame) -> Result<Option<(f64, f64)>> {
        let (Self::Click { x, y } | Self::Scroll { x, y, .. }) = self else {
            return Ok(None);
        };
        let (x, y, _, _) = frame
            .view
            .resolve_strict_region((*x).into(), (*y).into(), 1., 1.)
            .map_err(anyhow::Error::msg)?;
        Ok(Some((x, y)))
    }

    fn prompt(&self, label: Option<&str>) -> String {
        match self {
            Self::Click { .. } => match label {
                Some(name) => format!("{} {name:?}{}", tr("Click", "点击"), tr("?", "？")),
                None if cfg!(target_os = "linux") => {
                    tr("Click this position?", "点击这个位置？").into()
                }
                None => tr("Click where the pointer is?", "点击光标指向的位置？").into(),
            },
            Self::Scroll { lines, .. } => {
                format!("{} {lines}{}", tr("Scroll by", "滚动行数"), tr("?", "？"))
            }
            Self::Type { text } => format!("{} {text:?}{}", tr("Type", "输入"), tr("?", "？")),
            _ => unreachable!("only input requires approval"),
        }
    }
    fn validate(&self, frame: &Frame) -> Result<()> {
        if let Self::Click { x, y } | Self::Scroll { x, y, .. } = self {
            ensure!(
                *x < frame.width && *y < frame.height,
                "point outside window"
            );
        }
        if let Self::Scroll { lines, .. } = self {
            ensure!(
                (1..=8).contains(&lines.unsigned_abs()),
                "invalid scroll distance"
            );
        }
        if let Self::Type { text } = self {
            let forbidden = text.chars().any(|c| {
                c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            });
            ensure!(
                (1..=200).contains(&text.chars().count()) && !forbidden,
                "invalid text"
            );
        }
        Ok(())
    }
}

trait Window {
    fn semantic_only(&self) -> bool {
        false
    }
    fn native_buttons(&self) -> bool {
        self.semantic_only()
    }
    async fn activate_button(
        &mut self,
        _name: &str,
        _approved: Controls,
        _current: Controls,
    ) -> Result<()> {
        bail!("no accessible button backend")
    }
    fn routine_scope(&self) -> Option<String> {
        None
    }
    async fn observe(&mut self) -> Result<Frame>;
    /// A preview frame can never be used to dispatch input.
    async fn preview(&mut self) -> Result<Frame> {
        self.observe().await
    }
    async fn read_text(&self, frame: &Frame) -> Result<Vec<nova::platform::OcrLine>> {
        let jpeg = frame.jpeg.clone();
        let (w, h) = (frame.width, frame.height);
        tokio::task::spawn_blocking(move || {
            let ocr = nova::platform::ocr();
            let lines = ocr
                .recognize_with_mode(
                    &jpeg,
                    w,
                    h,
                    &["zh-Hans", "en-US"],
                    nova::platform::OcrMode::Auto,
                )
                .map_err(anyhow::Error::msg)?;
            #[cfg(target_os = "macos")]
            let lines = if lines
                .iter()
                .any(|l| l.confidence < 0.75 && l.text.is_ascii())
            {
                // Vision's multilingual Accurate recognizer can assign a
                // low score to English captions. Cross-check on these same
                // pixels, keeping all competing and duplicate lines.
                let fast = ocr
                    .recognize_with_mode(&jpeg, w, h, &["en-US"], nova::platform::OcrMode::Fast)
                    .unwrap_or_default();
                corroborate_english(lines, &fast)
            } else {
                lines
            };
            Ok(lines)
        })
        .await?
    }
    async fn controls(&self, frame: Option<&Frame>, expected: Option<&str>) -> Controls;
    fn check_pointer(&self) -> Result<()>;
    fn approved(&mut self) -> Result<()> {
        Ok(())
    }
    fn dispatched(&mut self) {}
    fn apply(&mut self, frame: &Frame, action: &Action, label: Option<&str>) -> Result<()>;
}

// Only --stream speculates, and only on loopback model metadata.
// The exact account and model remain pinned for all later decisions.
#[derive(Default)]
struct Planner {
    discovery: Option<AbortOnDropHandle<Result<ModelClient>>>,
    selected: Option<ModelClient>,
}

impl Planner {
    fn start(&mut self, options: &Options) {
        let port = options.port.unwrap_or(9562);
        let model = options.model.clone();
        self.discovery = Some(AbortOnDropHandle::new(tokio::spawn(async move {
            ModelClient::connect(port, model.as_deref()).await
        })));
    }

    async fn model(&mut self, options: &Options) -> Result<&ModelClient> {
        ensure!(
            !options.local_only && !options.local_match && !options.ocr,
            "local-only mode could not resolve the button or verify the expected status"
        );
        if self.selected.is_none() {
            if self.discovery.is_none() {
                self.start(options);
            }
            self.selected = Some(self.discovery.take().unwrap().await??);
        }
        Ok(self.selected.as_ref().unwrap())
    }
}

async fn planning_frame(window: &mut impl Window, execute: bool) -> Result<Frame> {
    let started = std::time::Instant::now();
    let frame = if execute {
        window.observe().await?
    } else {
        window.preview().await?
    };
    eprintln!("Window capture {} ms.", started.elapsed().as_millis());
    Ok(frame)
}

#[cfg(any(target_os = "macos", test))]
fn corroborate_english(
    mut lines: Vec<nova::platform::OcrLine>,
    fast: &[nova::platform::OcrLine],
) -> Vec<nova::platform::OcrLine> {
    for line in &mut lines {
        if line.confidence >= 0.75 || !line.text.is_ascii() {
            continue;
        }
        let mut matches = fast.iter().filter(|f| f.text == line.text);
        if let Some(other) = matches.next() {
            if matches.next().is_none()
                && other.confidence >= 0.75
                && (line.center.0 - other.center.0).hypot(line.center.1 - other.center.1) <= 8.0
            {
                line.confidence = other.confidence;
            }
        }
    }
    lines
}

async fn text_target(
    window: &impl Window,
    frame: &Frame,
    controls: &Controls,
    goal: &str,
    semantic: bool,
    shared: Option<u16>,
) -> Result<(String, Action)> {
    let lines = window.read_text(frame).await?;
    let goal = goal.to_owned();
    let line = tokio::task::spawn_blocking(move || {
        let labels: Vec<_> = lines.iter().map(|l| l.text.clone()).collect();
        let index = semantic::select(&goal, &labels, semantic, shared)?;
        Ok::<_, anyhow::Error>(lines[index].clone())
    })
    .await??;
    let (x, y) = (line.center.0.round(), line.center.1.round());
    ensure!(
        x >= 0. && y >= 0. && x < f64::from(frame.width) && y < f64::from(frame.height),
        "invalid OCR center"
    );
    if line.confidence >= 0.75 {
        return Ok((
            line.text,
            Action::Click {
                x: x as u32,
                y: y as u32,
            },
        ));
    }
    // Do not dispatch a low-confidence OCR point. Only a uniquely named
    // native button can authorize a proposal at its own verified center.
    let Some(Action::Click { x: bx, y: by }) = controls.resolve(&line.text)? else {
        bail!("unreliable OCR target without a matching native button")
    };
    ensure!(
        (x - f64::from(bx)).hypot(y - f64::from(by)) <= 8.,
        "OCR and native positions disagree"
    );
    eprintln!("Weak OCR backed by matching native button.");
    Ok((line.text, Action::Click { x: bx, y: by }))
}

impl Options {
    pub(crate) fn executing_window(&self) -> bool {
        self.window.is_some() && self.execute
    }

    fn configure_backend(&mut self, backend: Backend) -> Result<()> {
        ensure!(
            self.port.is_none() || matches!(backend, Backend::Bamboo { .. }) || self.shared,
            "--port is specific to Bamboo"
        );
        if matches!(
            backend,
            Backend::OnDevice { .. } | Backend::Local {} | Backend::Acp { .. }
        ) {
            ensure!(
                self.window.is_some() && self.model.is_none() && !self.shared,
                "use a local window action, --search, or nova acp for this backend"
            );
            // Even with --stream or --match, disable speculative provider
            // discovery and shared MiniLM before any window or model work.
            self.local_only = true;
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if let Backend::OnDevice { model } = backend {
                if !self.execute
                    && !self.local_match
                    && !self.ocr
                    && !self.stream
                    && self.expect.is_none()
                {
                    self.local_model.get_or_insert(model);
                    return Ok(());
                }
            }
            ensure!(
                !self.vision,
                "--vision requires a vision provider or an on-device preview"
            );
        }
        Ok(())
    }

    fn shared_port(&self) -> Result<Option<u16>> {
        if self.local_only {
            return Ok(None);
        }
        if !self.shared {
            match config::load()?.semantic.mode {
                Mode::Local => return Ok(None),
                Mode::Shared => {
                    ensure!(
                        crate::MINILM_KEY.get().is_some(),
                        "shared MiniLM session unavailable"
                    );
                }
                _ => {}
            }
        }
        self.resolve_shared_port(
            std::env::var_os("BAMBOO_MINILM_PORT").as_deref(),
            crate::MINILM_KEY.get().is_some(),
        )
    }

    fn resolve_shared_port(
        &self,
        configured: Option<&std::ffi::OsStr>,
        has_key: bool,
    ) -> Result<Option<u16>> {
        if !(self.local_match || self.similar_routines || self.stream) || self.local_only {
            return Ok(None);
        }
        if !self.shared && !has_key && configured.is_none() {
            return Ok(None);
        }
        if let Some(port) = self.port {
            return Ok(Some(port));
        }
        if let Some(raw) = configured {
            let port = raw
                .to_str()
                .context("invalid MiniLM port")?
                .parse::<u16>()?;
            ensure!(port > 0, "invalid MiniLM port");
            return Ok(Some(port));
        }
        Ok(Some(9562))
    }
}

async fn match_target(
    options: &Options,
    native: &Controls,
    window: &mut impl Window,
) -> Result<(Plan, Option<Frame>)> {
    let mut plan = Plan {
        direct: true,
        ..Default::default()
    };
    ensure!(
        plan::valid_label(&options.goal),
        "provide a short target label"
    );
    // Ignore unnamed window controls, but keep duplicate and competing
    // names visible to the ranker. Never take just the first N names.
    if options.ocr || !native.complete || native.buttons.iter().all(|(s, _, _)| s.trim().is_empty())
    {
        return Ok((plan, Some(planning_frame(window, options.execute).await?)));
    }
    let choose = Target::Match(options.goal.clone()).resolve(native, options);
    let (name, frame) = if options.execute && !window.native_buttons() {
        let (name, frame) = tokio::try_join!(choose, planning_frame(window, true))?;
        (name, Some(frame))
    } else {
        (choose.await?, None)
    };
    native.resolve(&name)?.context("local button disappeared")?;
    plan.pending.push_back(Target::Exact(name));
    Ok((plan, frame))
}

async fn initial_plan(
    options: &Options,
    native: &Controls,
    client: &mut Planner,
    window: &mut impl Window,
    history: &mut history::History,
    panel: Option<&mut overlay::Turn>,
) -> Result<(Plan, Option<Frame>)> {
    if options.local_match || options.ocr {
        return match_target(options, native, window).await;
    }
    let local = Plan::offline(&options.goal, native, options.max_steps)?;
    if !local.pending.is_empty() {
        eprintln!("Local button plan. No model requested.");
        return Ok((local, None));
    }
    if let Some(saved) = history.recall(native, options).await? {
        return Ok((saved, None));
    }
    if options.stream && native.complete && !native.buttons.is_empty() {
        if let Some(target) = Target::simple(&options.goal) {
            if options.shared_port()?.is_some() || semantic::installed() {
                let name = target.resolve(native, options).await?;
                let mut plan = Plan::proposed(vec![name], 1)?;
                plan.direct = true;
                return Ok((plan, None));
            }
        }
    }
    ensure!(
        !options.local_only,
        "local-only mode could not resolve the button"
    );
    if let Some(ui) = panel {
        let model = client.model(options).await?;
        let prompt = if !window.semantic_only() && model.supports_vision() {
            tr(
                "Share button labels and, if needed, window images for this task?",
                "允许为这次操作发送按钮名称和必要的窗口截图？",
            )
        } else {
            tr(
                "Share button labels for this task?",
                "允许为这次操作发送按钮名称？",
            )
        };
        ui.confirm(prompt.into()).await?;
        ui.phase(Phase::Waiting);
    }
    let labels = native.labels();
    if options.vision || labels.is_empty() {
        // The image is already required, so hide model discovery behind
        // capture. No speculative image is sent to a provider.
        let (_, frame) = tokio::try_join!(
            client.model(options),
            planning_frame(window, options.execute)
        )?;
        return Ok((Plan::default(), Some(frame)));
    }
    let choose = async {
        let model = client.model(options).await?;
        if options.stream {
            Plan::streamed(model, options, &labels, native).await
        } else {
            model.choose_buttons(options, &labels).await
        }
    };
    // Visual execution requires a local frame for the approval guard.
    // Capture it during text planning. If vision is requested, ground the
    // proposal on this same frame. Re-capture after approval on every route.
    let (plan, frame) = if options.execute && !window.native_buttons() {
        let (plan, frame) = tokio::try_join!(choose, planning_frame(window, true))?;
        (plan, Some(frame))
    } else {
        (choose.await?, None)
    };
    ensure!(
        !window.semantic_only() || plan.is_some(),
        "Wayland Live requires an accessible button. Use MCP screenshot for visual control."
    );
    if plan.is_none() {
        eprintln!("Button labels insufficient. Switching to visual planning.");
    }
    Ok((plan.unwrap_or_default(), frame))
}

// Only after a confirmed dispatch can we observe the next screen. If the
// planner is still producing a name, overlap that work with local capture.
// Never propose from a frame that sat waiting on a slow network response.
async fn next_frame(window: &mut impl Window, plan: &mut Plan, execute: bool) -> Result<Frame> {
    if !plan.pending.is_empty() || plan.feed.is_none() {
        return planning_frame(window, execute).await;
    }
    let capture = async {
        let frame = planning_frame(window, execute).await?;
        Ok::<_, anyhow::Error>((frame, std::time::Instant::now()))
    };
    let ((), (frame, taken)) = tokio::try_join!(plan.receive(), capture)?;
    window.check_pointer()?;
    if taken.elapsed() > Duration::from_millis(100) {
        return planning_frame(window, execute).await;
    }
    Ok(frame)
}

async fn session(
    options: &Options,
    window: &mut impl Window,
    approval: impl tokio::io::AsyncBufRead + Unpin,
) -> Result<()> {
    supervised(options, window, approval, None).await
}

async fn supervised(
    options: &Options,
    window: &mut impl Window,
    mut approval: impl tokio::io::AsyncBufRead + Unpin,
    mut panel: Option<&mut overlay::Turn>,
) -> Result<()> {
    ensure!(
        !window.semantic_only() || (!options.vision && !options.ocr),
        "Wayland Live uses accessible buttons. Use MCP screenshot and OCR for a shared monitor."
    );
    let discovery = std::time::Instant::now();
    window.check_pointer()?;
    let mut client = Planner::default();
    if options.stream
        && !options.local_only
        && !options.local_match
        && !options.ocr
        && Target::simple(&options.goal).is_none()
    {
        client.start(options);
    }
    let mut history = history::History::open(options, window)?;
    let (native, ()) = tokio::join!(
        window.controls(None, options.expect.as_deref()),
        history.lookup(),
    );
    window.check_pointer()?;
    eprintln!(
        "Native control discovery {} ms.",
        discovery.elapsed().as_millis()
    );
    if !native.complete {
        history.disable_recording();
    }
    if options.expect.is_some() && native.expected_visible {
        eprintln!("Verified exact status without input.");
        return Ok(());
    }

    let (mut plan, mut prepared) = initial_plan(
        options,
        &native,
        &mut client,
        window,
        &mut history,
        panel.as_deref_mut(),
    )
    .await?;
    window.check_pointer()?;
    if options.execute && history.suggested() {
        eprintln!("Similarity can miss negation or conditions. Type reuse to review this sequence, or press Return to cancel.");
        let mut answer = String::new();
        approval.read_line(&mut answer).await?;
        ensure!(answer.trim() == "reuse", "cancelled");
    }
    window.check_pointer()?;
    if !options.execute && !plan.pending.is_empty() {
        if let Some(target @ Target::Match(_)) = plan.pending.front() {
            plan.pending[0] = Target::Exact(target.clone().resolve(&native, options).await?);
        }
        eprintln!(
            "Preview only. Button sequence {:?}. No screenshot or input. Planning {} ms.",
            plan.pending,
            discovery.elapsed().as_millis()
        );
        return Ok(());
    }

    if window.semantic_only()
        || (options.execute
            && window.native_buttons()
            && native.complete
            && prepared.is_none()
            && !options.vision
            && !options.ocr
            && !plan.pending.is_empty())
    {
        return native::execute(options, window, plan, history, approval, panel, &mut client).await;
    }

    let mut attempts = Vec::new();
    let mut previous = None;
    let mut last_label = None;
    let mut streamed_labels = Vec::new();
    let mut verify_only = false;
    loop {
        let started = if attempts.is_empty() {
            discovery
        } else {
            std::time::Instant::now()
        };
        window.check_pointer()?;
        if let Some(ui) = panel.as_deref() {
            ui.phase(if plan.pending.is_empty() && plan.feed.is_some() {
                Phase::Waiting
            } else {
                Phase::Inspecting
            });
        }
        let frame = match prepared.take() {
            Some(frame) => frame,
            None => next_frame(window, &mut plan, options.execute).await?,
        };
        window.check_pointer()?;
        let reading = std::time::Instant::now();
        let controls = window
            .controls(Some(&frame), options.expect.as_deref())
            .await;
        eprintln!(
            "Frame control discovery {} ms.",
            reading.elapsed().as_millis()
        );
        window.check_pointer()?;
        if controls.expected_visible && options.expect.is_some() {
            if plan.feed.is_none() && plan.pending.is_empty() && controls.complete {
                history.verified(window, options).await;
            }
            eprintln!(
                "Verified exact status (actions={}, check={} ms).",
                attempts.len(),
                started.elapsed().as_millis()
            );
            return Ok(());
        }
        let remaining = usize::from(options.max_steps) - attempts.len();
        verify_only |= remaining == 0;
        let mut label = None;
        let mut ocr_label = None;
        let decision = if !plan.pending.is_empty() {
            let (step, name) = plan.next(&controls, options).await?;
            if options.stream {
                ensure!(!streamed_labels.contains(&name), "repeated streamed button");
                streamed_labels.push(name.clone());
            }
            label = Some(name);
            step
        } else if attempts.is_empty() && (options.ocr || options.local_match) {
            let (name, action) = text_target(
                window,
                &frame,
                &controls,
                &options.goal,
                options.local_match,
                options.shared_port()?,
            )
            .await?;
            eprintln!("Local OCR text {name:?}.");
            ocr_label = Some(name);
            action
        } else {
            ensure!(
                !history.replaying(),
                "saved sequence ended without the requested native status"
            );
            if let Some(ui) = panel.as_deref() {
                ui.phase(Phase::Waiting);
            }
            let response = client
                .model(options)
                .await?
                .decide(
                    options,
                    &frame,
                    &attempts,
                    &controls,
                    verify_only,
                    previous.as_ref(),
                )
                .await?;
            if verify_only {
                ensure!(
                    matches!(response, Action::Done {} | Action::Stop {}),
                    "action limit reached, verification only"
                );
            }
            if let Action::Plan { buttons } = response {
                plan = Plan::proposed(buttons, remaining)?;
                let (step, name) = plan.next(&controls, options).await?;
                label = Some(name);
                step
            } else {
                response
            }
        };
        let last_planned_button = label.is_some() && plan.pending.is_empty() && plan.feed.is_none();
        if let (None, Action::Click { x, y }) = (&label, &decision) {
            label = controls.button_at(*x, *y)?.map(str::to_owned);
            if let (Some(text), Some(button)) = (&ocr_label, &label) {
                ensure!(text == button, "OCR and native button disagree");
            }
        }
        plan.check_stream().await?;
        if let Some(name) = &label {
            eprintln!(
                "Accessibility button {name:?} ({} queued)",
                plan.pending.len()
            );
        }
        decision.validate(&frame)?;
        eprintln!(
            "Step {} ({}×{} px, {} ms) {decision:?}",
            attempts.len() + 1,
            frame.width,
            frame.height,
            started.elapsed().as_millis()
        );
        match decision {
            Action::Done {} => return Ok(()),
            Action::Plan { .. }
            | Action::Full {}
            | Action::Search { .. }
            | Action::Clarify { .. } => {
                bail!("unexpected window action")
            }
            Action::Stop {} => bail!("model stopped without confirming completion"),
            _ if !options.execute => {
                eprintln!("Preview only. No input sent.");
                return Ok(());
            }
            _ if attempts.len() >= usize::from(options.max_steps) => bail!("action limit reached"),
            Action::Wait {} => {
                if let Some(ui) = panel.as_deref() {
                    ui.phase(Phase::Settling);
                }
                tokio::time::sleep(Duration::from_millis(500)).await
            }
            _ => {
                ensure!(
                    attempts.last() != Some(&decision)
                        || (label.is_some() && last_label.is_some() && last_label != label),
                    "repeated action blocked"
                );
                let cue = overlay::Cue::new(decision.point(&frame)?);
                if let Some(ui) = panel.as_deref_mut() {
                    let prompt = cue.describe(decision.prompt(label.as_deref()));
                    ui.confirm(prompt).await?;
                    window.approved()?;
                } else {
                    eprintln!("Type yes to perform this action, or press Return to stop.");
                    let mut answer = String::new();
                    approval.read_line(&mut answer).await?;
                    ensure!(answer.trim() == "yes", "cancelled");
                }
                let execution = std::time::Instant::now();
                let current = window.observe().await?;
                ensure!(
                    frame.view == current.view
                        && frame.target_pid == current.target_pid
                        && frame.jpeg == current.jpeg,
                    "window changed before execution, stopped"
                );
                if ocr_label.is_some() || label.is_some() {
                    let fresh = window
                        .controls(Some(&current), options.expect.as_deref())
                        .await;
                    ensure!(
                        !fresh.expected_visible,
                        "expected status reached before execution"
                    );
                    if let Some(name) = &ocr_label {
                        let (_, point) =
                            text_target(window, &current, &fresh, name, false, None).await?;
                        ensure!(point == decision, "OCR target changed before execution");
                    }
                    if let Some(name) = &label {
                        ensure!(
                            fresh.resolve(name)?.as_ref() == Some(&decision),
                            "button changed before execution, stopped"
                        );
                    }
                }
                plan.check_stream().await?;
                history.check_scope(window)?;
                window.check_pointer()?;
                if let Some(ui) = panel.as_deref() {
                    ui.phase(Phase::Executing);
                }
                window.apply(&frame, &decision, label.as_deref())?;
                window.dispatched();
                if let Some(ui) = panel.as_deref_mut() {
                    ui.dispatched(label.as_deref());
                }
                cue.dispatched(if let Action::Scroll { lines, .. } = &decision {
                    Some(*lines)
                } else {
                    None
                });
                eprintln!(
                    "Confirmed input dispatched in {} ms.",
                    execution.elapsed().as_millis()
                );
                history.applied(label.as_deref());
                if plan.direct
                    && plan.pending.is_empty()
                    && plan.feed.is_none()
                    && options.expect.is_none()
                {
                    eprintln!("Requested button presses dispatched. No status check requested.");
                    return Ok(());
                }
                if let Some(ui) = panel.as_deref() {
                    ui.phase(Phase::Settling);
                }
                verify_only |= last_planned_button;
                let settled = tokio::time::Instant::now() + Duration::from_millis(200);
                let mut ready = false;
                if options.expect.is_some() || !plan.pending.is_empty() || plan.feed.is_some() {
                    tokio::time::sleep(Duration::from_millis(35)).await;
                    window.check_pointer()?;
                    let status = window.controls(None, options.expect.as_deref()).await;
                    window.check_pointer()?;
                    plan.check_stream().await?;
                    if status.expected_visible && options.expect.is_some() {
                        if plan.feed.is_none() && plan.pending.is_empty() && status.complete {
                            history.verified(window, options).await;
                        }
                        eprintln!(
                            "Verified exact status locally after {} action(s).",
                            attempts.len() + 1
                        );
                        return Ok(());
                    }
                    if let (Some(pressed), Some(next)) = (label.as_deref(), plan.pending.front()) {
                        ready = status.next_ready(&controls, pressed, next.text());
                        if ready {
                            eprintln!("Next button {next:?} available after transition. Rechecking window.");
                        }
                    }
                }
                if !ready {
                    tokio::time::sleep_until(settled).await;
                }
            }
        }
        last_label = label;
        previous = Some(frame);
        attempts.push(decision);
    }
}

fn region_default(locale: &str) -> SearchEngine {
    let region = locale
        .split(['@', '.'])
        .next()
        .unwrap_or_default()
        .split(['_', '-'])
        .skip(1)
        .find(|part| {
            part.len() == 2 || part.len() == 3 && part.bytes().all(|c| c.is_ascii_digit())
        });
    if region.is_some_and(|code| code.eq_ignore_ascii_case("CN")) {
        SearchEngine::Baidu
    } else {
        SearchEngine::Google
    }
}

fn select_engine(
    flag: Option<SearchEngine>,
    named: Option<SearchEngine>,
    preference: Option<&str>,
) -> Result<SearchEngine> {
    if let (Some(explicit), Some(requested)) = (flag, named) {
        ensure!(
            explicit == requested,
            "requested engine conflicts with --engine, check the search goal"
        );
    }
    if let Some(engine) = flag.or(named) {
        return Ok(engine);
    }
    if let Some(name) = preference {
        return SearchEngine::from_str(name.trim(), true)
            .map_err(|_| anyhow::anyhow!("NOVA_SEARCH_ENGINE must be google, baidu or bing"));
    }
    #[cfg(target_os = "windows")]
    let locale = windows::Globalization::GeographicRegion::new()
        .and_then(|region| region.CodeTwoLetter())
        .map(|code| format!("und-{code}"))
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    let locale = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    Ok(region_default(locale.trim()))
}

// The planner can only propose a search, never a URL or command.
// Chrome launch is matched directly against the user's original words.
async fn search_query(options: &Options) -> Result<(SearchEngine, String)> {
    ensure!(
        options.window.is_none() && !options.local_only && options.expect.is_none(),
        "search cannot access a window or run in local-only mode"
    );
    let (named, query) = if options.search {
        (None, options.goal.clone())
    } else {
        let model =
            ModelClient::connect(options.port.unwrap_or(9562), options.model.as_deref()).await?;
        let started = std::time::Instant::now();
        let decision = if options.stream {
            model.stream_search(&options.goal).await?
        } else {
            model.interpret_search(&options.goal).await?
        };
        eprintln!("Planning took {} ms.", started.elapsed().as_millis());
        match decision {
            Action::Search { engine, query } => (engine, query),
            Action::Clarify { question } if plan::valid_label(&question) => {
                bail!("More information needed. {question}")
            }
            Action::Stop {} => bail!("No clear search request. Describe what to look up or select a window with --window."),
            _ => bail!("unexpected action without a selected window"),
        }
    };
    let engine = resolve_search(options.engine, named, &query)?;
    Ok((engine, query))
}

pub(crate) fn resolve_search(
    flag: Option<SearchEngine>,
    named: Option<SearchEngine>,
    query: &str,
) -> Result<SearchEngine> {
    ensure!(
        plan::valid_label(query),
        "invalid search query (expected 1–160 visible characters)"
    );
    let preference = std::env::var("NOVA_SEARCH_ENGINE").ok();
    select_engine(flag, named, preference.as_deref())
}

pub(crate) fn direct_request(goal: &str) -> bool {
    [
        "点击",
        "请点击",
        "按下",
        "Click ",
        "click ",
        "Press ",
        "press ",
    ]
    .iter()
    .any(|prefix| goal.starts_with(prefix))
}

pub(crate) async fn panel(
    pid: i32,
    id: u64,
    goal: &str,
    local: bool,
    cancel: tokio_util::sync::CancellationToken,
    ui: &mut overlay::Turn,
) -> Result<String> {
    let mut desktop = Desktop::panel(pid, id, cancel).await?;
    let options = Options {
        window: Some(desktop.title().into()),
        goal: goal.into(),
        execute: true,
        stream: true,
        local_only: local,
        max_steps: 6,
        port: None,
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        local_model: None,
        model: None,
        engine: None,
        search: false,
        shared: false,
        local_match: false,
        ocr: false,
        vision: false,
        prewarm: false,
        jiandu: None,
        routines_dir: None,
        similar_routines: false,
        expect: None,
    };
    match supervised(&options, &mut desktop, tokio::io::empty(), Some(ui)).await {
        Ok(()) => Ok(ui.completion()),
        Err(error) if error.is::<stream::Clarification>() => Ok(error.to_string()),
        Err(error) => Err(error),
    }
}

async fn confirm_browser(execute: bool, prompt: &str) -> Result<bool> {
    if !execute {
        eprintln!("Preview only. No browser opened.");
        return Ok(false);
    }
    eprintln!("Type yes to {prompt}, or press Return to cancel.");
    let mut answer = String::new();
    BufReader::new(tokio::io::stdin())
        .read_line(&mut answer)
        .await?;
    ensure!(answer.trim() == "yes", "cancelled");
    Ok(true)
}

pub async fn run(mut options: Options) -> Result<()> {
    ensure!(
        !options.goal.trim().is_empty() && options.goal.len() <= 8192,
        "provide a window and a task of at most 8192 bytes"
    );
    ensure!(
        !options.execute || (std::io::stdin().is_terminal() && std::io::stderr().is_terminal()),
        "--execute requires an interactive terminal"
    );
    ensure!(
        options.expect.as_deref().is_none_or(plan::valid_label),
        "invalid expected status"
    );
    if options.window.is_none()
        && !options.search
        && options.engine.is_none()
        && overlay::open_chrome_request(&options.goal)
    {
        eprintln!("Open Google Chrome.");
        if confirm_browser(options.execute, "open Google Chrome").await? {
            tokio::task::spawn_blocking(overlay::launch_chrome).await??;
        }
        return Ok(());
    }
    if !options.local_only && !options.search {
        options.configure_backend(config::load()?.backend)?;
    }
    let Some(window) = options.window.as_ref() else {
        let (engine, query) = search_query(&options).await?;
        #[cfg(not(target_os = "macos"))]
        eprintln!("Open {engine:?} in your default browser with query {query:?}. This may appear in browser history.");
        #[cfg(target_os = "macos")]
        eprintln!("Open a temporary Chrome window and send this query to {engine:?}: {query:?}");
        if !confirm_browser(options.execute, "open and submit").await? {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        return nova::browser::web_search(engine, &query).await;
        #[cfg(not(target_os = "macos"))]
        return nova::search::open_default_browser(engine, &query);
    };
    ensure!(!window.trim().is_empty(), "provide a window title");
    let started = std::time::Instant::now();
    // A warmup is best-effort. Never make an exact match wait for a model.
    let _warmup = if options.prewarm {
        let port = options.shared_port()?.context("shared MiniLM required")?;
        Some(AbortOnDropHandle::new(tokio::spawn(semantic::warm(port))))
    } else {
        None
    };
    let mut desktop = Desktop::new(window.clone()).await?;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if let Some(model) = &options.local_model {
        ensure!(!options.execute, "local inference is preview-only");
        let frame = planning_frame(&mut desktop, false).await?;
        return crate::models::inference::preview(model, &options.goal, &frame.jpeg).await;
    }
    let Some(guard) = desktop.pointer else {
        eprintln!("Wayland accessibility control. Press Ctrl-C to stop.");
        return session(&options, &mut desktop, BufReader::new(tokio::io::stdin())).await;
    };
    eprintln!(
        "Ready in {} ms. Move the pointer or press Ctrl-C to stop.",
        started.elapsed().as_millis()
    );
    tokio::select! {
        biased;
        result = guard.watch() => result,
        result = session(&options,&mut desktop,BufReader::new(tokio::io::stdin())) => result,
    }
}
