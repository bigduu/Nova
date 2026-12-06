//! Persistent ScreenCaptureKit stream — the churn-free capture path.
//!
//! The root cause of nova's high screenshot failure rate (confirmed by sampling a
//! hung worker) is the ONE-SHOT `SCScreenshotManager::capture_image`: each call
//! opens then tears down a replayd XPC connection, and that teardown's
//! `port_destroyed` notification races replayd's reconnect
//! (`issueSandboxExtensionForMainBundleRead` → `consumeSandboxExtension:processNewConnection:`),
//! which intermittently wedges — the capture's completion never fires and it hangs
//! forever.
//!
//! This replaces it with ONE long-lived `SCStream` that stays connected. Frames
//! arrive on a background GCD dispatch queue. Pixel-bearing frames are copied
//! out of the stream's buffer pool before the callback returns. The connection
//! stays open between captures (repeated captures of the same window — the
//! exact failing case — reuse it), avoiding per-capture `port_destroyed` and the
//! reconnect wedge. Delivering frames on a custom dispatch queue (not the main
//! queue) also means the worker thread never blocks waiting on a main-queue
//! completion, structurally avoiding the deadlock the one-shot path had.
//!
//! Switching target (display ↔ window, or to a different window) calls
//! `update_content_filter`/`update_configuration` — a lightweight reconfigure of
//! the live stream, not a fresh connection.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use screencapturekit::cg::CGRect;
use screencapturekit::cm::{CMSampleBuffer, CMSampleBufferExt, SCFrameStatus};
use screencapturekit::dispatch_queue::{DispatchQoS, DispatchQueue};
use screencapturekit::screenshot_manager::CGImageExt;
use screencapturekit::shareable_content::{SCShareableContent, SCWindow};
use screencapturekit::stream::{
    configuration::SCStreamConfiguration, content_filter::SCContentFilter,
    output_type::SCStreamOutputType, SCStream,
};

use crate::capture::screenshot::{rgba_to_rgb, step, RawCapture};
use crate::display::scaling::{
    compute_target_dims, compute_target_dims_capped, REGION_MAX_DIMENSION, WINDOW_MAX_DIMENSION,
};
use crate::display::view::ViewFrame;

use super::frame::{duration_in_sample_ticks, sample_clock, sample_info, FrameState, Freshness};
use super::run_loop::RunLoopWake;

/// What the live stream is currently targeting; used to decide whether a capture
/// can reuse the running stream (no churn) or must reconfigure it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Display,
    Window(u32), // SCWindow::window_id()
    Region(u64), // hash of the (rounded) source rect — different rect ⇒ retarget
}

fn filter_changed(
    current: Option<Target>,
    current_exclusions: &[u32],
    next: Target,
    next_exclusions: &[u32],
) -> bool {
    current != Some(next) || current_exclusions != next_exclusions
}

fn sorted_exclusion_ids(mut ids: Vec<u32>) -> Vec<u32> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn matches_overlay_owner(
    title: Option<&str>,
    pid: i32,
    nova_executable: &Path,
    owner_executable: impl FnOnce(i32) -> Option<PathBuf>,
) -> bool {
    title == Some(super::super::cursor_overlay::WINDOW_TITLE)
        && pid > 0
        && owner_executable(pid).is_some_and(|owner| owner == nova_executable)
}

/// Capture runs in a different Nova process. Read WindowServer metadata here
/// rather than trusting a process-local panel ID or opening another IPC route.
fn overlay_exclusions(content: &SCShareableContent) -> (Vec<SCWindow>, Vec<u32>) {
    let Ok(executable) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
        return (Vec::new(), Vec::new());
    };
    let windows: Vec<_> = content
        .windows()
        .into_iter()
        .filter(|window| {
            let Some(owner) = window.owning_application() else {
                return false;
            };
            matches_overlay_owner(
                window.title().as_deref(),
                owner.process_id(),
                &executable,
                |pid| {
                    super::super::geometry::proc_path(pid)
                        .and_then(|path| Path::new(path.trim_end_matches('\0')).canonicalize().ok())
                },
            )
        })
        .collect();
    let ids = sorted_exclusion_ids(windows.iter().map(SCWindow::window_id).collect());
    (windows, ids)
}

struct CallbackState<T> {
    frames: Mutex<FrameState<T>>,
    dead: AtomicBool,
    waiting_for_frame: AtomicBool,
}

impl<T> Default for CallbackState<T> {
    fn default() -> Self {
        Self {
            frames: Mutex::default(),
            dead: AtomicBool::new(false),
            waiting_for_frame: AtomicBool::new(false),
        }
    }
}

/// Resolved capture target: the SCK filter to point the stream at, the dimensions
/// to render at, the coordinate frame, and (for a window) its owning pid.
struct Resolved {
    filter: SCContentFilter,
    width: u32,
    height: u32,
    /// Set for a region/zoom capture: the sub-rectangle of the display to capture
    /// (display points, top-left origin). `None` captures the whole filter target.
    source_rect: Option<CGRect>,
    view: ViewFrame,
    window_pid: Option<i32>,
    target: Target,
    excluded_window_ids: Vec<u32>,
}

/// Owns the long-lived stream on the capture thread. Only the callback state
/// and wake source are shared with the GCD output handler.
pub struct StreamCapturer {
    stream: Option<SCStream>,
    target: Option<Target>,
    excluded_window_ids: Vec<u32>,
    callbacks: Arc<CallbackState<Arc<image::RgbImage>>>,
    wake: Arc<RunLoopWake>,
    queue: DispatchQueue,
    /// When the stream last served a capture — drives the idle TTL.
    last_use: Instant,
}

impl Default for StreamCapturer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for StreamCapturer {
    /// Stop the stream on the way out. Dropping a live `SCStream` only releases
    /// the LOCAL object — replayd keeps the stream registered as long as this
    /// process lives, and a lingering registration is exactly what other
    /// same-binary processes' stream starts collide with (proven by the
    /// selftest's direct capture wedging the daemon spawned right after it).
    fn drop(&mut self) {
        self.reset();
    }
}

impl StreamCapturer {
    pub fn new() -> Self {
        // Register the screen-unlock observer once, on this (the worker capture
        // loop's) thread — the run loop we pump and where the notification lands.
        OBSERVER_ONCE.call_once(register_screen_reveal_observer);
        Self {
            stream: None,
            target: None,
            excluded_window_ids: Vec::new(),
            callbacks: Arc::default(),
            wake: Arc::new(RunLoopWake::new()),
            // UserInitiated: deliver frames promptly without main-queue contention.
            queue: DispatchQueue::new("com.zenith.nova.capture", DispatchQoS::UserInitiated),
            last_use: Instant::now(),
        }
    }

    pub(super) fn wake_handle(&self) -> Arc<RunLoopWake> {
        self.wake.clone()
    }

    /// Tear down and settle if the stream stopped underneath us.
    fn reset_if_dead(&mut self) {
        if self.callbacks.dead.load(Ordering::Acquire) && self.stream.is_some() {
            step("stream: stopped underneath us (replayd restarted / target gone) — rebuilding");
            self.reset();
            pump_run_loop(0.3);
        }
    }

    /// Idle-time maintenance, called between requests:
    /// - eagerly tear down a stream that spanned a screen lock/unlock, instead
    ///   of waiting for the next capture: a stale-but-registered stream sitting
    ///   idle is exactly what new stream starts collide with;
    /// - stop a stream nobody has used for [`STREAM_IDLE_TTL`] — releases the
    ///   replayd session (and the "screen is being captured" indicator) while
    ///   nova is not actively looking.
    pub fn housekeeping(&mut self) {
        self.reset_if_dead();
        if SCREEN_REVEALED.swap(false, Ordering::Relaxed) && self.stream.is_some() {
            step(
                "stream: screen revealed (unlock/screensaver) — eagerly invalidating stale stream",
            );
            self.reset();
            pump_run_loop(0.3); // let replayd finish the teardown
        }
        if self.stream.is_some() && self.last_use.elapsed() >= STREAM_IDLE_TTL {
            step("stream: idle TTL expired — stopping stream until the next capture");
            self.reset();
        }
    }

    /// Capture the main display via the live stream. Returns the freshest frame.
    pub fn capture_display(&mut self) -> Result<RawCapture, String> {
        self.capture_target(resolve_display)
    }

    /// Capture a single on-screen window (matched like the one-shot path) via the
    /// live stream.
    pub fn capture_window(&mut self, query: &str) -> Result<RawCapture, String> {
        self.capture_target(|| resolve_window(query))
    }

    /// Capture a sub-rectangle of the display (zoom) via the live stream, using a
    /// source rect on the display filter — native-resolution crop, no separate
    /// one-shot path.
    pub fn capture_region(&mut self, rect: (f64, f64, f64, f64)) -> Result<RawCapture, String> {
        self.capture_target(|| resolve_region(rect))
    }

    fn capture_target(
        &mut self,
        resolve: impl FnOnce() -> Result<Resolved, String>,
    ) -> Result<RawCapture, String> {
        // Target resolution can run while ScreenCaptureKit delivers a frame.
        // Count both that frame and the time spent resolving towards freshness.
        let started_at = Instant::now();
        let requested_at = sample_clock();
        let freshness = Freshness {
            sequence: self.callbacks.frames.lock().unwrap().sequence,
            requested_at,
            idle_after: duration_in_sample_ticks(IDLE_CONFIRMATION_DELAY)
                .map_or(u64::MAX, |ticks| requested_at.saturating_add(ticks)),
        };
        let r = resolve()?;
        // Drain any pending screen-lock/unlock notification onto this thread's run
        // loop (a few 0-timeout passes service the queued mach message without
        // adding latency), then honor it: a stream that spanned a lock/screensaver
        // is serving a pre-lock frame, so tear it down and cold-rebuild for a
        // guaranteed-fresh first frame. Done BEFORE the cold/retarget/same decision
        // so this very capture starts clean, not the next one.
        for _ in 0..3 {
            pump_run_loop(0.0);
        }
        if SCREEN_REVEALED.swap(false, Ordering::Relaxed) {
            step("stream: screen revealed (unlock/screensaver) since last capture — invalidating stale stream");
            self.reset();
            // Give replayd a beat to finish the async teardown before starting
            // a new stream on the same target. An immediate restart races it
            // and can strand a half-dead registration that every later start
            // collides with (the 23:32 unlock-wedge signature).
            pump_run_loop(0.3);
        }
        // A stream that died underneath us (replayd bounce, window destroyed)
        // must cold-rebuild NOW — its latest-frame slot still holds the last
        // pre-death frame, which a same-target capture would happily serve.
        self.reset_if_dead();
        self.last_use = Instant::now();

        // Exclusions require a restart, with independent callback state for the
        // new filter. Target-only changes still reconfigure the same stream.
        if self.stream.is_some() && self.excluded_window_ids != r.excluded_window_ids {
            self.reset();
        }

        // Reapplying unchanged config/filter emits no new frame and would stall.
        let need_new_target = filter_changed(
            self.target,
            &self.excluded_window_ids,
            r.target,
            &r.excluded_window_ids,
        );
        if need_new_target {
            let mut config = SCStreamConfiguration::new()
                .with_width(r.width)
                .with_height(r.height)
                .with_fps(STREAM_FPS)
                .with_queue_depth(3)
                .with_shows_cursor(false);
            if let Some(rect) = r.source_rect {
                config = config.with_source_rect(rect);
            }
            if let Some(stream) = &self.stream {
                step(&format!("stream: retarget -> {:?}", r.target));
                let updated = stream
                    .update_configuration(&config)
                    .map_err(|e| format!("update_configuration: {e}"))
                    .and_then(|()| {
                        stream
                            .update_content_filter(&r.filter)
                            .map_err(|e| format!("update_content_filter: {e}"))
                    });
                if let Err(error) = updated {
                    self.reset();
                    return Err(error);
                }
                // Reject samples still queued from before the filter update.
                // An idle observation can't fill the frame slot.
                let retargeted_at = sample_clock();
                self.callbacks
                    .frames
                    .lock()
                    .unwrap()
                    .retarget(retargeted_at);
            } else {
                step(&format!("stream: start (target={:?})", r.target));
                self.start_stream(&r.filter, &config)?;
            }
        }
        self.target = Some(r.target);
        self.excluded_window_ids = r.excluded_window_ids;

        self.callbacks
            .waiting_for_frame
            .store(true, Ordering::SeqCst);
        let frame = self.wait_for_frame(
            (!need_new_target).then_some(&freshness),
            started_at + FRESH_FRAME_GRACE,
        );
        self.callbacks
            .waiting_for_frame
            .store(false, Ordering::SeqCst);
        let rgb = match frame {
            Ok(rgb) => rgb,
            Err(e) => {
                // Self-heal: drop the (apparently stalled) stream so the NEXT
                // capture rebuilds a fresh one. No replayd restart, no process
                // kill — just a clean in-process reset. The caller gets a plain
                // error and can retry.
                step(&format!(
                    "stream: stalled ({e}) — dropping stream for rebuild"
                ));
                self.reset();
                return Err(e);
            }
        };

        let (width, height) = (rgb.width(), rgb.height());
        // The stream renders at our requested dims; keep the view's screenshot dims
        // in sync with what actually came back.
        let mut view = r.view;
        view.screenshot = (width as f64, height as f64);
        Ok(RawCapture {
            image: rgb,
            view,
            window_pid: r.window_pid,
        })
    }

    /// Tear down the current stream so the next capture starts a fresh one.
    fn reset(&mut self) {
        if let Some(s) = self.stream.take() {
            // A failed stop means replayd may still hold a half-dead
            // registration for this target — log it so a later wedge can be
            // traced back here. (The daemon's watchdog is the safety net: if
            // that registration wedges the next start, the daemon exits and
            // its death clears every registration.)
            if let Err(e) = s.stop_capture() {
                step(&format!("stream: stop_capture failed during reset ({e})"));
            }
        }
        self.target = None;
        self.excluded_window_ids.clear();
        // A callback still queued on a stopped stream keeps its old state.
        self.callbacks = Arc::default();
    }

    fn start_stream(
        &mut self,
        filter: &SCContentFilter,
        config: &SCStreamConfiguration,
    ) -> Result<(), String> {
        let stopped = self.callbacks.clone();
        let stop_wake = self.wake.clone();
        let failed = self.callbacks.clone();
        let error_wake = self.wake.clone();
        let callbacks = screencapturekit::stream::delegate_trait::StreamCallbacks::new()
            .on_stop(move |err| {
                step(&format!("stream: did_stop (err={err:?})"));
                stopped.dead.store(true, Ordering::Release);
                stop_wake.signal();
            })
            .on_error(move |e| {
                step(&format!("stream: error delegate fired ({e})"));
                failed.dead.store(true, Ordering::Release);
                error_wake.signal();
            });
        let mut stream = SCStream::new_with_delegate(filter, config, callbacks);
        let state = self.callbacks.clone();
        let wake = self.wake.clone();
        stream.add_output_handler_with_queue(
            move |sample: CMSampleBuffer, _ty: SCStreamOutputType| {
                let (status, displayed_at) = sample_info(&sample);
                // Retaining a sample can exhaust ScreenCaptureKit's surface
                // pool and stall both pixel and idle delivery.
                let pixels = match status {
                    Some(SCFrameStatus::Complete | SCFrameStatus::Started) => decode_frame(&sample),
                    None if !sample.image_buffer_ptr().is_null() => decode_frame(&sample),
                    None => return,
                    _ => None,
                };
                {
                    let mut frames = state.frames.lock().unwrap();
                    match (status, pixels) {
                        (Some(SCFrameStatus::Idle), _) => frames.observe_idle(displayed_at),
                        (_, Some(pixels)) => frames.publish(Arc::new(pixels), displayed_at),
                        _ => frames.clear(),
                    }
                }
                // The waiter sets its flag before inspecting the frame slot.
                // There is no need to wake the thread with no pending capture.
                if state.waiting_for_frame.load(Ordering::SeqCst) {
                    wake.signal();
                }
            },
            SCStreamOutputType::Screen,
            Some(&self.queue),
        );
        if let Err(e) = stream.start_capture() {
            self.callbacks = Arc::default();
            return Err(format!("start_capture: {e}"));
        }
        self.stream = Some(stream);
        Ok(())
    }

    fn wait_for_frame(
        &self,
        freshness: Option<&Freshness>,
        fresh_until: Instant,
    ) -> Result<image::RgbImage, String> {
        let deadline = Instant::now() + FRAME_WAIT_TIMEOUT;
        loop {
            if self.callbacks.dead.load(Ordering::Acquire)
                || SCREEN_REVEALED.load(Ordering::Relaxed)
            {
                return Err("stream invalidated while waiting for a frame".to_string());
            }
            let now = Instant::now();
            let pixels = self
                .callbacks
                .frames
                .lock()
                .unwrap()
                .available(freshness, now >= fresh_until)
                .map(|frame| frame.sample.clone());
            if let Some(pixels) = pixels {
                return Ok((*pixels).clone());
            }
            if now >= deadline {
                return Err(format!(
                    "stream produced no frame within {FRAME_WAIT_TIMEOUT:?}"
                ));
            }
            let wake_at = if freshness.is_some() && now < fresh_until {
                deadline.min(fresh_until)
            } else {
                deadline
            };
            self.wake.wait(wake_at.saturating_duration_since(now));
        }
    }
}

fn decode_frame(sample: &CMSampleBuffer) -> Option<image::RgbImage> {
    let cg = sample.cg_image().ok()?;
    let (w, h) = (cg.width() as u32, cg.height() as u32);
    let rgba = cg.rgba_data().ok()?;
    image::RgbImage::from_raw(w, h, rgba_to_rgb(&rgba, w as usize, h as usize))
}

/// Drain queued system notifications or let replayd finish a teardown,
/// servicing the current thread's run loop throughout.
fn pump_run_loop(seconds: f64) {
    use core_foundation::runloop::{kCFRunLoopDefaultMode, CFRunLoop};
    let start = Instant::now();
    let duration = Duration::from_secs_f64(seconds);
    CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, duration, false);
    if let Some(remaining) = duration.checked_sub(start.elapsed()) {
        std::thread::sleep(remaining);
    }
}

/// Set by the screen-unlock / screensaver-stop observer (a CoreFoundation
/// distributed-notification callback). A persistent SCStream STOPS delivering
/// frames while the screen is locked or the screensaver runs, and the system
/// switches to loginwindow's secure session; on unlock our latest-frame slot
/// still holds the pre-lock frame. Without invalidation a same-target capture
/// would keep serving that stale frame indefinitely (the bug screenpipe hit:
/// captures stuck on the lock screen for 50+ minutes). On the next capture we
/// observe this flag and rebuild the stream so the first post-unlock frame is
/// guaranteed fresh. Process-global because there is exactly one capture worker
/// (hence one stream) per process.
static SCREEN_REVEALED: AtomicBool = AtomicBool::new(false);
static OBSERVER_ONCE: Once = Once::new();

/// CoreFoundation distributed-notification callback. Must do the bare minimum
/// (it runs on the run-loop servicing thread): just raise the flag.
extern "C" fn on_screen_revealed(
    _center: *const c_void,
    _observer: *mut c_void,
    _name: *const c_void,
    _object: *const c_void,
    _user_info: *const c_void,
) {
    SCREEN_REVEALED.store(true, Ordering::Relaxed);
}

/// Register (once per process) for the screen-unlock / screensaver-stop
/// distributed notifications, so a stream that spanned a lock/screensaver is
/// invalidated on the next capture. Must be called on the thread whose run loop
/// is pumped (the worker capture loop, i.e. the main thread) — distributed
/// notifications are delivered there. If the center is unavailable this is a
/// no-op and capture simply behaves as before (graceful degradation).
fn register_screen_reveal_observer() {
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFNotificationCenterGetDistributedCenter() -> *const c_void;
        fn CFNotificationCenterAddObserver(
            center: *const c_void,
            observer: *const c_void,
            call_back: extern "C" fn(
                *const c_void,
                *mut c_void,
                *const c_void,
                *const c_void,
                *const c_void,
            ),
            name: *const c_void,
            object: *const c_void,
            suspension_behavior: i64,
        );
    }
    // CFNotificationSuspensionBehaviorDeliverImmediately — fire even though we are
    // not a UI app with a foreground run loop in the usual sense.
    const DELIVER_IMMEDIATELY: i64 = 4;
    // SAFETY: standard CFNotificationCenter registration. The name CFStrings are
    // intentionally leaked (`forget`) so they outlive the process-lifetime
    // observer; the callback only touches a static AtomicBool.
    unsafe {
        let center = CFNotificationCenterGetDistributedCenter();
        if center.is_null() {
            return;
        }
        let observer = &SCREEN_REVEALED as *const AtomicBool as *const c_void;
        for name in [
            "com.apple.screenIsUnlocked",
            "com.apple.screensaver.didstop",
        ] {
            let cf = CFString::new(name);
            let name_ref = cf.as_concrete_TypeRef() as *const c_void;
            std::mem::forget(cf);
            CFNotificationCenterAddObserver(
                center,
                observer,
                on_screen_revealed,
                name_ref,
                std::ptr::null(),
                DELIVER_IMMEDIATELY,
            );
        }
    }
}

/// Keep up with a 60 Hz desktop. Idle samples need no pixel conversion.
const STREAM_FPS: u32 = 60;
/// Give a just-flushed change one compositor interval to appear before an idle
/// sample can certify previously captured pixels.
const IDLE_CONFIRMATION_DELAY: Duration =
    Duration::from_nanos(1_000_000_000_u64.div_ceil(STREAM_FPS as u64));
/// A stalled stream must leave time for the broker's recovery path.
const FRAME_WAIT_TIMEOUT: Duration = Duration::from_secs(3);
/// Preserve the bounded same-target fallback on systems that do not attach
/// usable idle timestamps. A new target still requires a pixel-bearing frame.
const FRESH_FRAME_GRACE: Duration = Duration::from_millis(140);
/// Stop the warm stream after this much idle time. Long enough that an agent
/// taking screenshots in a loop never pays a cold start; short enough that nova
/// doesn't sit on a replayd session (and the capture indicator) for hours.
const STREAM_IDLE_TTL: Duration = Duration::from_secs(60);

fn resolve_display() -> Result<Resolved, String> {
    step("stream: resolve display (SCShareableContent::get)");
    let content = SCShareableContent::get().map_err(|e| format!("SCShareableContent::get: {e}"))?;
    let displays = content.displays();
    let main_id = core_graphics::display::CGDisplay::main().id;
    let display = displays
        .iter()
        .find(|d| d.display_id() == main_id)
        .or_else(|| displays.first())
        .ok_or_else(|| "no displays found — SCShareableContent lists no displays while the display is asleep/locked; wake it and retry".to_string())?;
    let disp = crate::platform::mac::geometry::primary_display();
    let dims = compute_target_dims(disp.width, disp.height);
    let (excluded_windows, excluded_window_ids) = overlay_exclusions(&content);
    let filter = SCContentFilter::create()
        .with_display(display)
        .with_excluding_windows(&excluded_windows.iter().collect::<Vec<_>>())
        .build();
    Ok(Resolved {
        filter,
        width: dims.width,
        height: dims.height,
        source_rect: None,
        view: ViewFrame {
            origin: (0.0, 0.0),
            region: (disp.width as f64, disp.height as f64),
            screenshot: (dims.width as f64, dims.height as f64),
        },
        window_pid: None,
        target: Target::Display,
        excluded_window_ids,
    })
}

/// Resolve a region/zoom: capture the main display filtered to `rect` (display
/// points) via a source rect, at the region's native resolution (capped to the
/// model budget) — replaces the one-shot source-rect path.
fn resolve_region(rect: (f64, f64, f64, f64)) -> Result<Resolved, String> {
    let (x, y, w, h) = rect;
    if ![x, y, w, h].iter().all(|value| value.is_finite()) {
        return Err("region coordinates must all be finite".to_string());
    }
    if x < 0.0 || y < 0.0 || w <= 0.0 || h <= 0.0 {
        return Err("region must have a non-negative origin and positive size".to_string());
    }
    let main = core_graphics::display::CGDisplay::main();
    let logical = main.bounds().size;
    if logical.width <= 0.0 || logical.height <= 0.0 {
        return Err("main display has no geometry".to_string());
    }
    let right = x + w;
    let bottom = y + h;
    if !right.is_finite() || !bottom.is_finite() || right > logical.width || bottom > logical.height
    {
        return Err(format!(
            "region ({x}, {y}, {w}, {h}) lies outside the main display ({}x{}); \
             refusing to clamp because that would invalidate OCR/click coordinates",
            logical.width, logical.height
        ));
    }
    let scale = main.pixels_wide() as f64 / logical.width;
    let region_native_w = (w * scale).round().max(1.0) as u32;
    let region_native_h = (h * scale).round().max(1.0) as u32;
    // A zoom is for reading fine detail — give it the larger region budget
    // (high-res models accept up to 2576px @ 1:1). Already native pixels.
    let dims = compute_target_dims_capped(region_native_w, region_native_h, REGION_MAX_DIMENSION);

    step("stream: resolve region (SCShareableContent::get)");
    let content = SCShareableContent::get().map_err(|e| format!("SCShareableContent::get: {e}"))?;
    let displays = content.displays();
    let main_id = main.id;
    let display = displays
        .iter()
        .find(|d| d.display_id() == main_id)
        .or_else(|| displays.first())
        .ok_or_else(|| "no displays found — SCShareableContent lists no displays while the display is asleep/locked; wake it and retry".to_string())?;
    let (excluded_windows, excluded_window_ids) = overlay_exclusions(&content);
    let filter = SCContentFilter::create()
        .with_display(display)
        .with_excluding_windows(&excluded_windows.iter().collect::<Vec<_>>())
        .build();

    // Identity = rounded rect, so an identical re-zoom can reuse, others retarget.
    let key = {
        let r = |v: f64| (v.round() as i64) as u64;
        r(x).wrapping_mul(73856093)
            ^ r(y).wrapping_mul(19349663)
            ^ r(w).wrapping_mul(83492791)
            ^ r(h).wrapping_mul(2654435761)
    };
    Ok(Resolved {
        filter,
        width: dims.width,
        height: dims.height,
        source_rect: Some(CGRect::new(x, y, w, h)),
        view: ViewFrame {
            origin: (x, y),
            region: (w, h),
            screenshot: (dims.width as f64, dims.height as f64),
        },
        window_pid: None,
        target: Target::Region(key),
        excluded_window_ids,
    })
}

fn resolve_window(query: &str) -> Result<Resolved, String> {
    step(&format!(
        "stream: resolve window:{query:?} (SCShareableContent::get)"
    ));
    let content = SCShareableContent::create()
        .with_on_screen_windows_only(true)
        .with_exclude_desktop_windows(true)
        .get()
        .map_err(|e| format!("SCShareableContent::get: {e}"))?;
    let q = query.to_lowercase();
    let windows = content.windows();
    let is_real = |w: &screencapturekit::shareable_content::SCWindow| {
        if !w.is_on_screen() {
            return false;
        }
        if w.title().unwrap_or_default().is_empty() {
            return false;
        }
        let f = w.frame();
        f.size.width > 0.0 && f.size.height > 0.0
    };
    // Pick the LARGEST matching on-screen window, deterministically. A query like
    // "微信" matches several of WeChat's windows; `find` (first match) returns a
    // different one as enumeration order shifts, so consecutive captures would keep
    // RETARGETING the stream (and a retarget that stalls falls back to the
    // wedge-prone one-shot path). Largest-area is stable AND is the real main window.
    let window = windows
        .iter()
        .filter(|w| {
            if !is_real(w) {
                return false;
            }
            let title = w.title().unwrap_or_default();
            let app = w
                .owning_application()
                .map(|a| a.application_name())
                .unwrap_or_default();
            title.to_lowercase().contains(&q) || app.to_lowercase().contains(&q)
        })
        .max_by(|a, b| {
            let area = |w: &screencapturekit::shareable_content::SCWindow| {
                let f = w.frame();
                f.size.width * f.size.height
            };
            area(a)
                .partial_cmp(&area(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .ok_or_else(|| {
            let mut avail: Vec<String> = windows
                .iter()
                .filter(|w| is_real(w))
                .map(|w| {
                    let title = w.title().unwrap_or_default();
                    let app = w
                        .owning_application()
                        .map(|a| a.application_name())
                        .unwrap_or_default();
                    if app.is_empty() {
                        title
                    } else {
                        format!("{app} — {title}")
                    }
                })
                .collect();
            avail.sort();
            avail.dedup();
            let more = avail.len().saturating_sub(25);
            let shown = avail
                .iter()
                .take(25)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ");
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
        })?;

    let frame = window.frame();
    if frame.size.width <= 0.0 || frame.size.height <= 0.0 {
        return Err(format!("window {query:?} has zero size"));
    }
    // Size the capture from PHYSICAL (Retina) pixels, not logical points: a
    // window smaller than the cap would otherwise be rendered at 1×, throwing
    // away backing-scale detail and leaving small text soft. Multiplying by the
    // display's scale factor lets SCK render at native resolution, capped to the
    // window budget. `ViewFrame.region` stays in logical points, so clicks map
    // correctly regardless of the output pixel size. Use the scale of the
    // display the window is ON (not the primary's) so a window on a non-primary
    // display in a mixed-DPI setup isn't under- or over-sampled.
    let scale = crate::platform::mac::geometry::scale_factor_at(
        frame.origin.x + frame.size.width / 2.0,
        frame.origin.y + frame.size.height / 2.0,
    );
    let phys_w = (frame.size.width * scale).round().max(1.0) as u32;
    let phys_h = (frame.size.height * scale).round().max(1.0) as u32;
    let dims = compute_target_dims_capped(phys_w, phys_h, WINDOW_MAX_DIMENSION);
    let pid = window.owning_application().map(|a| a.process_id());
    let window_id = window.window_id();
    let filter = SCContentFilter::create().with_window(window).build();
    Ok(Resolved {
        filter,
        width: dims.width,
        height: dims.height,
        source_rect: None,
        view: ViewFrame {
            origin: (frame.origin.x, frame.origin.y),
            region: (frame.size.width, frame.size.height),
            screenshot: (dims.width as f64, dims.height as f64),
        },
        window_pid: pid,
        target: Target::Window(window_id),
        excluded_window_ids: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_old_publisher_and_delegate_cannot_touch_replacement_stream() {
        let mut capturer = StreamCapturer::new();
        let old = capturer.callbacks.clone();
        capturer.reset();
        old.frames.lock().unwrap().publish(
            Arc::new(image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0]))),
            Some(1),
        );
        old.dead.store(true, Ordering::Release);
        assert!(capturer
            .callbacks
            .frames
            .lock()
            .unwrap()
            .available(None, false)
            .is_none());
        assert!(!capturer.callbacks.dead.load(Ordering::Acquire));
    }

    #[test]
    fn overlay_title_requires_exact_executable_owner() {
        let executable = Path::new("/fixture/Nova.app/Contents/MacOS/nova");
        let title = Some(super::super::super::cursor_overlay::WINDOW_TITLE);
        assert!(matches_overlay_owner(title, 42, executable, |pid| {
            assert_eq!(pid, 42);
            Some(executable.to_path_buf())
        }));
        assert!(!matches_overlay_owner(title, 42, executable, |_| {
            Some(PathBuf::from("/fixture/Other.app/Contents/MacOS/nova"))
        }));
        assert!(!matches_overlay_owner(title, 42, executable, |_| None));
        for rejected in [None, Some("Nova Native Virtual Cursor "), Some("Nova")] {
            assert!(!matches_overlay_owner(rejected, 42, executable, |_| {
                panic!("unrelated titles must not trigger an owner lookup")
            }));
        }
        assert!(!matches_overlay_owner(title, 0, executable, |_| {
            panic!("invalid PID must not trigger an owner lookup")
        }));
    }

    #[test]
    fn display_and_region_warm_filter_changes_require_retarget() {
        let ids = sorted_exclusion_ids(vec![9, 3, 9]);
        assert_eq!(ids, vec![3, 9]);
        for target in [Target::Display, Target::Region(123)] {
            assert!(filter_changed(None, &[], target, &ids)); // cold start
            assert!(filter_changed(Some(target), &[], target, &ids)); // new overlay
            assert!(!filter_changed(Some(target), &ids, target, &ids)); // reuse
            assert!(filter_changed(Some(target), &ids, target, &[3, 10])); // replacement
            assert!(filter_changed(Some(target), &ids, target, &[])); // quit
        }
        let reordered = sorted_exclusion_ids(vec![9, 3]);
        assert!(!filter_changed(
            Some(Target::Display),
            &ids,
            Target::Display,
            &reordered
        ));
        assert!(filter_changed(
            Some(Target::Region(1)),
            &ids,
            Target::Region(2),
            &ids
        ));
    }

    #[test]
    fn other_app_single_window_identity_has_no_overlay_exclusions() {
        assert!(!filter_changed(
            Some(Target::Window(12)),
            &[],
            Target::Window(12),
            &[]
        ));
        assert!(filter_changed(
            Some(Target::Display),
            &[7],
            Target::Window(12),
            &[]
        ));
        assert!(filter_changed(
            Some(Target::Window(12)),
            &[],
            Target::Window(13),
            &[]
        ));
    }
}
