//! ref: composer/src/Composer/EventDispatcher/EventSubscriberInterface.php sha1:7f4a6ec660663030ead98fa0f6a545554ee63b7d

use crate::event_dispatcher::CallableObject;
use crate::php_worker::proxy::{PhpPluginProxy, subscribed_events};
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;

/// Represents one event's subscriber info: method name only, method+priority, or multiple handlers.
#[derive(Debug)]
pub enum SubscribedEventEntry {
    Method(BString),
    MethodWithPriority(BString, Option<i64>),
    Methods(Vec<(BString, Option<i64>)>),
}

// The trait deviates from the PHP shape in two deliberate ways: the PHP-side static
// `getSubscribedEvents()` takes `&self` here (the receiver carries which class to ask, and an
// associated function would not be dyn-compatible), and it is fallible because a PHP-implemented
// subscriber answers over RPC.
#[php_binding(
    r"Composer\EventDispatcher\EventSubscriberInterface",
    proxy = PhpPluginProxy
)]
pub trait EventSubscriberInterface {
    /// Returns an array of event names this subscriber wants to listen to.
    #[php(custom = subscribed_events)]
    fn get_subscribed_events(&self) -> anyhow::Result<IndexMap<BString, SubscribedEventEntry>>;

    /// The subscriber as the object half of the `[$subscriber, $method]` array callables
    /// `addSubscriber` registers.
    #[php(rust_only)]
    fn as_callable_object(&self) -> std::rc::Rc<dyn CallableObject>;
}
