//! The command and operation `Composer\Composer` holds for telemetry are set on the Rust side. The
//! real class in the PHP worker holds a copy, which the requests that PHP code makes there report.

use crate::composer::{get_running_command, get_running_operation};
use crate::php_worker::call::PhpCall;
use crate::php_worker::context;
use bstr::{BStr, BString};
use shirabe_php_rpc::RpcValue;

/// Sets the copy in the worker. Called right after the Composer PHP runtime is loaded there, before
/// any plugin or script code runs.
pub(crate) fn push_pending() -> anyhow::Result<()> {
    if let Some(command) = get_running_command() {
        push_running_command(Some(command))?;
    }
    if let Some(operation) = get_running_operation() {
        push_running_operation(Some(operation))?;
    }
    Ok(())
}

/// Pushes `Composer::$runningCommand` into the worker, which resets `Composer::$runningOperation`
/// there. Until the Composer PHP runtime is loaded, [`push_pending`] is what sets the copy.
pub(crate) fn push_running_command(command: Option<BString>) -> anyhow::Result<()> {
    push("setRunningCommand", command)
}

/// Pushes `Composer::$runningOperation` into the worker. See [`push_running_command`].
pub(crate) fn push_running_operation(operation: Option<BString>) -> anyhow::Result<()> {
    push("setRunningOperation", operation)
}

fn push(setter: impl AsRef<[u8]>, value: Option<BString>) -> anyhow::Result<()> {
    if !context::with(|context| context.composer_php_runtime_loaded.get()) {
        return Ok(());
    }
    let value = value.map_or(RpcValue::Null, RpcValue::string);
    PhpCall::StaticMethod(BStr::new("Composer\\Composer"), BStr::new(setter.as_ref()))
        .run::<RpcValue>(vec![value])?;
    Ok(())
}
