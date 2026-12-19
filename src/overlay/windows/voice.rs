//! One utterance on the installed Windows desktop speech engine. COM objects
//! stay on the worker. Dropping the session discards even already queued text.
use anyhow::{ensure, Result};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use windows::{
    core::{Interface, PCWSTR, PWSTR},
    Win32::{Media::Speech::*, System::Com::*},
};

pub(super) struct Session {
    result: Receiver<Result<String>>,
    cancel: CancellationToken,
    deadline: Instant,
}

impl Session {
    pub fn start() -> Result<Self> {
        let (tx, result) = mpsc::channel();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let deadline = Instant::now() + Duration::from_secs(20);
        std::thread::Builder::new()
            .name("nova-voice".into())
            .spawn(move || {
                // SAFETY: this new thread owns the apartment. All SAPI objects
                // are released inside recognize, before CoUninitialize.
                let result = unsafe {
                    CoInitializeEx(None, COINIT_MULTITHREADED)
                        .ok()
                        .map_err(anyhow::Error::from)
                        .and_then(|()| {
                            let result = recognize(&stop, deadline);
                            CoUninitialize();
                            result
                        })
                };
                let _ = tx.send(result);
            })?;
        Ok(Self {
            result,
            cancel,
            deadline,
        })
    }

    pub fn poll(&self) -> Option<Result<String>> {
        if Instant::now() >= self.deadline {
            return Some(Err(anyhow::anyhow!("voice timeout")));
        }
        match self.result.try_recv() {
            Ok(value) => Some(value),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("speech worker stopped"))),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

unsafe fn recognize(stop: &CancellationToken, deadline: Instant) -> Result<String> {
    // An in-process recognizer has no shared microphone session or other
    // applications' contexts. Start audio only once the grammar is ready.
    let recognizer: ISpRecognizer =
        CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_INPROC_SERVER)?;
    recognizer.SetRecoState(SPRST_INACTIVE)?;
    let audio: ISpMMSysAudio = CoCreateInstance(&SpMMAudioIn, None, CLSCTX_INPROC_SERVER)?;
    audio.SetDeviceId(u32::MAX)?; // WAVE_MAPPER
    recognizer.SetInput(&audio, true)?;
    let context = recognizer.CreateRecoContext()?;
    context.SetNotifyWin32Event()?;
    // SPFEI(SPEI_RECOGNITION) includes the two SAPI format-check bits.
    let interest =
        (1u64 << SPEI_RESERVED1.0) | (1u64 << SPEI_RESERVED2.0) | (1u64 << SPEI_RECOGNITION.0);
    context.SetInterest(interest, interest)?;
    let grammar = context.CreateGrammar(1)?;
    grammar.LoadDictation(PCWSTR::null(), SPLO_STATIC)?;
    grammar.SetDictationState(SPRS_ACTIVE_WITH_AUTO_PAUSE)?;
    ensure!(
        !stop.is_cancelled() && Instant::now() < deadline,
        "voice cancelled"
    );
    recognizer.SetRecoState(SPRST_ACTIVE)?;
    while !stop.is_cancelled() && Instant::now() < deadline {
        context.WaitForNotifyEvent(80)?;
        let mut event = SPEVENT::default();
        let mut fetched = 0;
        context.GetEvents(1, &mut event, &mut fetched)?;
        if fetched == 0 {
            continue;
        }
        // The event's low and high words identify its kind and payload.
        // SPEI_RECOGNITION transfers one owned ISpRecoResult reference.
        ensure!(
            event._bitfield & 0xffff == SPEI_RECOGNITION.0
                && event._bitfield >> 16 == SPET_LPARAM_IS_OBJECT.0
                && event.lParam.0 != 0,
            "unexpected speech event"
        );
        let phrase = ISpRecoResult::from_raw(event.lParam.0 as *mut _);
        ensure!(
            event.wParam.0
                & (SPREF_Emulated.0 | SPREF_FalseRecognition.0 | SPREF_Hypothesis.0) as usize
                == 0,
            "not a final utterance"
        );
        let mut raw = PWSTR::null();
        phrase.GetText(0, SPPR_ALL_ELEMENTS.0 as u32, true, &mut raw, None)?;
        ensure!(!raw.is_null(), "no text");
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        let text = text?.trim().to_owned();
        ensure!(
            !text.is_empty() && text.len() <= 8192 && !text.chars().any(char::is_control),
            "invalid utterance"
        );
        return Ok(text);
    }
    anyhow::bail!("voice cancelled or timed out")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_or_replaced_session_cannot_submit_a_late_phrase() {
        let (tx, result) = mpsc::channel();
        let cancel = CancellationToken::new();
        let session = Session {
            result,
            cancel: cancel.clone(),
            deadline: Instant::now(),
        };
        tx.send(Ok("late".into())).unwrap();
        assert!(session.poll().unwrap().is_err());
        drop(session);
        assert!(cancel.is_cancelled());
        assert!(tx.send(Ok("later".into())).is_err());
    }
}
