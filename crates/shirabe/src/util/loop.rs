//! ref: composer/src/Composer/Util/Loop.php sha1:2b94cf47b787ec4fe488ef819f3542bb94648184

use crate::util::jobs::{self, JobOwner};
use crate::util::{HttpDownloader, ProcessExecutor};
use futures::StreamExt as _;
use shirabe_php_shim::microtime;
use shirabe_symfony_console::helper::ProgressBar;

#[derive(Debug)]
pub struct Loop {
    http_downloader: std::rc::Rc<HttpDownloader>,
    process_executor: Option<std::rc::Rc<ProcessExecutor>>,
    /// The services whose jobs a wait waits for.
    job_owners: Vec<JobOwner>,
    /// Test-only seam. Always `None` in production; see [`Loop::__mock_active_jobs`].
    active_jobs_mock: Option<std::cell::RefCell<std::collections::VecDeque<i64>>>,
}

impl Loop {
    pub fn new(
        http_downloader: std::rc::Rc<HttpDownloader>,
        process_executor: Option<std::rc::Rc<ProcessExecutor>>,
    ) -> Self {
        http_downloader.enable_async();

        let process_executor = process_executor.inspect(|pe| {
            pe.enable_async();
        });

        let mut job_owners = vec![JobOwner::http_downloader(&http_downloader)];
        if let Some(process_executor) = &process_executor {
            job_owners.push(JobOwner::process_executor(process_executor));
        }
        Self {
            http_downloader,
            process_executor,
            job_owners,
            active_jobs_mock: None,
        }
    }

    pub fn get_http_downloader(&self) -> &std::rc::Rc<HttpDownloader> {
        &self.http_downloader
    }

    pub fn get_process_executor(&self) -> Option<&std::rc::Rc<ProcessExecutor>> {
        self.process_executor.as_ref()
    }

    pub async fn wait<'p>(
        &self,
        promises: Vec<
            std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + 'p>>,
        >,
        progress: Option<&mut ProgressBar>,
    ) -> anyhow::Result<()> {
        self.wait_with_on_progress(promises, progress, None).await
    }

    pub async fn wait_with_on_progress<'p>(
        &self,
        promises: Vec<
            std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + 'p>>,
        >,
        mut progress: Option<&mut ProgressBar>,
        on_progress: Option<&dyn Fn(i64)>,
    ) -> anyhow::Result<()> {
        let mut pending: futures::stream::FuturesUnordered<_> = promises.into_iter().collect();
        let mut uncaught: Option<anyhow::Error> = None;
        let owners = self.job_owners.clone();
        // The awaits a wait further up the stack is parked on are not this group's.
        let foreign = jobs::foreign_jobs();
        let parked_before = foreign.map_or_else(Vec::new, |foreign| foreign.parked_awaits());
        let mut progress_started = false;
        let mut last_update = 0.0;
        let mut progress_error: Option<anyhow::Error> = None;

        std::future::poll_fn(|cx| {
            // PHP's jobs start inside `add()` / `executeAsync()`, before the wait; these futures
            // start on their first poll, so the bar is sized after the first pass over them.
            while let std::task::Poll::Ready(Some(result)) = pending.poll_next_unpin(cx) {
                if let Err(e) = result
                    && uncaught.is_none()
                {
                    uncaught = Some(e);
                }
            }

            // PHP's wait ends when the two services report no active job, which covers the jobs
            // plugin code started on them and never waited on. Those back Rust-owned promises in
            // the promise registry, which is empty in a run that never started the plugin worker.
            let jobs_left =
                match foreign.map_or(Ok(false), |foreign| foreign.poll_in_wait(&owners, cx)) {
                    Ok(jobs_left) => jobs_left,
                    Err(e) => {
                        if uncaught.is_none() {
                            uncaught = Some(e);
                        }
                        false
                    }
                };

            let mut active_jobs = 0;
            if let Some(progress) = progress.as_deref_mut() {
                let mut update = || -> anyhow::Result<()> {
                    if !progress_started {
                        progress_started = true;
                        progress.start(Some(self.count_active_jobs()))?;
                    }
                    active_jobs = self.count_active_jobs();
                    if microtime() - last_update > 0.1 {
                        last_update = microtime();
                        progress.set_progress(progress.get_max_steps() - active_jobs)?;
                        if let Some(on_progress) = on_progress
                            && progress.get_max_steps() > 0
                        {
                            on_progress(100 * progress.get_progress() / progress.get_max_steps());
                        }
                    }
                    Ok(())
                };
                if let Err(e) = update() {
                    progress_error = Some(e);
                    return std::task::Poll::Ready(());
                }
            }

            if self.active_jobs_mock.is_some() && active_jobs > 0 {
                cx.waker().wake_by_ref();
                return std::task::Poll::Pending;
            }

            if pending.is_empty() && !jobs_left {
                return std::task::Poll::Ready(());
            }

            // A promise plugin code built settles only while PHP code runs. With no job left to
            // push a settle and every remaining future parked on such a promise, nothing can run
            // that code any more; PHP spins in its wait loop forever at this point.
            if !jobs_left
                && !pending.is_empty()
                && let Some(foreign) = foreign
            {
                let parked: Vec<u64> = foreign
                    .parked_awaits()
                    .into_iter()
                    .filter(|id| !parked_before.contains(id))
                    .collect();
                if parked.len() >= pending.len() {
                    foreign.fail_awaits(&parked);
                }
            }

            std::task::Poll::Pending
        })
        .await;

        if let Some(e) = progress_error {
            return Err(e);
        }

        // as we skip progress updates if they are too quick, make sure we do one last one here at 100%
        if let Some(progress) = progress {
            progress.finish()?;
            if let Some(on_progress) = on_progress {
                on_progress(100);
            }
        }

        uncaught.map_or(Ok(()), Err)
    }

    /// For testing only. Answers `HttpDownloader::countActiveJobs()` with each of `counts` in turn,
    /// like a PHPUnit mock of the downloader.
    pub fn __mock_active_jobs(&mut self, counts: impl IntoIterator<Item = i64>) {
        self.active_jobs_mock = Some(std::cell::RefCell::new(counts.into_iter().collect()));
    }

    fn count_active_jobs(&self) -> i64 {
        if let Some(counts) = &self.active_jobs_mock {
            return counts
                .borrow_mut()
                .pop_front()
                .expect("no more calls were expected");
        }
        self.job_owners
            .iter()
            .copied()
            .map(jobs::count_active_jobs)
            .sum()
    }

    pub fn abort_jobs(&self) {
        // TODO(async): only the requests the Rust side awaits on the downloader are cancelled.
        // PHP cancels every promise of the groups being waited on, which also reaches the
        // processes they started.
        jobs::abort_internal_jobs(Some(&self.job_owners));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::io::{IOInterface, NullIO};
    use crate::util::StreamContextOptions;
    use crate::util::sync_executor::block_on;
    use shirabe_symfony_console::output::BufferedOutput;

    #[test]
    fn wait_advances_progress_over_active_jobs() {
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
        let config = std::rc::Rc::new(Config::new(false, None));
        let http_downloader = std::rc::Rc::new(
            HttpDownloader::new(io, config, StreamContextOptions::new(), true).unwrap(),
        );
        let process_executor = std::rc::Rc::new(ProcessExecutor::new(None));
        let r#loop = Loop::new(http_downloader, Some(process_executor.clone()));

        let output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
            None, false, None,
        )));
        let mut progress = ProgressBar::new(output.clone(), 0, 0.0);

        let promises: Vec<
            std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>>>>,
        > = (0..2)
            .map(|_| {
                let process = process_executor.execute_async(&["sleep", "0.2"], None);
                Box::pin(async move { process.await.map(|_| ()) })
                    as std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>>>>
            })
            .collect();

        block_on(r#loop.wait(promises, Some(&mut progress))).unwrap();

        assert_eq!(2, progress.get_max_steps());
        let rendered = output.borrow().fetch();
        assert!(rendered.starts_with(b" 0/2 ["), "{rendered:?}");
        assert!(
            rendered.ends_with(b" 2/2 [============================] 100%"),
            "{rendered:?}"
        );
    }
}
