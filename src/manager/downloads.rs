//! A download outlives a browser tab. Deduplicate concurrent requests and
//! keep hashing and filesystem writes off the HTTP runtime.
use crate::models::{self, Failure, Progress};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Downloads {
    current: Mutex<Option<Arc<Job>>>,
}

struct Job {
    id: String,
    action: String,
    total: u64,
    progress: Progress,
    outcome: Mutex<Option<Result<(), &'static str>>>,
}

impl Job {
    fn running(&self) -> bool {
        self.outcome.lock().unwrap().is_none()
    }

    fn description(&self) -> Value {
        let (state, error) = match *self.outcome.lock().unwrap() {
            None => ("running", None),
            Some(Ok(())) => ("done", None),
            Some(Err("cancelled")) => ("cancelled", None),
            Some(Err(code)) => ("failed", Some(code)),
        };
        json!({"id":self.id, "action":self.action, "total":self.total,
            "bytes":self.progress.bytes().min(self.total), "state":state, "error":error})
    }

    fn run(&self) {
        let verify = self.action == "verify";
        let result = models::manage(&self.id, verify, &self.progress).map_err(|err| {
            if self.progress.cancelled() {
                return "cancelled";
            }
            match err.downcast_ref::<Failure>() {
                Some(Failure::Storage) => "storage_unavailable",
                Some(Failure::Space(..)) => "insufficient_space",
                Some(Failure::Locked) => "concurrent_pull",
                Some(Failure::Checksum(_)) => "checksum_mismatch",
                None if verify => "verify_failed",
                None => "download_failed",
            }
        });
        *self.outcome.lock().unwrap() = Some(result);
    }
}

impl Downloads {
    pub(super) fn catalog(&self) -> Result<Value> {
        // Snapshot the job before looking at disk. A finished job must never
        // be paired with an older partial inventory that would stop polling.
        let job = self
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map_or(Value::Null, |job| job.description());
        let mut inventory = models::inventory()?;
        if let Some(rows) = inventory["models"].as_array_mut() {
            for row in rows {
                let id = row["id"].as_str().unwrap_or("");
                row["selectable"] = Value::Bool(
                    row["status"] == "installed" && id != "whisper" && models::ready(id).is_ok(),
                );
            }
        }
        inventory["job"] = job;
        Ok(inventory)
    }

    pub(super) fn start(&self, id: &str, action: &str) -> Result<()> {
        let mut current = self.current.lock().unwrap();
        if action == "cancel" {
            let job = current
                .as_ref()
                .filter(|job| job.id == id && job.running())
                .context("no matching job")?;
            job.progress.cancel();
            return Ok(());
        }
        ensure!(
            matches!(action, "download" | "verify"),
            "unknown model action"
        );
        ensure!(
            !current.as_ref().is_some_and(|job| job.running()),
            "model job already running"
        );
        let job = Arc::new(Job {
            id: id.to_owned(),
            action: action.to_owned(),
            total: models::bytes(id)?,
            progress: Progress::default(),
            outcome: Mutex::new(None),
        });
        let worker = Arc::clone(&job);
        std::thread::Builder::new()
            .name("nova-model".into())
            .spawn(move || worker.run())?;
        *current = Some(job);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cancel_a_matching_job_and_never_accept_paths() {
        let jobs = Downloads::default();
        assert!(jobs.start("../whisper", "download").is_err());
        assert!(jobs.start("whisper", "delete").is_err());
        let job = Arc::new(Job {
            id: "fixture".into(),
            action: "download".into(),
            total: 10,
            progress: Progress::default(),
            outcome: Mutex::new(None),
        });
        *jobs.current.lock().unwrap() = Some(job.clone());
        assert!(jobs.start("whisper", "verify").is_err());
        assert!(jobs.start("whisper", "cancel").is_err());
        assert!(!job.progress.cancelled());
        jobs.start("fixture", "cancel").unwrap();
        assert!(job.progress.cancelled());
        job.run();
        assert_eq!(job.description()["state"], "cancelled");
    }
}
