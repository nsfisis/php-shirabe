//! The process-wide state the worker shares with this process: environment writes made on either
//! side reach the other one before it runs anything else.

use bstr::BStr;
use indexmap::IndexMap;
use shirabe_php_rpc::{
    PhpThrow, RpcValue, RustMethodDispatcher, WorkerConfig, WorkerHooks, call_function, install,
};
use shirabe_php_shim::{os_str_from_bytes, putenv};

/// Answers the worker's `set_env(key, value)`, which sets the variable on this side, and
/// `set_env_and_read_back(key, value)`, which also asks the worker, in a nested call, what
/// `getenv()` reads for it there.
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
