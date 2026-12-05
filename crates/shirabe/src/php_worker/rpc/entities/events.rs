//! The methods the events declare, answered over RPC: the base event's, and those each event
//! class declares beyond it.

use crate::event_dispatcher::{__php_binding_event_interface, EventInterface};
use crate::installer::{
    __php_binding_installer_event, __php_binding_package_event, InstallerEvent, PackageEvent,
};
use crate::php_worker::proxy::PhpEventProxy;
use crate::plugin::{
    __php_binding_command_event, __php_binding_post_file_download_event,
    __php_binding_pre_command_run_event, __php_binding_pre_file_download_event,
    __php_binding_pre_pool_create_event, CommandEvent, PostFileDownloadEvent, PreCommandRunEvent,
    PreFileDownloadEvent, PrePoolCreateEvent,
};
use crate::script::{__php_binding_event, Event as ScriptEvent};
use shirabe_php_binding_macros::php_entity;
use shirabe_php_rpc::codec::DecodeError;
use shirabe_php_rpc::{PhpEntityHandle, PhpThrow};
use shirabe_php_shim::{bformat, display_to_bytes};

#[expect(clippy::disallowed_types, reason = "the message `expect` takes")]
const CONCRETE: &str = "an event crosses as the class of its concrete type";

// TODO(plugin): the originating event of a script event needs the event it wraps proxied the
// other way round.
php_entity! {
    handle: std::rc::Rc<dyn EventInterface>,
    type_error: "an event",
    class_of: |event| {
        event.php_class().map(|class| &**class).ok_or_else(|| {
            // TODO(plugin): an event class without a proxy stub cannot cross the boundary.
            PhpThrow::runtime(bformat!(
                "no proxy stub is available yet for the event `{}`",
                event.get_name()
            ))
        })
    },
    classes: {
        r"Composer\EventDispatcher\Event": {},
        r"Composer\Script\Event": { constructor: unimplemented },
        r"Composer\Installer\PackageEvent": { constructor: unimplemented },
        r"Composer\Installer\InstallerEvent": { constructor: unimplemented },
        r"Composer\Plugin\CommandEvent": { constructor: unimplemented },
        r"Composer\Plugin\PreCommandRunEvent": {},
        r"Composer\Plugin\PreFileDownloadEvent": { constructor: unimplemented },
        r"Composer\Plugin\PostFileDownloadEvent": { constructor: unimplemented },
        r"Composer\Plugin\PrePoolCreateEvent": { constructor: unimplemented },
    },
    methods: {
        r"Composer\EventDispatcher\Event": {
            instance: {
                adapters: __php_binding_event_interface,
                target: dyn EventInterface,
                deref: |event| &**event,
            },
        },
        r"Composer\Script\Event": {
            instance: {
                adapters: __php_binding_event,
                target: ScriptEvent,
                deref: |event| event.as_any().downcast_ref::<ScriptEvent>().expect(CONCRETE),
            },
            unimplemented: [getOriginatingEvent, setOriginatingEvent],
        },
        r"Composer\Installer\PackageEvent": {
            instance: {
                adapters: __php_binding_package_event,
                target: PackageEvent,
                deref: |event| event.as_any().downcast_ref::<PackageEvent>().expect(CONCRETE),
            },
        },
        r"Composer\Installer\InstallerEvent": {
            instance: {
                adapters: __php_binding_installer_event,
                target: InstallerEvent,
                deref: |event| event.as_any().downcast_ref::<InstallerEvent>().expect(CONCRETE),
            },
        },
        r"Composer\Plugin\CommandEvent": {
            instance: {
                adapters: __php_binding_command_event,
                target: CommandEvent,
                deref: |event| event.as_any().downcast_ref::<CommandEvent>().expect(CONCRETE),
            },
            refused: {
                getInput: "the console input cannot cross the boundary",
                getOutput: "the console output cannot cross the boundary",
            },
        },
        r"Composer\Plugin\PreCommandRunEvent": {
            instance: {
                adapters: __php_binding_pre_command_run_event,
                target: PreCommandRunEvent,
                deref: |event| event.as_any().downcast_ref::<PreCommandRunEvent>().expect(CONCRETE),
            },
            refused: {
                getInput: "the console input cannot cross the boundary",
            },
        },
        r"Composer\Plugin\PreFileDownloadEvent": {
            instance: {
                adapters: __php_binding_pre_file_download_event,
                target: PreFileDownloadEvent,
                deref: |event| event.as_any().downcast_ref::<PreFileDownloadEvent>().expect(CONCRETE),
            },
        },
        r"Composer\Plugin\PostFileDownloadEvent": {
            instance: {
                adapters: __php_binding_post_file_download_event,
                target: PostFileDownloadEvent,
                deref: |event| event.as_any().downcast_ref::<PostFileDownloadEvent>().expect(CONCRETE),
            },
        },
        r"Composer\Plugin\PrePoolCreateEvent": {
            instance: {
                adapters: __php_binding_pre_pool_create_event,
                target: PrePoolCreateEvent,
                deref: |event| event.as_any().downcast_ref::<PrePoolCreateEvent>().expect(CONCRETE),
            },
            refused: {
                getRequest: "the Request cannot cross the boundary",
            },
        },
    },
    handlers: { php_object: php_object, from_php_object: from_php_object },
}

/// The event plugin code constructed that an event is the adapter of.
fn php_object(event: &std::rc::Rc<dyn EventInterface>) -> Option<PhpEntityHandle> {
    event
        .as_any()
        .downcast_ref::<PhpEventProxy>()
        .map(|proxy| proxy.php_handle().clone())
}

/// The adapter of an event plugin code constructed. Where an event is expected, PHP lets only an
/// `Event` through.
fn from_php_object(
    handle: &PhpEntityHandle,
) -> Result<Option<std::rc::Rc<dyn EventInterface>>, DecodeError> {
    let proxy = PhpEventProxy::new(handle)
        .map_err(|error| DecodeError::new(display_to_bytes(format_args!("{error:#}"))))?;
    Ok(Some(std::rc::Rc::new(proxy)))
}
