//! Synchronization of the process-wide state the worker and this process share in PHP's eyes.
//!
//! The worker is a long-lived child: it holds the environment it was handed at spawn, so a
//! `putenv()` or a `$_ENV`/`$_SERVER` write the Rust side makes afterwards is invisible to the
//! PHP code running in it — `@putenv` in a `scripts` entry, the bin dir the event dispatcher
//! prepends to `PATH`, `COMPOSER_DEV_MODE` — and a write a plugin makes there, such as
//! `Platform::putEnv()`, is invisible to the Rust side. Each side sends the writes the other has
//! not seen yet in a `SyncGlobalState` frame written ahead of every frame it sends, so the other
//! side sees them before it runs anything the frame asks for, however deeply the call is nested.

use crate::frame::Frame;
use crate::session;
use shirabe_php_shim::{EnvMutation, apply_env_mutations, env_mutations_since};

/// The `SyncGlobalState` frame that carries the changes the worker has not been told about yet,
/// or `None` if there are none. The changes count as told once this returns.
pub(crate) fn outgoing() -> Option<Frame> {
    session::with(|session| {
        let (cursor, env) = env_mutations_since(session.env_synced.get());
        session.env_synced.set(cursor);
        (!env.is_empty()).then_some(Frame::SyncGlobalState { env })
    })
}

/// Applies the changes a `SyncGlobalState` frame from the worker carries.
pub(crate) fn incoming(env: Vec<EnvMutation>) {
    // SAFETY: the writes are those PHP code made while this thread waited for it, which Composer
    // makes in its only thread.
    let recorded = unsafe { apply_env_mutations(env) };
    session::with(|session| {
        // The worker already holds what it wrote. Writes recorded in between by another thread are
        // still to be sent.
        if session.env_synced.get() == recorded.start {
            session.env_synced.set(recorded.end);
        }
    });
}
