//! ref: composer/src/Composer/DependencyResolver/PoolOptimizer.php sha1:e6e222e20a0ca1f1894a82e5b59c57af112298d8

use crate::dependency_resolver::{PolicyInterface, Pool, Request};
use crate::package::version::VersionParser;
use crate::package::{BasePackageHandle, Link};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_shim::{CmpOp, ToPhpString, bformat, bwrite, implode, ksort};
use shirabe_semver::constraint::{AnyConstraint, MultiConstraint, SimpleConstraint};
use shirabe_semver::{CompilingMatcher, Intervals};

/// Optimizes a given pool
#[derive(Debug)]
pub struct PoolOptimizer {
    policy: std::rc::Rc<dyn PolicyInterface>,
    irremovable_packages: IndexMap<i64, bool>,
    require_constraints_per_package: IndexMap<BString, IndexMap<BString, AnyConstraint>>,
    conflict_constraints_per_package: IndexMap<BString, IndexMap<BString, AnyConstraint>>,
    packages_to_remove: IndexMap<i64, bool>,
    aliases_per_package: IndexMap<i64, Vec<BasePackageHandle>>,
    removed_versions_by_package: IndexMap<i64, IndexMap<BString, BString>>,
}

impl PoolOptimizer {
    pub fn new(policy: std::rc::Rc<dyn PolicyInterface>) -> Self {
        Self {
            policy,
            irremovable_packages: IndexMap::new(),
            require_constraints_per_package: IndexMap::new(),
            conflict_constraints_per_package: IndexMap::new(),
            packages_to_remove: IndexMap::new(),
            aliases_per_package: IndexMap::new(),
            removed_versions_by_package: IndexMap::new(),
        }
    }

    #[tracing::instrument(skip_all)]
    pub fn optimize(&mut self, request: &Request, pool: &Pool) -> anyhow::Result<Pool> {
        self.prepare(request, pool);

        self.optimize_by_identical_dependencies(request, pool)?;

        self.optimize_impossible_packages_away(request, pool);

        let optimized_pool = self.apply_removals_to_pool(pool);

        // No need to run this recursively at the moment
        // because the current optimizations cannot provide
        // even more gains when ran again. Might change
        // in the future with additional optimizations.

        self.irremovable_packages = IndexMap::new();
        self.require_constraints_per_package = IndexMap::new();
        self.conflict_constraints_per_package = IndexMap::new();
        self.packages_to_remove = IndexMap::new();
        self.aliases_per_package = IndexMap::new();
        self.removed_versions_by_package = IndexMap::new();

        Ok(optimized_pool)
    }

    #[tracing::instrument(skip_all)]
    fn prepare(&mut self, request: &Request, pool: &Pool) {
        let mut irremovable_package_constraint_groups: IndexMap<BString, Vec<AnyConstraint>> =
            IndexMap::new();

        // Mark fixed or locked packages as irremovable
        for package in request.get_fixed_or_locked_packages() {
            irremovable_package_constraint_groups
                .entry(BString::from(&package.get_name()[..]))
                .or_default()
                .push(
                    SimpleConstraint::new("==", BString::from(&package.get_version()[..]), None)
                        .into(),
                );
        }

        // Extract requested package requirements
        for (require, constraint) in request.get_requires().iter() {
            self.extract_require_constraints_per_package(require.as_bstr(), constraint.clone());
        }

        // First pass over all packages to extract information and mark package constraints irremovable
        for package in pool.get_packages() {
            // Extract package requirements
            for link in package.get_requires().values() {
                self.extract_require_constraints_per_package(
                    link.get_target(),
                    link.get_constraint().clone(),
                );
            }
            // Extract package conflicts
            for link in package.get_conflicts().values() {
                self.extract_conflict_constraints_per_package(
                    link.get_target(),
                    link.get_constraint().clone(),
                );
            }

            // Keep track of alias packages for every package so if either the alias or aliased is kept
            // we keep the others as they are a unit of packages really
            if let Some(alias_pkg) = package.as_alias() {
                self.aliases_per_package
                    .entry(alias_pkg.get_alias_of().id())
                    .or_default()
                    .push(package.clone());
            }
        }

        let mut irremovable_package_constraints: IndexMap<BString, AnyConstraint> = IndexMap::new();
        for (package_name, constraints) in irremovable_package_constraint_groups {
            irremovable_package_constraints.insert(
                package_name,
                if 1 == constraints.len() {
                    constraints.into_iter().next().unwrap()
                } else {
                    MultiConstraint::new(constraints, false, None).into()
                },
            );
        }
        // PHP: unset($irremovablePackageConstraintGroups);

        // Mark the packages as irremovable based on the constraints
        for package in pool.get_packages() {
            if !irremovable_package_constraints.contains_key(&package.get_name()) {
                continue;
            }

            let constraint = irremovable_package_constraints
                .get(&package.get_name())
                .unwrap();
            if CompilingMatcher::r#match(constraint, CmpOp::Eq, package.get_version()) {
                self.mark_package_irremovable(package.clone());
            }
        }
    }

    fn mark_package_irremovable(&mut self, package: BasePackageHandle) {
        self.irremovable_packages.insert(package.id(), true);
        if let Some(alias_pkg) = package.as_alias() {
            // recursing here so aliasesPerPackage for the aliasOf can be checked
            // and all its aliases marked as irremovable as well
            let aliased: BasePackageHandle = alias_pkg.get_alias_of().into();
            self.mark_package_irremovable(aliased);
        }
        // PHP: foreach ($this->aliasesPerPackage[$package->id] as $aliasPackage)
        let alias_ids: Vec<i64> = self
            .aliases_per_package
            .get(&package.id())
            .map(|aliases| aliases.iter().map(|a| a.id()).collect())
            .unwrap_or_default();
        for alias_id in alias_ids {
            self.irremovable_packages.insert(alias_id, true);
        }
    }

    #[tracing::instrument(skip_all)]
    fn apply_removals_to_pool(&self, pool: &Pool) -> Pool {
        let mut packages: Vec<BasePackageHandle> = vec![];
        let mut removed_versions: IndexMap<BString, IndexMap<BString, BString>> = IndexMap::new();
        for package in pool.get_packages() {
            if !self.packages_to_remove.contains_key(&package.id()) {
                packages.push(package.clone());
            } else {
                removed_versions
                    .entry(BString::from(&package.get_name()[..]))
                    .or_default()
                    .insert(
                        BString::from(&package.get_version()[..]),
                        BString::from(&package.get_pretty_version()[..]),
                    );
            }
        }

        Pool::new(
            packages,
            pool.get_unacceptable_fixed_or_locked_packages().clone(),
            removed_versions,
            self.removed_versions_by_package.clone(),
            pool.get_all_policy_removed_versions().clone(),
        )
    }

    #[tracing::instrument(skip_all)]
    fn optimize_by_identical_dependencies(
        &mut self,
        _request: &Request,
        pool: &Pool,
    ) -> anyhow::Result<()> {
        let mut identical_definitions_per_package: IndexMap<
            BString,
            IndexMap<BString, IndexMap<BString, Vec<i64>>>,
        > = IndexMap::new();

        for package in pool.get_packages() {
            // If that package was already marked irremovable, we can skip
            // the entire process for it
            if self.irremovable_packages.contains_key(&package.id()) {
                continue;
            }

            self.mark_package_for_removal(package.id());

            let dependency_hash = self.calculate_dependency_hash(package.clone());

            let package_version = package.get_version();
            let mut replace_hash_parts: Vec<BString> = vec![];
            for link in package.get_replaces().values() {
                if CompilingMatcher::r#match(link.get_constraint(), CmpOp::Eq, &package_version) {
                    // Use the same hash part as the regular require hash because that's what the replacement does
                    replace_hash_parts.push(bformat!(
                        "require:{}",
                        link.get_constraint().to_php_string()
                    ));
                }
            }

            for package_name in package.get_names(false) {
                let Some(require_constraints) =
                    self.require_constraints_per_package.get(&package_name)
                else {
                    continue;
                };

                let mut invariant_hash_parts = replace_hash_parts.clone();
                for conflict_constraint in self
                    .conflict_constraints_per_package
                    .get(&package_name)
                    .into_iter()
                    .flat_map(|constraints| constraints.values())
                {
                    if CompilingMatcher::r#match(conflict_constraint, CmpOp::Eq, &package_version) {
                        invariant_hash_parts
                            .push(bformat!("conflict:{}", conflict_constraint.to_php_string()));
                    }
                }

                let invariant_hash = implode("", &invariant_hash_parts);
                let mut added_to_invariant_group = false;
                for require_constraint in require_constraints.values() {
                    let group_hash = if CompilingMatcher::r#match(
                        require_constraint,
                        CmpOp::Eq,
                        &package_version,
                    ) {
                        bformat!(
                            "require:{}{invariant_hash}",
                            require_constraint.to_php_string()
                        )
                    } else {
                        // Every non-matching constraint yields the same hash, only add the package to it once
                        if added_to_invariant_group || invariant_hash.is_empty() {
                            continue;
                        }
                        added_to_invariant_group = true;
                        invariant_hash.clone()
                    };

                    identical_definitions_per_package
                        .entry(package_name.clone())
                        .or_default()
                        .entry(group_hash)
                        .or_default()
                        .entry(dependency_hash.clone())
                        .or_default()
                        .push(package.id());
                }
            }
        }

        for (package_name, constraint_groups) in identical_definitions_per_package.iter() {
            for (_, constraint_group) in constraint_groups.iter() {
                for (_, package_ids) in constraint_group.iter() {
                    let versions = Self::get_group_versions(pool, package_ids);

                    // Only one package in this constraint group has the same requirements, we're not allowed to remove that package
                    if 1 == package_ids.len() {
                        self.keep_package_in_group(
                            pool.package_by_id(package_ids[0]),
                            package_name.as_bstr(),
                            &versions,
                        );
                        continue;
                    }

                    // Otherwise we find out which one is the preferred package in this constraint group which is
                    // then not allowed to be removed either
                    for preferred_literal in
                        self.policy
                            .select_preferred_packages(pool, package_ids.clone(), None)?
                    {
                        self.keep_package_in_group(
                            pool.literal_to_package(preferred_literal),
                            package_name.as_bstr(),
                            &versions,
                        );
                    }
                }
            }
        }

        Ok(())
    }

    fn calculate_dependency_hash(&self, package: BasePackageHandle) -> BString {
        let mut hash = BString::default();

        let hash_relevant_links: Vec<(&BStr, Vec<Link>)> = vec![
            (
                BStr::new("requires"),
                package.get_requires().values().cloned().collect(),
            ),
            (
                BStr::new("conflicts"),
                package.get_conflicts().values().cloned().collect(),
            ),
            (
                BStr::new("replaces"),
                package.get_replaces().values().cloned().collect(),
            ),
            (
                BStr::new("provides"),
                package.get_provides().values().cloned().collect(),
            ),
        ];

        for (key, links) in hash_relevant_links {
            if links.is_empty() {
                continue;
            }

            // start new hash section
            bwrite!(hash, "{key}:");

            let mut subhash: IndexMap<BString, BString> = IndexMap::new();

            for link in links {
                // Intervals::compactConstraint() would let equivalent constraints hash the same, but constraints are
                // nearly always written in their compact form already, so it only adds overhead without grouping more packages.
                subhash.insert(
                    BString::from(link.get_target()),
                    BString::from(&link.get_constraint().to_php_string()[..]),
                );
            }

            // Sort for best result
            ksort(&mut subhash);

            for (target, constraint) in subhash {
                bwrite!(hash, "{target}@{constraint}");
            }
        }

        hash
    }

    fn mark_package_for_removal(&mut self, id: i64) {
        // We are not allowed to remove packages if they have been marked as irremovable
        assert!(
            !self.irremovable_packages.contains_key(&id),
            "Attempted removing a package which was previously marked irremovable"
        );

        self.packages_to_remove.insert(id, true);
    }

    fn keep_package_in_group(
        &mut self,
        package: BasePackageHandle,
        package_name: &BStr,
        versions: &IndexMap<BString, BString>,
    ) {
        // Always record versions even if already kept — the package may appear in
        // groups for multiple names (own name + replacement names)
        self.record_removed_versions_for_package(&package, package_name, versions);

        // Already marked to keep — version recording done, skip unmarking/alias handling
        if !self.packages_to_remove.contains_key(&package.id()) {
            return;
        }

        self.unmark_package_for_removal(&package);

        if let Some(alias_pkg) = package.as_alias() {
            let alias_of: BasePackageHandle = alias_pkg.get_alias_of().into();
            self.unmark_package_for_removal(&alias_of);
            self.record_removed_versions_for_package(&alias_of, package_name, versions);

            if let Some(aliases) = self.aliases_per_package.get(&alias_of.id()).cloned() {
                for alias_package in aliases {
                    self.unmark_package_for_removal(&alias_package);
                    self.record_removed_versions_for_package(
                        &alias_package,
                        package_name,
                        versions,
                    );
                }
            }

            return;
        }

        if let Some(aliases) = self.aliases_per_package.get(&package.id()).cloned() {
            for alias_package in aliases {
                self.unmark_package_for_removal(&alias_package);
                self.record_removed_versions_for_package(&alias_package, package_name, versions);
            }
        }
    }

    fn get_group_versions(pool: &Pool, package_ids: &[i64]) -> IndexMap<BString, BString> {
        let mut versions: IndexMap<BString, BString> = IndexMap::new();
        for package_id in package_ids {
            let mut group_package = pool.package_by_id(*package_id);
            if let Some(alias_pkg) = group_package.as_alias()
                && alias_pkg.get_pretty_version() == VersionParser::DEFAULT_BRANCH_ALIAS
            {
                group_package = alias_pkg.get_alias_of().into();
            }
            versions.insert(
                BString::from(&group_package.get_version()[..]),
                BString::from(&group_package.get_pretty_version()[..]),
            );
        }

        versions
    }

    fn unmark_package_for_removal(&mut self, package: &BasePackageHandle) {
        self.packages_to_remove.shift_remove(&package.id());
    }

    fn record_removed_versions_for_package(
        &mut self,
        package: &BasePackageHandle,
        package_name: &BStr,
        versions: &IndexMap<BString, BString>,
    ) {
        if !package
            .get_names(false)
            .iter()
            .any(|name| name == package_name)
        {
            return;
        }

        for (version, pretty_version) in versions {
            self.removed_versions_by_package
                .entry(package.ptr_id())
                .or_default()
                .insert(version.clone(), pretty_version.clone());
        }
    }

    /// Use the list of locked packages to constrain the loaded packages
    /// This will reduce packages with significant numbers of historical versions to a smaller number
    /// and reduce the resulting rule set that is generated
    #[tracing::instrument(skip_all)]
    fn optimize_impossible_packages_away(&mut self, request: &Request, pool: &Pool) {
        if request.get_locked_packages().is_empty() {
            return;
        }

        let mut package_index: IndexMap<BString, IndexMap<i64, BasePackageHandle>> =
            IndexMap::new();

        for package in pool.get_packages() {
            let id = package.id();

            // Do not remove irremovable packages
            if self.irremovable_packages.contains_key(&id) {
                continue;
            }
            // Do not remove a package aliased by another package, nor aliases
            if self.aliases_per_package.contains_key(&id) || package.as_alias().is_some() {
                continue;
            }
            // Do not remove locked packages
            if request.is_fixed_package(package.clone())
                || request.is_locked_package(package.clone())
            {
                continue;
            }

            package_index
                .entry(BString::from(&package.get_name()[..]))
                .or_default()
                .insert(package.id(), package.clone());
        }

        let required_package_names = self.get_required_package_names(request);

        for package in request.get_locked_packages() {
            // Only a locked package required by root, directly or through other such locked packages, is sure to remain installed,
            // others may get uninstalled by the update so do not apply their requirements
            let mut is_unused_package = true;
            for package_name in package.get_names(false) {
                if required_package_names.contains(&package_name) {
                    is_unused_package = false;
                    break;
                }
            }

            if is_unused_package {
                continue;
            }

            for link in package.get_requires().values() {
                let require = link.get_target();
                if !package_index.contains_key(require) {
                    continue;
                }

                let link_constraint = link.get_constraint();
                let ids: Vec<i64> = package_index
                    .get(require)
                    .map(|m| m.keys().copied().collect())
                    .unwrap_or_default();
                for id in ids {
                    let version_str = package_index
                        .get(require)
                        .and_then(|m| m.get(&id))
                        .map(|p| p.get_version());
                    if let Some(version_str) = version_str
                        && !CompilingMatcher::r#match(link_constraint, CmpOp::Eq, &version_str)
                    {
                        self.mark_package_for_removal(id);
                        if let Some(map) = package_index.get_mut(require) {
                            map.shift_remove(&id);
                        }
                    }
                }
            }
        }
    }

    /// Returns the names required by root, directly or through the requirements of the locked packages it requires
    ///
    /// Packages being updated are not followed, as the update may pick a version which does not have the same requirements.
    fn get_required_package_names(&self, request: &Request) -> IndexSet<BString> {
        let mut locked_packages_per_name: IndexMap<BString, Vec<BasePackageHandle>> =
            IndexMap::new();
        for package in request.get_locked_packages() {
            for name in package.get_names(false) {
                locked_packages_per_name
                    .entry(name)
                    .or_default()
                    .push(package.clone());
            }
        }

        let mut required_names: IndexSet<BString> = IndexSet::new();
        let mut names: Vec<BString> = request.get_requires().keys().cloned().collect();
        while let Some(name) = names.pop() {
            if required_names.contains(&name) {
                continue;
            }

            for package in locked_packages_per_name.get(&name).into_iter().flatten() {
                for link in package.get_requires().values() {
                    names.push(link.get_target().to_owned());
                }
            }
            required_names.insert(name);
        }

        required_names
    }

    /// Disjunctive require constraints need to be considered in their own group. E.g. "^2.14 || ^3.3" needs to generate
    /// two require constraint groups in order for us to keep the best matching package for "^2.14" AND "^3.3" as otherwise, we'd
    /// only keep either one which can cause trouble (e.g. when using --prefer-lowest).
    fn extract_require_constraints_per_package(
        &mut self,
        package: &BStr,
        constraint: AnyConstraint,
    ) {
        for expanded in self.expand_disjunctive_multi_constraints(constraint) {
            self.require_constraints_per_package
                .entry(BString::from(package))
                .or_default()
                .insert(BString::from(&expanded.to_php_string()[..]), expanded);
        }
    }

    /// Disjunctive conflict constraints need to be considered in their own group. E.g. "^2.14 || ^3.3" needs to generate
    /// two conflict constraint groups in order for us to keep the best matching package for "^2.14" AND "^3.3" as otherwise, we'd
    /// only keep either one which can cause trouble (e.g. when using --prefer-lowest).
    fn extract_conflict_constraints_per_package(
        &mut self,
        package: &BStr,
        constraint: AnyConstraint,
    ) {
        for expanded in self.expand_disjunctive_multi_constraints(constraint) {
            self.conflict_constraints_per_package
                .entry(BString::from(package))
                .or_default()
                .insert(BString::from(&expanded.to_php_string()[..]), expanded);
        }
    }

    fn expand_disjunctive_multi_constraints(
        &self,
        constraint: AnyConstraint,
    ) -> Vec<AnyConstraint> {
        let constraint = Intervals::compact_constraint(&constraint).unwrap_or(constraint);

        if let Some(multi) = constraint.as_multi_constraint()
            && multi.is_disjunctive_mc()
        {
            // No need to call ourselves recursively here because Intervals::compactConstraint() ensures that there
            // are no nested disjunctive MultiConstraint instances possible
            return multi.get_constraints().to_vec();
        }

        // Regular constraints and conjunctive MultiConstraints
        vec![constraint]
    }
}
