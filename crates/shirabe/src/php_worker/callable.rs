//! The PHP callables `EventDispatcher` invokes in the worker: a subscriber's listener method, a
//! `Class::method` script, and a `scripts` Command class.

use crate::event_dispatcher::{CallableObject, EventInterface};
use crate::php_worker::call::PhpCall;
use crate::php_worker::rpc::entity::entity_value;
use crate::php_worker::runtime::{PhpRuntime, ensure_script_autoloader};
use crate::php_worker::throwable::throw_into_error;
use bstr::{BStr, BString};
use shirabe_php_rpc::{PhpEntityHandle, PhpThrow, RpcValue};
use shirabe_php_shim::{PhpMixed, RuntimeException, bformat};

/// The event as the argument a PHP callable receives: a proxy stub of the event's class.
fn event_argument(
    event: &std::rc::Rc<std::cell::RefCell<dyn EventInterface>>,
    callee: BString,
) -> anyhow::Result<RpcValue> {
    // TODO(plugin): an event class without a proxy stub cannot cross the boundary.
    entity_value(event).map_err(|_| -> anyhow::Error {
        RuntimeException::new(bformat!(
            "no proxy stub is available yet for the event `{}` dispatched to {callee}",
            event.borrow().get_name()
        ))
        .into()
    })
}

/// The object half of an `[$object, $method]` callable when the object lives in the PHP worker.
#[derive(Debug)]
pub struct PhpCallableObject {
    handle: PhpEntityHandle,
}

impl PhpCallableObject {
    pub fn new(handle: PhpEntityHandle) -> Self {
        Self { handle }
    }
}

impl CallableObject for PhpCallableObject {
    fn get_class_name(&self) -> BString {
        self.handle.class().to_owned()
    }

    fn is_callable_method(&self, method_name: &BStr) -> anyhow::Result<bool> {
        ensure_script_autoloader()?;
        PhpCall::Function(BStr::new("is_callable")).run(vec![RpcValue::List(vec![
            RpcValue::PhpEntityHandle(self.handle.clone()),
            RpcValue::string(method_name),
        ])])
    }

    fn call_method_with_event(
        &self,
        method_name: &BStr,
        event: &std::rc::Rc<std::cell::RefCell<dyn EventInterface>>,
    ) -> anyhow::Result<bool> {
        let argument = event_argument(event, bformat!("{}::{method_name}", self.handle.class()))?;
        let value: RpcValue = PhpCall::Method(&self.handle, method_name).run(vec![argument])?;
        Ok(matches!(value, RpcValue::Bool(false)))
    }

    fn is_same_object(&self, other: &dyn CallableObject) -> bool {
        (other as &dyn std::any::Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| other.handle == self.handle)
    }
}

/// `$className::$methodName($event)` for a `Class::method` script.
pub(crate) fn call_static_with_event(
    runtime: &PhpRuntime,
    class_name: &BStr,
    method_name: &BStr,
    event: &std::rc::Rc<std::cell::RefCell<dyn EventInterface>>,
) -> anyhow::Result<PhpMixed> {
    let argument = event_argument(event, bformat!("{class_name}::{method_name}"))?;
    // The event stub the script receives hands out stubs of the Composer object graph, and
    // those extend and implement the real Composer contracts (`PackageInterface` and the
    // rest), which only the Composer PHP runtime carries.
    runtime.run(
        PhpCall::StaticMethod(class_name, method_name),
        vec![argument],
    )
}

shirabe_php_rpc::rpc_value_record! {
    /// What `__shirabe_run_command_script` reports about the run of a `scripts` Command class: the exit status,
    /// or the exception it ended with and whether Composer would have caught that exception.
    #[derive(Debug)]
    struct ScriptCommandResult {
        status: Option<i64>,
        output: BString,
        throw: Option<RpcValue>,
        caught: bool,
    }
}

/// How a `scripts` Command class run by [`run_command_script`] ended.
#[derive(Debug)]
pub(crate) struct CommandScriptOutcome {
    /// The exit status, `None` when the run threw.
    pub(crate) status: Option<i64>,
    /// What the command wrote to its output.
    pub(crate) output: BString,
    /// The exception the run ended with.
    pub(crate) throw: Option<anyhow::Error>,
    /// Whether Composer would have caught [`Self::throw`] (it is an `\Exception`).
    pub(crate) caught: bool,
}

/// Runs the `scripts` Command class `class_name` for the event `event_name`. PHP hosts the
/// command in a throwaway, bare `Symfony\Component\Console\Application` (NOT Composer's
/// Application), built by `__shirabe_run_command_script` in the worker.
///
/// TODO(plugin): the BufferedOutput has to go. The command has to run against the real output
/// stream, the way upstream hands the live output object of `$this->io` to `$app->run()`;
/// collecting the output and writing the buffer back once the run has returned is not a
/// substitute.
pub(crate) fn run_command_script(
    runtime: &PhpRuntime,
    class_name: &BStr,
    event_name: &BStr,
    verbosity: i64,
    decorated: bool,
    input: &BStr,
) -> anyhow::Result<CommandScriptOutcome> {
    let result: ScriptCommandResult = runtime.run(
        PhpCall::Function(BStr::new("__shirabe_run_command_script")),
        vec![
            RpcValue::string(class_name),
            RpcValue::string(event_name),
            RpcValue::Int(verbosity),
            RpcValue::Bool(decorated),
            RpcValue::string(input),
        ],
    )?;
    Ok(CommandScriptOutcome {
        status: result.status,
        output: result.output,
        throw: result
            .throw
            .map(|throw| throw_into_error(PhpThrow::from_rpc_value(throw))),
        caught: result.caught,
    })
}
