//! Synchronization of the process-wide state the worker and this process share in PHP's eyes.
//!
//! The worker is a long-lived child: it holds the environment it was handed at spawn, so a
//! `putenv()` or a `$_ENV`/`$_SERVER` write the Rust side makes afterwards is invisible to the
//! PHP code running in it — `@putenv` in a `scripts` entry, the bin dir the event dispatcher
//! prepends to `PATH`, `COMPOSER_DEV_MODE`. The shim records every such write; this module
//! replays the ones the worker has not seen yet in a `SyncGlobalState` frame written ahead of
//! every frame this side sends, so the worker sees them before it runs anything the frame asks
//! for, however deeply the call is nested.
//!
//! TODO(php-runtime): the reverse direction is missing — a write PHP code makes to its own
//! environment is not reflected back into the Rust-side storages.

use crate::frame::Frame;
use crate::session;
use shirabe_php_shim::env_mutations_since;

/// The `SyncGlobalState` frame that carries the changes the worker has not been told about yet,
/// or `None` if there are none. The changes count as told once this returns.
pub(crate) fn outgoing() -> Option<Frame> {
    session::with(|session| {
        let (cursor, env) = env_mutations_since(session.env_synced.get());
        session.env_synced.set(cursor);
        (!env.is_empty()).then_some(Frame::SyncGlobalState { env })
    })
}
