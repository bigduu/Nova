//! Match rendered text in a bounded region. Do not rank duplicate targets by
//! confidence: identical labels can represent different actions.
use super::OcrParams;
use crate::platform::OcrLine;

pub(super) fn valid(s: &str) -> bool {
    !s.trim().is_empty()
        && s == s.trim()
        && s.chars().count() <= 160
        && !s.chars().any(char::is_control)
}

pub(super) fn validate(p: &OcrParams) -> Result<(), &'static str> {
    if p.locate.is_none() && p.below.is_none() {
        return Ok(());
    }
    if !p.window.as_deref().is_some_and(valid)
        || !p.locate.as_deref().is_some_and(valid)
        || p.below.as_deref().is_some_and(|s| !valid(s))
    {
        return Err(
            "locate requires a named window and nonempty exact text, below requires locate",
        );
    }
    Ok(())
}

pub(super) fn unique<'a>(
    lines: &'a [OcrLine],
    text: &str,
    below: Option<&str>,
    size: (u32, u32),
    accept: impl Fn((f64, f64)) -> bool,
) -> Result<&'a OcrLine, &'static str> {
    let find = |name: &str, anchor: Option<(f64, f64)>| {
        let mut matches = lines.iter().filter(|line| {
            let (x, y) = line.center;
            line.text.trim() == name
                && (0.0..f64::from(size.0)).contains(&x)
                && (0.0..f64::from(size.1)).contains(&y)
                && accept((x, y))
                && anchor.is_none_or(|(ax, ay)| {
                    // Bound a column by the halfway points to its peers, not by
                    // a percentage of the whole screen. Blank margins add no evidence.
                    let dx = (x - ax).abs();
                    y > ay
                        && dx <= 64.
                        && !lines.iter().any(|peer| {
                            let (px, py) = peer.center;
                            (py - ay).abs() <= 12. && (px - ax).abs() > 1. && (px - x).abs() <= dx
                        })
                })
        });
        let line = matches.next().ok_or("rendered text not found")?;
        if matches.next().is_some() {
            return Err("ambiguous rendered text");
        }
        if !(0.5..=1.).contains(&line.confidence) {
            return Err("low confidence rendered text");
        }
        Ok(line)
    };
    let anchor = below.map(|s| find(s, None).map(|l| l.center)).transpose()?;
    find(text, anchor)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(name: &str, x: f64, y: f64) -> OcrLine {
        OcrLine {
            text: name.into(),
            center: (x, y),
            confidence: 0.9,
        }
    }
    #[test]
    fn rendered_labels_require_unique_column_and_heading() {
        let mut lines = vec![
            line("First", 120., 50.),
            line("Second", 650., 50.),
            line("Details", 115., 170.),
            line("Details", 620., 165.),
            line("Details", 639., 23.),
        ];
        assert!(unique(&lines, "Details", None, (900, 400), |_| true).is_err());
        assert_eq!(
            unique(&lines, "Details", Some("Second"), (900, 400), |_| true)
                .unwrap()
                .center,
            (620., 165.)
        );
        lines.push(line("Second", 240., 80.));
        assert!(unique(&lines, "Details", Some("Second"), (900, 400), |_| true).is_err());
    }

    #[test]
    fn widening_window_does_not_transfer_a_label_to_an_empty_column() {
        let lines = vec![
            line("A", 280., 50.),
            line("B", 380., 50.),
            line("Details", 280., 150.),
            line("Unavailable", 380., 150.),
        ];
        for width in [800, 1000, 3000] {
            assert!(unique(&lines, "Details", Some("B"), (width, 400), |_| true).is_err());
            assert!(unique(&lines, "Details", Some("A"), (width, 400), |_| true).is_ok());
        }
        let tight = vec![
            line("A", 100., 50.),
            line("B", 150., 50.),
            line("Details", 109., 150.),
        ];
        assert!(unique(&tight, "Details", Some("B"), (800, 400), |_| true).is_err());
    }

    #[test]
    fn scope_excludes_sidebar_and_rejects_weak_or_duplicate_title() {
        let mut lines = vec![line("Xcode", 30., 60.), line("Xcode", 300., 200.)];
        let card = |(x, y)| x > 200. && y > 150.;
        assert!(unique(&lines, "Xcode", None, (800, 600), card).is_ok());
        lines[1].confidence = 0.3;
        assert!(unique(&lines, "Xcode", None, (800, 600), card).is_err());
        lines.push(line("Xcode", 330., 185.));
        assert!(unique(&lines, "Xcode", None, (800, 600), card).is_err());
        assert!(unique(&lines, "Xco", None, (800, 600), card).is_err());
    }
}
