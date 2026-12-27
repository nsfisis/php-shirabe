//! ref: composer/src/Composer/Package/RootAliasPackage.php sha1:4ce3293acb03778811142181959f6b2fe0c1d4c7

use crate::package::{
    CompleteAliasPackage, CompletePackageHandle, Link, PackageInterface, RootPackageHandle,
    RootPackageInterface, delegate_complete_package_interface_to_inner,
    delegate_package_interface_to_inner,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, impl_php_class};

#[derive(Debug, Clone)]
pub struct RootAliasPackage {
    pub(crate) inner: CompleteAliasPackage,
    // overrides CompleteAliasPackage::alias_of with the more specific RootPackage type
    pub(crate) alias_of: RootPackageHandle,
}

impl RootAliasPackage {
    pub fn new(
        alias_of: RootPackageHandle,
        version: BString,
        pretty_version: BString,
    ) -> anyhow::Result<Self> {
        let inner = CompleteAliasPackage::new(
            CompletePackageHandle::from(alias_of.clone()),
            version,
            pretty_version,
        )?;
        Ok(Self { inner, alias_of })
    }

    pub fn get_alias_of(&self) -> RootPackageHandle {
        self.alias_of.clone()
    }

    pub fn set_root_package_alias(&self, value: bool) {
        self.inner.set_root_package_alias(value);
    }

    pub fn is_root_package_alias(&self) -> bool {
        self.inner.is_root_package_alias()
    }

    pub fn has_self_version_requires(&self) -> bool {
        self.inner.has_self_version_requires()
    }
}

impl_php_class!(RootAliasPackage, r"Composer\Package\RootAliasPackage");

delegate_package_interface_to_inner!(RootAliasPackage, inner);

impl RootPackageInterface for RootAliasPackage {
    fn get_aliases(&self) -> std::rc::Rc<Vec<IndexMap<BString, BString>>> {
        self.alias_of.get_aliases()
    }

    fn get_minimum_stability(&self) -> BString {
        self.alias_of.get_minimum_stability()
    }

    fn get_stability_flags(&self) -> std::rc::Rc<IndexMap<BString, i64>> {
        self.alias_of.get_stability_flags()
    }

    fn get_references(&self) -> std::rc::Rc<IndexMap<BString, BString>> {
        self.alias_of.get_references()
    }

    fn get_prefer_stable(&self) -> bool {
        self.alias_of.get_prefer_stable()
    }

    fn get_config(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.alias_of.get_config()
    }

    fn set_requires(&self, requires: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.requires.set(std::rc::Rc::new(
            self.inner
                .inner
                .replace_self_version_dependencies(requires.clone(), Link::TYPE_REQUIRE)?,
        ));

        self.alias_of.set_requires(requires)
    }

    fn set_dev_requires(&self, dev_requires: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.dev_requires.set(std::rc::Rc::new(
            self.inner
                .inner
                .replace_self_version_dependencies(dev_requires.clone(), Link::TYPE_DEV_REQUIRE)?,
        ));

        self.alias_of.set_dev_requires(dev_requires)
    }

    fn set_conflicts(&self, conflicts: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.conflicts.set(std::rc::Rc::new(
            self.inner
                .inner
                .replace_self_version_dependencies(conflicts.clone(), Link::TYPE_CONFLICT)?,
        ));
        self.alias_of.set_conflicts(conflicts)
    }

    fn set_provides(&self, provides: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.provides.set(std::rc::Rc::new(
            self.inner
                .inner
                .replace_self_version_dependencies(provides.clone(), Link::TYPE_PROVIDE)?,
        ));
        self.alias_of.set_provides(provides)
    }

    fn set_replaces(&self, replaces: IndexMap<BString, Link>) -> anyhow::Result<()> {
        self.inner.inner.replaces.set(std::rc::Rc::new(
            self.inner
                .inner
                .replace_self_version_dependencies(replaces.clone(), Link::TYPE_REPLACE)?,
        ));
        self.alias_of.set_replaces(replaces)
    }

    fn set_autoload(&self, autoload: IndexMap<BString, PhpMixed>) {
        self.alias_of.set_autoload(autoload);
    }

    fn set_dev_autoload(&self, dev_autoload: IndexMap<BString, PhpMixed>) {
        self.alias_of.set_dev_autoload(dev_autoload);
    }

    fn set_stability_flags(&self, stability_flags: IndexMap<BString, i64>) {
        self.alias_of.set_stability_flags(stability_flags);
    }

    fn set_minimum_stability(&self, minimum_stability: BString) {
        self.alias_of.set_minimum_stability(minimum_stability);
    }

    fn set_prefer_stable(&self, prefer_stable: bool) {
        self.alias_of.set_prefer_stable(prefer_stable);
    }

    fn set_config(&self, config: IndexMap<BString, PhpMixed>) {
        self.alias_of.set_config(config);
    }

    fn set_references(&self, references: IndexMap<BString, BString>) {
        self.alias_of.set_references(references);
    }

    fn set_aliases(&self, aliases: Vec<IndexMap<BString, BString>>) {
        self.alias_of.set_aliases(aliases);
    }

    fn set_suggests(&self, suggests: IndexMap<BString, BString>) {
        self.alias_of.set_suggests(suggests);
    }

    fn set_extra(&self, extra: IndexMap<BString, PhpMixed>) {
        self.alias_of.set_extra(extra);
    }

    fn as_package_interface(&self) -> &dyn PackageInterface {
        self
    }
}

delegate_complete_package_interface_to_inner!(RootAliasPackage, inner);
