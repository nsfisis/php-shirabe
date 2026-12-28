//! `EventInterface` adapter for an event living in the PHP child process.

use crate::event_dispatcher::{EventFlags, EventInterface};
use crate::php_worker::call::PhpCall;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_rpc::PhpEntityHandle;
use shirabe_php_shim::PhpMixed;

/// `EventInterface` adapter for an event plugin code constructed and dispatched through a
/// dispatcher of the Rust side. The event crosses back to PHP listeners as the object plugin code
/// built; the Rust side reads its name, arguments and flags once, since `Event` sets them only in
/// its constructor, and forwards its propagation state.
#[derive(Debug)]
pub struct PhpEventProxy {
    handle: PhpEntityHandle,
    name: BString,
    arguments: Vec<BString>,
    flags: EventFlags,
}

impl PhpEventProxy {
    pub(crate) fn new(handle: &PhpEntityHandle) -> anyhow::Result<Self> {
        let name = PhpCall::Method(handle, BStr::new("getName")).run(vec![])?;
        let arguments = PhpCall::Method(handle, BStr::new("getArguments")).run(vec![])?;
        let mut extra: IndexMap<BString, PhpMixed> =
            PhpCall::Method(handle, BStr::new("getFlags")).run(vec![])?;
        let mut flags = EventFlags::default();
        if let Some(PhpMixed::String(input)) = extra.get(&b"script-alias-input"[..]) {
            flags.script_alias_input = Some(input.clone());
            extra.shift_remove(&b"script-alias-input"[..]);
        }
        if let Some(PhpMixed::Bool(optimize)) = extra.get(&b"optimize"[..]) {
            flags.optimize = Some(*optimize);
            extra.shift_remove(&b"optimize"[..]);
        }
        flags.extra = extra;
        Ok(Self {
            handle: handle.clone(),
            name,
            arguments,
            flags,
        })
    }

    pub(crate) fn php_handle(&self) -> &PhpEntityHandle {
        &self.handle
    }
}

impl EventInterface for PhpEventProxy {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn php_class(&self) -> Option<&'static BStr> {
        None
    }

    fn get_name(&self) -> &BStr {
        self.name.as_ref()
    }

    fn get_arguments(&self) -> &Vec<BString> {
        &self.arguments
    }

    fn get_flags(&self) -> &EventFlags {
        &self.flags
    }

    fn is_propagation_stopped(&self) -> anyhow::Result<bool> {
        PhpCall::Method(&self.handle, BStr::new("isPropagationStopped")).run(vec![])
    }

    fn stop_propagation(&self) -> anyhow::Result<()> {
        PhpCall::Method(&self.handle, BStr::new("stopPropagation")).run::<PhpMixed>(vec![])?;
        Ok(())
    }
}
