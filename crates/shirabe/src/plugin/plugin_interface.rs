//! ref: composer/src/Composer/Plugin/PluginInterface.php sha1:2a78cfbb3da001e3aa62070227b145ea63ccd950

use crate::composer::ComposerHandle;
use crate::event_dispatcher::EventSubscriberInterface;
use crate::io::IOInterface;
use crate::php_worker::proxy::PhpPluginProxy;
use crate::plugin::Capable;
use bstr::{BStr, BString};
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::php_str;

pub const PLUGIN_API_VERSION: &BStr = php_str(b"2.11.0");

#[php_binding(
    r"Composer\Plugin\PluginInterface",
    proxy = PhpPluginProxy
)]
pub trait PluginInterface: std::any::Any + std::fmt::Debug {
    // The PHP methods return void but may throw; the owned `ComposerHandle` follows the shared
    // handle policy — plugins typically store `$composer` beyond the call.
    fn activate(
        &self,
        composer: ComposerHandle,
        io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()>;

    fn deactivate(
        &self,
        composer: ComposerHandle,
        io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()>;

    fn uninstall(
        &self,
        composer: ComposerHandle,
        io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()>;

    /// PHP: `get_class($plugin)`. Rust has no runtime class name, so each implementor carries
    /// the name PHP would report.
    #[php(rust_only)]
    fn get_class_name(&self) -> BString;

    // PHP-side `instanceof EventSubscriberInterface` / `instanceof Capable` checks map to
    // these downcast accessors.
    #[php(rust_only)]
    fn as_event_subscriber(&self) -> Option<&dyn EventSubscriberInterface> {
        None
    }

    #[php(rust_only)]
    fn as_capable(&self) -> Option<&dyn Capable> {
        None
    }
}
