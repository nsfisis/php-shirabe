//! Shirabe-specific integration tests for the subscriber plugin path: upstream Composer
//! has no test that exercises `addSubscriber`/`getSubscribedEvents` through a real plugin, so
//! these tests use a Shirabe-owned fixture (`fixtures/subscriber-v1`) instead of a ported one.

use crate::async_runtime::run;
use crate::php_worker::lock_php_worker;
use crate::plugin_installer_test::{SetUp, new_installer, set_up};
use bstr::BStr;
use shirabe::installer::InstallerInterface;
use shirabe::package::PackageInterfaceHandle;
use shirabe::package::loader::{ArrayLoader, JsonLoader, JsonLoaderInput};
use shirabe_php_shim::path_to_bytes;

fn subscriber_fixture_package() -> PackageInterfaceHandle {
    let loader = JsonLoader::new(Box::new(ArrayLoader::new(None, false)));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/plugin/fixtures/subscriber-v1/composer.json");
    loader
        .load(JsonLoaderInput::String(
            path_to_bytes(&path.canonicalize().unwrap()).into(),
        ))
        .unwrap()
}

/// Installs the subscriber fixture plugin: activate runs in the PHP child and
/// `addSubscriber` registers its listeners with the event dispatcher.
fn install_subscriber_plugin(set_up: &SetUp) {
    let installer = new_installer(set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();
    run(installer.install(&set_up.repository, subscriber_fixture_package())).unwrap();
    assert_eq!("activate subscriber-v1\n", set_up.io.get_output());
}

fn dispatch(set_up: &SetUp, event_name: &BStr) -> i64 {
    let dispatcher = set_up.composer.get_event_dispatcher();
    let result = dispatcher.dispatch(Some(event_name), None);
    result.unwrap()
}

#[test]
fn test_subscriber_listener_receives_event() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    // 'post-install-cmd' => 'onPostInstall' (bare method-name shape); the listener calls
    // $event->getName() back over RPC.
    let return_code = dispatch(&set_up, BStr::new("post-install-cmd"));

    assert_eq!(0, return_code);
    assert_eq!(
        "activate subscriber-v1\nsubscriber saw post-install-cmd\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_subscriber_listeners_run_in_priority_order() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    // 'shirabe-priority-event' => [['early', 10], ['late', -10]] (multi-handler shape).
    let return_code = dispatch(&set_up, BStr::new("shirabe-priority-event"));

    assert_eq!(0, return_code);
    assert_eq!(
        "activate subscriber-v1\nearly listener\nlate listener\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_subscriber_listener_returning_false_sets_return_code() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    // 'shirabe-false-event' => ['returnsFalse', 0] (method+priority shape); PHP maps a false
    // listener return to exit code 1.
    let return_code = dispatch(&set_up, BStr::new("shirabe-false-event"));

    assert_eq!(1, return_code);
    assert_eq!(
        "activate subscriber-v1\nfailing listener\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_listener_can_dispatch_through_the_same_dispatcher() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    // 'shirabe-reentrant-event' => 'dispatchesNested': the listener dispatches an event without
    // listeners through `$composer->getEventDispatcher()` while the outer dispatch is running.
    let return_code = dispatch(&set_up, BStr::new("shirabe-reentrant-event"));

    assert_eq!(0, return_code);
    assert_eq!(
        "activate subscriber-v1\nnested dispatch returned 0\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_listener_can_dispatch_its_own_event_through_the_same_dispatcher() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    // 'shirabe-dispatching-event' => 'dispatchesPayloadEvent': the listener constructs an `Event`
    // subclass carrying a payload and dispatches it through `$composer->getEventDispatcher()`.
    // The listener subscribed to it gets that very object and stops its propagation, so the
    // lower-priority listener does not run.
    let return_code = dispatch(&set_up, BStr::new("shirabe-dispatching-event"));

    assert_eq!(0, return_code);
    assert_eq!(
        concat!(
            "activate subscriber-v1\n",
            "payload listener same=true payload=the payload arguments=[\"first-argument\"] flags={\"custom-flag\":true}\n",
            "payload dispatch returned 0 stopped=true\n",
        ),
        set_up.io.get_output()
    );
}

#[test]
fn test_listener_reaches_a_private_property_of_the_config() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    // 'shirabe-config-property-event' => 'touchesConfigProperty': the listener reads and changes
    // in place the private `$config` of `$composer->getConfig()` from a closure bound to it, and
    // the change reaches the Config of the Rust side once control leaves the worker.
    let return_code = dispatch(&set_up, BStr::new("shirabe-config-property-event"));

    assert_eq!(0, return_code);
    assert_eq!(
        "activate subscriber-v1\nconfig property before=300 after=1234 isset=false\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_remove_plugin_removes_its_subscribed_listeners() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    assert_eq!(0, dispatch(&set_up, BStr::new("post-install-cmd")));

    // The worker is shared across tests: when another test already defined the plugin class,
    // this install registered it under a `_composer_tmpN` rename (as upstream does).
    let plugin = set_up
        .pm
        .borrow()
        .get_plugins()
        .iter()
        .find(|p| p.get_class_name().starts_with(b"Subscriber\\Plugin"))
        .expect("the subscriber plugin is registered")
        .clone();
    set_up.pm.borrow_mut().remove_plugin(&plugin).unwrap();

    // removePlugin removed the plugin's `[$subscriber, 'onPostInstall']` listener, so the
    // second dispatch produces no further output.
    let return_code = dispatch(&set_up, BStr::new("post-install-cmd"));

    assert_eq!(0, return_code);
    assert_eq!(
        "activate subscriber-v1\nsubscriber saw post-install-cmd\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_unrelated_event_does_not_reach_the_subscriber() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    install_subscriber_plugin(&set_up);

    let return_code = dispatch(&set_up, BStr::new("shirabe-unrelated-event"));

    assert_eq!(0, return_code);
    assert_eq!("activate subscriber-v1\n", set_up.io.get_output());
}
