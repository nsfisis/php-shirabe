//! ref: composer/src/Composer/DependencyResolver/Request.php sha1:a86b087dbae59617c19395026117858d57592eae

use crate::package::{BasePackageHandle, base_package};
use crate::repository::{LockArrayRepositoryHandle, RepositoryInterface};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{LogicException, bformat, preg_is_match, strtolower};
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint};

/// Identifies a partial update for listed packages only, all dependencies will remain at locked versions
pub const UPDATE_ONLY_LISTED: i64 = 0;

/// Identifies a partial update for listed packages and recursively all their dependencies, however
/// dependencies also directly required by the root composer.json and their dependencies will remain
/// at the locked version.
pub const UPDATE_LISTED_WITH_TRANSITIVE_DEPS_NO_ROOT_REQUIRE: i64 = 1;

/// Identifies a partial update for listed packages and recursively all their dependencies, even
/// dependencies also directly required by the root composer.json will be updated.
pub const UPDATE_LISTED_WITH_TRANSITIVE_DEPS: i64 = 2;

impl Request {
    pub const UPDATE_ONLY_LISTED: i64 = UPDATE_ONLY_LISTED;
    pub const UPDATE_LISTED_WITH_TRANSITIVE_DEPS_NO_ROOT_REQUIRE: i64 =
        UPDATE_LISTED_WITH_TRANSITIVE_DEPS_NO_ROOT_REQUIRE;
    pub const UPDATE_LISTED_WITH_TRANSITIVE_DEPS: i64 = UPDATE_LISTED_WITH_TRANSITIVE_DEPS;

    pub fn new(locked_repository: Option<LockArrayRepositoryHandle>) -> Self {
        Self {
            locked_repository,
            requires: IndexMap::new(),
            fixed_packages: IndexMap::new(),
            locked_packages: IndexMap::new(),
            fixed_locked_packages: IndexMap::new(),
            update_allow_list: vec![],
            update_allow_list_regex: None,
            update_allow_transitive_dependencies: UpdateAllowTransitiveDeps::False,
            restrict_packages: None,
        }
    }

    pub fn require_name(
        &mut self,
        package_name: &BStr,
        constraint: Option<AnyConstraint>,
    ) -> anyhow::Result<()> {
        let package_name = BString::from(&strtolower(package_name)[..]);
        let constraint = constraint.unwrap_or_else(|| MatchAllConstraint::new(None).into());
        if self.requires.contains_key(&package_name) {
            return Err(LogicException::new(bformat!("Overwriting requires seems like a bug ({package_name} {} => {}, check why it is happening, might be a root alias", self.requires[&package_name].get_pretty_string(), constraint.get_pretty_string()))
            .into());
        }
        self.requires.insert(package_name, constraint);
        Ok(())
    }

    /// Mark a package as currently present and having to remain installed.
    ///
    /// This is used for platform packages which cannot be modified by Composer. A rule enforcing
    /// their installation is generated for dependency resolution. Partial updates with dependencies
    /// cannot in any way modify these packages.
    pub fn fix_package(&mut self, package: BasePackageHandle) {
        let id = package.ptr_id();
        self.fixed_packages.insert(id, package);
    }

    /// Mark a package as locked to a specific version but removable.
    ///
    /// This is used for lock file packages which need to be treated similar to fixed packages by
    /// the pool builder in that by default they should really only have the currently present
    /// version loaded and no remote alternatives.
    ///
    /// However unlike fixed packages there will not be a special rule enforcing their installation
    /// for the solver, so if nothing requires these packages they will be removed. Additionally in
    /// a partial update these packages can be unlocked, meaning other versions can be installed if
    /// explicitly requested as part of the update.
    pub fn lock_package(&mut self, package: BasePackageHandle) {
        let id = package.ptr_id();
        self.locked_packages.insert(id, package);
    }

    /// Marks a locked package fixed. So it's treated irremovable like a platform package.
    ///
    /// This is necessary for the composer install step which verifies the lock file integrity and
    /// should not allow removal of any packages. At the same time lock packages there cannot simply
    /// be marked fixed, as error reporting would then report them as platform packages, so this
    /// still marks them as locked packages at the same time.
    pub fn fix_locked_package(&mut self, package: BasePackageHandle) {
        let id = package.ptr_id();
        self.fixed_packages.insert(id, package.clone());
        self.fixed_locked_packages.insert(id, package);
    }

    pub fn unlock_package(&mut self, package: BasePackageHandle) {
        self.locked_packages.shift_remove(&package.ptr_id());
    }

    pub fn set_update_allow_list(
        &mut self,
        update_allow_list: Vec<BString>,
        update_allow_transitive_dependencies: UpdateAllowTransitiveDeps,
    ) {
        self.update_allow_list_regex = if update_allow_list.is_empty() {
            None
        } else {
            Some(base_package::package_names_to_regexp(
                &update_allow_list,
                "{^(?:%s)$}iD",
            ))
        };
        self.update_allow_list = update_allow_list;
        self.update_allow_transitive_dependencies = update_allow_transitive_dependencies;
    }

    /// Whether the package name matches one of the update allow list patterns (not including transitive dependencies)
    pub fn is_in_update_allow_list(&self, package_name: &BStr) -> bool {
        self.update_allow_list_regex
            .as_ref()
            .is_some_and(|regex| preg_is_match(regex, package_name))
    }

    pub fn get_update_allow_list(&self) -> &Vec<BString> {
        &self.update_allow_list
    }

    pub fn get_update_allow_transitive_dependencies(&self) -> bool {
        // PHP: $this->updateAllowTransitiveDependencies !== self::UPDATE_ONLY_LISTED
        // false !== 0 is true in PHP (strict inequality, different types)
        self.update_allow_transitive_dependencies != UpdateAllowTransitiveDeps::UpdateOnlyListed
    }

    pub fn get_update_allow_transitive_root_dependencies(&self) -> bool {
        self.update_allow_transitive_dependencies
            == UpdateAllowTransitiveDeps::UpdateListedWithTransitiveDeps
    }

    pub fn get_requires(&self) -> &IndexMap<BString, AnyConstraint> {
        &self.requires
    }

    pub fn get_fixed_packages(&self) -> &IndexMap<i64, BasePackageHandle> {
        &self.fixed_packages
    }

    pub fn is_fixed_package(&self, package: BasePackageHandle) -> bool {
        self.fixed_packages.contains_key(&package.ptr_id())
    }

    pub fn get_locked_packages(&self) -> Vec<BasePackageHandle> {
        // array_merge() of integer-keyed arrays
        self.locked_packages
            .values()
            .chain(self.fixed_locked_packages.values())
            .cloned()
            .collect()
    }

    pub fn is_locked_package(&self, package: BasePackageHandle) -> bool {
        let id = package.ptr_id();
        self.locked_packages.contains_key(&id) || self.fixed_locked_packages.contains_key(&id)
    }

    pub fn get_fixed_or_locked_packages(&self) -> Vec<BasePackageHandle> {
        // array_merge() of integer-keyed arrays
        self.fixed_packages
            .values()
            .chain(self.locked_packages.values())
            .cloned()
            .collect()
    }

    /// @TODO look into removing the packageIds option, the only place true is used
    ///       is for the installed map in the solver problems.
    ///       Some locked packages may not be in the pool,
    ///       so they have a package->id of -1
    pub fn get_present_map(
        &self,
        package_ids: bool,
    ) -> anyhow::Result<IndexMap<i64, BasePackageHandle>> {
        let mut present_map: IndexMap<i64, BasePackageHandle> = IndexMap::new();

        if let Some(ref locked_repository) = self.locked_repository {
            for package in locked_repository.get_packages()? {
                let key = if package_ids {
                    package.get_id()
                } else {
                    package.ptr_id()
                };
                present_map.insert(key, package);
            }
        }

        for (_, package) in &self.fixed_packages {
            let key = if package_ids {
                package.get_id()
            } else {
                package.ptr_id()
            };
            present_map.insert(key, package.clone());
        }

        Ok(present_map)
    }

    pub fn get_fixed_packages_map(&self) -> IndexMap<i64, BasePackageHandle> {
        let mut fixed_packages_map: IndexMap<i64, BasePackageHandle> = IndexMap::new();
        for (_, package) in &self.fixed_packages {
            fixed_packages_map.insert(package.get_id(), package.clone());
        }
        fixed_packages_map
    }

    pub fn get_locked_repository(&self) -> Option<LockArrayRepositoryHandle> {
        self.locked_repository.clone()
    }

    /// Restricts the pool builder from loading other packages than those listed here.
    pub fn restrict_packages(&mut self, names: Vec<BString>) {
        self.restrict_packages = Some(names);
    }

    pub fn get_restricted_packages(&self) -> Option<&Vec<BString>> {
        self.restrict_packages.as_ref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAllowTransitiveDeps {
    /// Corresponds to PHP false.
    False,
    /// \Composer\DependencyResolver\Request::UPDATE_ONLY_LISTED
    UpdateOnlyListed,
    /// \Composer\DependencyResolver\Request::UPDATE_LISTED_WITH_TRANSITIVE_DEPS_NO_ROOT_REQUIRE
    UpdateListedWithTransitiveDepsNoRootRequire,
    /// \Composer\DependencyResolver\Request::UPDATE_LISTED_WITH_TRANSITIVE_DEPS
    UpdateListedWithTransitiveDeps,
}

#[derive(Debug)]
pub struct Request {
    locked_repository: Option<LockArrayRepositoryHandle>,
    requires: IndexMap<BString, AnyConstraint>,
    fixed_packages: IndexMap<i64, BasePackageHandle>,
    locked_packages: IndexMap<i64, BasePackageHandle>,
    fixed_locked_packages: IndexMap<i64, BasePackageHandle>,
    update_allow_list: Vec<BString>,
    update_allow_list_regex: Option<BString>,
    update_allow_transitive_dependencies: UpdateAllowTransitiveDeps,
    restrict_packages: Option<Vec<BString>>,
}
