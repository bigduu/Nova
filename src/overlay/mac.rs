//! Native Nova panel. AppKit owns the field editor (including IME composition).
//! This view can share the menu app's main loop or run standalone.
mod menu;
mod voice;

const DICTATE: usize = 6;
const SETTINGS: usize = 7;

use super::{controls::*, Ui};
use anyhow::{Context, Result};
use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{ProtocolObject, Sel},
    sel, DefinedClass, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBezierPath, NSColor,
    NSControl, NSControlTextEditingDelegate, NSEvent, NSEventModifierFlags, NSEventType,
    NSFloatingWindowLevel, NSFont, NSPanel, NSScreen, NSScrollView, NSTextField,
    NSTextFieldDelegate, NSTextView, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString,
};
use std::cell::{Cell, RefCell};
use std::time::Instant;

const ORB: f64 = super::layout::ORB as f64;
const WIDTH: f64 = super::layout::WIDTH as f64;
const BAR: f64 = super::layout::BAR as f64;
const GAP: f64 = super::layout::GAP as f64;

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

define_class!(
    // SAFETY: NSPanel has no special subclass requirements. This borderless
    // panel accepts a first responder so the native text field can be edited.
    #[unsafe(super = NSPanel)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<usize>]
    struct NovaLivePanel;

    unsafe impl NSObjectProtocol for NovaLivePanel {}
    impl NovaLivePanel {
        #[unsafe(method(performKeyEquivalent:))]
        fn shortcut(&self, event: &NSEvent) -> bool {
            let flags = event.modifierFlags();
            if event.r#type() == NSEventType::KeyDown && flags.contains(NSEventModifierFlags::Command)
                && !flags.intersects(NSEventModifierFlags::Control | NSEventModifierFlags::Option | NSEventModifierFlags::Shift)
            {
                let key = event.charactersIgnoringModifiers().map(|k| k.to_string()).unwrap_or_default();
                let editor = self.firstResponder().and_then(|r| r.downcast::<NSTextView>().ok());
                // SAFETY: NSTextView implements NSTextInputClient. Never mistake
                // an IME candidate acceptance for a desktop action approval.
                let composing = editor.as_ref().is_some_and(|e| unsafe { msg_send![&**e, hasMarkedText] });
                if !composing {
                    let command = match key.as_str() {
                        "w" => Some(QUIT),
                        "d" => Some(DICTATE),
                        // Pinyin can supply a full-width comma even with ⌘ held.
                        "," | "，" => Some(SETTINGS),
                        "\r" | "\u{3}" => Some(APPROVE),
                        _ => None,
                    };
                    if let Some(tag) = command {
                        if !event.isARepeat() { self.ivars().set(tag); }
                        return true.into();
                    }
                    if let Some(editor) = editor {
                        // An accessory app may lack an Edit menu. Route these
                        // shortcuts only to the active native text responder.
                        // SAFETY: AppKit edit actions accept a nil sender.
                        unsafe {
                            match key.as_str() {
                                "a" => editor.selectAll(None),
                                "c" => editor.copy(None),
                                "x" if editor.isEditable() => editor.cut(None),
                                "v" if editor.isEditable() => editor.pasteAsPlainText(None),
                                _ => return msg_send![super(self), performKeyEquivalent: event],
                            }
                        }
                        return true.into();
                    }
                }
            }
            // SAFETY: forward all non-Nova shortcuts to NSPanel.
            unsafe {msg_send![super(self), performKeyEquivalent: event]}
        }

        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool { true }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool { false }
    }
);

#[derive(Default)]
struct Surface {
    spinner: Cell<Option<u8>>,
    reveal: Cell<Option<f64>>,
    action: Cell<usize>,
    edited: Cell<bool>,
    drag: Cell<Option<(NSPoint, NSPoint)>>,
    moved: Cell<bool>,
}

define_class!(
    // SAFETY: NSView's designated initializer is used. Target actions only
    // enqueue events; ticking the panel performs all controller mutations.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Surface]
    struct NovaLiveSurface;
    unsafe impl NSObjectProtocol for NovaLiveSurface {}
    unsafe impl NSControlTextEditingDelegate for NovaLiveSurface {
        // NSTextView handles IME candidates before forwarding editing commands.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        unsafe fn command(&self, _: &NSControl, _: &NSTextView, selector: Sel) -> bool {
            if selector == sel!(insertNewline:) {
                let repeated = self.window().and_then(|w| w.currentEvent()).is_some_and(|event|
                    event.r#type() == NSEventType::KeyDown && event.isARepeat());
                if !repeated { self.ivars().action.set(START); }
            } else if selector == sel!(cancelOperation:) {
                self.ivars().action.set(STOP);
            } else {
                return false.into();
            }
            true
        }

        #[unsafe(method(controlTextDidChange:))]
        fn changed(&self, _note: &NSNotification) {
            self.ivars().edited.set(true);
        }
    }
    unsafe impl NSTextFieldDelegate for NovaLiveSurface {}

    impl NovaLiveSurface {
        #[unsafe(method(drawRect:))]
        fn draw(&self, dirty: NSRect) {
            NSColor::clearColor().set();
            objc2_app_kit::NSRectFillUsingOperation(dirty, objc2_app_kit::NSCompositingOperation::Copy);
            if self.bounds().size.width <= ORB {
                draw_orb(0., 0., ORB);
            } else {
                draw_background(self.bounds(), self.ivars().reveal.get().unwrap_or(1.), self.ivars().spinner.get());
            }
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first(&self, _event: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(rightMouseDown:))]
        fn speak(&self, event: &NSEvent) {
            let p = event.locationInWindow();
            if p.y < BAR && p.x < BAR { self.ivars().action.set(DICTATE); }
        }

        #[unsafe(method(mouseDown:))]
        fn pressed(&self, _event: &NSEvent) {
            if let Some(win) = self.window() {
                self.ivars().drag.set(Some((NSEvent::mouseLocation(),win.frame().origin)));
                self.ivars().moved.set(false);
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, _event: &NSEvent) {
            if let (Some((mouse,origin)), Some(win)) = (self.ivars().drag.get(), self.window()) {
                let p = NSEvent::mouseLocation();
                let (dx,dy) = (p.x - mouse.x, p.y - mouse.y);
                if dx.hypot(dy) >= 3. || self.ivars().moved.get() {
                    self.ivars().moved.set(true);
                    win.setFrameOrigin(NSPoint::new(origin.x + dx, origin.y + dy));
                }
            }
        }

        #[unsafe(method(mouseUp:))]
        fn released(&self, event: &NSEvent) {
            let p = event.locationInWindow();
            if self.ivars().drag.take().is_some() && !self.ivars().moved.get() && p.y < BAR && p.x < BAR {
                self.ivars().action.set(FOLD);
            }
        }
    }
);

fn draw_background(bounds: NSRect, progress: f64, spinner: Option<u8>) {
    // Keep the text fully opaque while the app behind the pill remains visible.
    let pane = |frame, radius| {
        NSColor::windowBackgroundColor()
            .colorWithAlphaComponent(0.86)
            .set();
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(frame, radius, radius);
        path.fill();
        NSColor::separatorColor().set();
        path.setLineWidth(0.65);
        path.stroke();
    };
    let inset = (WIDTH - ORB) * (1. - progress);
    let h = ORB + (BAR - ORB) * progress;
    if progress > 0. {
        pane(rect(inset, BAR - h, WIDTH - inset, h), h / 2.);
    }
    let [x, _, side, _] = super::layout::layout(0, false).logo.map(f64::from);
    let size = ORB + (side - ORB) * progress;
    draw_orb(inset + x * progress, BAR - (h + size) * 0.5, size);
    if let Some(frame) = spinner {
        let k = side / f64::from(super::layout::ARTBOARD);
        NSColor::colorWithSRGBRed_green_blue_alpha(0.10, 0.78, 0.57, 1.).set();
        for (cx, cy, r) in super::activity::trail(frame) {
            NSBezierPath::bezierPathWithOvalInRect(rect(
                x + (cx - r) * k,
                (BAR + side) * 0.5 - (cy + r) * k,
                2. * r * k,
                2. * r * k,
            ))
            .fill();
        }
    }
    if bounds.size.height > BAR {
        pane(
            rect(0., BAR + GAP, WIDTH, bounds.size.height - BAR - GAP),
            18.,
        );
    }
}

fn draw_orb(left: f64, bottom: f64, size: f64) {
    let k = size / f64::from(super::layout::ARTBOARD);
    let point = |x, y| NSPoint::new(left + x * k, bottom + y * k);
    NSColor::colorWithSRGBRed_green_blue_alpha(0.04, 0.20, 0.19, 0.9).set();
    NSBezierPath::bezierPathWithOvalInRect(rect(left + k, bottom + k, 54. * k, 54. * k)).fill();
    NSColor::colorWithSRGBRed_green_blue_alpha(0.59, 1., 0.83, 1.).set();
    let star = NSBezierPath::bezierPath();
    star.moveToPoint(point(28., 45.));
    for (x, y) in [
        (32., 32.),
        (45., 28.),
        (32., 24.),
        (28., 11.),
        (24., 24.),
        (11., 28.),
        (24., 32.),
    ] {
        star.lineToPoint(point(x, y));
    }
    star.closePath();
    star.fill();
    NSBezierPath::bezierPathWithOvalInRect(rect(left + 36. * k, bottom + 36. * k, 5. * k, 5. * k))
        .fill();
}

fn reduced_motion() -> bool {
    let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
    // SAFETY: NSWorkspace exposes this read-only BOOL on every supported macOS.
    unsafe { msg_send![&*workspace, accessibilityDisplayShouldReduceMotion] }
}

pub(super) struct Panel {
    transition: Cell<Option<(Instant, f64)>>,
    reduced: Cell<bool>,
    window: Retained<NovaLivePanel>,
    surface: Retained<NovaLiveSurface>,
    input: Retained<NSTextField>,
    scroll: Retained<NSScrollView>,
    status: Retained<NSTextField>,
    message: Retained<NSTextView>,
    controls: RefCell<Controls>,
    voice: RefCell<Option<voice::Session>>,
}

impl Panel {
    pub(super) fn new(ui: Ui, mtm: MainThreadMarker) -> Result<Self> {
        let screen = NSScreen::mainScreen(mtm)
            .context("No display for Nova Live")?
            .visibleFrame();
        let frame = rect(
            screen.origin.x + screen.size.width - ORB - 28.,
            screen.origin.y + 64.,
            ORB,
            ORB,
        );
        // SAFETY: standard NSPanel initializer. Keep an owning reference until close.
        let allocated = NovaLivePanel::alloc(mtm).set_ivars(Cell::new(0));
        let window: Retained<NovaLivePanel> = unsafe {
            msg_send![super(allocated),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered, defer: false]
        };
        // SAFETY: Panel retains the native window.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str("Nova Live"));
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHidesOnDeactivate(false);
        window.setFloatingPanel(true);
        window.setLevel(NSFloatingWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let allocated = NovaLiveSurface::alloc(mtm).set_ivars(Surface::default());
        // SAFETY: designated NSView initializer.
        let surface: Retained<NovaLiveSurface> =
            unsafe { msg_send![super(allocated), initWithFrame: rect(0.,0.,ORB,ORB)] };
        window.setContentView(Some(&surface));
        surface.setToolTip(Some(&NSString::from_str(tr(
            "Click to toggle · drag to move · right-click to speak and send",
            "点击收起或展开，拖动移动，右键说话并发送",
        ))));
        let input = NSTextField::textFieldWithString(&NSString::from_str(""), mtm);
        let [x, y, w, h] = super::layout::layout(0, false).input.map(f64::from);
        input.setFrame(rect(x, BAR - y - h, w, h));
        input.setFont(Some(&NSFont::systemFontOfSize(17.)));
        input.setUsesSingleLineMode(true);
        input.setBezeled(false);
        input.setDrawsBackground(false);
        input.setBordered(false);
        input.setFocusRingType(objc2_app_kit::NSFocusRingType::None);
        input.setPlaceholderString(Some(&NSString::from_str(tr(
            "Ask Nova · ⌘D to speak and send",
            "问我，或按 ⌘D 说话并发送",
        ))));
        input.setHidden(true);
        // SAFETY: surface is retained until the delegate has been detached.
        unsafe { input.setDelegate(Some(ProtocolObject::from_ref(&*surface))) }
        surface.addSubview(&input);
        let status = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        status.setFont(Some(&NSFont::systemFontOfSize(13.)));
        status.setFrame(rect(17., BAR + GAP + 9., WIDTH - 34., 21.));
        status.setHidden(true);
        surface.addSubview(&status);
        let scroll = NSTextView::scrollableTextView(mtm);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setHidden(true);
        let message = scroll
            .documentView()
            .and_then(|v| v.downcast::<NSTextView>().ok())
            .context("Cannot initialize Nova Live output")?;
        message.setEditable(false);
        message.setSelectable(true);
        message.setFont(Some(&NSFont::systemFontOfSize(16.)));
        message.setDrawsBackground(false);
        message.setTextContainerInset(NSSize::new(0., 0.));
        surface.addSubview(&scroll);
        let this = Self {
            transition: Cell::new(None),
            reduced: Cell::new(reduced_motion()),
            window,
            surface,
            input,
            scroll,
            status,
            message,
            controls: RefCell::new(Controls::new(ui)),
            voice: RefCell::new(None),
        };
        this.window.orderFrontRegardless();
        Ok(this)
    }

    fn resize(&self, w: f64, h: f64) {
        let old = self.window.frame();
        if old.size.width == w && old.size.height == h {
            return;
        }
        let mut x = old.origin.x + old.size.width - w;
        let mut y = old.origin.y + old.size.height.min(BAR) - h.min(BAR);
        if let Some(screen) = self.window.screen() {
            let f = screen.visibleFrame();
            x = x.min(f.origin.x + f.size.width - w).max(f.origin.x);
            y = y.min(f.origin.y + f.size.height - h).max(f.origin.y);
        }
        self.window.setFrame_display(rect(x, y, w, h), false);
        self.surface.setNeedsDisplay(true);
        self.window.invalidateShadow();
    }

    fn settings(&self) {
        if self.voice.borrow_mut().take().is_some() {
            self.controls.borrow_mut().view.message.clear();
            self.render();
        }
        self.controls.borrow().settings();
    }

    fn hide(&self) {
        // Never let pending approvals or queued input survive a deliberate hide.
        self.voice.borrow_mut().take();
        self.controls.borrow_mut().stop();
        self.surface.ivars().action.take();
        self.window.ivars().take();
        if !self.input.isHidden() {
            self.toggle();
        }
        self.finish_transition();
        self.window.orderOut(None);
    }

    fn toggle(&self) {
        let opening = self.input.isHidden();
        self.reduced.set(reduced_motion());
        let surface = self.surface.ivars();
        let from = surface
            .reveal
            .get()
            .unwrap_or(if opening { 0. } else { 1. });
        surface.spinner.set(None);
        if !self.reduced.get() {
            surface.reveal.set(Some(from));
            self.input.setAlphaValue(0.);
        }
        if opening {
            self.controls.borrow_mut().capture_target(true);
            self.input.setHidden(false);
            self.render();
            self.window.makeKeyAndOrderFront(None);
            self.window.makeFirstResponder(Some(&self.input));
        } else {
            self.window.makeFirstResponder(None);
            self.window.resignKeyWindow();
            self.input.setHidden(true);
            self.scroll.setHidden(true);
            self.status.setHidden(true);
            self.controls.borrow_mut().view.message.clear();
            self.resize(WIDTH, BAR);
        }
        if self.reduced.get() {
            self.finish_transition();
        } else {
            // Start after window selection and focus acquisition. Neither
            // operation should consume any of the reveal's frame budget.
            self.transition.set(Some((Instant::now(), from)));
        }
    }

    fn finish_transition(&self) {
        self.transition.set(None);
        self.surface.ivars().reveal.set(None);
        self.input.setAlphaValue(1.);
        if self.input.isHidden() {
            self.resize(ORB, ORB);
        }
        self.surface.setNeedsDisplay(true);
    }

    fn animate(&self) {
        let surface = self.surface.ivars();
        if let Some((start, from)) = self.transition.get() {
            let opening = !self.input.isHidden();
            let t = (start.elapsed().as_secs_f64() / 0.18).min(1.);
            if t >= 1. || self.controls.borrow().view.running() {
                self.finish_transition();
            } else {
                let end = if opening { 1. } else { 0. };
                let progress = from + (end - from) * (1. - (1. - t).powi(3));
                surface.reveal.set(Some(progress));
                self.input.setAlphaValue(((progress - 0.8) * 5.).max(0.));
                self.surface.setNeedsDisplay(true);
                return;
            }
        }
        if self.input.isHidden() {
            return;
        }
        let next = self.controls.borrow().spinner(self.reduced.get());
        if surface.spinner.replace(next) != next {
            // Leave the native field, caption, selection and shadow untouched.
            self.surface.setNeedsDisplayInRect(rect(4., 4., 40., 40.));
        }
    }

    fn render(&self) {
        if self.input.isHidden() {
            return;
        }
        let controls = self.controls.borrow();
        let v = &controls.view;
        let lines = caption_lines(v);
        let layout = super::layout::layout(lines, v.approval.is_some());
        let height = BAR + f64::from(layout.caption);
        self.resize(WIDTH, height);
        self.status.setHidden(v.approval.is_none());
        self.status.setStringValue(&NSString::from_str(tr(
            "Awaiting approval     ⌘↩ Approve once     Esc Stop",
            "等待确认     ⌘↩ 确认这一步     Esc 停止",
        )));
        self.scroll.setHidden(lines == 0);
        if lines > 0 {
            let [x, y, w, h] = layout.reply.map(f64::from);
            self.scroll.setFrame(rect(x, height - y - h, w, h));
            self.message.setString(&NSString::from_str(&v.message));
            let cursor = if v.approval.is_some() {
                0
            } else {
                v.message.encode_utf16().count()
            };
            self.message.scrollRangeToVisible(NSRange::new(cursor, 0));
        }
    }

    pub(super) fn tick(&self) -> bool {
        let mut action = self.surface.ivars().action.take();
        let shortcut = self.window.ivars().take();
        if shortcut != 0 {
            action = shortcut;
        }
        if action == QUIT {
            return false;
        }
        if action == SETTINGS {
            self.settings();
            return true;
        }
        let mut controls = self.controls.borrow_mut();
        if self.input.isHidden() || !self.window.isKeyWindow() {
            controls.capture_target(false);
        }
        let changed = self.surface.ivars().edited.take();
        let edited = changed && controls.view.running();
        let mut speaking = self.voice.borrow_mut();
        if action == DICTATE && speaking.is_none() && !controls.view.running() && !changed {
            drop(controls);
            if self.input.isHidden() {
                self.toggle();
            } else {
                self.window.makeKeyAndOrderFront(None);
                self.window.makeFirstResponder(Some(&self.input));
            }
            self.finish_transition();
            *speaking = Some(voice::Session::new(self.window.mtm()));
            controls = self.controls.borrow_mut();
            action = 0;
        }
        if let Some(session) = speaking.as_ref() {
            // Never send the previous contents of the field while listening.
            if changed || matches!(action, STOP | FOLD) || !self.window.isKeyWindow() {
                speaking.take();
                controls.view.message.clear();
                drop(controls);
                if action == FOLD {
                    self.toggle();
                } else {
                    self.render();
                }
                return true;
            }
            if matches!(action, DICTATE | START) {
                session.finish();
            }
            match session.poll() {
                None => return true,
                Some(voice::Event::Progress(text)) => controls.view.message = text,
                Some(voice::Event::Failed(text)) => {
                    speaking.take();
                    controls.view.message = text;
                }
                Some(voice::Event::Final(text)) => {
                    speaking.take();
                    self.window.makeFirstResponder(None);
                    self.input.setStringValue(&NSString::from_str(&text));
                    self.window.makeFirstResponder(Some(&self.input));
                    controls.action(START, text);
                }
            }
            drop(controls);
            self.render();
            self.animate();
            return true;
        }
        if edited {
            controls.stop();
        }
        if matches!(action, FOLD | STOP) {
            if controls.view.running() {
                controls.stop();
            } else {
                drop(controls);
                self.toggle();
                return true;
            }
        } else if action != 0 && !edited && !self.input.isHidden() {
            let text = self
                .input
                .currentEditor()
                .map(|v| v.string())
                .unwrap_or_else(|| self.input.stringValue());
            controls.action(action, text.to_string());
        }
        let refresh = controls.update() || edited || action != 0;
        drop(controls);
        if refresh {
            self.render();
        }
        self.animate();
        true
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.voice.get_mut().take();
        self.controls.get_mut().stop();
        // SAFETY: disconnect the delegates while the view hierarchy is live.
        unsafe {
            self.input.setDelegate(None);
        }
        self.window.close();
    }
}

pub(super) fn run(ui: Ui) -> Result<()> {
    use nova::platform::mac::{cursor_overlay::CursorOverlay, event_loop::pump_application};
    let mtm = MainThreadMarker::new().context("Nova Live needs the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let cursor = CursorOverlay::new(mtm);
    let panel = Panel::new(ui, mtm)?;
    let mut menu = menu::Menu::new(mtm);
    while objc2::rc::autoreleasepool(|_| {
        pump_application(&app);
        cursor.tick();
        menu.tick(&panel)
    }) {}
    cursor.stop();
    Ok(())
}
