//! `Composer\Util\RemoteFilesystem` has no Rust port. Only PHP's stream layer can serve the
//! requests it takes, so the real class runs in the PHP worker, and `RemoteFilesystem` is
//! re-exported here from the adapter that forwards to it (`php_worker::proxy::remote_filesystem`).
//!
//! `Composer\Util\Silencer` has no Rust port. It lowers PHP's `error_reporting()` level so that
//! warnings and notices raised by the work it wraps are not reported. Rust code raises no PHP
//! errors, so each place where Composer uses it runs the work unguarded instead.

pub mod auth_helper;
pub mod bitbucket;
pub mod composer_mirror;
pub mod config_validator;
pub mod error_handler;
pub mod filesystem;
pub mod forgejo;
pub mod forgejo_repository_data;
pub mod forgejo_url;
pub mod git;
pub mod github;
pub mod gitlab;
pub mod hg;
pub mod http;
pub mod http_downloader;
pub mod ini_helper;
pub mod jobs;
pub mod local_filesystem;
pub mod r#loop;
pub mod no_proxy_pattern;
pub mod package_info;
pub mod package_sorter;
pub mod perforce;
pub mod platform;
pub mod process_executor;
pub mod stream_context_factory;
pub mod stream_context_options;
pub mod svn;
pub mod sync_executor;
pub mod sync_helper;
pub mod tar;
pub mod url;
pub mod zip;

pub use crate::php_worker::proxy::remote_filesystem::*;
pub use auth_helper::*;
pub use bitbucket::*;
pub use composer_mirror::*;
pub use config_validator::*;
pub use error_handler::*;
pub use filesystem::*;
pub use forgejo::*;
pub use forgejo_repository_data::*;
pub use forgejo_url::*;
pub use git::*;
pub use github::*;
pub use gitlab::*;
pub use hg::*;
pub use http_downloader::*;
pub use ini_helper::*;
pub use local_filesystem::*;
pub use no_proxy_pattern::*;
pub use package_info::*;
pub use package_sorter::*;
pub use perforce::*;
pub use platform::*;
pub use process_executor::*;
pub use stream_context_factory::*;
pub use stream_context_options::*;
pub use svn::*;
pub use sync_helper::*;
pub use tar::*;
pub use url::*;
pub use zip::*;
