//! The threads `ClassMapGenerator::scan_paths()` parses files on. They outlive a scan, since a
//! project is scanned directory by directory and a new thread has to warm up its regex caches.

use crate::php_file_parser::PhpFileParser;
use bstr::{BString, ByteSlice as _};
use indexmap::IndexMap;

#[derive(Debug, Clone)]
pub(crate) struct ParseThreadPool {
    max_threads: Option<usize>,
    /// Holds `None` if files are to be parsed on the calling thread.
    thread_pool: std::sync::Arc<std::sync::OnceLock<Option<rayon::ThreadPool>>>,
}

impl ParseThreadPool {
    const BATCH_SIZE: usize = 8;

    pub(crate) fn new(max_threads: Option<usize>) -> Self {
        Self {
            max_threads,
            thread_pool: std::sync::Arc::new(std::sync::OnceLock::new()),
        }
    }

    pub(crate) fn start_scan(&self) -> ScanSession {
        let (result_sender, result_receiver) = std::sync::mpsc::channel();
        ScanSession {
            pool: self.clone(),
            spawned_count: 0,
            pending_files: vec![],
            result_sender,
            result_receiver,
            results: IndexMap::new(),
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    fn thread_pool(&self) -> Option<&rayon::ThreadPool> {
        self.thread_pool
            .get_or_init(|| {
                // TODO(perf): parsing stops scaling at a few threads, and one thread per logical
                // CPU is slower than this cap.
                let thread_count = self.max_threads.unwrap_or_else(|| {
                    std::thread::available_parallelism()
                        .map_or(1, std::num::NonZeroUsize::get)
                        .min(4)
                });
                // The PHP version lookup behind the extra types talks to the PHP runtime, so it
                // runs on this thread before any worker starts. If it fails, every file is parsed
                // sequentially so that the failure is reported for the first file PHP would parse.
                if thread_count < 2 || PhpFileParser::get_extra_types().is_err() {
                    return None;
                }
                Some(
                    rayon::ThreadPoolBuilder::new()
                        .num_threads(thread_count)
                        .build()
                        .expect("failed to start the parse threads"),
                )
            })
            .as_ref()
    }
}

/// Parses the files of one scan, which are numbered from 0 in the order they are pushed.
#[derive(Debug)]
pub(crate) struct ScanSession {
    pool: ParseThreadPool,
    spawned_count: usize,
    pending_files: Vec<BString>,
    result_sender:
        std::sync::mpsc::Sender<Vec<(usize, std::thread::Result<anyhow::Result<Vec<BString>>>)>>,
    result_receiver:
        std::sync::mpsc::Receiver<Vec<(usize, std::thread::Result<anyhow::Result<Vec<BString>>>)>>,
    results: IndexMap<usize, std::thread::Result<anyhow::Result<Vec<BString>>>>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ScanSession {
    pub(crate) fn push(&mut self, file_path: BString) {
        self.pending_files.push(file_path);
        if self.pending_files.len() >= ParseThreadPool::BATCH_SIZE {
            self.spawn_pending_files();
        }
    }

    /// Every file must have been pushed before.
    pub(crate) fn wait_for_result(&mut self, index: usize) -> anyhow::Result<Vec<BString>> {
        // A scan of less than one batch is not worth the handover.
        if self.spawned_count > 0 && !self.pending_files.is_empty() {
            self.spawn_pending_files();
        }
        if let Some(pending_index) = index.checked_sub(self.spawned_count) {
            return PhpFileParser::find_classes(self.pending_files[pending_index].as_bstr());
        }
        let result = loop {
            if let Some(result) = self.results.swap_remove(&index) {
                break result;
            }
            self.results.extend(
                self.result_receiver
                    .recv()
                    .expect("the session holds a sender itself"),
            );
        };
        result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
    }

    fn spawn_pending_files(&mut self) {
        let Some(thread_pool) = self.pool.thread_pool() else {
            return;
        };
        let first_index = self.spawned_count;
        let files = std::mem::take(&mut self.pending_files);
        self.spawned_count += files.len();
        let result_sender = self.result_sender.clone();
        let cancelled = std::sync::Arc::clone(&self.cancelled);
        thread_pool.spawn(move || {
            let results = files
                .into_iter()
                .enumerate()
                .take_while(|_| !cancelled.load(std::sync::atomic::Ordering::Relaxed))
                .map(|(offset, file_path)| {
                    // rayon aborts the process if a panic leaves a spawned job.
                    let result = std::panic::catch_unwind(|| {
                        PhpFileParser::find_classes(file_path.as_bstr())
                    });
                    (first_index + offset, result)
                })
                .collect();
            // This only fails once the session is dropped, when nobody waits for the results.
            let _ = result_sender.send(results);
        });
    }
}

impl Drop for ScanSession {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
