//! Optional offline decoder. Cache the verified weights, never the audio or
//! per-utterance decoder state. Model loading and inference stay off AppKit.
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{mpsc, Mutex},
};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext};

const SHA256: &str = "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898";
const SIZE: u64 = 59_707_625;
static MODEL: Mutex<Option<WhisperContext>> = Mutex::new(None);

fn path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".nova/models/whisper/ggml-base-q5_1.bin"))
}

pub(super) fn installed() -> bool {
    path().is_some_and(|p| p.is_file())
}

fn load() -> Result<WhisperContext> {
    whisper_rs::install_logging_hooks();
    let file = std::fs::File::open(path().context("no model path")?)?;
    ensure!(file.metadata()?.len() == SIZE, "incomplete voice model");
    let mut bytes = Vec::with_capacity(SIZE as usize);
    use std::io::Read;
    file.take(SIZE + 1).read_to_end(&mut bytes)?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == SHA256,
        "invalid voice model"
    );
    Ok(WhisperContext::new_from_buffer_with_params(
        &bytes,
        Default::default(),
    )?)
}

fn decode(ctx: &WhisperContext, samples: &[f32], chinese: bool) -> Result<String> {
    ensure!(
        (3200..=320_000).contains(&samples.len()),
        "invalid voice duration"
    );
    let mut state = ctx.create_state()?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(if chinese { "zh" } else { "en" }));
    if chinese {
        params.set_initial_prompt(
            "简体中文语音输入。常见应用有谷歌浏览器、Chrome、百度、必应、Google 和 Bing。",
        );
    }
    params.set_n_threads(4);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    params.set_no_context(true);
    params.set_no_timestamps(true);
    params.set_single_segment(true);
    params.set_temperature_inc(0.);
    state.full(params, samples)?;
    let mut text = String::new();
    for segment in state.as_iter() {
        ensure!(segment.no_speech_probability() < 0.6, "no speech");
        text.push_str(segment.to_str()?);
    }
    ensure!(!text.trim().is_empty(), "empty transcript");
    Ok(text)
}

pub(super) struct Decoder {
    input: mpsc::Sender<Vec<f32>>,
    output: mpsc::Receiver<Result<String>>,
}
impl Decoder {
    pub fn new(chinese: bool) -> Self {
        let (input, audio) = mpsc::channel::<Vec<f32>>();
        let (tx, output) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| {
                let mut model = MODEL
                    .lock()
                    .map_err(|_| anyhow::anyhow!("voice unavailable"))?;
                if model.is_none() {
                    *model = Some(load()?);
                }
                let samples = audio.recv()?;
                decode(model.as_ref().unwrap(), &samples, chinese)
            })();
            let _ = tx.send(result);
        });
        Self { input, output }
    }

    pub fn submit(&self, samples: Vec<f32>) {
        let _ = self.input.send(samples);
    }

    pub fn poll(&self) -> Option<Result<String>> {
        match self.output.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(anyhow::anyhow!("decoder exited"))),
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the pinned model and synthetic mono 16 kHz float samples"]
fn offline_utterance() {
    let bytes = std::fs::read(std::env::var_os("NOVA_TEST_PCM").unwrap()).unwrap();
    let samples: Vec<_> = bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let chinese = std::env::var_os("NOVA_TEST_EN").is_none();
    let start = std::time::Instant::now();
    let ctx = load().unwrap();
    eprintln!("Cold load {:?}", start.elapsed());
    let now = std::time::Instant::now();
    let text = decode(&ctx, &samples, chinese).unwrap();
    eprintln!("Decoded in {:?}", now.elapsed());
    assert!(text.contains(&std::env::var("NOVA_TEST_EXPECT").unwrap()));
}
