//! NSH owns the shared view tree in logical points. Native hosts retain their
//! field editors, accessibility, window stacking and drag capture.
use nsh_core::{
    geometry::{px, size},
    ApproxTextEngine, Core, NodeId, Op, Style, StylePatch,
    StyleValue::{self, Number, Str},
    Tag, ROOT_ID,
};
use std::sync::OnceLock;

pub(super) const WIDTH: i32 = 440;
pub(super) const ORB: i32 = 36;
// The star and satellite use a fixed 56-unit drawing grid at every display size.
pub(super) const ARTBOARD: i32 = 56;
pub(super) const BAR: i32 = 48;
pub(super) const GAP: i32 = 8;
const MAX_LINES: usize = 6; // five answer lines plus the Windows approval hint

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub input: [i32; 4],
    pub reply: [i32; 4],
    pub logo: [i32; 4],
    pub caption: i32,
}

// A streamed answer frequently changes text without changing its dimensions.
// Only the bounded shape is cached, never the user's question or the reply.
pub(super) fn layout(lines: usize, separate_hint: bool) -> &'static Layout {
    static CACHE: [[OnceLock<Layout>; MAX_LINES + 1]; 2] =
        [const { [const { OnceLock::new() }; MAX_LINES + 1] }; 2];
    let lines = lines.min(MAX_LINES);
    CACHE[separate_hint as usize][lines].get_or_init(|| build(lines, separate_hint))
}

fn build(lines: usize, separate_hint: bool) -> Layout {
    const REPLY: NodeId = 2;
    const ROW: NodeId = 3;
    const LOGO: NodeId = 4;
    const FIELD: NodeId = 5;
    let mut core = Core::new(ApproxTextEngine, size(px(WIDTH as f32), px(320.)));
    let mut child = |id, parent, tag, props: &[(&str, StyleValue<'_>)]| {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(key, value) in props {
            patch
                .set(&mut style, key, value)
                .expect("static Nova style");
        }
        for op in [
            Op::Create { id, tag },
            Op::SetStyle { id, style, patch },
            Op::Insert {
                parent,
                child: id,
                before: None,
            },
        ] {
            core.apply(op).expect("static Nova tree");
        }
    };
    if lines > 0 {
        child(
            REPLY,
            ROOT_ID,
            Tag::Scroll,
            &[
                ("height", Number(24. * lines as f32)),
                ("marginHorizontal", Number(14.)),
                ("marginTop", Number(13.)),
                (
                    "marginBottom",
                    Number((GAP + if separate_hint { 39 } else { 13 }) as f32),
                ),
            ],
        );
    }
    child(
        ROW,
        ROOT_ID,
        Tag::View,
        &[
            ("height", Number(BAR as f32)),
            ("flexDirection", Str("row")),
            ("alignItems", Str("center")),
            ("paddingLeft", Number(10.)),
            ("paddingRight", Number(20.)),
            ("gap", Number(11.)),
        ],
    );
    child(
        LOGO,
        ROW,
        Tag::View,
        &[("width", Number(28.)), ("height", Number(28.))],
    );
    child(
        FIELD,
        ROW,
        Tag::Input,
        &[("flex", Number(1.)), ("height", Number(24.))],
    );
    core.commit();
    let frame = |id| {
        let m = core.measure(id).expect("mounted Nova view");
        [
            m.page.x.0,
            m.page.y.0,
            m.frame.size.width.0,
            m.frame.size.height.0,
        ]
        .map(|v| v.round() as i32)
    };
    Layout {
        input: frame(FIELD),
        reply: if lines == 0 { [0; 4] } else { frame(REPLY) },
        logo: frame(LOGO),
        caption: frame(ROW)[1],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_and_logo_stay_fixed_as_the_caption_grows() {
        let idle = layout(0, false);
        assert_eq!(idle.input, [49, 12, 371, 24]);
        assert_eq!(idle.logo, [10, 10, 28, 28]);
        assert_eq!(idle.caption, 0);
        for n in 1..=6 {
            for hint in [false, true] {
                let l = layout(n, hint);
                assert_eq!(l.input[1] - l.caption, 12);
                assert_eq!(l.logo[1] - l.caption, 10);
                assert_eq!(l.reply, [14, 13, 412, 24 * n as i32]);
                assert_eq!(l.caption - l.reply[3], if hint { 60 } else { 34 });
            }
        }
        assert!(std::ptr::eq(layout(6, false), layout(100, false)));
    }
}
