//! Rust adapters for entities living in the PHP child process: a plugin, an installer, a
//! capability, a command, an event, a `RemoteFilesystem`, a repository. Each holds the entity's PHP entity
//! handle and forwards the Rust trait or methods it implements over RPC.

mod capability;
mod command;
mod event;
mod installer;
mod plugin;
pub mod remote_filesystem;
mod repository;

/// An adapter for an entity living in the PHP child process, whose trait impl
/// `#[php_binding(.., proxy = ..)]` generates: the entity the calls go to.
pub(crate) trait PhpProxy {
    fn php_handle(&self) -> &shirabe_php_rpc::PhpEntityHandle;
}

pub use capability::*;
pub use command::*;
pub use event::*;
pub use installer::*;
pub use plugin::*;
pub use repository::*;
