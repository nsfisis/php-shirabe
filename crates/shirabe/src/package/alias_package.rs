//! ref: composer/src/Composer/Package/AliasPackage.php sha1:e90a6b93d2d37b384b920c0c33d2d95e2096968e

use crate::package::version::VersionParser;
use crate::package::{BasePackage, DisplayMode, Link, Mirror, PackageHandle, PackageInterface};
use crate::repository::{RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{
    LogicException, PhpDisplay, PhpMixed, PhpProp, ToPhpString, bformat, bwrite, impl_php_class,
    strtolower,
};
use shirabe_semver::constraint::SimpleConstraint;

#[derive(Debug, Clone)]
pub struct AliasPackage {
    id: PhpProp<i64>,
    name: BString,
    pretty_name: BString,
    /// Back-reference to the owning repository. `Weak` breaks the repository -> packages cycle.
    repository: PhpProp<Option<RepositoryInterfaceWeakHandle>>,

    version: BString,
    pretty_version: BString,
    dev: bool,
    root_package_alias: PhpProp<bool>,
    stability: BString,
    has_self_version_requires: PhpProp<bool>,

    pub(crate) alias_of: PackageHandle,
    pub(crate) requires: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    pub(crate) dev_requires: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    pub(crate) conflicts: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    pub(crate) provides: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
    pub(crate) replaces: PhpProp<std::rc::Rc<IndexMap<BString, Link>>>,
}

#[php_binding(r"Composer\Package\AliasPackage", members = instance)]
impl AliasPackage {
    /// All descendants' constructors should call this parent constructor
    pub fn new(
        alias_of: PackageHandle,
        version: BString,
        pretty_version: BString,
    ) -> anyhow::Result<Self> {
        let alias_name = alias_of.get_name();

        let stability = VersionParser::parse_stability(&version);
        let dev = stability == "dev";

        let this = Self {
            id: PhpProp::new(-1),
            name: strtolower(&alias_name),
            pretty_name: alias_name,
            repository: PhpProp::new(None),
            version,
            pretty_version,
            dev,
            root_package_alias: PhpProp::new(false),
            stability,
            has_self_version_requires: PhpProp::new(false),
            alias_of,
            requires: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            dev_requires: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            conflicts: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            provides: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            replaces: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
        };

        for r#type in Link::types() {
            let links: std::rc::Rc<IndexMap<BString, Link>> =
                this.alias_of.get_links_for_type(r#type);
            let replaced =
                std::rc::Rc::new(this.replace_self_version_dependencies(
                    std::rc::Rc::unwrap_or_clone(links),
                    r#type,
                )?);
            if r#type == Link::TYPE_REQUIRE {
                this.requires.set(replaced);
            } else if r#type == Link::TYPE_DEV_REQUIRE {
                this.dev_requires.set(replaced);
            } else if r#type == Link::TYPE_PROVIDE {
                this.provides.set(replaced);
            } else if r#type == Link::TYPE_CONFLICT {
                this.conflicts.set(replaced);
            } else if r#type == Link::TYPE_REPLACE {
                this.replaces.set(replaced);
            } else {
                unreachable!();
            }
        }

        Ok(this)
    }

    pub fn get_alias_of(&self) -> PackageHandle {
        self.alias_of.clone()
    }

    /// Stores whether this is an alias created by an aliasing in the requirements of the root package or not
    ///
    /// Use by the policy for sorting manually aliased packages first, see #576
    pub fn set_root_package_alias(&self, value: bool) {
        self.root_package_alias.set(value);
    }

    pub fn is_root_package_alias(&self) -> bool {
        self.root_package_alias.cloned()
    }

    pub(crate) fn replace_self_version_dependencies(
        &self,
        mut links: IndexMap<BString, Link>,
        link_type: &BStr,
    ) -> anyhow::Result<IndexMap<BString, Link>> {
        // for self.version requirements, we use the original package's branch name instead, to avoid leaking the magic dev-master-alias to users
        let mut pretty_version = self.pretty_version.clone();
        if pretty_version == VersionParser::DEFAULT_BRANCH_ALIAS {
            pretty_version = self.alias_of.get_pretty_version();
        }

        if [Link::TYPE_CONFLICT, Link::TYPE_PROVIDE, Link::TYPE_REPLACE].contains(&link_type) {
            let mut new_links: Vec<Link> = vec![];
            for link in links.values() {
                // link is self.version, but must be replacing also the replaced version
                if link.get_pretty_constraint()? == "self.version" {
                    let constraint = SimpleConstraint::new(
                        "=",
                        self.version.clone(),
                        Some(pretty_version.clone()),
                    );
                    let new_link = Link::new(
                        BString::from(link.get_source()),
                        BString::from(link.get_target()),
                        constraint.into(),
                        Some(link_type.into()),
                        Some(pretty_version.clone()),
                    );
                    new_links.push(new_link);
                }
            }
            for (index, new_link) in new_links.into_iter().enumerate() {
                links.insert(index.to_php_string(), new_link);
            }
        } else {
            for link in links.values_mut() {
                if link.get_pretty_constraint()? == "self.version" {
                    if link_type == Link::TYPE_REQUIRE {
                        self.has_self_version_requires.set(true);
                    }
                    let constraint = SimpleConstraint::new(
                        "=",
                        self.version.clone(),
                        Some(pretty_version.clone()),
                    );
                    *link = Link::new(
                        BString::from(link.get_source()),
                        BString::from(link.get_target()),
                        constraint.into(),
                        Some(link_type.into()),
                        Some(pretty_version.clone()),
                    );
                }
            }
        }

        Ok(links)
    }

    pub fn has_self_version_requires(&self) -> bool {
        self.has_self_version_requires.cloned()
    }
}

impl_php_class!(AliasPackage, r"Composer\Package\AliasPackage");

impl PackageInterface for AliasPackage {
    fn get_name(&self) -> &BStr {
        // PHP delegates to aliasOf; the local name mirrors aliasOf->getName().
        self.name.as_bstr()
    }

    fn get_pretty_name(&self) -> &BStr {
        self.pretty_name.as_bstr()
    }

    fn get_names(&self, provides: bool) -> Vec<BString> {
        let mut names: IndexSet<BString> = IndexSet::new();
        names.insert(BString::from(self.get_name()));

        if provides {
            for link in self.provides.cloned().values() {
                names.insert(BString::from(link.get_target()));
            }
        }

        for link in self.replaces.cloned().values() {
            names.insert(BString::from(link.get_target()));
        }

        names.into_iter().collect()
    }

    fn set_id(&self, id: i64) {
        self.id.set(id);
    }

    fn get_id(&self) -> i64 {
        self.id.cloned()
    }

    fn is_dev(&self) -> bool {
        self.dev
    }

    fn get_version(&self) -> BString {
        self.version.clone()
    }

    fn get_stability(&self) -> BString {
        self.stability.clone()
    }

    fn get_pretty_version(&self) -> BString {
        self.pretty_version.clone()
    }

    fn get_requires(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.requires.cloned()
    }

    fn get_conflicts(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.conflicts.cloned()
    }

    fn get_provides(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.provides.cloned()
    }

    fn get_replaces(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.replaces.cloned()
    }

    fn get_dev_requires(&self) -> std::rc::Rc<IndexMap<BString, Link>> {
        self.dev_requires.cloned()
    }

    fn get_type(&self) -> BString {
        self.alias_of.get_type()
    }

    fn get_target_dir(&self) -> Option<BString> {
        self.alias_of.get_target_dir()
    }

    fn get_extra(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.alias_of.get_extra()
    }

    fn set_installation_source(&self, r#type: Option<BString>) {
        self.alias_of.set_installation_source(r#type);
    }

    fn get_installation_source(&self) -> Option<BString> {
        self.alias_of.get_installation_source()
    }

    fn get_source_type(&self) -> Option<BString> {
        self.alias_of.get_source_type()
    }

    fn get_source_url(&self) -> Option<BString> {
        self.alias_of.get_source_url()
    }

    fn get_source_urls(&self) -> Vec<BString> {
        self.alias_of.get_source_urls()
    }

    fn get_source_reference(&self) -> Option<BString> {
        self.alias_of.get_source_reference()
    }

    fn set_source_reference(&self, reference: Option<BString>) {
        self.alias_of.set_source_reference(reference);
    }

    fn set_source_mirrors(&self, mirrors: Option<Vec<Mirror>>) {
        self.alias_of.set_source_mirrors(mirrors);
    }

    fn get_source_mirrors(&self) -> Option<std::rc::Rc<Vec<Mirror>>> {
        self.alias_of.get_source_mirrors()
    }

    fn get_dist_type(&self) -> Option<BString> {
        self.alias_of.get_dist_type()
    }

    fn get_dist_url(&self) -> Option<BString> {
        self.alias_of.get_dist_url()
    }

    fn get_dist_urls(&self) -> Vec<BString> {
        self.alias_of.get_dist_urls()
    }

    fn get_dist_reference(&self) -> Option<BString> {
        self.alias_of.get_dist_reference()
    }

    fn set_dist_reference(&self, reference: Option<BString>) {
        self.alias_of.set_dist_reference(reference);
    }

    fn get_dist_sha1_checksum(&self) -> Option<BString> {
        self.alias_of.get_dist_sha1_checksum()
    }

    fn set_transport_options(&self, options: IndexMap<BString, PhpMixed>) {
        self.alias_of.set_transport_options(options);
    }

    fn get_transport_options(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.alias_of.get_transport_options()
    }

    fn set_dist_mirrors(&self, mirrors: Option<Vec<Mirror>>) {
        self.alias_of.set_dist_mirrors(mirrors);
    }

    fn get_dist_mirrors(&self) -> Option<std::rc::Rc<Vec<Mirror>>> {
        self.alias_of.get_dist_mirrors()
    }

    fn get_autoload(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.alias_of.get_autoload()
    }

    fn get_dev_autoload(&self) -> std::rc::Rc<IndexMap<BString, PhpMixed>> {
        self.alias_of.get_dev_autoload()
    }

    fn get_include_paths(&self) -> std::rc::Rc<Vec<BString>> {
        self.alias_of.get_include_paths()
    }

    fn get_php_ext(&self) -> Option<std::rc::Rc<IndexMap<BString, PhpMixed>>> {
        self.alias_of.get_php_ext()
    }

    fn get_release_date(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        self.alias_of.get_release_date()
    }

    fn get_published_date(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        self.alias_of.get_published_date()
    }

    fn get_binaries(&self) -> std::rc::Rc<Vec<BString>> {
        self.alias_of.get_binaries()
    }

    fn get_suggests(&self) -> std::rc::Rc<IndexMap<BString, BString>> {
        self.alias_of.get_suggests()
    }

    fn get_notification_url(&self) -> Option<BString> {
        self.alias_of.get_notification_url()
    }

    fn is_default_branch(&self) -> bool {
        self.alias_of.is_default_branch()
    }

    fn set_source_url(&self, url: Option<BString>) {
        self.alias_of.set_source_url(url);
    }

    fn set_dist_url(&self, url: Option<BString>) {
        self.alias_of.set_dist_url(url);
    }

    fn set_dist_type(&self, r#type: Option<BString>) {
        self.alias_of.set_dist_type(r#type);
    }

    fn set_source_dist_references(&self, reference: BString) {
        self.alias_of.set_source_dist_references(reference);
    }

    fn get_full_pretty_version(&self, truncate: bool, display_mode: DisplayMode) -> BString {
        BasePackage::get_full_pretty_version(self, truncate, display_mode)
    }

    fn get_unique_name(&self) -> BString {
        bformat!("{}-{}", self.get_name(), self.get_version())
    }

    fn get_pretty_string(&self) -> BString {
        bformat!("{} {}", self.get_pretty_name(), self.get_pretty_version())
    }

    fn set_repository(&self, repository: RepositoryInterfaceHandle) -> anyhow::Result<()> {
        if let Some(existing) = self.repository.cloned().and_then(|w| w.upgrade())
            && !std::rc::Rc::ptr_eq(&existing, repository.as_rc())
        {
            return Err(LogicException::new(BString::from(
                "A package can only be added to one repository",
            ))
            .into());
        }
        self.repository.set(Some(repository.downgrade()));
        Ok(())
    }

    fn get_repository(&self) -> Option<RepositoryInterfaceHandle> {
        self.repository_opt()
    }
}

impl PhpDisplay for AliasPackage {
    fn fmt(&self, out: &mut BString) {
        bwrite!(
            out,
            "{} ({}alias of {})",
            self.get_unique_name(),
            if self.root_package_alias.cloned() {
                "root "
            } else {
                ""
            },
            self.alias_of.get_version()
        );
    }
}

impl BasePackage for AliasPackage {
    fn id(&self) -> i64 {
        self.id.cloned()
    }

    fn name(&self) -> &BStr {
        self.name.as_bstr()
    }

    fn pretty_name(&self) -> &BStr {
        self.pretty_name.as_bstr()
    }

    fn repository_opt(&self) -> Option<RepositoryInterfaceHandle> {
        self.repository
            .cloned()
            .and_then(|w| w.upgrade())
            .map(RepositoryInterfaceHandle::from_rc)
    }

    fn take_repository(&self) -> Option<RepositoryInterfaceHandle> {
        self.repository
            .take()
            .and_then(|w| w.upgrade())
            .map(RepositoryInterfaceHandle::from_rc)
    }
}
