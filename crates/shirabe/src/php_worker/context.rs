//! The Rust half of a worker session: the state that refers to what lives in the PHP worker.
//!
//! `shirabe_php_rpc` keeps one worker per thread (see `shirabe_php_rpc::session`), and this
//! context is kept beside it, so the Rust entity ids, promise ids and PHP entity handles the two
//! halves exchange always name state of the same session. Everything here lives as long as the
//! thread does, as the worker does.

use crate::console::Application;
use crate::installer::InstallerInterface;
use crate::php_worker::console::PhpConsoleApplicationContext;
use crate::php_worker::error_handler;
use crate::php_worker::job::Registry;
use crate::php_worker::rpc::table::RustEntityTable;
use crate::repository::RepositoryInterfaceHandle;
use indexmap::IndexMap;
use shirabe_php_rpc::PhpEntityHandle;

#[derive(Debug, Default)]
pub(crate) struct PhpWorkerContext {
    /// The entities handed to the worker, held while a stub of them lives there.
    pub(crate) entity_table: std::cell::RefCell<RustEntityTable>,
    /// The promises either side holds over the boundary, and the jobs behind the Rust-owned ones.
    pub(crate) jobs: std::cell::RefCell<Registry>,
    /// The installer adapters handed to `InstallationManager::addInstaller` over RPC, keyed by
    /// the entity. `removeInstaller` arrives carrying the same entity, and the manager compares
    /// installers by identity, so the adapter it was given has to be found again rather than
    /// rebuilt.
    pub(crate) installer_proxies:
        std::cell::RefCell<IndexMap<PhpEntityHandle, std::rc::Rc<dyn InstallerInterface>>>,
    /// The adapters of the repositories plugin code constructed, keyed by the entity. A package
    /// keeps only a weak reference to its repository, so the adapter is held here for as long as
    /// the worker runs, the way the worker holds the repository while the Rust side does.
    pub(crate) repository_proxies:
        std::cell::RefCell<IndexMap<PhpEntityHandle, RepositoryInterfaceHandle>>,
    /// The handoff the worker-side console application boots from, read by a worker-hosted
    /// command when it runs.
    pub(crate) console_application:
        std::cell::RefCell<Option<std::rc::Rc<PhpConsoleApplicationContext>>>,
    /// The application answering `__shirabe_run_rust_command` callbacks from the worker's
    /// reverse command stubs.
    pub(crate) reverse_application:
        std::cell::RefCell<Option<std::rc::Weak<std::cell::RefCell<Application>>>>,
    /// The `ErrorHandler::register()` calls made so far, or that they are forwarded.
    pub(crate) error_handler: std::cell::RefCell<error_handler::State>,
    /// Where the worker reads the Composer PHP runtime from, or why it cannot, once resolved:
    /// the bundle is opened in the worker itself.
    pub(crate) runtime_base_path: std::cell::RefCell<Option<Result<bstr::BString, bstr::BString>>>,
    /// Whether the Composer PHP runtime is loaded into the worker.
    pub(crate) composer_php_runtime_loaded: std::cell::Cell<bool>,
    /// Whether the worker's script autoloader is on.
    pub(crate) script_autoloader_enabled: std::cell::Cell<bool>,
    /// The `installed.php` waiting for the Composer PHP runtime to be loaded into the worker.
    pub(crate) pending_installed_versions: std::cell::RefCell<Option<std::path::PathBuf>>,
}

thread_local! {
    static CONTEXT: PhpWorkerContext = PhpWorkerContext::default();
}

/// Runs `f` on this thread's context. The fields are borrowed only for the duration of a table
/// operation: the worker may call back into Rust while a call is in flight.
pub(crate) fn with<R>(f: impl FnOnce(&PhpWorkerContext) -> R) -> R {
    CONTEXT.with(f)
}
