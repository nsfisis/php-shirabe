//! Shared tokio runtime bridge for integration tests.
//!
//! Holds a single process-wide `multi_thread` Runtime, and every test bridges into async code
//! through it.
#![allow(dead_code)]

static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> = std::sync::LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
});

pub fn run<F: std::future::Future>(future: F) -> F::Output {
    RUNTIME.block_on(future)
}
