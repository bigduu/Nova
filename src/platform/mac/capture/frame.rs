use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::Duration;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use screencapturekit::cm::{CMSampleBuffer, SCFrameStatus};

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    fn CMSampleBufferGetSampleAttachmentsArray(
        buffer: *const c_void,
        create_if_necessary: u8,
    ) -> CFArrayRef;
}

#[link(name = "ScreenCaptureKit", kind = "framework")]
extern "C" {
    static SCStreamFrameInfoStatus: CFStringRef;
    static SCStreamFrameInfoDisplayTime: CFStringRef;
}

/// ScreenCaptureKit carries both values as NSNumbers, including on idle
/// samples, which have no pixel buffer.
pub(super) fn sample_info(sample: &CMSampleBuffer) -> (Option<SCFrameStatus>, Option<u64>) {
    // SAFETY: CoreMedia returns a borrowed array of per-sample dictionaries.
    // The sample stays alive throughout the read, and the keys are framework
    // constants. Downcast attachment values before interpreting them.
    unsafe {
        let array = CMSampleBufferGetSampleAttachmentsArray(sample.as_ptr(), 0);
        if array.is_null() {
            return (None, None);
        }
        let attachments = CFArray::<CFDictionary<CFString, CFType>>::wrap_under_get_rule(array);
        let Some(info) = attachments.get(0) else {
            return (None, None);
        };
        let number = |key| {
            let key = CFString::wrap_under_get_rule(key);
            info.find(key)?.downcast::<CFNumber>()?.to_i64()
        };
        let status = number(SCStreamFrameInfoStatus)
            .and_then(|value| i32::try_from(value).ok())
            .and_then(SCFrameStatus::from_raw);
        let displayed_at = number(SCStreamFrameInfoDisplayTime)
            .and_then(|value| u64::try_from(value).ok())
            .filter(|&value| value != 0);
        (status, displayed_at)
    }
}

/// The clock used by SCStreamFrameInfoDisplayTime.
#[allow(deprecated)]
pub(super) fn sample_clock() -> u64 {
    // SAFETY: the system clock needs no state or arguments.
    unsafe { libc::mach_absolute_time() }
}

#[allow(deprecated)]
pub(super) fn duration_in_sample_ticks(duration: Duration) -> Option<u64> {
    static TIMEBASE: OnceLock<Option<libc::mach_timebase_info>> = OnceLock::new();
    let timebase = TIMEBASE
        .get_or_init(|| {
            let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
            // SAFETY: info is a valid writable timebase struct.
            let result = unsafe { libc::mach_timebase_info(&mut info) };
            (result == 0 && info.numer != 0 && info.denom != 0).then_some(info)
        })
        .as_ref()?;
    (duration.as_nanos() * u128::from(timebase.denom))
        .div_ceil(u128::from(timebase.numer))
        .try_into()
        .ok()
}

pub(super) struct Frame<T> {
    pub(super) sample: T,
    sequence: u64,
    displayed_at: Option<u64>,
}

/// Request-time bounds on a warm stream. A frame without a display timestamp
/// can still be accepted if it arrived after the request.
pub(super) struct Freshness {
    pub(super) sequence: u64,
    pub(super) requested_at: u64,
    pub(super) idle_after: u64,
}

pub(super) struct FrameState<T> {
    pub(super) sequence: u64,
    latest: Option<Frame<T>>,
    idle_at: Option<u64>,
    seen_idle_timestamp: bool,
    retargeted_at: Option<u64>,
}

impl<T> Default for FrameState<T> {
    fn default() -> Self {
        Self {
            sequence: 0,
            latest: None,
            idle_at: None,
            seen_idle_timestamp: false,
            retargeted_at: None,
        }
    }
}

impl<T> FrameState<T> {
    pub(super) fn publish(&mut self, sample: T, displayed_at: Option<u64>) {
        if self
            .retargeted_at
            .is_some_and(|retargeted| displayed_at <= Some(retargeted))
        {
            return;
        }
        self.sequence += 1;
        self.latest = Some(Frame {
            sample,
            sequence: self.sequence,
            displayed_at,
        });
        self.idle_at = None;
    }

    pub(super) fn observe_idle(&mut self, displayed_at: Option<u64>) {
        self.seen_idle_timestamp |= displayed_at.is_some();
        if let Some(frame) = &self.latest {
            // Do not let a delayed observation certify a later frame.
            if displayed_at > frame.displayed_at {
                self.idle_at = self.idle_at.max(displayed_at);
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.latest = None;
        self.idle_at = None;
    }

    pub(super) fn retarget(&mut self, at: u64) {
        self.clear();
        self.retargeted_at = Some(at);
    }

    pub(super) fn available(
        &self,
        freshness: Option<&Freshness>,
        grace_elapsed: bool,
    ) -> Option<&Frame<T>> {
        let frame = self.latest.as_ref()?;
        let Some(request) = freshness else {
            return Some(frame);
        };
        let frame_is_current = frame
            .displayed_at
            .map_or(frame.sequence > request.sequence, |at| {
                at >= request.requested_at
            });
        let idle_is_current = self.idle_at.is_some_and(|at| at >= request.idle_after);
        let fallback_is_allowed = grace_elapsed && !self.seen_idle_timestamp;
        (frame_is_current || idle_is_current || fallback_is_allowed).then_some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Freshness {
        Freshness {
            sequence: 1,
            requested_at: 100,
            idle_after: 117,
        }
    }

    #[test]
    fn old_pixels_only_qualify_after_a_current_idle_observation() {
        let mut frames = FrameState::default();
        let request = request();
        frames.publish("old", Some(83));
        frames.observe_idle(None);
        assert!(frames.available(Some(&request), false).is_none());
        assert_eq!(
            frames.available(Some(&request), true).unwrap().sample,
            "old"
        );
        frames.observe_idle(Some(115));
        assert!(frames.available(Some(&request), true).is_none());
        frames.observe_idle(Some(122));
        assert_eq!(
            frames.available(Some(&request), false).unwrap().sample,
            "old"
        );
    }

    #[test]
    fn callbacks_use_sample_time_and_prefer_new_pixels() {
        let mut frames = FrameState::default();
        let request = request();
        frames.publish("initial", Some(80));
        frames.publish("queued old frame", Some(94));
        assert!(frames.available(Some(&request), false).is_none());
        frames.publish("current", Some(110));
        assert_eq!(
            frames.available(Some(&request), false).unwrap().sample,
            "current"
        );
    }

    #[test]
    fn idle_cannot_reuse_an_invalidated_or_retargeted_frame() {
        let mut frames = FrameState::default();
        frames.publish("initial", Some(80));
        frames.observe_idle(Some(120));
        frames.clear();
        frames.observe_idle(Some(145));
        assert!(frames.available(Some(&request()), true).is_none());

        frames.retarget(150);
        frames.publish("unverified target", None);
        frames.publish("old target queued before the update", Some(149));
        frames.observe_idle(Some(167));
        assert!(frames.available(None, true).is_none());
        frames.publish("new target", Some(183));
        assert_eq!(frames.available(None, false).unwrap().sample, "new target");
    }
}
