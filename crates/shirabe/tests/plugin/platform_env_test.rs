//! Environment writes a plugin makes through Composer's own `Platform` in the worker, which Composer
//! makes in its only process, reach the Rust side's `Platform`.

use crate::php_worker::{load_composer_php_runtime, lock_php_worker, php_call_static};
use bstr::BString;
use shirabe::util::Platform;
use shirabe_php_rpc::RpcValue;
use shirabe_php_shim::getenv;

#[test]
fn a_put_env_in_the_worker_reaches_the_rust_side() {
    let _worker = lock_php_worker();
    load_composer_php_runtime();

    php_call_static(
        "Composer\\Util\\Platform",
        "putEnv",
        vec![
            RpcValue::string("SHIRABE_TEST_PLATFORM_PUT_ENV"),
            RpcValue::string("plugin"),
        ],
    );
    assert_eq!(
        Platform::get_env("SHIRABE_TEST_PLATFORM_PUT_ENV"),
        Some(BString::from("plugin"))
    );
    assert_eq!(
        getenv("SHIRABE_TEST_PLATFORM_PUT_ENV"),
        Some("plugin".into())
    );

    php_call_static(
        "Composer\\Util\\Platform",
        "clearEnv",
        vec![RpcValue::string("SHIRABE_TEST_PLATFORM_PUT_ENV")],
    );
    assert_eq!(Platform::get_env("SHIRABE_TEST_PLATFORM_PUT_ENV"), None);
}
