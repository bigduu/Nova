//! Offline ranking of a short target label, never an instruction planner.
//! The pinned multilingual MiniLM graph uses masked mean pooling. No hub,
//! Python runtime, general model loader or user-controlled graph is needed.
mod bamboo;
use super::plan::valid_label;
use anyhow::{ensure, Context, Result};
use rten::{Model, ValueView};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};
use tokenizers::Tokenizer;

const DIM: usize = 384;
const MAX_LABELS: usize = 48;
const MODEL: (&str, usize, &str) = (
    "model.onnx",
    63_173_230,
    "432450db271d4c5074c231bd5d6dee1348b18fee69d0f09532277093204a6bec",
);
const TOKENIZER: (&str, usize, &str) = (
    "tokenizer.json",
    3_715_468,
    "062c7107ab948333c3b57b58a23aedc5bcfd66f1b78b2e9d6864e486df76a4f5",
);

fn verified(dir: &Path, (name, size, digest): (&str, usize, &str)) -> Result<Vec<u8>> {
    let file = std::fs::File::open(dir.join(name)).with_context(|| {
        format!("missing models/minilm-zh-en-v1/{name}, install the offline pack under ~/.nova")
    })?;
    ensure!(
        file.metadata()?.len() == size as u64,
        "wrong size for {name}"
    );
    let mut data = Vec::with_capacity(size);
    file.take(size as u64 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() == size && format!("{:x}", Sha256::digest(&data)) == digest,
        "invalid checksum for {name}"
    );
    Ok(data)
}

fn local(dir: &Path, texts: Vec<&str>) -> Result<Vec<[f32; DIM]>> {
    let mut tokenizer =
        Tokenizer::from_bytes(verified(dir, TOKENIZER)?).map_err(anyhow::Error::msg)?;
    tokenizer
        .with_truncation(None)
        .map_err(anyhow::Error::msg)?;
    let rows = tokenizer
        .encode_batch_fast(texts, true)
        .map_err(anyhow::Error::msg)?;
    let shape = [rows.len(), rows[0].len()];
    // Never silently truncate a label, including a differentiating suffix.
    ensure!(
        shape[1] <= 64 && rows.iter().all(|r| r.len() == shape[1]),
        "target or candidate too long"
    );
    let ids: Vec<_> = rows
        .iter()
        .flat_map(|r| r.get_ids())
        .map(|&i| i as i32)
        .collect();
    let mask: Vec<_> = rows
        .iter()
        .flat_map(|r| r.get_attention_mask())
        .map(|&i| i as i32)
        .collect();
    let types = vec![0i32; ids.len()];
    let model = Model::load(verified(dir, MODEL)?)?;
    let inputs = vec![
        (
            model.node_id("input_ids")?,
            ValueView::from_shape(shape, &ids)?.into(),
        ),
        (
            model.node_id("attention_mask")?,
            ValueView::from_shape(shape, &mask)?.into(),
        ),
        (
            model.node_id("token_type_ids")?,
            ValueView::from_shape(shape, &types)?.into(),
        ),
    ];
    let [out] = model.run_n(inputs, [model.node_id("last_hidden_state")?], None)?;
    let ([n, len, d], data) = out.into_shape_vec::<f32, 3>()?;
    ensure!([n, len] == shape && d == DIM, "invalid embedding shape");
    // L2 normalization cancels the mean's divisor.
    let mut vectors = vec![[0f32; DIM]; n];
    for (i, token) in data.chunks_exact(d).enumerate() {
        if mask[i] != 0 {
            for (x, a) in vectors[i / len].iter_mut().zip(token) {
                *x += a;
            }
        }
    }
    for v in &mut vectors {
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        ensure!(norm.is_finite() && norm > 0., "invalid embedding");
        for x in v {
            *x /= norm;
        }
    }
    Ok(vectors)
}

fn scores(vectors: &[[f32; DIM]]) -> Vec<f32> {
    vectors[1..]
        .iter()
        .map(|v| v.iter().zip(&vectors[0]).map(|(x, y)| x * y).sum())
        .collect()
}

fn unique_best(scores: &[f32]) -> Result<usize> {
    ensure!(
        !scores.is_empty() && scores.iter().all(|s| s.is_finite()),
        "invalid scores"
    );
    let mut order: Vec<_> = (0..scores.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    let best = scores[order[0]];
    // Cosine similarity is not a probability. Require both absolute
    // evidence and separation from the nearest competing label.
    ensure!(
        best >= 0.70 && (order.len() == 1 || best - scores[order[1]] >= 0.08),
        "weak or ambiguous local match"
    );
    eprintln!("MiniLM local similarity {best:.3}.");
    Ok(order[0])
}

fn model_dir() -> Result<std::path::PathBuf> {
    if let Some(home) = std::env::home_dir() {
        let own = home.join(".nova/models/minilm-zh-en-v1");
        if own.try_exists()? {
            return Ok(own);
        }
        let shared = home.join(".bamboo").join("models").join("minilm-zh-en-v1");
        if shared.try_exists()? {
            return Ok(shared);
        }
    }
    Ok(std::env::current_exe()?
        .with_file_name("models")
        .join("minilm-zh-en-v1"))
}

pub(super) fn installed() -> bool {
    model_dir().is_ok_and(|dir| dir.join(MODEL.0).is_file() && dir.join(TOKENIZER.0).is_file())
}

pub(super) async fn warm(port: u16) -> Result<()> {
    let start = std::time::Instant::now();
    tokio::task::spawn_blocking(move || bamboo::Client::connect(port)?.encode(&["warm"])).await??;
    eprintln!("Shared MiniLM ready in {} ms.", start.elapsed().as_millis());
    Ok(())
}

// Persist normalized embeddings, never the original instructions. A score
// can nominate an existing plan for review but cannot authorize input.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Embedding {
    model: String,
    values: Vec<f32>,
}

impl Embedding {
    pub async fn for_goal(options: &super::Options) -> Result<Self> {
        ensure!(valid_label(&options.goal), "expected a short routine goal");
        let goal = options.goal.clone();
        let port = options.shared_port()?;
        tokio::task::spawn_blocking(move || {
            let rows = match port {
                Some(port) => bamboo::Client::connect(port)?.encode(&[&goal])?,
                None => local(&model_dir()?, vec![&goal])?,
            };
            Ok(Self {
                model: bamboo::ID.into(),
                values: rows[0].to_vec(),
            })
        })
        .await?
    }

    pub fn suggest(&self, candidates: &[&Self]) -> Result<Option<usize>> {
        ensure!(candidates.len() <= MAX_LABELS, "too many routines");
        let mut similarity = Vec::new();
        for vector in candidates {
            let norm = vector.values.iter().map(|x| x * x).sum::<f32>();
            ensure!(
                vector.model == self.model
                    && vector.values.len() == DIM
                    && (norm - 1.).abs() < 0.001,
                "incompatible routine embedding"
            );
            similarity.push(
                vector
                    .values
                    .iter()
                    .zip(&self.values)
                    .map(|(a, b)| a * b)
                    .sum(),
            );
        }
        Ok(unique_best(&similarity).ok())
    }
}

pub(super) fn select(
    goal: &str,
    labels: &[String],
    semantic: bool,
    shared: Option<u16>,
) -> Result<usize> {
    ensure!(
        valid_label(goal) && !labels.is_empty(),
        "expected a short target and visible candidates"
    );
    let mut exact = labels
        .iter()
        .enumerate()
        .filter(|(_, name)| name.as_str() == goal);
    if let Some((i, _)) = exact.next() {
        ensure!(exact.next().is_none(), "ambiguous exact target");
        return Ok(i);
    }
    ensure!(semantic, "no exact on-screen text match");
    ensure!(
        labels.len() <= MAX_LABELS && labels.iter().all(|s| valid_label(s)),
        "narrow the window or specify an exact label"
    );
    let texts: Vec<_> = std::iter::once(goal)
        .chain(labels.iter().map(String::as_str))
        .collect();
    let vectors = match shared {
        Some(port) => bamboo::Client::connect(port)?.encode(&texts)?,
        None => local(&model_dir()?, texts)?,
    };
    unique_best(&scores(&vectors))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_matches_need_no_weights_and_duplicates_are_ambiguous() {
        let labels = ["Next".into(), "Back".into(), "Back".into()];
        assert_eq!(select("Next", &labels, true, None).unwrap(), 0);
        assert!(select("Back", &labels, true, None).is_err());
        assert!(select("Next", &[], true, None).is_err());
        assert!(select("Forward", &labels, false, None).is_err());
        assert!(select("Close", &vec!["X".into(); 49], true, None).is_err());
    }
    #[test]
    fn no_guess_for_weak_or_competing_targets() {
        for values in [
            &[][..],
            &[0.69],
            &[0.93, 0.93],
            &[0.8, 0.85],
            &[f32::NAN, 0.9],
        ] {
            assert!(unique_best(values).is_err());
        }
        assert_eq!(unique_best(&[0.45, 0.84, 0.65]).unwrap(), 1);
    }
    #[test]
    fn invalid_bytes_never_reach_inference() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let size = dir.join("Cargo.toml").metadata().unwrap().len() as usize;
        assert!(verified(dir, ("Cargo.toml", size, "bad")).is_err());
        assert!(verified(dir, ("Cargo.toml", 2, "bad")).is_err());
    }
    #[test]
    #[ignore = "requires shared MiniLM under ~/.bamboo"]
    fn shared_model_selection() {
        assert_eq!(
            model_dir().unwrap(),
            std::env::home_dir()
                .unwrap()
                .join(".bamboo/models/minilm-zh-en-v1")
        );
        let labels = ["Create Meeting".into(), "Search".into(), "Save".into()];
        assert_eq!(select("搜索", &labels, true, None).unwrap(), 1);
    }
    #[test]
    #[ignore = "requires verified local MiniLM pack at NOVA_TEST_MINILM"]
    fn multilingual_button_ranking() {
        let path = std::env::var_os("NOVA_TEST_MINILM").unwrap();
        for (query, expected) in [("安排会议", 0), ("搜索", 1), ("保存", 2), ("日程", 3)]
        {
            let values = scores(
                &local(
                    Path::new(&path),
                    vec![
                        query,
                        "Create Meeting",
                        "Search",
                        "Save",
                        "Calendar",
                        "Cancel Meeting",
                    ],
                )
                .unwrap(),
            );
            assert_eq!(
                unique_best(&values).unwrap(),
                expected,
                "{query} {values:?}"
            );
        }
    }
}
