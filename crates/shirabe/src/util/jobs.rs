//! The jobs the services of a `Loop` run, as `Loop::wait()` counts, waits for and aborts them.
//!
//! This module has no Composer counterpart. Composer's `HttpDownloader` and `ProcessExecutor`
//! count their own jobs; here a request or a process is a future that whoever awaits it owns, so
//! the services record the ones in flight here instead. Jobs that code outside the Rust side
//! starts on them (plugin code in the PHP worker) are reported by the [`ForeignJobs`] the embedder
//! installs.

use crate::util::{HttpDownloader, ProcessExecutor};
use indexmap::IndexMap;

/// The service a job is counted against: the one whose `countActiveJobs()` reports it and whose
/// tick drives it. Each `HttpDownloader` and `ProcessExecutor` gets a key of its own when it is
/// built, never given to another service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobOwner(u64);

impl JobOwner {
    pub(crate) fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    pub(crate) fn http_downloader(
        downloader: &std::rc::Rc<std::cell::RefCell<HttpDownloader>>,
    ) -> Self {
        downloader.borrow().job_owner()
    }

    pub(crate) fn process_executor(
        process: &std::rc::Rc<std::cell::RefCell<ProcessExecutor>>,
    ) -> Self {
        process.borrow().job_owner()
    }
}

/// The jobs started on the services by code the Rust side does not run itself, and the awaits
/// parked on promises only that code settles.
pub trait ForeignJobs {
    /// How many such jobs are active on `owner`.
    fn count(&self, owner: JobOwner) -> i64;

    /// Polls the jobs active on `owners` from inside a wait. Returns whether any are left.
    fn poll_in_wait(
        &self,
        owners: &[JobOwner],
        cx: &mut std::task::Context<'_>,
    ) -> anyhow::Result<bool>;

    /// The awaits parked on a promise the foreign code has not settled yet.
    fn parked_awaits(&self) -> Vec<u64>;

    /// Fails the parked awaits `ids`: nothing is left that could settle them.
    fn fail_awaits(&self, ids: &[u64]);
}

static FOREIGN_JOBS: std::sync::OnceLock<&'static (dyn ForeignJobs + Sync)> =
    std::sync::OnceLock::new();

/// Installs the [`ForeignJobs`] of the process. A second installation is ignored.
pub fn install_foreign_jobs(jobs: &'static (dyn ForeignJobs + Sync)) {
    let _ = FOREIGN_JOBS.set(jobs);
}

/// The installed [`ForeignJobs`]; none when nothing outside the Rust side can start a job.
pub(crate) fn foreign_jobs() -> Option<&'static (dyn ForeignJobs + Sync)> {
    FOREIGN_JOBS.get().copied()
}

/// The requests and processes the Rust side started for itself and has not finished awaiting.
#[derive(Debug, Default)]
struct InternalJobs {
    jobs: IndexMap<u64, (JobOwner, Option<futures::future::AbortHandle>)>,
    next_id: u64,
}

thread_local! {
    static INTERNAL_JOBS: std::cell::RefCell<InternalJobs> =
        std::cell::RefCell::new(InternalJobs::default());
}

/// Records a request or process the Rust side started for itself on `owner`, until the guard is
/// dropped. `abort_handle` lets `abortJobs()` cancel it.
pub(crate) fn record_internal_job(
    owner: JobOwner,
    abort_handle: Option<futures::future::AbortHandle>,
) -> InternalJobGuard {
    INTERNAL_JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        let id = jobs.next_id;
        jobs.next_id += 1;
        jobs.jobs.insert(id, (owner, abort_handle));
        InternalJobGuard(id)
    })
}

#[derive(Debug)]
pub(crate) struct InternalJobGuard(u64);

impl Drop for InternalJobGuard {
    fn drop(&mut self) {
        INTERNAL_JOBS.with(|jobs| {
            jobs.borrow_mut().jobs.shift_remove(&self.0);
        });
    }
}

/// How many jobs are active on `owner`, the ones the Rust side started for itself and the foreign
/// ones: what Composer's `countActiveJobs()` reports to `Loop::wait()`.
pub(crate) fn count_active_jobs(owner: JobOwner) -> i64 {
    let internal = INTERNAL_JOBS.with(|jobs| {
        jobs.borrow()
            .jobs
            .values()
            .filter(|(job_owner, _)| *job_owner == owner)
            .count() as i64
    });
    internal + foreign_jobs().map_or(0, |foreign| foreign.count(owner))
}

/// Cancels the requests the Rust side is awaiting on `owners`, or on every service when `owners`
/// is `None`.
pub fn abort_internal_jobs(owners: Option<&[JobOwner]>) {
    let handles: Vec<futures::future::AbortHandle> = INTERNAL_JOBS.with(|jobs| {
        jobs.borrow()
            .jobs
            .values()
            .filter(|(owner, _)| owners.is_none_or(|owners| owners.contains(owner)))
            .filter_map(|(_, handle)| handle.clone())
            .collect()
    });
    for handle in handles {
        handle.abort();
    }
}
