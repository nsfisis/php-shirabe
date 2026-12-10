//! The process-wide state the worker shares with this process: environment writes made on either
//! side reach the other one before it runs anything else.

use bstr::BStr;
use indexmap::IndexMap;
use shirabe_php_rpc::{
    PhpThrow, RpcValue, RustMethodDispatcher, WorkerConfig, WorkerHooks, call_function, install,
};
use shirabe_php_shim::{
    PHP_ENV, PHP_SERVER, chdir, getcwd, getenv, os_str_from_bytes, path_to_bytes, putenv,
};

/// Answers the worker's `set_env(key, value)`, which sets the variable on this side,
/// `set_env_and_read_back(key, value)`, which also asks the worker, in a nested call, what
/// `getenv()` reads for it there, `get_env(key)`, which reads it on this side, and `get_cwd()`, which
/// reads the working directory on this side.
struct Dispatcher;

impl RustMethodDispatcher for Dispatcher {
    fn dispatch(
        &self,
        _entity_id: u64,
        _method_name: &BStr,
        _args: Vec<RpcValue>,
        _out_params: &mut IndexMap<u32, RpcValue>,
    ) -> Result<RpcValue, PhpThrow> {
        unreachable!("the tests hand no Rust entity to the worker")
    }

    fn call_function(
        &self,
        function_name: &BStr,
        args: Vec<RpcValue>,
    ) -> Result<RpcValue, PhpThrow> {
        if function_name == "get_cwd" {
            return Ok(RpcValue::String(path_to_bytes(&getcwd().unwrap()).into()));
        }
        if function_name == "get_env" {
            let [RpcValue::String(key)] = &args[..] else {
                panic!("unexpected arguments: {args:?}");
            };
            return Ok(match getenv(os_str_from_bytes(key)) {
                Some(value) => RpcValue::String(value.into_encoded_bytes().into()),
                None => RpcValue::Bool(false),
            });
        }
        let [RpcValue::String(key), RpcValue::String(value)] = &args[..] else {
            panic!("unexpected arguments: {args:?}");
        };
        let mut assignment = key.clone();
        assignment.push(b'=');
        assignment.extend_from_slice(value);
        unsafe { putenv(os_str_from_bytes(&assignment)) }.unwrap();
        match &**function_name {
            b"set_env" => Ok(RpcValue::Null),
            b"set_env_and_read_back" => {
                call_function("getenv", vec![RpcValue::String(key.clone())]).unwrap()
            }
            _ => panic!("unexpected function: {function_name:?}"),
        }
    }

    fn construct(&self, _class: &BStr, _ctor_args: Vec<RpcValue>) -> Result<u64, PhpThrow> {
        unreachable!("the tests construct no Rust entity")
    }

    fn call_static(
        &self,
        _class: &BStr,
        _method_name: &BStr,
        _args: Vec<RpcValue>,
    ) -> Result<RpcValue, PhpThrow> {
        unreachable!("the tests call no Rust static method")
    }

    fn release(&self, _entity_id: u64) {
        unreachable!("the tests hand no Rust entity to the worker")
    }
}

fn install_hooks() {
    // As `main` does: the superglobals are snapshots of the environment the process starts with.
    std::sync::LazyLock::force(&PHP_ENV);
    std::sync::LazyLock::force(&PHP_SERVER);
    install(WorkerHooks {
        config: WorkerConfig::default,
        dispatcher: &Dispatcher,
    });
}

fn php_eval(code: impl AsRef<[u8]>) -> RpcValue {
    install_hooks();
    call_function("__shirabe_eval", vec![RpcValue::string(code.as_ref())])
        .expect("eval request failed")
        .expect("eval threw")
}

#[test]
fn a_rust_side_write_reaches_the_worker_before_the_next_call() {
    php_eval("return null;");
    unsafe { putenv("SHIRABE_TEST_RUST_WRITE=1") }.unwrap();
    assert_eq!(
        php_eval("return getenv('SHIRABE_TEST_RUST_WRITE');"),
        RpcValue::string("1")
    );
    unsafe { putenv("SHIRABE_TEST_RUST_WRITE") }.unwrap();
    assert_eq!(
        php_eval("return getenv('SHIRABE_TEST_RUST_WRITE');"),
        RpcValue::Bool(false)
    );
}

#[test]
fn a_rust_side_write_reaches_the_worker_in_a_nested_call() {
    assert_eq!(
        php_eval(
            "return \\Shirabe\\RpcRuntime::callRustFunction(\
                'set_env_and_read_back', ['SHIRABE_TEST_NESTED_WRITE', 'nested']);"
        ),
        RpcValue::string("nested")
    );
}

#[test]
fn a_rust_side_write_reaches_the_worker_with_the_answer_to_its_call() {
    assert_eq!(
        php_eval(
            "\\Shirabe\\RpcRuntime::callRustFunction('set_env', ['SHIRABE_TEST_ANSWER_WRITE', 'answer']);
            return getenv('SHIRABE_TEST_ANSWER_WRITE');"
        ),
        RpcValue::string("answer")
    );
}

#[test]
fn a_worker_side_write_reaches_this_side_with_the_answer_to_a_call() {
    php_eval(
        "putenv('SHIRABE_TEST_WORKER_PROCESS=process');
        $_ENV['SHIRABE_TEST_WORKER_ENV'] = 'env';
        $_SERVER['SHIRABE_TEST_WORKER_SERVER'] = 'server';
        $_SERVER['SHIRABE_TEST_WORKER_NOT_A_STRING'] = ['array'];",
    );
    assert_eq!(
        getenv("SHIRABE_TEST_WORKER_PROCESS"),
        Some("process".into())
    );
    assert_eq!(
        PHP_ENV.lock().unwrap().get("SHIRABE_TEST_WORKER_ENV"),
        Some("env".into())
    );
    assert_eq!(
        PHP_SERVER.lock().unwrap().get("SHIRABE_TEST_WORKER_SERVER"),
        Some("server".into())
    );
    assert_eq!(
        PHP_SERVER
            .lock()
            .unwrap()
            .get("SHIRABE_TEST_WORKER_NOT_A_STRING"),
        None
    );
    assert_eq!(getenv("SHIRABE_TEST_WORKER_ENV"), None);
    assert_eq!(
        PHP_ENV.lock().unwrap().get("SHIRABE_TEST_WORKER_PROCESS"),
        None
    );

    php_eval(
        "putenv('SHIRABE_TEST_WORKER_PROCESS');
        unset($_ENV['SHIRABE_TEST_WORKER_ENV'], $_SERVER['SHIRABE_TEST_WORKER_SERVER']);",
    );
    assert_eq!(getenv("SHIRABE_TEST_WORKER_PROCESS"), None);
    assert_eq!(PHP_ENV.lock().unwrap().get("SHIRABE_TEST_WORKER_ENV"), None);
    assert_eq!(
        PHP_SERVER.lock().unwrap().get("SHIRABE_TEST_WORKER_SERVER"),
        None
    );
}

#[test]
fn a_worker_side_write_reaches_this_side_with_a_call_from_the_worker() {
    assert_eq!(
        php_eval(
            "putenv('SHIRABE_TEST_WORKER_CALL=called');
            return \\Shirabe\\RpcRuntime::callRustFunction('get_env', ['SHIRABE_TEST_WORKER_CALL']);"
        ),
        RpcValue::string("called")
    );
}

/// The only test of this binary that changes the working directory, which belongs to the whole
/// process.
#[test]
fn the_working_directory_follows_the_side_that_changes_it() {
    php_eval("return null;");
    let original = getcwd().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    std::fs::create_dir(dir.join("worker")).unwrap();
    std::fs::create_dir(dir.join("nested")).unwrap();

    chdir(&dir).unwrap();
    assert_eq!(
        php_eval("return getcwd();"),
        RpcValue::String(path_to_bytes(&dir).into())
    );

    php_eval("chdir('worker');");
    assert_eq!(getcwd(), Some(dir.join("worker")));

    assert_eq!(
        php_eval(
            "chdir('../nested'); return \\Shirabe\\RpcRuntime::callRustFunction('get_cwd', []);"
        ),
        RpcValue::String(path_to_bytes(&dir.join("nested")).into())
    );

    chdir(&original).unwrap();
    assert_eq!(
        php_eval("return getcwd();"),
        RpcValue::String(path_to_bytes(&original).into())
    );
}
