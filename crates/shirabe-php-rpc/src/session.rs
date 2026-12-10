//! The worker session: the PHP worker and everything that refers to the state inside it.
//!
//! A session belongs to one thread. The thread spawns its worker on first use and ends it when the
//! thread ends, and the PHP entity handles and the environment and working directory the worker has
//! been told about live beside it. The embedder keeps the Rust half of the session (the entities it hands to PHP, the
//! jobs behind its promises) per thread as well, so a handle minted on one thread is never looked
//! up on another: each thread talks to a worker of its own.
//!
//! Calls nest: a dispatcher serving a request from the worker may call back into it, and such a
//! call runs in the same session as the outer one.

use crate::transport::{RefuseCallbacks, RustMethodDispatcher};
use crate::value::PhpEntityHandleTable;
use crate::worker::{Worker, WorkerConfig};

/// What the embedder plugs into every session. It is installed once per process, before any
/// session spawns its worker.
#[derive(Clone, Copy)]
pub struct WorkerHooks {
    /// Builds the [`WorkerConfig`] a worker is spawned with. It is asked at spawn time, so a
    /// setting that depends on the environment sees the environment of that moment.
    pub config: fn() -> WorkerConfig,
    /// Serves the requests the worker makes while a call into it is in flight, on the thread of
    /// the session they arrive in.
    pub dispatcher: &'static (dyn RustMethodDispatcher + Sync),
}

impl WorkerHooks {
    /// The hooks of an embedder that adds nothing to the worker and whose calls never run code
    /// that calls back.
    pub const STANDALONE: WorkerHooks = WorkerHooks {
        config: WorkerConfig::default,
        dispatcher: &RefuseCallbacks,
    };
}

static HOOKS: std::sync::OnceLock<WorkerHooks> = std::sync::OnceLock::new();

/// Installs the embedder's hooks. A second installation is ignored.
pub fn install(hooks: WorkerHooks) {
    let _ = HOOKS.set(hooks);
}

pub(crate) fn hooks() -> &'static WorkerHooks {
    HOOKS.get().unwrap_or_else(|| {
        panic!(
            "PHP RPC: the worker is used before shirabe_php_rpc::install is called; it would lack \
             the embedder's settings and entry points for the rest of the process"
        )
    })
}

#[derive(Default)]
pub(crate) struct Session {
    pub(crate) worker: std::cell::RefCell<Option<Worker>>,
    pub(crate) php_entity_handles: std::cell::RefCell<PhpEntityHandleTable>,
    /// How many recorded environment mutations the worker has been told about.
    pub(crate) env_synced: std::cell::Cell<usize>,
    /// The working directory the worker has been told about, if any.
    pub(crate) cwd_synced: std::cell::RefCell<Option<std::path::PathBuf>>,
}

thread_local! {
    static SESSION: Session = Session::default();
}

/// Runs `f` on this thread's session.
pub(crate) fn with<R>(f: impl FnOnce(&Session) -> R) -> R {
    SESSION.with(f)
}

/// Runs `f` on this thread's session, unless the thread is ending and the session is gone.
pub(crate) fn try_with<R>(f: impl FnOnce(&Session) -> R) -> Option<R> {
    SESSION.try_with(f).ok()
}

/// Whether this thread's session has spawned its worker. Callers that only need to mirror state
/// into an already-running worker use this to avoid spawning a worker that would have nothing to
/// observe.
pub fn worker_is_running() -> bool {
    with(|session| session.worker.borrow().is_some())
}
