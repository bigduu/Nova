use crate::capture::screenshot::{encode_raw_capture, RawCapture};
use crate::display::view::ViewFrame;
use crate::platform::{self, OcrCaptureResult, OcrLine, OcrMode};
#[cfg(target_os = "macos")]
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};

use super::{ocr_gate, ocr_run_timeout, OCR_ENCODE_TIMEOUT, OCR_QUEUE_TIMEOUT};

// Short UI animations can alternate between several exact frames.
const MAX_CACHED_RESULTS: usize = 4;

/// A bounded cache of recognized text and pixel digests per MCP session.
#[derive(Clone, Default)]
pub(super) struct OcrCache(Arc<Mutex<VecDeque<CachedOcr>>>);

impl fmt::Debug for OcrCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OcrCache").finish_non_exhaustive()
    }
}

#[derive(PartialEq, Eq)]
struct OcrKey {
    fingerprint: Option<[u8; 32]>,
    dimensions: (u32, u32),
    languages: Vec<String>,
    mode: OcrMode,
}

struct CachedOcr {
    key: OcrKey,
    lines: Arc<[OcrLine]>,
}

enum PreparedOcr {
    Cached(Arc<[OcrLine]>),
    Jpeg(Vec<u8>),
}

pub(super) struct RecognizedCapture {
    pub(super) dimensions: (u32, u32),
    pub(super) view: ViewFrame,
    pub(super) target_pid: Option<i32>,
    pub(super) lines: Arc<[OcrLine]>,
}

impl OcrCache {
    pub(super) async fn read(
        &self,
        raw: RawCapture,
        languages: Vec<String>,
        mode: OcrMode,
    ) -> Result<RecognizedCapture, String> {
        let view = raw.view;
        let target_pid = raw.window_pid;
        let dimensions = raw.image.dimensions();
        let cache = self.clone();
        let prepare = tokio::task::spawn_blocking(move || cache.prepare(raw, languages, mode));
        let (key, prepared) = match tokio::time::timeout(OCR_ENCODE_TIMEOUT, prepare).await {
            Ok(Ok(Ok(prepared))) => prepared,
            Ok(Ok(Err(error))) => return Err(format!("failed to encode OCR capture: {error}")),
            Ok(Err(error)) => return Err(format!("OCR encode task failed: {error}")),
            Err(_) => return Err("OCR JPEG encoding timed out after 10s".to_string()),
        };

        let lines = match prepared {
            PreparedOcr::Cached(lines) => {
                tracing::debug!("Reused OCR for identical captured pixels");
                lines
            }
            PreparedOcr::Jpeg(jpeg) => self.recognize(key, jpeg).await?,
        };
        Ok(RecognizedCapture {
            dimensions,
            view,
            target_pid,
            lines,
        })
    }

    fn prepare(
        &self,
        raw: RawCapture,
        languages: Vec<String>,
        mode: OcrMode,
    ) -> Result<(OcrKey, PreparedOcr), String> {
        // Vision reports when its result is reusable. Engines without that
        // support can go straight to the existing JPEG path.
        #[cfg(target_os = "macos")]
        let fingerprint = Some(Sha256::digest(raw.image.as_raw()).into());
        #[cfg(not(target_os = "macos"))]
        let fingerprint = None;
        let key = OcrKey {
            fingerprint,
            dimensions: raw.image.dimensions(),
            languages,
            mode,
        };
        let prior = key.fingerprint.and_then(|_| {
            let entries = self.0.lock().ok()?;
            let cached = entries.iter().find(|cached| cached.key == key)?;
            Some(Arc::clone(&cached.lines))
        });
        let prepared = match prior {
            Some(lines) => PreparedOcr::Cached(lines),
            None => PreparedOcr::Jpeg(encode_raw_capture(raw)?.jpeg),
        };
        Ok((key, prepared))
    }

    async fn recognize(&self, key: OcrKey, jpeg: Vec<u8>) -> Result<Arc<[OcrLine]>, String> {
        let permit = tokio::time::timeout(OCR_QUEUE_TIMEOUT, ocr_gate().acquire_owned())
            .await
            .map_err(|_| {
                "OCR is busy: both recognition slots remained occupied for 5s; retry shortly"
                    .to_string()
            })?
            .map_err(|error| format!("OCR concurrency gate closed: {error}"))?;
        let mode = key.mode;
        let run_timeout = ocr_run_timeout(mode);
        let task = tokio::task::spawn_blocking(move || {
            // Keep the worker slot until the synchronous platform call returns,
            // even when the caller reaches its deadline first.
            let _permit = permit;
            let languages: Vec<_> = key.languages.iter().map(String::as_str).collect();
            let (w, h) = key.dimensions;
            let result = platform::ocr().recognize_capture(&jpeg, w, h, &languages, mode);
            (key, result)
        });
        let (key, result) = tokio::time::timeout(run_timeout, task)
            .await
            .map_err(|_| {
                format!(
                    "OCR mode={} timed out after {run_timeout:?}; its bounded worker slot will \
                     remain reserved until the synchronous platform recognizer exits",
                    mode.as_str()
                )
            })?
            .map_err(|error| format!("OCR task failed: {error}"))?;
        let result = result.map_err(|error| format!("OCR failed: {error}"))?;
        Ok(self.remember(key, result))
    }

    fn remember(&self, key: OcrKey, result: OcrCaptureResult) -> Arc<[OcrLine]> {
        let lines: Arc<[OcrLine]> = result.lines.into();
        if key.fingerprint.is_some() && result.reusable && !lines.is_empty() {
            if let Ok(mut entries) = self.0.lock() {
                if let Some(index) = entries.iter().position(|cached| cached.key == key) {
                    entries.remove(index);
                }
                entries.push_front(CachedOcr {
                    key,
                    lines: Arc::clone(&lines),
                });
                entries.truncate(MAX_CACHED_RESULTS);
            }
        }
        lines
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32) -> RawCapture {
        RawCapture {
            image: image::RgbImage::from_pixel(w, h, image::Rgb([10, 20, 30])),
            view: ViewFrame {
                origin: (40.0, 60.0),
                region: (f64::from(w), f64::from(h)),
                screenshot: (f64::from(w), f64::from(h)),
            },
            window_pid: Some(142),
        }
    }

    fn languages() -> Vec<String> {
        vec!["zh-Hans".into(), "en-US".into()]
    }

    fn line() -> OcrLine {
        OcrLine {
            text: "fixture".into(),
            confidence: 0.9,
            center: (1.0, 2.0),
        }
    }

    #[tokio::test]
    async fn cache_hit_uses_the_current_capture_metadata_and_stays_in_the_session() {
        let cache = OcrCache::default();
        let (key, _) = cache
            .prepare(frame(8, 8), languages(), OcrMode::Auto)
            .unwrap();
        let lines = cache.remember(
            key,
            OcrCaptureResult {
                lines: vec![line()],
                reusable: true,
            },
        );
        let mut moved = frame(8, 8);
        moved.view.origin = (200.0, 100.0);
        moved.window_pid = Some(261);
        let recognized = cache
            .clone()
            .read(moved, languages(), OcrMode::Auto)
            .await
            .unwrap();
        assert_eq!(recognized.view.origin, (200.0, 100.0));
        assert_eq!(recognized.target_pid, Some(261));
        assert!(Arc::ptr_eq(&recognized.lines, &lines));
        let (_, other_session) = OcrCache::default()
            .prepare(frame(8, 8), languages(), OcrMode::Auto)
            .unwrap();
        assert!(matches!(other_session, PreparedOcr::Jpeg(_)));
    }

    #[test]
    fn changed_pixels_dimensions_mode_or_language_order_require_recognition() {
        let cache = OcrCache::default();
        let (key, _) = cache
            .prepare(frame(8, 8), languages(), OcrMode::Auto)
            .unwrap();
        cache.remember(
            key,
            OcrCaptureResult {
                lines: vec![line()],
                reusable: true,
            },
        );
        let mut changed = frame(8, 8);
        changed.image.put_pixel(0, 0, image::Rgb([10, 20, 31]));
        let mut reordered = languages();
        reordered.reverse();
        for (raw, hints, mode) in [
            (changed, languages(), OcrMode::Auto),
            (frame(4, 16), languages(), OcrMode::Auto),
            (frame(8, 8), languages(), OcrMode::Accurate),
            (frame(8, 8), reordered, OcrMode::Auto),
        ] {
            let (_, next) = cache.prepare(raw, hints, mode).unwrap();
            assert!(matches!(next, PreparedOcr::Jpeg(_)));
        }
    }

    #[test]
    fn empty_or_degraded_results_are_eligible_for_a_retry() {
        let cache = OcrCache::default();
        for result in [
            OcrCaptureResult {
                lines: Vec::new(),
                reusable: true,
            },
            OcrCaptureResult {
                lines: vec![line()],
                reusable: false,
            },
        ] {
            let (key, _) = cache
                .prepare(frame(8, 8), languages(), OcrMode::Auto)
                .unwrap();
            cache.remember(key, result);
            let (_, retry) = cache
                .prepare(frame(8, 8), languages(), OcrMode::Auto)
                .unwrap();
            assert!(matches!(retry, PreparedOcr::Jpeg(_)));
        }
    }

    #[test]
    fn alternating_exact_frames_keep_their_own_results_until_evicted() {
        let cache = OcrCache::default();
        let capture = |blue| {
            let mut raw = frame(8, 8);
            raw.image.put_pixel(0, 0, image::Rgb([10, 20, blue]));
            raw
        };
        for index in 0..MAX_CACHED_RESULTS as u8 {
            let (key, _) = cache
                .prepare(capture(index), languages(), OcrMode::Auto)
                .unwrap();
            let mut recognized = line();
            recognized.text = index.to_string();
            cache.remember(
                key,
                OcrCaptureResult {
                    lines: vec![recognized],
                    reusable: true,
                },
            );
        }
        for index in [0, 1, 0] {
            let (_, result) = cache
                .prepare(capture(index), languages(), OcrMode::Auto)
                .unwrap();
            let PreparedOcr::Cached(lines) = result else {
                panic!("an exact recent frame should still be cached");
            };
            assert_eq!(lines[0].text, index.to_string());
        }
        let (key, _) = cache
            .prepare(capture(99), languages(), OcrMode::Auto)
            .unwrap();
        cache.remember(
            key,
            OcrCaptureResult {
                lines: vec![line()],
                reusable: true,
            },
        );
        let (_, evicted) = cache
            .prepare(capture(0), languages(), OcrMode::Auto)
            .unwrap();
        assert!(matches!(evicted, PreparedOcr::Jpeg(_)));
    }
}
