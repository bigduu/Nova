//! Blocking loopback client for Bamboo's pinned, local-only encoder.
//! No remote provider URL, redirects, automatic retries, or disk fallback.
use super::DIM;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::time::Duration;
pub(super) const ID: &str = "minilm-l12-v2-e8f8c211-zh-en-106185-int8-384-v1";

pub(super) struct Client {
    agent: ureq::Agent,
    endpoint: String,
    key: String,
}

#[derive(serde::Deserialize)]
struct Response {
    model: String,
    vectors: Vec<Vec<f32>>,
}

impl Client {
    pub(super) fn connect(port: u16) -> Result<Self> {
        let key = crate::MINILM_KEY
            .get()
            .and_then(|key| key.to_str())
            .context("missing Bamboo MiniLM session key")?;
        ensure!(
            port > 0 && key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid Bamboo MiniLM configuration"
        );
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        let endpoint = format!("http://127.0.0.1:{port}/api/v1/local/minilm");
        Ok(Self {
            agent,
            endpoint,
            key: key.to_owned(),
        })
    }
    pub(super) fn encode(&self, texts: &[&str]) -> Result<Vec<[f32; DIM]>> {
        // Verify the listener before each batch, even if the client
        // outlives a server restart. Do not send text during this check.
        let mut random = [0u8; 32];
        getrandom::fill(&mut random)
            .map_err(|_| anyhow::anyhow!("MiniLM challenge unavailable"))?;
        let nonce = format!("{:x}", Sha256::digest(random));
        let mut check = self
            .agent
            .get(&self.endpoint)
            .header("x-bamboo-minilm-nonce", nonce.as_str())
            .call()
            .map_err(|_| anyhow::anyhow!("Bamboo MiniLM unavailable"))?;
        ensure!(check.status() == 200, "Bamboo MiniLM unavailable");
        let proof = check.body_mut().with_config().limit(128).read_to_vec()?;
        let expected = Sha256::new()
            .chain_update(ID.as_bytes())
            .chain_update(nonce.as_bytes())
            .chain_update(self.key.as_bytes())
            .finalize();
        ensure!(
            proof == format!("{expected:x}").as_bytes(),
            "wrong Bamboo MiniLM model or session"
        );
        let data =
            serde_json::to_vec(&serde_json::json!({"model":ID,"input":texts,"truncate":false}))?;
        let mut reply = self
            .agent
            .post(&self.endpoint)
            .header("content-type", "application/json")
            .header("x-bamboo-minilm", self.key.as_str())
            .send(&data[..])
            .map_err(|_| anyhow::anyhow!("Bamboo MiniLM encoding failed"))?;
        ensure!(reply.status() == 200, "Bamboo MiniLM refused the request");
        let bytes = reply
            .body_mut()
            .with_config()
            .limit(512 * 1024)
            .read_to_vec()?;
        validate(serde_json::from_slice(&bytes)?, texts.len())
    }
}

fn validate(response: Response, count: usize) -> Result<Vec<[f32; DIM]>> {
    ensure!(
        response.model == ID && response.vectors.len() == count,
        "unexpected MiniLM response"
    );
    response
        .vectors
        .into_iter()
        .map(|row| {
            let norm = row.iter().map(|v| v * v).sum::<f32>();
            ensure!((norm - 1.).abs() < 0.001, "invalid MiniLM vector");
            row.try_into()
                .map_err(|_| anyhow::anyhow!("unexpected MiniLM dimensions"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mismatched_or_malformed_embeddings_fail_closed() {
        let mut unit = vec![0.; DIM];
        unit[0] = 1.;
        let reply = |id: &str, v| Response {
            model: id.into(),
            vectors: vec![v],
        };
        assert!(validate(reply("other", unit.clone()), 1).is_err());
        assert!(validate(reply(ID, unit.clone()), 2).is_err());
        assert!(validate(reply(ID, vec![1.]), 1).is_err());
        assert!(validate(reply(ID, vec![0.; DIM]), 1).is_err());
        assert!(validate(reply(ID, unit), 1).is_ok());
    }
}
