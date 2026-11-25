//! ref: composer/src/Composer/Package/CompletePackageInterface.php sha1:f1701fccaf9209d6526949090f954f20ddd76c2e

use crate::package::PackageInterface;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::PhpMixed;

#[php_binding(r"Composer\Package\CompletePackageInterface")]
pub trait CompletePackageInterface: PackageInterface {
    fn get_scripts(&self) -> std::rc::Rc<IndexMap<BString, Vec<BString>>>;

    fn set_scripts(&self, scripts: IndexMap<BString, Vec<BString>>);

    fn get_repositories(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>>;

    fn set_repositories(&self, repositories: IndexMap<BString, PhpMixed>);

    fn get_license(&self) -> std::rc::Rc<Vec<BString>>;

    fn set_license(&self, license: Vec<BString>);

    fn get_keywords(&self) -> std::rc::Rc<Vec<BString>>;

    fn set_keywords(&self, keywords: Vec<BString>);

    fn get_description(&self) -> Option<BString>;

    fn set_description(&self, description: BString);

    fn get_homepage(&self) -> Option<BString>;

    fn set_homepage(&self, homepage: BString);

    fn get_authors(&self) -> std::rc::Rc<Vec<IndexMap<BString, BString>>>;

    fn set_authors(&self, authors: Vec<IndexMap<BString, BString>>);

    fn get_support(&self) -> std::rc::Rc<IndexMap<BString, BString>>;

    fn set_support(&self, support: IndexMap<BString, BString>);

    fn get_funding(&self) -> std::rc::Rc<Vec<IndexMap<BString, PhpMixed>>>;

    fn set_funding(&self, funding: Vec<IndexMap<BString, PhpMixed>>);

    fn is_abandoned(&self) -> bool;

    fn get_replacement_package(&self) -> Option<BString>;

    fn set_abandoned(&self, abandoned: PhpMixed);

    fn get_archive_name(&self) -> Option<BString>;

    fn set_archive_name(&self, name: BString);

    fn get_archive_excludes(&self) -> std::rc::Rc<Vec<BString>>;

    fn set_archive_excludes(&self, excludes: Vec<BString>);

    fn as_package_interface(&self) -> &dyn PackageInterface;
}
