use nsh_core::prelude::*;

pub(super) fn tr(zh: bool, cn: &'static str, en: &'static str) -> &'static str {
    if zh {
        cn
    } else {
        en
    }
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub bg: u32,
    pub ink: u32,
    pub muted: u32,
    pub line: u32,
    pub card: u32,
    pub accent: u32,
    pub faint: u32,
    pub warn: u32,
    pub danger: u32,
}
impl Palette {
    pub fn get() -> Self {
        if dark() {
            Self {
                bg: 0x111917,
                ink: 0xe8f3ef,
                muted: 0xadbfba,
                line: 0x33403d,
                card: 0x1b2522,
                accent: 0x8ee9c6,
                faint: 0x204337,
                warn: 0x52342b,
                danger: 0xffc5ae,
            }
        } else {
            Self {
                bg: 0xf5f8f7,
                ink: 0x152b25,
                muted: 0x5c716a,
                line: 0xdce6e1,
                card: 0xffffff,
                accent: 0x00654e,
                faint: 0xe6f6ee,
                warn: 0xfff1e8,
                danger: 0x9b3820,
            }
        }
    }
}
pub(super) fn row() -> View {
    view().flex_row().items_center()
}
pub(super) fn label(s: impl Into<String>, size: f32, color: u32) -> Text {
    text(s.into()).text_size(px(size)).text_color(rgb(color))
}
pub(super) fn bold(s: impl Into<String>, size: f32, color: u32) -> Text {
    label(s, size, color).font_weight(FontWeight::SEMIBOLD)
}

#[derive(Clone, Copy)]
pub(super) enum Tone {
    Quiet,
    Soft,
    Primary,
    Light,
    Glass,
}
pub(super) fn button(s: impl Into<String>, tone: Tone, pressed: impl Fn() + 'static) -> View {
    let name = s.into();
    let p = Palette::get();
    let (bg, fg, hover) = match tone {
        Tone::Quiet => (p.card, p.muted, p.bg),
        Tone::Soft => (p.faint, p.accent, if dark() { 0x295f48 } else { 0xd4ede1 }),
        Tone::Light => (0xb7f5dc, 0x103930, 0xe1ffed),
        Tone::Glass => (0x24534c, 0xffffff, 0x35675d),
        Tone::Primary => (0x106652, 0xffffff, 0x0a5143),
    };
    row()
        .h(px(34.))
        .px(px(14.))
        .rounded(px(9.))
        .justify_center()
        .accessible(true)
        .role(AccessibilityRole::Button)
        .label(name.clone())
        .focusable(true)
        .cursor_pointer()
        .bg(rgb(bg))
        .hover(move |s| s.bg(rgb(hover)))
        .focus_visible(|s| s.border_1().border_color(rgb(0x339f89)))
        .disabled_style(|s| s.opacity(0.52))
        .on_press(pressed)
        .child(bold(name, 13., fg))
}

pub(super) fn chip(s: impl Into<String>, bg: u32, fg: u32) -> View {
    row()
        .gap(px(6.))
        .px(px(10.))
        .h(px(25.))
        .rounded(px(14.))
        .bg(rgb(bg))
        .child(view().w(px(6.)).h(px(6.)).rounded_full().bg(rgb(fg)))
        .child(bold(s, 12., fg))
}

fn sparkle(p: Painter, x: f32, y: f32, r: f32) -> Painter {
    let mid = point(px(x), px(y));
    p.begin_path()
        .move_to(px(x), px(y - r))
        .quadratic_curve_to(mid, point(px(x + r), px(y)))
        .quadratic_curve_to(mid, point(px(x), px(y + r)))
        .quadratic_curve_to(mid, point(px(x - r), px(y)))
        .quadratic_curve_to(mid, point(px(x), px(y - r)))
        .fill_style(rgb(0xb4ffdd))
        .fill()
}
pub(super) fn logo() -> View {
    let p = sparkle(sparkle(Painter::new(), 15., 17., 13.), 25., 7., 4.);
    view()
        .w(px(33.))
        .h(px(33.))
        .rounded(px(10.))
        .bg(rgb(0x0b3832))
        .child(canvas(p).size_full())
}
pub(super) fn waves() -> CanvasView {
    let mut p = Painter::new().line_width(px(0.85));
    let pt = |x, y| point(px(x), px(y));
    for i in 0..35 {
        let a = i as f32 / 34.;
        p = p
            .begin_path()
            .move_to(px(0.), px(220. + a * 38.))
            .bezier_curve_to(
                pt(80., 200. - a * 135.),
                pt(120., 20. + a * 145.),
                pt(216., 86. + a * 43.),
            )
            .bezier_curve_to(
                pt(312., 152. - a * 58.),
                pt(349., 190. - a * 162.),
                pt(420., 95. - a * 150.),
            )
            .stroke_style(rgba(0x88dfc635 + i * 2))
            .stroke();
    }
    for (x, y, r) in [
        (220., 78., 16.),
        (315., 45., 5.),
        (165., 150., 6.),
        (360., 130., 3.),
    ] {
        p = sparkle(p, x, y, r);
    }
    canvas(p)
        .absolute()
        .w(px(400.))
        .h(px(210.))
        .top(px(0.))
        .right(px(0.))
}

pub(super) fn model_icon(id: &str, fg: u32) -> CanvasView {
    // One coordinate space for the four native vector marks.
    let paths: &[&[(u8, u8)]] = match id {
        "dexter" => &[
            &[(2, 8), (2, 3), (8, 3)],
            &[(18, 3), (24, 3), (24, 8)],
            &[(2, 18), (2, 23), (8, 23)],
            &[(24, 18), (24, 23), (18, 23)],
            &[(9, 9), (20, 13), (15, 15), (13, 20), (9, 9)],
        ],
        "vlx" => &[
            &[(2, 8), (13, 2), (24, 8), (13, 14), (2, 8)],
            &[(2, 13), (13, 19), (24, 13)],
            &[(2, 18), (13, 24), (24, 18)],
        ],
        "qwen" => &[
            &[
                (13, 2),
                (23, 7),
                (23, 19),
                (13, 24),
                (3, 19),
                (3, 7),
                (13, 2),
            ],
            &[(3, 7), (13, 13), (23, 7)],
            &[(13, 13), (13, 24)],
            &[(8, 5), (18, 10), (18, 15)],
        ],
        _ => &[
            &[(3, 11), (3, 15)],
            &[(7, 6), (7, 20)],
            &[(11, 2), (11, 24)],
            &[(15, 8), (15, 18)],
            &[(19, 5), (19, 21)],
            &[(23, 11), (23, 15)],
        ],
    };
    let mut lines = Painter::new().line_width(px(1.8)).stroke_style(rgb(fg));
    for path in paths {
        let (x, y) = path[0];
        lines = lines.begin_path().move_to(px(x.into()), px(y.into()));
        for &(x, y) in &path[1..] {
            lines = lines.line_to(px(x.into()), px(y.into()));
        }
        lines = lines.stroke();
    }
    canvas(lines).w(px(26.)).h(px(26.))
}
