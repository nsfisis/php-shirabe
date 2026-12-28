//! The methods a `Symfony\Component\Process\Process` entity answers over RPC.

use crate::php_worker::rpc::entity::Call;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::{PhpThrow, RpcValue, ToRpcValue};
use shirabe_php_shim::PhpMixed;

shirabe_php_rpc::rpc_value_record! {
    /// Everything `Shirabe\RustProcessStub` answers about the terminated process behind it.
    #[derive(Debug, Clone)]
    pub(crate) struct ProcessFacts {
        exit_code: Option<i64>,
        exit_code_text: Option<BString>,
        output: BString,
        error_output: BString,
        signaled: bool,
        term_signal: i64,
        stopped: bool,
        stop_signal: i64,
        command_line: BString,
        working_directory: Option<std::path::PathBuf>,
        env: IndexMap<BString, PhpMixed>,
        timeout: Option<f64>,
        start_time: f64,
    }
}

impl ProcessFacts {
    /// Reads what the stub answers out of a child that ran to its exit. Nothing about a
    /// terminated process changes afterwards, so the facts are read once, when its promise
    /// settles.
    pub(crate) fn of(mut process: shirabe_symfony_process::Process) -> anyhow::Result<Self> {
        Ok(Self {
            exit_code: process.get_exit_code()?,
            exit_code_text: process.get_exit_code_text()?,
            output: process.get_output()?,
            error_output: process.get_error_output()?,
            signaled: process.has_been_signaled()?,
            term_signal: process.get_term_signal()?,
            stopped: process.has_been_stopped()?,
            stop_signal: process.get_stop_signal()?,
            command_line: process.get_command_line(),
            working_directory: process.get_working_directory(),
            env: process.get_env().clone(),
            timeout: process.get_timeout(),
            start_time: process.get_start_time()?,
        })
    }
}

// A child a `ProcessExecutor` job ran to its exit.
php_entity! {
    handle: std::rc::Rc<ProcessFacts>,
    type_error: "a Process",
    classes: {
        r"Shirabe\RustProcessStub": {},
    },
    methods: {
        r"Shirabe\RustProcessStub": {
            handwritten: { module: self },
        },
    },
}

/// Everything the stub answers about the terminated process behind it, read in one round
/// trip.
fn __shirabe_facts(
    process: &std::rc::Rc<ProcessFacts>,
    _: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    Ok(ProcessFacts::clone(process).to_rpc_value())
}
