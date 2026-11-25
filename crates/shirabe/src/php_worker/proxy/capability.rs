//! `Capability` adapters for capability entities living in the PHP child process.

use crate::command::BaseCommand;
use crate::php_worker::call::PhpCall;
use crate::php_worker::proxy::{PhpCommandProxy, plugin_value};
use crate::php_worker::rpc::entity::entity_value;
use crate::php_worker::runtime::{self, PhpRuntime};
use crate::php_worker::throwable::throw_into_error;
use crate::plugin::capability::{Capability, CommandProvider};
use crate::plugin::{CapabilityArgument, PluginInterface};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_rpc::{PhpEntityHandle, RpcValue, ToRpcValue as _};
use shirabe_php_shim::{UnexpectedValueException, bformat};

/// `new $capabilityClass($ctorArgs)` with `$ctorArgs['plugin'] = $plugin`: the capability
/// constructor receives the plugin instance itself. A PHP-implemented plugin already has an
/// entity in the child's PHP entity table; a Rust-implemented one crosses as a Rust entity handle
/// to its entity.
pub(crate) fn new_capability_object(
    runtime: &PhpRuntime,
    capability_class: &BStr,
    ctor_args: IndexMap<BString, CapabilityArgument>,
    plugin: &std::rc::Rc<std::cell::RefCell<dyn PluginInterface>>,
) -> anyhow::Result<PhpEntityHandle> {
    let mut args: IndexMap<BString, RpcValue> = IndexMap::new();
    for (key, value) in ctor_args {
        let value = match value {
            CapabilityArgument::Composer(composer) => {
                entity_value(&composer).map_err(throw_into_error)?
            }
            CapabilityArgument::IO(io) => entity_value(&io).map_err(throw_into_error)?,
            CapabilityArgument::Value(value) => value.to_rpc_value(),
        };
        args.insert(key, value);
    }
    args.insert(BString::from("plugin"), plugin_value(plugin)?);
    runtime.new_object(
        capability_class,
        vec![RpcValue::Array(args.into_iter().collect())],
    )
}

/// `Capability` adapter for a capability entity living in the PHP child process, for
/// capability interfaces that add no methods of their own (the plain
/// `Composer\Plugin\Capability\Capability` marker).
#[derive(Debug)]
pub struct PhpCapabilityProxy {
    handle: PhpEntityHandle,
}

impl PhpCapabilityProxy {
    pub(crate) fn new(handle: PhpEntityHandle) -> Self {
        Self { handle }
    }

    /// For testing only: the PHP entity handle, whose class and interface list answer the
    /// `assertInstanceOf` checks PHPUnit makes on a capability.
    pub fn __handle(&self) -> &PhpEntityHandle {
        &self.handle
    }

    /// For testing only: reads a public property of the capability entity in the child. Unlike
    /// `PhpPluginProxy::__get_property` the value keeps its RPC value form, so a test can assert
    /// the object identity behind a handle instead of only the plain data around it.
    pub fn __get_property(&self, name: &BStr) -> anyhow::Result<RpcValue> {
        PhpCall::Function(BStr::new("__shirabe_get_property")).run(vec![
            RpcValue::PhpEntityHandle(self.handle.clone()),
            RpcValue::string(name),
        ])
    }
}

impl Capability for PhpCapabilityProxy {}

/// For testing only: recovers the PHP-backed proxy behind a capability so tests can read
/// capability properties the way PHPUnit asserts `$capability->args`.
pub fn __as_php_capability_proxy(capability: &dyn Capability) -> Option<&PhpCapabilityProxy> {
    (capability as &dyn std::any::Any).downcast_ref::<PhpCapabilityProxy>()
}

/// `CommandProvider` adapter for a capability entity living in the PHP child process.
#[derive(Debug)]
pub struct PhpCommandProviderProxy {
    handle: PhpEntityHandle,
}

impl PhpCommandProviderProxy {
    pub(crate) fn new(handle: PhpEntityHandle) -> Self {
        Self { handle }
    }
}

impl Capability for PhpCommandProviderProxy {
    fn as_command_provider(&self) -> Option<&dyn CommandProvider> {
        Some(self)
    }
}

impl CommandProvider for PhpCommandProviderProxy {
    fn get_commands(
        &self,
    ) -> anyhow::Result<Vec<std::rc::Rc<std::cell::RefCell<dyn BaseCommand>>>> {
        let value: RpcValue =
            PhpCall::Method(&self.handle, BStr::new("getCommands")).run(Vec::new())?;
        // PHP's getCommands(): array is unenforceable over RPC, and a
        // `Vec<Box<dyn BaseCommand>>` asserts every element up front, so the two checks
        // Application::getPluginCommands performs on the raw value live here, with its
        // messages.
        let items = match value {
            RpcValue::List(items) => items,
            RpcValue::Array(map) => map.into_values().collect(),
            _ => {
                return Err(UnexpectedValueException::new(bformat!(
                    "Plugin capability {} failed to return an array from getCommands",
                    self.handle.class()
                ))
                .into());
            }
        };
        let mut commands: Vec<std::rc::Rc<std::cell::RefCell<dyn BaseCommand>>> = Vec::new();
        for item in items {
            let command_handle = match item {
                RpcValue::PhpEntityHandle(handle) => handle,
                _ => return Err(invalid_command_error(&self.handle)),
            };
            if !runtime::is_a(&command_handle, BStr::new("Composer\\Command\\BaseCommand"))? {
                return Err(invalid_command_error(&self.handle));
            }
            commands.push(std::rc::Rc::new(std::cell::RefCell::new(
                PhpCommandProxy::new(command_handle)?,
            )));
        }
        Ok(commands)
    }
}

fn invalid_command_error(capability: &PhpEntityHandle) -> anyhow::Error {
    UnexpectedValueException::new(bformat!("Plugin capability {} returned an invalid value, we expected an array of Composer\\Command\\BaseCommand objects", capability.class()))
    .into()
}
