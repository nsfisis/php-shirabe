//! The methods a `Composer\EventDispatcher\EventDispatcher` entity answers over RPC.

use crate::event_dispatcher::{EventDispatcherInterface, EventInterface};
use crate::php_worker::call::PhpCall;
use crate::php_worker::rpc::entity::Call;
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::{PhpThrow, RpcValue};

/// PHP's `is_callable($value)`, answered by the worker because only its own function and class
/// tables can say whether a string or a `[$object, 'method']` pair names something callable.
/// Values that cannot name a callable at all are answered here rather than over a round trip.
pub(crate) fn is_php_callable(value: &RpcValue) -> anyhow::Result<bool> {
    match value {
        RpcValue::String(_)
        | RpcValue::List(_)
        | RpcValue::Array(_)
        | RpcValue::PhpEntityHandle(_) => {
            PhpCall::Function(BStr::new("is_callable")).run(vec![value.clone()])
        }
        _ => Ok(false),
    }
}

/// Calls a PHP callable value in the worker, whatever form it takes: `call_user_func` resolves a
/// closure, a function name and an `[$object, 'method']` pair exactly as the original call site
/// would have.
pub(crate) fn call_php_callable(
    callable: &RpcValue,
    args: Vec<RpcValue>,
) -> anyhow::Result<RpcValue> {
    let mut call_args = Vec::with_capacity(args.len() + 1);
    call_args.push(callable.clone());
    call_args.extend(args);
    PhpCall::Function(BStr::new("call_user_func")).run(call_args)
}

php_entity! {
    handle: std::rc::Rc<dyn EventDispatcherInterface>,
    type_error: "an EventDispatcher",
    classes: {
        r"Composer\EventDispatcher\EventDispatcher": {},
    },
    methods: {
        r"Composer\EventDispatcher\EventDispatcher": {
            handwritten: { module: self },
            unimplemented: [
                addListener,
                addSubscriber,
                dispatchInstallerEvent,
                dispatchPackageEvent,
                dispatchScript,
                hasEventListeners,
                removeListener,
                setRunScripts,
            ],
        },
    },
}

fn dispatch(
    dispatcher: &std::rc::Rc<dyn EventDispatcherInterface>,
    call: &mut Call<'_>,
) -> Result<RpcValue, PhpThrow> {
    let name = call.arg::<Option<BString>>(0)?;
    let event = call.optional_entity::<std::rc::Rc<dyn EventInterface>>(1)?;
    let listeners = dispatcher
        .dispatch(name.as_ref().map(|name| name.as_bstr()), event)
        .map_err(call.failed())?;
    Ok(RpcValue::Int(listeners))
}
