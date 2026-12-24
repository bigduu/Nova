//! GTK owns the editor, input method, and native move gesture. NSH supplies
//! the same bounded layout as the other hosts. Only the main thread touches GTK.
mod placement;

use super::{
    controls::{caption_lines, Controls, APPROVE, FOLD, QUIT, START, STOP},
    layout::{layout, ARTBOARD, BAR, GAP, ORB, WIDTH},
    tr, Ui,
};
use anyhow::{Context, Result};
use gtk4::{self as gtk, gdk, glib, prelude::*, Orientation};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

const STYLE: &str = "
window.nova { background: transparent; box-shadow: none; border: none; }
.nova .bubble, .nova .bar { background: rgba(26,32,38,0.92); color: white; }
.nova .bubble { border-radius: 15px; font-size: 15px; }
.nova .bar { border-radius: 24px; }
.nova .bar.folded { background: transparent; }
.nova .bar:focus-within { box-shadow: inset 0 0 0 1px rgba(150,255,212,0.34); }
.nova entry { color: white; background: transparent; box-shadow: none;
              border: none; outline: none; padding: 0; min-height: 0; font-size: 16px; }
.nova entry placeholder { color: #c0c8cc; }
.nova .allow { color: #10332f; background: #96ffd4; border-radius: 14px; }
";

struct Panel {
    controls: RefCell<Controls>,
    folded: Cell<bool>,
    window: gtk::Window,
    bar: gtk::Box,
    logo: gtk::DrawingArea,
    spinner: Rc<Cell<Option<u8>>>,
    input: gtk::Entry,
    answer: gtk::Label,
    scroll: gtk::ScrolledWindow,
    bubble: gtk::Box,
    approve: gtk::Button,
    menu: gtk::Popover,
}

impl Panel {
    fn new(ui: Ui) -> Rc<Self> {
        let window = gtk::Window::builder()
            .title("Nova Live")
            .decorated(false)
            .resizable(false)
            .css_classes(["nova"])
            .build();
        let style = gtk::CssProvider::new();
        style.load_from_string(STYLE);
        gtk::style_context_add_provider_for_display(
            &WidgetExt::display(&window),
            &style,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let column = gtk::Box::new(Orientation::Vertical, GAP);
        window.set_child(Some(&column));

        let bubble = gtk::Box::new(Orientation::Vertical, 0);
        bubble.add_css_class("bubble");
        let answer = gtk::Label::builder()
            .wrap(true)
            .max_width_chars(48)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .xalign(0.)
            .yalign(0.)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&answer)
            .build();
        let [x, y, width, _] = layout(1, false).reply;
        scroll.set_margin_top(y);
        scroll.set_margin_bottom(y);
        scroll.set_margin_start(x);
        scroll.set_margin_end(WIDTH - width - x);
        bubble.append(&scroll);
        let approve = gtk::Button::with_label(tr(
            "Approve once  ·  Ctrl+Enter",
            "确认这一步  ·  Ctrl+Enter",
        ));
        approve.add_css_class("allow");
        approve.set_margin_start(x);
        approve.set_margin_end(x);
        approve.set_margin_bottom(10);
        approve.set_focus_on_click(false);
        bubble.append(&approve);
        column.append(&bubble);

        let l = layout(0, false);
        let bar = gtk::Box::new(Orientation::Horizontal, 0);
        bar.add_css_class("bar");
        let logo = gtk::DrawingArea::new();
        let spinner = Rc::new(Cell::new(None));
        let frame = spinner.clone();
        logo.set_draw_func(move |_, ctx, w, h| draw_logo(frame.get(), ctx, w, h));
        logo.set_cursor_from_name(Some("grab"));
        logo.set_tooltip_text(Some(tr(
            "Click to toggle or stop · Drag to move · Right-click for settings",
            "点击展开、收起或停止 · 拖动移动 · 右键打开设置",
        )));
        bar.append(&logo);
        let input = gtk::Entry::builder()
            .placeholder_text(tr("Ask Nova", "问问 Nova"))
            .hexpand(true)
            .max_length(4096)
            .build();
        input.set_margin_start(l.input[0] - BAR);
        input.set_margin_end(WIDTH - l.input[0] - l.input[2]);
        bar.append(&input);
        column.append(&bar);

        let menu = gtk::Popover::new();
        menu.set_parent(&logo);
        let panel = Rc::new(Self {
            controls: RefCell::new(Controls::new(ui)),
            folded: Cell::new(true),
            window,
            bar,
            logo,
            spinner,
            input,
            answer,
            scroll,
            bubble,
            approve,
            menu,
        });
        panel.connect_events();
        panel.render();
        panel
    }

    fn action(&self, tag: usize) {
        if tag == QUIT {
            self.window.close();
            return;
        }
        let mut controls = self.controls.borrow_mut();
        let opening = tag == FOLD && self.folded.get();
        if tag == FOLD && !controls.view.running() {
            if opening {
                controls.capture_target(true);
            } else {
                controls.view.message.clear();
            }
            self.folded.set(!opening);
        } else if tag == FOLD || tag == STOP {
            controls.stop();
        } else if !self.folded.get() {
            controls.action(tag, self.input.text().to_string());
        }
        drop(controls);
        self.render();
        if opening {
            self.window.present();
            self.input.grab_focus();
            self.input.select_region(0, -1);
        }
    }

    fn animate(&self) {
        let controls = self.controls.borrow();
        let frame = if !self.folded.get() && controls.view.loading() {
            controls.spinner(!self.window.settings().is_gtk_enable_animations())
        } else {
            None
        };
        if self.spinner.replace(frame) != frame {
            self.logo.queue_draw();
        }
    }

    fn render(&self) {
        self.animate();
        let folded = self.folded.get();
        let view = self.controls.borrow().view.clone();
        let lines = caption_lines(&view);
        let l = layout(lines, false);
        let side = if folded { ORB } else { BAR };
        self.logo.set_size_request(side, side);
        self.bar
            .set_size_request(if folded { ORB } else { WIDTH }, side);
        if folded {
            self.bar.add_css_class("folded");
        } else {
            self.bar.remove_css_class("folded");
        }
        self.input.set_visible(!folded);
        self.approve.set_visible(view.approval.is_some());
        self.bubble.set_visible(!folded && lines > 0);
        if lines > 0 {
            // Some GTK themes reserve two lines for the scrollbar thumb.
            let vertical = if lines == 1 {
                gtk::PolicyType::External
            } else {
                gtk::PolicyType::Automatic
            };
            self.scroll.set_policy(gtk::PolicyType::Never, vertical);
            self.scroll.set_min_content_height(l.reply[3]);
        }
        // GTK label strings must be NUL-free even for untrusted model output.
        self.answer.set_text(&view.message.replace('\0', "�"));
        self.window.set_default_size(
            if folded { ORB } else { WIDTH },
            if folded { ORB } else { BAR + l.caption },
        );
    }

    fn connect_events(self: &Rc<Self>) {
        let panel = self;
        // A Wayland focus lookup involves AT-SPI. Only sample on approach,
        // off the GTK thread, while the previous app still has focus.
        if nova::platform::linux::is_wayland() {
            let motion = gtk::EventControllerMotion::new();
            motion.connect_enter(glib::clone!(
                #[weak]
                panel,
                move |_, _, _| {
                    if !panel.window.is_active() {
                        panel.controls.borrow_mut().sample_wayland_window();
                    }
                }
            ));
            self.window.add_controller(motion);
        }
        self.input.connect_activate(glib::clone!(
            #[weak]
            panel,
            move |_| panel.action(START)
        ));
        self.input.connect_changed(glib::clone!(
            #[weak]
            panel,
            move |_| {
                if panel.controls.borrow().view.running() {
                    panel.action(STOP);
                }
            }
        ));
        self.approve.connect_clicked(glib::clone!(
            #[weak]
            panel,
            move |_| panel.action(APPROVE)
        ));

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let held = Rc::new(Cell::new(None));
        keys.connect_key_pressed(glib::clone!(
            #[weak]
            panel,
            #[strong]
            held,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, code, mods| {
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                match key {
                    gdk::Key::Escape if panel.menu.is_visible() => panel.menu.popdown(),
                    gdk::Key::Escape if !panel.folded.get() => panel.action(FOLD),
                    gdk::Key::comma if ctrl => panel.controls.borrow().settings(),
                    gdk::Key::q if ctrl => panel.action(QUIT),
                    // Consume repeats, including repeated Return after Ctrl was
                    // released. Let GTK deliver the first plain Return to the IME.
                    gdk::Key::Return | gdk::Key::KP_Enter => match (held.replace(Some(code)), ctrl)
                    {
                        (None, true) => panel.action(APPROVE),
                        (None, false) => return glib::Propagation::Proceed,
                        _ => (),
                    },
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        ));
        // The approved app can receive the key-up after taking focus.
        self.window.connect_is_active_notify(glib::clone!(
            #[strong]
            held,
            move |window| {
                if !window.is_active() {
                    held.set(None);
                }
            }
        ));
        keys.connect_key_released(move |_, _, code, _| {
            if held.get() == Some(code) {
                held.set(None);
            }
        });
        self.window.add_controller(keys);

        let actions = gtk::Box::new(Orientation::Vertical, 2);
        let settings = gtk::Button::with_label(tr("Models & Connections", "模型与连接"));
        let quit = gtk::Button::with_label(tr("Quit Nova Live", "退出 Nova Live"));
        settings.connect_clicked(glib::clone!(
            #[weak]
            panel,
            move |_| {
                panel.menu.popdown();
                panel.controls.borrow().settings();
            }
        ));
        quit.connect_clicked(glib::clone!(
            #[weak]
            panel,
            move |_| panel.action(QUIT)
        ));
        actions.append(&settings);
        actions.append(&quit);
        self.menu.set_child(Some(&actions));
        let right = gtk::GestureClick::new();
        right.set_button(gdk::BUTTON_SECONDARY);
        right.connect_pressed(glib::clone!(
            #[weak]
            panel,
            move |_, _, _, _| panel.menu.popup()
        ));
        self.logo.add_controller(right);

        // Wait for a genuine drag before handing the pointer to the compositor.
        // A plain click toggles the editor without a spurious move.
        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let moved = Rc::new(Cell::new(false));
        drag.connect_drag_begin(glib::clone!(
            #[strong]
            moved,
            move |_, _, _| moved.set(false)
        ));
        drag.connect_drag_update(glib::clone!(
            #[strong]
            moved,
            move |gesture, dx, dy| {
                if dx.hypot(dy) < 5. || moved.replace(true) {
                    return;
                }
                let Some(event) = gesture.current_event() else {
                    return;
                };
                let Some(surface) = event.surface().and_downcast::<gdk::Toplevel>() else {
                    return;
                };
                let (Some(device), Some((x, y))) = (event.device(), event.position()) else {
                    return;
                };
                surface.begin_move(&device, gdk::BUTTON_PRIMARY as i32, x, y, event.time());
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak]
            panel,
            move |_, dx, dy| {
                if !moved.get() && dx.hypot(dy) < 5. {
                    panel.action(FOLD);
                }
            }
        ));
        self.logo.add_controller(drag);
        self.window.connect_map(|window| {
            if let Some(surface) = window.surface().and_downcast::<gdk4_x11::X11Surface>() {
                surface.set_skip_taskbar_hint(true);
                surface.set_skip_pager_hint(true);
                if let Err(error) = placement::attach(&surface) {
                    tracing::warn!(%error, "Cannot request a floating X11 window");
                }
            }
        });
    }
}

fn draw_logo(frame: Option<u8>, context: &gtk::cairo::Context, w: i32, h: i32) {
    let [x, y, side, _] = layout(0, false).logo;
    let size = if w == ORB { w } else { side };
    if w != ORB {
        context.translate(x.into(), y.into());
    }
    let scale = f64::from(size.min(h)) / f64::from(ARTBOARD);
    context.scale(scale, scale);
    context.set_source_rgba(0.04, 0.2, 0.19, 0.94);
    context.arc(28., 28., 28., 0., std::f64::consts::TAU);
    let _ = context.fill();
    context.set_source_rgb(0.59, 1., 0.83);
    context.move_to(28., 11.);
    for (x, y) in [
        (32., 24.),
        (45., 28.),
        (32., 32.),
        (28., 45.),
        (24., 32.),
        (11., 28.),
        (24., 24.),
    ] {
        context.line_to(x, y);
    }
    context.close_path();
    let _ = context.fill();
    context.arc(38.5, 17.5, 2.5, 0., std::f64::consts::TAU);
    let _ = context.fill();
    if let Some(frame) = frame {
        for (x, y, r) in super::activity::trail(frame) {
            context.arc(x, y, r, 0., std::f64::consts::TAU);
            let _ = context.fill();
        }
    }
}

pub(super) fn run(ui: Ui) -> Result<()> {
    gtk::init().context("Nova Live requires a working GTK display")?;
    let event_loop = glib::MainLoop::new(None, false);
    let panel = Panel::new(ui);
    panel.controls.borrow_mut().capture_target(true);
    panel.window.connect_close_request(glib::clone!(
        #[strong]
        event_loop,
        move |_| {
            event_loop.quit();
            glib::Propagation::Stop
        }
    ));
    let timer = glib::timeout_add_local(
        Duration::from_millis(40),
        glib::clone!(
            #[strong]
            panel,
            move || {
                let mut controls = panel.controls.borrow_mut();
                if !panel.window.is_active() {
                    controls.capture_target(false);
                }
                let refresh = controls.update();
                drop(controls);
                if refresh {
                    panel.render();
                } else {
                    panel.animate();
                }
                glib::ControlFlow::Continue
            }
        ),
    );
    panel.window.set_visible(true);
    event_loop.run();
    timer.remove();
    panel.controls.borrow_mut().stop();
    panel.menu.unparent();
    panel.window.destroy();
    Ok(())
}
