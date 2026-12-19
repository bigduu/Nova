//! A main-thread-owned, single-utterance session. Swift never stores a pointer
//! to Rust state and has no way to submit a command or approve a proposal.
#[cfg(feature = "local-speech")]
mod local;

use objc2_foundation::MainThreadMarker;
use std::ffi::{c_char, c_void, CStr};

extern "C" {
    fn nova_voice_start(chinese: i32, local: i32) -> *mut c_void;
    #[cfg(feature = "local-speech")]
    fn nova_voice_active(session: *mut c_void) -> i32;
    #[cfg(feature = "local-speech")]
    fn nova_voice_copy_audio(session: *mut c_void, output: *mut f32, capacity: i32) -> i32;
    fn nova_voice_finish(session: *mut c_void);
    fn nova_voice_poll(session: *mut c_void, kind: *mut i32) -> *mut c_char;
    fn nova_voice_release(session: *mut c_void);
}

pub(super) struct Session {
    ptr: *mut c_void,
    #[cfg(feature = "local-speech")]
    decoder: Option<local::Decoder>,
}

pub(super) enum Event {
    Progress(String),
    Final(String),
    Failed(String),
}

fn event(kind: i32, text: &str) -> Event {
    match kind {
        1 => Event::Progress(text.into()),
        2 if !text.trim().is_empty()
            && text.len() <= 8192
            && !text.chars().any(char::is_control) =>
        {
            Event::Final(text.trim().into())
        }
        3 => Event::Failed(text.into()),
        _ => {
            Event::Failed(super::tr("Please say one short phrase.", "请说一句简短的指令。").into())
        }
    }
}

impl Session {
    pub fn new(_: MainThreadMarker) -> Self {
        let chinese = super::super::zh();
        #[cfg(feature = "local-speech")]
        let offline = local::installed();
        #[cfg(not(feature = "local-speech"))]
        let offline = false;
        // SAFETY: the Swift bridge returns a retained, non-null instance.
        let ptr = unsafe { nova_voice_start(chinese.into(), offline.into()) };
        Self {
            ptr,
            #[cfg(feature = "local-speech")]
            // SAFETY: ptr is the newly retained session. Don't load a model
            // if the microphone check already failed.
            decoder: (offline && unsafe { nova_voice_active(ptr) } != 0).then(|| local::Decoder::new(chinese)),
        }
    }

    pub fn finish(&self) {
        // SAFETY: self owns the instance until Drop.
        unsafe { nova_voice_finish(self.ptr) }
    }

    pub fn poll(&self) -> Option<Event> {
        #[cfg(feature = "local-speech")]
        if let Some(result) = self.decoder.as_ref().and_then(local::Decoder::poll) {
            return Some(match result {
                Ok(text) => event(2, &text),
                Err(_) => Event::Failed(
                    super::tr(
                        "Couldn’t recognize speech. Check the local model or try again.",
                        "没能识别语音，请检查本地模型或重试。",
                    )
                    .into(),
                ),
            });
        }
        let mut kind = 0;
        // SAFETY: the call is synchronous. A non-null result is a fresh
        // strdup allocation to be released by the caller.
        unsafe {
            let raw = nova_voice_poll(self.ptr, &mut kind);
            if raw.is_null() {
                return None;
            }
            #[cfg(feature = "local-speech")]
            if kind == 4 {
                let mut pcm = vec![0f32; 320_000];
                // SAFETY: the bridge checks the supplied capacity before copying.
                let count = nova_voice_copy_audio(self.ptr, pcm.as_mut_ptr(), pcm.len() as i32);
                pcm.truncate(count as usize);
                if let Some(decoder) = &self.decoder {
                    decoder.submit(pcm);
                    kind = 1;
                }
            }
            let result = event(kind, CStr::from_ptr(raw).to_str().unwrap_or(""));
            libc::free(raw.cast());
            Some(result)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: sole owner. Swift stops recording and drops pending work.
        unsafe { nova_voice_release(self.ptr) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_valid_final_utterance_is_submitted() {
        assert!(matches!(event(1, "打开 Chrome"), Event::Progress(_)));
        assert!(matches!(event(2, "  打开 Chrome "), Event::Final(s) if s == "打开 Chrome"));
        for (kind, text) in [(2, ""), (2, " a\nb "), (3, "failed"), (4, "unknown")] {
            assert!(matches!(event(kind, text), Event::Failed(_)));
        }
        assert!(matches!(event(2, &"x".repeat(8193)), Event::Failed(_)));
    }
}
