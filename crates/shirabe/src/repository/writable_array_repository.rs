//! ref: composer/src/Composer/Repository/WritableArrayRepository.php sha1:e9c7d8ff15c1d17bbf85191e945b2ae369a457f7

use crate::installer::InstallationManager;
use crate::package::{BasePackageHandle, PackageInterfaceHandle};
use crate::repository::{
    ArrayRepository, FindPackageConstraint, LoadPackagesResult, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceWeakHandle, SearchResult,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpProp, impl_php_class};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct WritableArrayRepository {
    inner: ArrayRepository,
    dev_package_names: PhpProp<std::rc::Rc<Vec<BString>>>,
    dev_mode: PhpProp<Option<bool>>,
}

impl WritableArrayRepository {
    pub fn new(packages: Vec<PackageInterfaceHandle>) -> anyhow::Result<Self> {
        Ok(Self {
            inner: ArrayRepository::new(packages)?,
            dev_package_names: PhpProp::new(std::rc::Rc::new(Vec::new())),
            dev_mode: PhpProp::new(None),
        })
    }

    /// Returns true if dev requirements were installed, false if --no-dev was used, None if yet unknown.
    pub fn get_dev_mode(&self) -> Option<bool> {
        self.dev_mode.cloned()
    }

    /// See `ArrayRepository::base_count`.
    pub(crate) fn base_count(&self) -> usize {
        self.inner.base_count()
    }

    pub fn set_dev_package_names(&self, dev_package_names: Vec<BString>) {
        self.dev_package_names
            .set(std::rc::Rc::new(dev_package_names));
    }

    pub fn get_dev_package_names(&self) -> Vec<BString> {
        self.dev_package_names.cloned().to_vec()
    }

    pub fn write(
        &self,
        dev_mode: bool,
        _installation_manager: &InstallationManager,
    ) -> anyhow::Result<()> {
        self.dev_mode.set(Some(dev_mode));
        Ok(())
    }

    pub fn reload(&self) {
        self.dev_mode.set(None);
    }

    pub fn reset_packages(&self) {
        self.inner.reset_packages();
    }

    pub(crate) fn is_initialized(&self) -> bool {
        self.inner.is_initialized()
    }

    pub fn add_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        self.inner.add_package(package)
    }

    pub fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        self.inner.set_self_handle(weak);
    }

    pub fn remove_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        self.inner.remove_package(package);
        Ok(())
    }

    pub fn initialize(&self) -> anyhow::Result<()> {
        self.inner.initialize();
        Ok(())
    }

    /// Get unique packages (at most one package of each name), with aliases resolved and removed.
    pub fn get_canonical_packages(&self) -> Vec<PackageInterfaceHandle> {
        let packages = self.inner.get_packages_internal();

        // get at most one package of each name, preferring non-aliased ones
        let mut packages_by_name: IndexMap<BString, PackageInterfaceHandle> = IndexMap::new();
        for package in packages {
            let name = BString::from(&package.get_name()[..]);
            let prefer_replace = packages_by_name
                .get(&name)
                .map(|existing| existing.as_alias().is_some())
                .unwrap_or(true);
            if prefer_replace {
                packages_by_name.insert(name, package);
            }
        }

        // unfold aliased packages
        let mut canonical_packages = Vec::new();
        for mut package in packages_by_name.into_values() {
            while let Some(alias) = package.as_alias() {
                package = alias.get_alias_of().into();
            }
            canonical_packages.push(package);
        }

        canonical_packages
    }

    pub fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.inner.get_packages()
    }

    pub fn get_repo_name(&self) -> anyhow::Result<BString> {
        RepositoryInterface::get_repo_name(&self.inner)
    }
}

impl_php_class!(
    WritableArrayRepository,
    r"Composer\Repository\WritableArrayRepository"
);

impl RepositoryInterface for WritableArrayRepository {
    fn count(&self) -> anyhow::Result<usize> {
        self.inner.count()
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        self.inner.has_package(package)
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        self.inner.find_package(name, constraint)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.inner.find_packages(name, constraint)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.inner.get_packages()
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        self.inner.load_packages(
            package_name_map,
            acceptable_stabilities,
            stability_flags,
            already_loaded,
        )
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        self.inner.search(query, mode, r#type)
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        self.inner.get_providers(package_name)
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        self.inner.get_repo_name()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        self.inner.set_self_handle(weak);
    }
}
