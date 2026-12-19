//! Share a single background job across views. Model download runs its own
//! runtime, and file verification can be slow on external disks.
use super::controller::{Action, Catalog, Error, Job, JobState};
use crate::models::{self, Failure, Progress};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Downloads {
    current: Mutex<Option<Arc<Worker>>>,
}

struct Worker {
    id: String,
    action: Action,
    total: u64,
    progress: Progress,
    state: Mutex<JobState>,
}

impl Worker {
    fn running(&self) -> bool {
        *self.state.lock().unwrap() == JobState::Running
    }

    fn snapshot(&self) -> Job {
        let state = *self.state.lock().unwrap();
        Job {
            id: self.id.clone(),
            action: self.action,
            total: self.total,
            bytes: self.progress.bytes().min(self.total),
            state,
        }
    }

    fn run(&self) {
        let verify = self.action == Action::Verify;
        let state = match models::manage(&self.id, verify, &self.progress) {
            Ok(()) => JobState::Done,
            Err(_) if self.progress.cancelled() => JobState::Cancelled,
            Err(err) => JobState::Failed(match err.downcast_ref::<Failure>() {
                Some(Failure::Storage) => Error::Storage,
                Some(Failure::Space(..)) => Error::InsufficientSpace,
                Some(Failure::Locked) => Error::ConcurrentPull,
                Some(Failure::Checksum(_)) => Error::Checksum,
                None if verify => Error::Verify,
                None => Error::Download,
            }),
        };
        *self.state.lock().unwrap() = state;
    }
}

impl Downloads {
    pub(super) fn progress(&self) -> Option<Job> {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .map(|worker| worker.snapshot())
    }
    pub(super) fn catalog(&self) -> Result<Catalog, Error> {
        // A finished job must never be paired with an older partial inventory.
        let job = self.progress();
        let (root, models) = models::inventory().map_err(|_| Error::Storage)?;
        Ok(Catalog { root, models, job })
    }

    pub(super) fn start(&self, id: &str, action: Action) -> Result<(), Error> {
        let mut current = self.current.lock().unwrap();
        if action == Action::Cancel {
            let job = current
                .as_ref()
                .filter(|job| job.id == id && job.running())
                .ok_or(Error::Job)?;
            job.progress.cancel();
            return Ok(());
        }
        if current.as_ref().is_some_and(|job| job.running()) {
            return Err(Error::ConcurrentPull);
        }
        let job = Arc::new(Worker {
            id: id.to_owned(),
            action,
            total: models::bytes(id).map_err(|_| Error::Job)?,
            progress: Progress::default(),
            state: Mutex::new(JobState::Running),
        });
        let worker = Arc::clone(&job);
        std::thread::Builder::new()
            .name("nova-model".into())
            .spawn(move || worker.run())
            .map_err(|_| Error::Job)?;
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
        assert_eq!(jobs.start("../whisper", Action::Download), Err(Error::Job));
        let job = Arc::new(Worker {
            id: "fixture".into(),
            action: Action::Download,
            total: 10,
            progress: Progress::default(),
            state: Mutex::new(JobState::Running),
        });
        *jobs.current.lock().unwrap() = Some(job.clone());
        assert_eq!(
            jobs.start("whisper", Action::Verify),
            Err(Error::ConcurrentPull)
        );
        assert_eq!(jobs.start("whisper", Action::Cancel), Err(Error::Job));
        assert!(!job.progress.cancelled());
        jobs.start("fixture", Action::Cancel).unwrap();
        assert!(job.progress.cancelled());
        job.run();
        assert_eq!(job.snapshot().state, JobState::Cancelled);
        assert_eq!(jobs.start("fixture", Action::Cancel), Err(Error::Job));
    }
}
