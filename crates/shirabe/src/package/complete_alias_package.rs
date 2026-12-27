//! ref: composer/src/Composer/Package/CompleteAliasPackage.php sha1:5c9bf40e01a3b3dab0eb10ddea81f5a0f44ed061

use crate::package::{
    AliasPackage, CompletePackageHandle, CompletePackageInterface, PackageHandle, PackageInterface,
    delegate_package_interface_to_inner,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, impl_php_class};

#[derive(Debug, Clone)]
pub struct CompleteAliasPackage {
    pub(crate) inner: AliasPackage,
    // overrides AliasPackage::alias_of with the more specific CompletePackage type
    pub(crate) alias_of: CompletePackageHandle,
}

impl CompleteAliasPackage {
    pub fn new(
        alias_of: CompletePackageHandle,
        version: BString,
        pretty_version: BString,
    ) -> anyhow::Result<Self> {
        let inner = AliasPackage::new(
            PackageHandle::from(alias_of.clone()),
            version,
            pretty_version,
        )?;
        Ok(Self { inner, alias_of })
    }

    pub fn get_alias_of(&self) -> CompletePackageHandle {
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

impl_php_class!(
    CompleteAliasPackage,
    r"Composer\Package\CompleteAliasPackage"
);

delegate_package_interface_to_inner!(CompleteAliasPackage, inner);

impl CompletePackageInterface for CompleteAliasPackage {
    fn get_scripts(&self) -> std::rc::Rc<IndexMap<BString, Vec<BString>>> {
        self.alias_of.get_scripts()
    }

    fn set_scripts(&self, scripts: IndexMap<BString, Vec<BString>>) {
        self.alias_of.set_scripts(scripts);
    }

    fn get_repositories(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.alias_of.get_repositories()
    }

    fn set_repositories(&self, repositories: IndexMap<BString, PhpMixed>) {
        self.alias_of.set_repositories(repositories);
    }

    fn get_license(&self) -> std::rc::Rc<Vec<BString>> {
        self.alias_of.get_license()
    }

    fn set_license(&self, license: Vec<BString>) {
        self.alias_of.set_license(license);
    }

    fn get_keywords(&self) -> std::rc::Rc<Vec<BString>> {
        self.alias_of.get_keywords()
    }

    fn set_keywords(&self, keywords: Vec<BString>) {
        self.alias_of.set_keywords(keywords);
    }

    fn get_description(&self) -> Option<BString> {
        self.alias_of.get_description()
    }

    fn set_description(&self, description: BString) {
        self.alias_of.set_description(description);
    }

    fn get_homepage(&self) -> Option<BString> {
        self.alias_of.get_homepage()
    }

    fn set_homepage(&self, homepage: BString) {
        self.alias_of.set_homepage(homepage);
    }

    fn get_authors(&self) -> std::rc::Rc<Vec<IndexMap<BString, BString>>> {
        self.alias_of.get_authors()
    }

    fn set_authors(&self, authors: Vec<IndexMap<BString, BString>>) {
        self.alias_of.set_authors(authors);
    }

    fn get_support(&self) -> std::rc::Rc<IndexMap<BString, BString>> {
        self.alias_of.get_support()
    }

    fn set_support(&self, support: IndexMap<BString, BString>) {
        self.alias_of.set_support(support);
    }

    fn get_funding(&self) -> std::rc::Rc<Vec<IndexMap<BString, PhpMixed>>> {
        self.alias_of.get_funding()
    }

    fn set_funding(&self, funding: Vec<IndexMap<BString, PhpMixed>>) {
        self.alias_of.set_funding(funding);
    }

    fn is_abandoned(&self) -> bool {
        self.alias_of.is_abandoned()
    }

    fn get_replacement_package(&self) -> Option<BString> {
        self.alias_of.get_replacement_package()
    }

    fn set_abandoned(&self, abandoned: PhpMixed) {
        self.alias_of.set_abandoned(abandoned);
    }

    fn get_archive_name(&self) -> Option<BString> {
        self.alias_of.get_archive_name()
    }

    fn set_archive_name(&self, name: BString) {
        self.alias_of.set_archive_name(name);
    }

    fn get_archive_excludes(&self) -> std::rc::Rc<Vec<BString>> {
        self.alias_of.get_archive_excludes()
    }

    fn set_archive_excludes(&self, excludes: Vec<BString>) {
        self.alias_of.set_archive_excludes(excludes);
    }

    fn as_package_interface(&self) -> &dyn PackageInterface {
        self
    }
}
