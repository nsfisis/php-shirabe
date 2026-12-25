//! `Composer\InstalledVersions` lives in the PHP worker, where the code that reads it (plugins and
//! scripts) runs: the state `FilesystemRepository` writes is pushed there.

use crate::php_worker::call::PhpCall;
use crate::php_worker::context;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_rpc::{RpcValue, ToRpcValue};
use shirabe_php_shim::{PhpMixed, path_to_bytes};

/// Defers validating and loading `installed.php` into the worker's `InstalledVersions` until the
/// Composer PHP runtime is loaded there (see [`load_pending`]). Only the first path is kept, as
/// Composer loads the file only while `InstalledVersions` is not defined yet.
pub(crate) fn safely_load(path: &std::path::Path) {
    context::with(|context| {
        let mut pending = context.pending_installed_versions.borrow_mut();
        if pending.is_none() {
            *pending = Some(path.to_path_buf());
        }
    });
}

/// Runs the deferred [`safely_load`] in the PHP worker. Called right after the Composer PHP
/// runtime is loaded there, before any plugin or script code runs.
pub(crate) fn load_pending() -> anyhow::Result<()> {
    let path = context::with(|context| context.pending_installed_versions.borrow_mut().take());
    if let Some(path) = path {
        PhpCall::Function(BStr::new("__shirabe_safely_load_installed_versions"))
            .run::<RpcValue>(vec![RpcValue::string(path_to_bytes(&path))])?;
    }
    Ok(())
}

/// Pushes `InstalledVersions::$installed` into the worker: reloads its `InstalledVersions` with
/// `versions`, the data just written to `{repo_dir}/installed.php`. Skipped when no worker is
/// running or the Composer PHP runtime is not loaded there: `InstalledVersions` comes with the
/// runtime, and so does every piece of PHP code that could observe the state.
pub(crate) fn push_installed(
    versions: IndexMap<BString, PhpMixed>,
    repo_dir: &std::path::Path,
) -> anyhow::Result<()> {
    if !shirabe_php_rpc::worker_is_running()
        || !context::with(|context| context.composer_php_runtime_loaded.get())
    {
        return Ok(());
    }
    PhpCall::Function(BStr::new("__shirabe_installed_versions_reload")).run::<RpcValue>(vec![
        PhpMixed::Array(versions).to_rpc_value(),
        RpcValue::string(path_to_bytes(repo_dir)),
    ])?;
    Ok(())
}
