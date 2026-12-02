//! ref: composer/src/Composer/Installer/PackageEvent.php sha1:281091ce5960f7bef66ca303fea29bacd86f9ebe

use crate::composer::ComposerWeakHandle;
use crate::dependency_resolver::operation::AnyOperation;
use crate::event_dispatcher::{Event, EventFlags, delegate_event_interface_to_inner};
use crate::io::IOInterface;
use crate::repository::InstalledRepositoryInterfaceHandle;
use bstr::BString;
use shirabe_php_binding_macros::php_binding;

/// The operations are shared rather than owned so that the same operation crosses the plugin
/// boundary as one object for both the pre- and the post-event, as it does in PHP.
#[derive(Debug)]
pub struct PackageEvent {
    inner: Event,
    composer: ComposerWeakHandle,
    io: std::rc::Rc<dyn IOInterface>,
    dev_mode: bool,
    local_repo: InstalledRepositoryInterfaceHandle,
    operations: Vec<std::rc::Rc<AnyOperation>>,
    operation: std::rc::Rc<AnyOperation>,
}

#[php_binding(r"Composer\Installer\PackageEvent", members = instance)]
impl PackageEvent {
    pub fn new(
        event_name: impl Into<BString>,
        composer: ComposerWeakHandle,
        io: std::rc::Rc<dyn IOInterface>,
        dev_mode: bool,
        local_repo: InstalledRepositoryInterfaceHandle,
        operations: Vec<std::rc::Rc<AnyOperation>>,
        operation: std::rc::Rc<AnyOperation>,
    ) -> Self {
        Self {
            inner: Event::new(event_name, vec![], EventFlags::default()),
            composer,
            io,
            dev_mode,
            local_repo,
            operations,
            operation,
        }
    }

    pub fn get_name(&self) -> &bstr::BStr {
        self.inner.get_name()
    }

    pub fn get_composer(&self) -> &ComposerWeakHandle {
        &self.composer
    }

    pub fn get_io(&self) -> std::rc::Rc<dyn IOInterface> {
        self.io.clone()
    }

    pub fn is_dev_mode(&self) -> bool {
        self.dev_mode
    }

    pub fn get_local_repo(&self) -> InstalledRepositoryInterfaceHandle {
        self.local_repo.clone()
    }

    pub fn get_operations(&self) -> &Vec<std::rc::Rc<AnyOperation>> {
        &self.operations
    }

    pub fn get_operation(&self) -> &std::rc::Rc<AnyOperation> {
        &self.operation
    }
}

delegate_event_interface_to_inner!(
    PackageEvent,
    inner,
    "Composer\\Installer\\PackageEvent",
    fn as_package_event(&self) -> Option<&PackageEvent> {
        Some(self)
    }
);
