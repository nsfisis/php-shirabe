//! ref: composer/src/Composer/Package/RootPackage.php sha1:ea647c4d9027dc1c7e7d30543cc6148b36822357

use crate::package::{
    CompletePackage, Link, PackageInterface, RootPackageInterface,
    delegate_complete_package_interface_to_inner, delegate_package_interface_to_inner,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{PhpMixed, PhpProp, impl_php_class, php_str};

#[derive(Debug, Clone)]
pub struct RootPackage {
    pub(crate) inner: CompletePackage,
    minimum_stability: PhpProp<BString>,
    prefer_stable: PhpProp<bool>,
    stability_flags: PhpProp<std::rc::Rc<IndexMap<BString, i64>>>,
    config: PhpProp<std::rc::Rc<IndexMap<BString, PhpMixed>>>,
    references: PhpProp<std::rc::Rc<IndexMap<BString, BString>>>,
    aliases: PhpProp<std::rc::Rc<Vec<IndexMap<BString, BString>>>>,
}

#[php_binding(r"Composer\Package\RootPackage", members = constructor)]
impl RootPackage {
    pub const DEFAULT_PRETTY_VERSION: &'static BStr = php_str(b"1.0.0+no-version-set");

    #[php(name = "__construct")]
    pub fn new(name: BString, version: BString, pretty_version: BString) -> Self {
        let inner = CompletePackage::new(name, version, pretty_version);
        Self {
            inner,
            minimum_stability: PhpProp::new("stable".into()),
            prefer_stable: PhpProp::new(false),
            stability_flags: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            config: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            references: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            aliases: PhpProp::new(std::rc::Rc::new(Vec::new())),
        }
    }

    pub fn replace_version(&self, version: BString, pretty_version: BString) {
        self.inner.replace_version(version, pretty_version);
    }

    pub fn set_release_date(&self, release_date: Option<chrono::DateTime<chrono::FixedOffset>>) {
        self.inner.set_release_date(release_date);
    }

    pub fn set_published_date(
        &self,
        published_date: Option<chrono::DateTime<chrono::FixedOffset>>,
    ) {
        self.inner.set_published_date(published_date);
    }
}

impl_php_class!(RootPackage, r"Composer\Package\RootPackage");

impl RootPackageInterface for RootPackage {
    fn set_minimum_stability(&self, minimum_stability: BString) {
        self.minimum_stability.set(minimum_stability);
    }

    fn get_minimum_stability(&self) -> BString {
        self.minimum_stability.cloned()
    }

    fn set_stability_flags(&self, stability_flags: IndexMap<BString, i64>) {
        self.stability_flags.set(std::rc::Rc::new(stability_flags));
    }

    fn get_stability_flags(&self) -> std::rc::Rc<IndexMap<BString, i64>> {
        self.stability_flags.cloned()
    }

    fn set_prefer_stable(&self, prefer_stable: bool) {
        self.prefer_stable.set(prefer_stable);
    }

    fn get_prefer_stable(&self) -> bool {
        self.prefer_stable.cloned()
    }

    fn set_config(&self, config: IndexMap<BString, PhpMixed>) {
        self.config.set(std::rc::Rc::new(config));
    }

    fn get_config(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.config.cloned()
    }

    fn set_references(&self, references: IndexMap<BString, BString>) {
        self.references.set(std::rc::Rc::new(references));
    }

    fn get_references(&self) -> std::rc::Rc<IndexMap<BString, BString>> {
        self.references.cloned()
    }

    fn set_aliases(&self, aliases: Vec<IndexMap<BString, BString>>) {
        self.aliases.set(std::rc::Rc::new(aliases));
    }

    fn get_aliases(&self) -> std::rc::Rc<Vec<IndexMap<BString, BString>>> {
        self.aliases.cloned()
    }

    fn set_requires(&self, requires: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.set_requires(requires);
        Ok(())
    }

    fn set_dev_requires(&self, dev_requires: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.set_dev_requires(dev_requires);
        Ok(())
    }

    fn set_conflicts(&self, conflicts: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.set_conflicts(conflicts);
        Ok(())
    }

    fn set_provides(&self, provides: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.set_provides(provides);
        Ok(())
    }

    fn set_replaces(&self, replaces: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.set_replaces(replaces);
        Ok(())
    }

    fn set_autoload(&self, autoload: IndexMap<BString, PhpMixed>) {
        self.inner.inner.set_autoload(autoload);
    }

    fn set_dev_autoload(&self, dev_autoload: IndexMap<BString, PhpMixed>) {
        self.inner.inner.set_dev_autoload(dev_autoload);
    }

    fn set_suggests(&self, suggests: IndexMap<BString, BString>) {
        self.inner.inner.set_suggests(suggests);
    }

    fn set_extra(&self, extra: IndexMap<BString, PhpMixed>) {
        self.inner.inner.set_extra(extra);
    }

    fn as_package_interface(&self) -> &dyn PackageInterface {
        self
    }
}

delegate_complete_package_interface_to_inner!(RootPackage, inner);

delegate_package_interface_to_inner!(RootPackage, inner);
