//! ref: composer/src/Composer/Package/RootPackageInterface.php sha1:8aac67e10d83fe5f33c4d4ed0a09348da4bd81d2

use crate::package::{CompletePackageInterface, Link, PackageInterface};
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::PhpMixed;

#[php_binding(r"Composer\Package\RootPackageInterface")]
pub trait RootPackageInterface: CompletePackageInterface {
    fn get_aliases(&self) -> std::rc::Rc<Vec<IndexMap<BString, BString>>>;

    fn get_minimum_stability(&self) -> BString;

    fn get_stability_flags(&self) -> std::rc::Rc<IndexMap<BString, i64>>;

    fn get_references(&self) -> std::rc::Rc<IndexMap<BString, BString>>;

    fn get_prefer_stable(&self) -> bool;

    fn get_config(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>>;

    fn set_requires(&self, requires: IndexMap<BString, Link>) -> anyhow::Result<()>;

    fn set_dev_requires(&self, dev_requires: IndexMap<BString, Link>) -> anyhow::Result<()>;

    fn set_conflicts(&self, conflicts: IndexMap<BString, Link>) -> anyhow::Result<()>;

    fn set_provides(&self, provides: IndexMap<BString, Link>) -> anyhow::Result<()>;

    fn set_replaces(&self, replaces: IndexMap<BString, Link>) -> anyhow::Result<()>;

    fn set_autoload(&self, autoload: IndexMap<BString, PhpMixed>);

    fn set_dev_autoload(&self, dev_autoload: IndexMap<BString, PhpMixed>);

    fn set_stability_flags(&self, stability_flags: IndexMap<BString, i64>);

    fn set_minimum_stability(&self, minimum_stability: BString);

    fn set_prefer_stable(&self, prefer_stable: bool);

    fn set_config(&self, config: IndexMap<BString, PhpMixed>);

    fn set_references(&self, references: IndexMap<BString, BString>);

    fn set_aliases(&self, aliases: Vec<IndexMap<BString, BString>>);

    fn set_suggests(&self, suggests: IndexMap<BString, BString>);

    fn set_extra(&self, extra: IndexMap<BString, PhpMixed>);

    fn as_package_interface(&self) -> &dyn PackageInterface;
}
