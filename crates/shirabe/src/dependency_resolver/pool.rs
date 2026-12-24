//! ref: composer/src/Composer/DependencyResolver/Pool.php sha1:2a131fd55c0beace81d584cd94156e3e9adbb86c

use crate::dependency_resolver::PolicyRemovalReason;
use crate::package::BasePackageHandle;
use crate::package::version::VersionParser;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    CmpOp, PhpDisplay, STR_PAD_LEFT, ToPhpString, bformat, bwrite, str_pad, version_compare,
};
use shirabe_semver::CompilingMatcher;
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

/// A package pool contains all packages for dependency resolution
#[derive(Debug)]
pub struct Pool {
    packages: Vec<BasePackageHandle>,
    package_by_name: IndexMap<BString, Vec<BasePackageHandle>>,
    version_parser: VersionParser,
    provider_cache: IndexMap<BString, IndexMap<BString, Vec<BasePackageHandle>>>,
    unacceptable_fixed_or_locked_packages: Vec<BasePackageHandle>,
    removed_versions: IndexMap<BString, IndexMap<BString, BString>>,
    removed_versions_by_package: IndexMap<i64, IndexMap<BString, BString>>,
    /// Map of package name => normalized version => why a policy removed it
    policy_removed_versions: IndexMap<BString, IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>>,
}

impl Pool {
    pub fn new(
        packages: Vec<BasePackageHandle>,
        unacceptable_fixed_or_locked_packages: Vec<BasePackageHandle>,
        removed_versions: IndexMap<BString, IndexMap<BString, BString>>,
        removed_versions_by_package: IndexMap<i64, IndexMap<BString, BString>>,
        policy_removed_versions: IndexMap<
            BString,
            IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>,
        >,
    ) -> Self {
        let mut this = Self {
            packages: vec![],
            package_by_name: IndexMap::new(),
            version_parser: VersionParser::new(),
            provider_cache: IndexMap::new(),
            unacceptable_fixed_or_locked_packages,
            removed_versions,
            removed_versions_by_package,
            policy_removed_versions,
        };
        this.set_packages(packages);
        this
    }

    pub fn get_removed_versions(
        &self,
        name: &BStr,
        constraint: &AnyConstraint,
    ) -> IndexMap<BString, BString> {
        let Some(versions) = self.removed_versions.get(name) else {
            return IndexMap::new();
        };

        let mut result: IndexMap<BString, BString> = IndexMap::new();
        for (version, pretty_version) in versions {
            if constraint.matches(&SimpleConstraint::new("==", version.clone(), None).into()) {
                result.insert(version.clone(), pretty_version.clone());
            }
        }

        result
    }

    pub fn get_all_removed_versions(&self) -> &IndexMap<BString, IndexMap<BString, BString>> {
        &self.removed_versions
    }

    pub fn get_removed_versions_by_package(&self, object_id: i64) -> IndexMap<BString, BString> {
        let Some(versions) = self.removed_versions_by_package.get(&object_id) else {
            return IndexMap::new();
        };

        versions.clone()
    }

    pub fn get_all_removed_versions_by_package(
        &self,
    ) -> &IndexMap<i64, IndexMap<BString, BString>> {
        &self.removed_versions_by_package
    }

    /// Versions of a package that dependency policies removed from the pool, with the reason for each
    ///
    /// Returns normalized version => reason, in ascending version order
    pub fn get_policy_removed_versions(
        &self,
        package_name: &BStr,
        constraint: Option<&AnyConstraint>,
    ) -> IndexMap<BString, std::rc::Rc<PolicyRemovalReason>> {
        let mut result: IndexMap<BString, std::rc::Rc<PolicyRemovalReason>> = IndexMap::new();
        for (version, reason) in self
            .policy_removed_versions
            .get(package_name)
            .into_iter()
            .flatten()
        {
            if constraint.is_none_or(|constraint| {
                constraint.matches(&SimpleConstraint::new("==", version.clone(), None).into())
            }) {
                result.insert(version.clone(), reason.clone());
            }
        }
        result.sort_by(|a, _, b, _| {
            if version_compare(a, b, CmpOp::Lt) {
                std::cmp::Ordering::Less
            } else if version_compare(a, b, CmpOp::Gt) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        });

        result
    }

    pub fn get_policy_removal_reason(
        &self,
        package_name: &BStr,
        version: &BStr,
    ) -> Option<&std::rc::Rc<PolicyRemovalReason>> {
        self.policy_removed_versions
            .get(package_name)
            .and_then(|versions| versions.get(version))
    }

    /// Records a removal under every name of the package, but a replacer never hides the removal of the package itself
    pub fn record_policy_removal(
        policy_removed_versions: &mut IndexMap<
            BString,
            IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>,
        >,
        package: &BasePackageHandle,
        reason: std::rc::Rc<PolicyRemovalReason>,
    ) {
        for name in package.get_names(false) {
            let existing = policy_removed_versions
                .get(&name)
                .and_then(|versions| versions.get(&package.get_version()));
            if existing.is_none_or(|existing| {
                existing.get_package_name() != name && package.get_name() == name
            }) {
                policy_removed_versions
                    .entry(name)
                    .or_default()
                    .insert(package.get_version(), reason.clone());
            }
        }
    }

    pub fn get_all_policy_removed_versions(
        &self,
    ) -> &IndexMap<BString, IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>> {
        &self.policy_removed_versions
    }

    fn set_packages(&mut self, packages: Vec<BasePackageHandle>) {
        let mut id: i64 = 1;

        for package in packages {
            package.set_id(id);
            id += 1;

            for provided in package.get_names(true) {
                self.package_by_name
                    .entry(BString::from(&provided[..]))
                    .or_default()
                    .push(package.clone());
            }

            self.packages.push(package);
        }
    }

    pub fn get_packages(&self) -> &Vec<BasePackageHandle> {
        &self.packages
    }

    /// Retrieves the package object for a given package id.
    pub fn package_by_id(&self, id: i64) -> BasePackageHandle {
        self.packages[(id - 1) as usize].clone()
    }

    /// Searches all packages providing the given package name and match the constraint
    pub fn what_provides(
        &mut self,
        name: &BStr,
        constraint: Option<&AnyConstraint>,
    ) -> Vec<BasePackageHandle> {
        // PHP: $key = (string) $constraint;
        let key = match constraint {
            Some(c) => BString::from(&c.to_php_string()[..]),
            None => BString::default(),
        };
        if let Some(by_key) = self.provider_cache.get(name)
            && let Some(cached) = by_key.get(&key)
        {
            return cached.clone();
        }

        let computed = self.compute_what_provides(name, constraint);
        self.provider_cache
            .entry(bstr::BString::from(name))
            .or_default()
            .insert(key, computed.clone());
        computed
    }

    pub(crate) fn compute_what_provides(
        &self,
        name: &BStr,
        constraint: Option<&AnyConstraint>,
    ) -> Vec<BasePackageHandle> {
        let Some(candidates) = self.package_by_name.get(name) else {
            return vec![];
        };

        let mut matches: Vec<BasePackageHandle> = vec![];

        for candidate in candidates {
            if self.r#match(candidate.clone(), name, constraint) {
                matches.push(candidate.clone());
            }
        }

        matches
    }

    pub fn literal_to_package(&self, literal: i64) -> BasePackageHandle {
        let package_id = literal.abs();

        self.package_by_id(package_id)
    }

    pub fn literal_to_pretty_string(
        &self,
        literal: i64,
        installed_map: &IndexMap<i64, BasePackageHandle>,
    ) -> BString {
        let package = self.literal_to_package(literal);

        let prefix = if installed_map.contains_key(&package.id()) {
            if literal > 0 { "keep" } else { "remove" }
        } else {
            if literal > 0 {
                "install"
            } else {
                "don't install"
            }
        };

        bformat!("{prefix} {}", package.get_pretty_string())
    }

    /// Checks if the package matches the given constraint directly or through
    /// provided or replaced packages
    pub fn r#match(
        &self,
        candidate: BasePackageHandle,
        name: &BStr,
        constraint: Option<&AnyConstraint>,
    ) -> bool {
        let candidate_name = candidate.get_name();
        let candidate_version = candidate.get_version();

        if candidate_name == name {
            return constraint.is_none()
                || CompilingMatcher::r#match(constraint.unwrap(), CmpOp::Eq, &candidate_version);
        }

        let provides = candidate.get_provides();
        let replaces = candidate.get_replaces();

        // aliases create multiple replaces/provides for one target so they can not use the shortcut below
        if replaces.contains_key(b"0".as_slice()) || provides.contains_key(b"0".as_slice()) {
            for link in provides.values() {
                if link.get_target() == name
                    && (constraint.is_none() || constraint.unwrap().matches(link.get_constraint()))
                {
                    return true;
                }
            }

            for link in replaces.values() {
                if link.get_target() == name
                    && (constraint.is_none() || constraint.unwrap().matches(link.get_constraint()))
                {
                    return true;
                }
            }

            return false;
        }

        if let Some(provide) = provides.get(name)
            && (constraint.is_none() || constraint.unwrap().matches(provide.get_constraint()))
        {
            return true;
        }

        if let Some(replace) = replaces.get(name)
            && (constraint.is_none() || constraint.unwrap().matches(replace.get_constraint()))
        {
            return true;
        }

        false
    }

    pub fn is_unacceptable_fixed_or_locked_package(&self, package: BasePackageHandle) -> bool {
        // PHP: \in_array($package, $this->unacceptableFixedOrLockedPackages, true)
        // strict comparison checks reference identity for objects
        self.unacceptable_fixed_or_locked_packages
            .iter()
            .any(|p| p.ptr_eq(&package))
    }

    pub fn get_unacceptable_fixed_or_locked_packages(&self) -> &Vec<BasePackageHandle> {
        &self.unacceptable_fixed_or_locked_packages
    }

    /// For testing only: mirrors PHP `Pool implements \Countable` (`count($pool)`),
    /// returning how many packages have been loaded into the pool.
    pub fn __count(&self) -> i64 {
        self.packages.len() as i64
    }
}

impl PhpDisplay for Pool {
    fn fmt(&self, out: &mut BString) {
        out.extend_from_slice(b"Pool:\n");

        for package in &self.packages {
            bwrite!(
                out,
                "- {}: {}\n",
                str_pad(package.id().to_php_string(), 6, " ", STR_PAD_LEFT),
                package.get_name()
            );
        }
    }
}
