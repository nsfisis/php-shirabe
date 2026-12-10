//! Synchronization of the process-wide state the worker and this process share in PHP's eyes.
//!
//! The worker is a long-lived child: it holds the environment it was handed at spawn, so a
//! `putenv()` or a `$_ENV`/`$_SERVER` write the Rust side makes afterwards is invisible to the
//! PHP code running in it — `@putenv` in a `scripts` entry, the bin dir the event dispatcher
//! prepends to `PATH`, `COMPOSER_DEV_MODE` — and a write a plugin makes there, such as
//! `Platform::putEnv()`, is invisible to the Rust side. The working directory is the same: a
//! `chdir()` on one side, such as the one `global` makes into the Composer home, leaves the other
//! where it was. Each side sends the changes the other has not seen yet in a `SyncGlobalState`
//! frame written ahead of every frame it sends, so the other side sees them before it runs anything
//! the frame asks for, however deeply the call is nested.

use crate::frame::Frame;
use crate::session;
use shirabe_php_shim::{EnvMutation, apply_env_mutations, chdir, env_mutations_since, getcwd};

/// The `SyncGlobalState` frame that carries the changes the worker has not been told about yet,
/// or `None` if there are none. The changes count as told once this returns.
///
/// A working directory that no longer exists has no path to send, and the worker stays where it
/// is, as PHP code that cannot `getcwd()` cannot `chdir()` back to it either. The same goes for one
/// removed before the worker gets to it.
pub(crate) fn outgoing() -> Option<Frame> {
    session::with(|session| {
        let (cursor, env) = env_mutations_since(session.env_synced.get());
        session.env_synced.set(cursor);
        let mut cwd_synced = session.cwd_synced.borrow_mut();
        let cwd = getcwd().filter(|cwd| cwd_synced.as_ref() != Some(cwd));
        if let Some(cwd) = &cwd {
            *cwd_synced = Some(cwd.clone());
        }
        (!env.is_empty() || cwd.is_some()).then_some(Frame::SyncGlobalState { env, cwd })
    })
}

/// Applies the changes a `SyncGlobalState` frame from the worker carries.
pub(crate) fn incoming(
    env: Vec<EnvMutation>,
    cwd: Option<std::path::PathBuf>,
) -> anyhow::Result<()> {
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
    if let Some(cwd) = cwd {
        // A directory removed since the worker read its path is one it could not have sent.
        if let Err(e) = chdir(&cwd)
            && cwd.is_dir()
        {
            let cwd = cwd.display();
            anyhow::bail!(
                "failed to follow the PHP worker into its working directory {cwd}: {e:#}"
            );
        }
        session::with(|session| *session.cwd_synced.borrow_mut() = Some(cwd));
    }
    Ok(())
}
