//! OCR via Apple's Vision framework (`VNRecognizeTextRequest`).
//!
//! Runs on an encoded image (the same JPEG a `screenshot` produces) and returns
//! recognized text lines with their centers in the image's pixel space — so the
//! recognized text is clickable through the very same coordinate frame as the
//! screenshot the agent is looking at.
//!
//! Native and on-device: no model files to download, no runtime to install, and
//! Chinese + Latin + many other scripts out of the box. This is the OCR member
//! of the same Apple-framework family nova already builds on (ScreenCaptureKit,
//! CoreGraphics, Accessibility).
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{AnyThread, ClassType};
use objc2_core_ml::MLCPUComputeDevice;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{
    VNComputeStageMain, VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
    VNRequestTextRecognitionLevel,
};
use std::sync::OnceLock;
use std::time::Instant;

use crate::platform::{OcrCaptureResult, OcrLine, OcrMode};

/// Fast results at or above this mean confidence are returned immediately in
/// [`OcrMode::Auto`]. UI text is normally well above this value; lower scores
/// are where Vision's Accurate recognizer materially improves glyph/language
/// disambiguation.
const AUTO_CONFIDENCE_THRESHOLD: f32 = 0.75;

/// Recognize text in `image` (an encoded JPEG/PNG of `img_w` × `img_h` pixels)
/// using the given BCP-47 language hints (e.g. `["zh-Hans", "en-US"]`). Returns
/// the lines Vision found, each with its center mapped into the image's pixels.
///
/// Synchronous and self-contained (creates and drops all Objective-C objects
/// internally), so it is safe to call from a `spawn_blocking` thread.
pub fn recognize(
    image: &[u8],
    img_w: u32,
    img_h: u32,
    languages: &[&str],
) -> Result<Vec<OcrLine>, String> {
    recognize_with_mode(image, img_w, img_h, languages, OcrMode::Accurate)
}

/// Recognize with an explicit latency/quality policy.
///
/// `Auto` tries Fast first when it covers the requested languages. It uses
/// Accurate for unsupported language hints and for weak or empty Fast results.
pub fn recognize_with_mode(
    image: &[u8],
    img_w: u32,
    img_h: u32,
    languages: &[&str],
    mode: OcrMode,
) -> Result<Vec<OcrLine>, String> {
    recognize_capture(image, img_w, img_h, languages, mode).map(|result| result.lines)
}

fn recognize_capture(
    image: &[u8],
    img_w: u32,
    img_h: u32,
    languages: &[&str],
    mode: OcrMode,
) -> Result<OcrCaptureResult, String> {
    let complete = |lines: Vec<OcrLine>| OcrCaptureResult {
        reusable: !lines.is_empty(),
        lines,
    };
    let fallback = |lines| OcrCaptureResult {
        lines,
        reusable: false,
    };
    let fast = || {
        recognize_once(
            image,
            img_w,
            img_h,
            languages,
            VNRequestTextRecognitionLevel::Fast,
        )
    };
    let accurate = || {
        recognize_once(
            image,
            img_w,
            img_h,
            languages,
            VNRequestTextRecognitionLevel::Accurate,
        )
    };

    match mode {
        OcrMode::Fast => fast().map(complete),
        OcrMode::Accurate => accurate().map(complete),
        OcrMode::Auto if fast_lacks_requested_languages(languages) => {
            let result = accurate();
            if matches!(&result, Ok(lines) if !lines.is_empty()) {
                return result.map(complete);
            }
            match fast() {
                Ok(lines) if !lines.is_empty() => Ok(fallback(lines)),
                _ => result.map(fallback),
            }
        }
        OcrMode::Auto => {
            let fast = match fast() {
                Ok(lines) => lines,
                Err(fast_error) => {
                    return accurate().map(fallback).map_err(|accurate_error| {
                        format!(
                            "Vision Fast failed ({fast_error}); Accurate fallback failed \
                             ({accurate_error})"
                        )
                    });
                }
            };

            if !needs_accurate_fallback(&fast) {
                return Ok(complete(fast));
            }

            match accurate() {
                Ok(accurate) if !accurate.is_empty() => Ok(complete(accurate)),
                Ok(_) => Ok(fallback(fast)),
                Err(error) if !fast.is_empty() => {
                    tracing::warn!(
                        "Vision Accurate fallback failed after a usable Fast OCR result: {error}"
                    );
                    Ok(fallback(fast))
                }
                Err(error) => Err(format!(
                    "Vision Fast found no text and Accurate fallback failed ({error})"
                )),
            }
        }
    }
}

fn fast_lacks_requested_languages(requested: &[&str]) -> bool {
    if requested.is_empty() {
        return false;
    }
    static SUPPORTED_LANGUAGES: OnceLock<Option<Vec<String>>> = OnceLock::new();
    let supported = SUPPORTED_LANGUAGES.get_or_init(|| {
        autoreleasepool(|_| {
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Fast);
            // SAFETY: a live text recognizer with its recognition level set.
            unsafe { request.supportedRecognitionLanguagesAndReturnError() }
                .ok()
                .map(|languages| languages.to_vec().iter().map(ToString::to_string).collect())
        })
    });
    supported
        .as_ref()
        .is_some_and(|supported| !covers_languages(supported, requested))
}

fn covers_languages(supported: &[String], requested: &[&str]) -> bool {
    requested.iter().all(|hint| {
        supported
            .iter()
            .any(|language| language.eq_ignore_ascii_case(hint))
    })
}

// Two synthetic text lines, "Nova OCR 123" and "文字识别测试 456". A blank image
// may skip loading the recognizer, so warm both language paths with real glyphs.
const WARMUP_IMAGE: &[u8] = include_bytes!("ocr-warmup.png");

pub(crate) fn warm_default_models(languages: &[&str]) {
    for level in [
        VNRequestTextRecognitionLevel::Accurate,
        VNRequestTextRecognitionLevel::Fast,
    ] {
        let start = Instant::now();
        match recognize_once(WARMUP_IMAGE, 240, 68, languages, level) {
            Ok(lines) => {
                tracing::debug!(
                    ?level, elapsed = ?start.elapsed(), lines = lines.len(),
                    "Vision OCR warmup completed"
                );
            }
            Err(error) => tracing::debug!(?level, %error, "Vision OCR warmup failed"),
        }
    }
}

fn select_cpu(request: &VNRequest) -> bool {
    // SAFETY: the main compute stage is an immutable Vision constant. The
    // query describes the valid devices for this live, configured request.
    let Some(stage) = (unsafe { VNComputeStageMain }) else {
        return false;
    };
    let Ok(devices) = (unsafe { request.supportedComputeStageDevicesAndReturnError() }) else {
        return false;
    };
    let Some(devices) = devices.objectForKey(stage) else {
        return false;
    };
    let Some(cpu) = devices
        .to_vec()
        .into_iter()
        .find(|device| device.isKindOfClass(MLCPUComputeDevice::class()))
    else {
        return false;
    };
    // SAFETY: the CPU device came from the request's supported list for this stage.
    unsafe { request.setComputeDevice_forComputeStage(Some(&cpu), stage) };
    true
}

fn recognize_once(
    image: &[u8],
    img_w: u32,
    img_h: u32,
    languages: &[&str],
    level: VNRequestTextRecognitionLevel,
) -> Result<Vec<OcrLine>, String> {
    autoreleasepool(|_| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(level);
        request.setUsesLanguageCorrection(level == VNRequestTextRecognitionLevel::Accurate);
        if !languages.is_empty() {
            let langs: Vec<Retained<NSString>> =
                languages.iter().map(|l| NSString::from_str(l)).collect();
            request.setRecognitionLanguages(&NSArray::from_retained_slice(&langs));
        }

        // A request handler over the encoded image bytes — Vision decodes the
        // image itself (JPEG/PNG), so no CGImage construction is needed.
        let data = NSData::with_bytes(image);
        let options = NSDictionary::<VNImageOption, AnyObject>::new();
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &options,
        );

        let req_ref: &VNRequest = &request;
        // Accurate can otherwise trigger a synchronous Neural Engine compile.
        // Use the same Vision recognition level and request its supported CPU.
        let cpu = level == VNRequestTextRecognitionLevel::Accurate && select_cpu(req_ref);
        let requests = NSArray::from_slice(&[req_ref]);
        let started = Instant::now();
        let result = handler.performRequests_error(&requests);
        tracing::debug!(?level, cpu, elapsed = ?started.elapsed(), "Vision OCR request completed");
        result.map_err(|e| format!("Vision performRequests failed: {e:?}"))?;

        let mut lines = Vec::new();
        if let Some(results) = request.results() {
            for obs in results.to_vec() {
                let candidates = obs.topCandidates(1);
                let Some(top) = candidates.to_vec().into_iter().next() else {
                    continue;
                };
                let text = top.string().to_string();
                if text.trim().is_empty() {
                    continue;
                }
                // Vision bounding boxes are normalized [0,1] with a BOTTOM-left
                // origin; convert the center to TOP-left image pixels.
                let bbox = unsafe { obs.boundingBox() };
                let cx = (bbox.origin.x + bbox.size.width / 2.0) * img_w as f64;
                let cy = (1.0 - (bbox.origin.y + bbox.size.height / 2.0)) * img_h as f64;
                lines.push(OcrLine {
                    text,
                    confidence: top.confidence(),
                    center: (cx, cy),
                });
            }
        }
        Ok(lines)
    })
}

fn needs_accurate_fallback(lines: &[OcrLine]) -> bool {
    if lines.is_empty() {
        return true;
    }
    let sum = lines
        .iter()
        .map(|line| line.confidence)
        .try_fold(0.0f32, |sum, confidence| {
            confidence.is_finite().then_some(sum + confidence)
        });
    match sum {
        Some(sum) => sum / (lines.len() as f32) < AUTO_CONFIDENCE_THRESHOLD,
        None => true,
    }
}

/// The macOS [`crate::platform::OcrEngine`]: Apple Vision, via [`recognize`].
pub struct MacOcrEngine;

impl crate::platform::OcrEngine for MacOcrEngine {
    fn recognize(
        &self,
        image: &[u8],
        img_w: u32,
        img_h: u32,
        languages: &[&str],
    ) -> Result<Vec<OcrLine>, String> {
        recognize(image, img_w, img_h, languages)
    }

    fn recognize_with_mode(
        &self,
        image: &[u8],
        img_w: u32,
        img_h: u32,
        languages: &[&str],
        mode: OcrMode,
    ) -> Result<Vec<OcrLine>, String> {
        crate::platform::mac::ocr::recognize_with_mode(image, img_w, img_h, languages, mode)
    }

    fn recognize_capture(
        &self,
        image: &[u8],
        img_w: u32,
        img_h: u32,
        languages: &[&str],
        mode: OcrMode,
    ) -> Result<OcrCaptureResult, String> {
        recognize_capture(image, img_w, img_h, languages, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(confidence: f32) -> OcrLine {
        OcrLine {
            text: "text".to_string(),
            confidence,
            center: (1.0, 1.0),
        }
    }

    #[test]
    fn auto_falls_back_for_empty_or_low_confidence_results() {
        assert!(needs_accurate_fallback(&[]));
        assert!(needs_accurate_fallback(&[line(0.5), line(0.7)]));
        assert!(needs_accurate_fallback(&[line(f32::NAN)]));
    }

    #[test]
    fn auto_keeps_confident_fast_results() {
        assert!(!needs_accurate_fallback(&[line(0.8), line(0.9)]));
        assert!(!needs_accurate_fallback(&[line(AUTO_CONFIDENCE_THRESHOLD)]));
    }

    #[test]
    fn auto_requires_coverage_for_every_explicit_language() {
        let fast_languages = vec!["en-US".to_string(), "fr-FR".to_string()];
        assert!(covers_languages(&fast_languages, &["EN-us", "fr-FR"]));
        assert!(!covers_languages(&fast_languages, &["en-US", "zh-Hans"]));
        assert!(covers_languages(&fast_languages, &[]));
    }

    #[test]
    fn accurate_recognizes_both_scripts_in_the_warmup_image() {
        let lines = recognize(WARMUP_IMAGE, 240, 68, &["zh-Hans", "en-US"])
            .expect("recognize synthetic warmup text");
        assert!(lines.iter().any(|line| line.text.contains("Nova")));
        assert!(lines.iter().any(|line| line
            .text
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))));
    }
}
