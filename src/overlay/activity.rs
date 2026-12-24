//! Display state only. Approval IDs and cancellation stay with the turn.
use super::{tr, View};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Analyzing,
    Waiting,
    Inspecting,
    Checking,
    Executing,
    Settling,
    Streaming,
    Approval,
    Stopping,
}

impl Phase {
    pub(super) fn label(self, seconds: u64) -> String {
        let text = match self {
            Self::Analyzing => tr("Analyzing request", "正在分析指令"),
            Self::Waiting => tr("Waiting for model", "正在等待模型响应"),
            Self::Inspecting => tr("Analyzing window", "正在分析窗口"),
            Self::Checking => tr("Verifying target", "正在核对操作目标"),
            Self::Executing => tr("Executing action", "正在执行操作"),
            Self::Settling => tr("Waiting for window", "正在等待窗口更新"),
            Self::Stopping => return tr("Stopping…", "正在停止…").into(),
            Self::Streaming | Self::Idle | Self::Approval => return String::new(),
        };
        let hint = tr("Esc to stop", "Esc 停止");
        if seconds > 0 {
            format!("{text} · {seconds}{}     {hint}", tr("s", " 秒"))
        } else {
            format!("{text}…     {hint}")
        }
    }
}

impl View {
    pub(super) fn busy(phase: Phase) -> Self {
        Self {
            phase,
            message: phase.label(0),
            approval: None,
        }
    }

    pub(super) fn running(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub(super) fn loading(&self) -> bool {
        !matches!(self.phase, Phase::Idle | Phase::Approval | Phase::Stopping)
    }
}

// All hosts sample the same clock from their existing event loop. No timer
// task, layout or text mutation is needed for a frame of the loading ring.
pub(super) const FRAMES: u8 = 24;
pub(super) fn frame(elapsed: Duration, reduced: bool) -> u8 {
    if reduced {
        0
    } else {
        ((elapsed.as_millis() / 42) % u128::from(FRAMES)) as u8
    }
}

// A clockwise comet around the 56-unit orb. Drawing the same small circles
// in native coordinates keeps DPI scaling and direction identical.
pub(super) fn trail(frame: u8) -> impl Iterator<Item = (f64, f64, f64)> {
    (0..10).map(move |i| {
        let angle = std::f64::consts::TAU * (f64::from(frame) - f64::from(i)) / f64::from(FRAMES);
        let (s, c) = angle.sin_cos();
        (28. + 34. * s, 28. - 34. * c, 3.4 - 0.24 * f64::from(i))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_when_reduced_and_bounded_when_the_event_loop_is_busy() {
        let samples: Vec<_> = (0..1008)
            .map(|ms| frame(Duration::from_millis(ms), false))
            .collect();
        assert_eq!(samples.windows(2).filter(|w| w[0] != w[1]).count(), 23);
        assert_eq!(frame(Duration::from_millis(1008), false), 0);
        for ms in [0, 1, 200, 1007, 3000] {
            assert_eq!(frame(Duration::from_millis(ms), true), 0);
        }
        for n in 0..FRAMES {
            for (x, y, r) in trail(n) {
                assert!(r > 0. && (x - 28.).abs() + r <= 40. && (y - 28.).abs() + r <= 40.);
            }
        }
    }
}
