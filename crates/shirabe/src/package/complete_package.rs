//! ref: composer/src/Composer/Package/CompletePackage.php sha1:5ecad7006f2ed8a45c520ed56eb176f5ea184f3f

use crate::package::{
    CompletePackageInterface, Package, PackageInterface, delegate_package_interface_to_inner,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{PhpMixed, PhpProp, impl_php_class};

#[derive(Debug, Clone)]
pub struct CompletePackage {
    pub(crate) inner: Package,
    repositories: PhpProp<std::rc::Rc<IndexMap<BString, PhpMixed>>>,
    license: PhpProp<std::rc::Rc<Vec<BString>>>,
    keywords: PhpProp<std::rc::Rc<Vec<BString>>>,
    authors: PhpProp<std::rc::Rc<Vec<IndexMap<BString, BString>>>>,
    description: PhpProp<Option<BString>>,
    homepage: PhpProp<Option<BString>>,
    scripts: PhpProp<std::rc::Rc<IndexMap<BString, Vec<BString>>>>,
    support: PhpProp<std::rc::Rc<IndexMap<BString, BString>>>,
    funding: PhpProp<std::rc::Rc<Vec<IndexMap<BString, PhpMixed>>>>,
    abandoned: PhpProp<PhpMixed>,
    archive_name: PhpProp<Option<BString>>,
    archive_excludes: PhpProp<std::rc::Rc<Vec<BString>>>,
}

#[php_binding(r"Composer\Package\CompletePackage", members = constructor)]
impl CompletePackage {
    #[php(name = "__construct")]
    pub fn new(name: BString, version: BString, pretty_version: BString) -> Self {
        Self {
            inner: Package::new(name, version, pretty_version),
            repositories: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            license: PhpProp::new(std::rc::Rc::new(Vec::new())),
            keywords: PhpProp::new(std::rc::Rc::new(Vec::new())),
            authors: PhpProp::new(std::rc::Rc::new(Vec::new())),
            description: PhpProp::new(None),
            homepage: PhpProp::new(None),
            scripts: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            support: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            funding: PhpProp::new(std::rc::Rc::new(Vec::new())),
            abandoned: PhpProp::new(PhpMixed::Bool(false)),
            archive_name: PhpProp::new(None),
            archive_excludes: PhpProp::new(std::rc::Rc::new(Vec::new())),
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

impl_php_class!(CompletePackage, r"Composer\Package\CompletePackage");

impl CompletePackageInterface for CompletePackage {
    fn set_scripts(&self, scripts: IndexMap<BString, Vec<BString>>) {
        self.scripts.set(std::rc::Rc::new(scripts));
    }

    fn get_scripts(&self) -> std::rc::Rc<IndexMap<BString, Vec<BString>>> {
        self.scripts.cloned()
    }

    fn set_repositories(&self, repositories: IndexMap<BString, PhpMixed>) {
        self.repositories.set(std::rc::Rc::new(repositories));
    }

    fn get_repositories(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.repositories.cloned()
    }

    fn set_license(&self, license: Vec<BString>) {
        self.license.set(std::rc::Rc::new(license));
    }

    fn get_license(&self) -> std::rc::Rc<Vec<BString>> {
        self.license.cloned()
    }

    fn set_keywords(&self, keywords: Vec<BString>) {
        self.keywords.set(std::rc::Rc::new(keywords));
    }

    fn get_keywords(&self) -> std::rc::Rc<Vec<BString>> {
        self.keywords.cloned()
    }

    fn set_authors(&self, authors: Vec<IndexMap<BString, BString>>) {
        self.authors.set(std::rc::Rc::new(authors));
    }

    fn get_authors(&self) -> std::rc::Rc<Vec<IndexMap<BString, BString>>> {
        self.authors.cloned()
    }

    fn set_description(&self, description: BString) {
        self.description.set(Some(description));
    }

    fn get_description(&self) -> Option<BString> {
        self.description.cloned()
    }

    fn set_homepage(&self, homepage: BString) {
        self.homepage.set(Some(homepage));
    }

    fn get_homepage(&self) -> Option<BString> {
        self.homepage.cloned()
    }

    fn set_support(&self, support: IndexMap<BString, BString>) {
        self.support.set(std::rc::Rc::new(support));
    }

    fn get_support(&self) -> std::rc::Rc<IndexMap<BString, BString>> {
        self.support.cloned()
    }

    fn set_funding(&self, funding: Vec<IndexMap<BString, PhpMixed>>) {
        self.funding.set(std::rc::Rc::new(funding));
    }

    fn get_funding(&self) -> std::rc::Rc<Vec<IndexMap<BString, PhpMixed>>> {
        self.funding.cloned()
    }

    fn is_abandoned(&self) -> bool {
        self.abandoned.cloned().to_bool()
    }

    fn set_abandoned(&self, abandoned: PhpMixed) {
        self.abandoned.set(abandoned);
    }

    fn get_replacement_package(&self) -> Option<BString> {
        match self.abandoned.cloned() {
            PhpMixed::String(s) => Some(s),
            _ => None,
        }
    }

    fn set_archive_name(&self, name: BString) {
        self.archive_name.set(Some(name));
    }

    fn get_archive_name(&self) -> Option<BString> {
        self.archive_name.cloned()
    }

    fn set_archive_excludes(&self, excludes: Vec<BString>) {
        self.archive_excludes.set(std::rc::Rc::new(excludes));
    }

    fn get_archive_excludes(&self) -> std::rc::Rc<Vec<BString>> {
        self.archive_excludes.cloned()
    }

    fn as_package_interface(&self) -> &dyn PackageInterface {
        self
    }
}

delegate_package_interface_to_inner!(CompletePackage, inner);
