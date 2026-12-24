//! ref: composer/src/Composer/DependencyResolver/RuleSetGenerator.php sha1:c2f679b13372d9bf08c15e43de12dae96436d9a9

use crate::dependency_resolver::{
    GenericRule, MultiConflictRule, PolicyInterface, PolicyRemovalReason, Pool, Request, Rule,
    Rule2Literals, RuleSet, rule,
};
use crate::filter::platform_requirement_filter::{
    IgnoreListPlatformRequirementFilter, PlatformRequirementFilterFactory,
    PlatformRequirementFilterInterface,
};
use crate::package::PackageInterfaceHandle;
use bstr::{BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{LogicException, bformat};

#[derive(Debug)]
pub struct RuleSetGenerator {
    policy: std::rc::Rc<dyn PolicyInterface>,
    pool: std::rc::Rc<std::cell::RefCell<Pool>>,
    rules: RuleSet,
    added_map: IndexMap<i64, PackageInterfaceHandle>,
    added_packages_by_names: IndexMap<BString, Vec<PackageInterfaceHandle>>,
}

impl RuleSetGenerator {
    pub fn new(
        policy: std::rc::Rc<dyn PolicyInterface>,
        pool: std::rc::Rc<std::cell::RefCell<Pool>>,
    ) -> Self {
        Self {
            policy,
            pool,
            rules: RuleSet::new(),
            added_map: IndexMap::new(),
            added_packages_by_names: IndexMap::new(),
        }
    }

    /// Creates a new rule for the requirements of a package.
    ///
    /// This rule is of the form (-A|B|C), where B and C are the providers of
    /// one requirement of the package A.
    fn create_require_rule(
        &self,
        package: PackageInterfaceHandle,
        providers: &[PackageInterfaceHandle],
        reason: i64,
        reason_data: rule::ReasonData,
    ) -> Option<GenericRule> {
        let mut literals = vec![-package.get_id()];

        for provider in providers {
            // self fulfilling rule?
            if provider.ptr_eq(&package) {
                return None;
            }
            literals.push(provider.get_id());
        }

        Some(GenericRule::new(literals, reason, reason_data))
    }

    /// Creates a rule to install at least one of a set of packages.
    ///
    /// The rule is (A|B|C) with A, B and C different packages. If the given
    /// set of packages is empty an impossible rule is generated.
    fn create_install_one_of_rule(
        &self,
        packages: &[PackageInterfaceHandle],
        reason: i64,
        reason_data: rule::ReasonData,
    ) -> GenericRule {
        let literals: Vec<i64> = packages.iter().map(|p| p.get_id()).collect();
        GenericRule::new(literals, reason, reason_data)
    }

    /// Creates a rule for two conflicting packages.
    ///
    /// The rule for conflicting packages A and B is (-A|-B). A is called the issuer
    /// and B the provider.
    fn create_rule2_literals(
        &self,
        issuer: PackageInterfaceHandle,
        provider: PackageInterfaceHandle,
        reason: i64,
        reason_data: rule::ReasonData,
    ) -> Option<Rule2Literals> {
        // ignore self conflict
        if issuer.ptr_eq(&provider) {
            return None;
        }

        Some(Rule2Literals::new(
            -issuer.get_id(),
            -provider.get_id(),
            reason,
            reason_data,
        ))
    }

    fn create_multi_conflict_rule(
        &self,
        packages: &[PackageInterfaceHandle],
        reason: i64,
        reason_data: rule::ReasonData,
    ) -> Rule {
        let literals: Vec<i64> = packages.iter().map(|p| -p.get_id()).collect();

        if literals.len() == 2 {
            Rule::TwoLiterals(Rule2Literals::new(
                literals[0],
                literals[1],
                reason,
                reason_data,
            ))
        } else {
            Rule::MultiConflict(MultiConflictRule::new(literals, reason, reason_data).unwrap())
        }
    }

    /// Adds a rule unless it duplicates an existing one of any type.
    ///
    /// To be able to directly pass in the result of one of the rule creation
    /// methods null is allowed which will not insert a rule.
    fn add_rule(&mut self, r#type: i64, new_rule: Option<Rule>) {
        if let Some(rule) = new_rule {
            self.rules
                .add(std::rc::Rc::new(std::cell::RefCell::new(rule)), r#type)
                .ok();
        }
    }

    fn add_rules_for_package(
        &mut self,
        package: PackageInterfaceHandle,
        platform_requirement_filter: &dyn PlatformRequirementFilterInterface,
    ) -> anyhow::Result<()> {
        let mut work_queue: std::collections::VecDeque<PackageInterfaceHandle> =
            std::collections::VecDeque::new();
        work_queue.push_back(package);

        while let Some(package) = work_queue.pop_front() {
            if self.added_map.contains_key(&package.get_id()) {
                continue;
            }

            self.added_map.insert(package.get_id(), package.clone());

            let is_alias = package.as_alias().is_some();

            if !is_alias {
                for name in package.get_names(false) {
                    self.added_packages_by_names
                        .entry(BString::from(&name[..]))
                        .or_default()
                        .push(package.clone());
                }
            } else {
                let alias_pkg = package.as_alias().unwrap();

                let alias_of: PackageInterfaceHandle = alias_pkg.get_alias_of().into();
                work_queue.push_back(alias_of.clone());
                let rule = self.create_require_rule(
                    package.clone(),
                    std::slice::from_ref(&alias_of),
                    rule::RULE_PACKAGE_ALIAS,
                    rule::ReasonData::BasePackage(package.clone()),
                );
                self.add_rule(RuleSet::TYPE_PACKAGE, rule.map(Rule::Generic));

                // aliases must be installed with their main package, so create a rule the other way around as well
                let inverse_rule = self.create_require_rule(
                    alias_of.clone(),
                    std::slice::from_ref(&package),
                    rule::RULE_PACKAGE_INVERSE_ALIAS,
                    rule::ReasonData::BasePackage(alias_of.clone()),
                );
                self.add_rule(RuleSet::TYPE_PACKAGE, inverse_rule.map(Rule::Generic));

                // if alias package has no self.version requires, its requirements do not
                // need to be added as the aliased package processing will take care of it
                if !alias_pkg.has_self_version_requires() {
                    continue;
                }
            }

            for link in package.get_requires().values() {
                let mut constraint = link.get_constraint().clone();
                if platform_requirement_filter.is_ignored(link.get_target().as_bstr())? {
                    continue;
                } else if let Some(ignore_list_filter) = platform_requirement_filter
                    .as_any()
                    .downcast_ref::<IgnoreListPlatformRequirementFilter>(
                ) {
                    let fallback = constraint.clone();
                    constraint = ignore_list_filter
                        .filter_constraint(link.get_target().as_bstr(), constraint, true)
                        .unwrap_or(fallback);
                }

                let possible_requires: Vec<PackageInterfaceHandle> = self
                    .pool
                    .borrow_mut()
                    .what_provides(bstr::BStr::new(link.get_target()), Some(&constraint))
                    .into_iter()
                    .collect();

                let rule = self.create_require_rule(
                    package.clone(),
                    &possible_requires,
                    rule::RULE_PACKAGE_REQUIRES,
                    rule::ReasonData::Link(link.clone()),
                );
                self.add_rule(RuleSet::TYPE_PACKAGE, rule.map(Rule::Generic));

                for require in possible_requires {
                    work_queue.push_back(require);
                }
            }
        }

        Ok(())
    }

    fn add_conflict_rules(
        &mut self,
        platform_requirement_filter: &dyn PlatformRequirementFilterInterface,
    ) -> anyhow::Result<()> {
        let packages: Vec<PackageInterfaceHandle> = self.added_map.values().cloned().collect();

        for package in &packages {
            for link in package.get_conflicts().values() {
                // even if conflict ends up being with an alias, there would be at least one actual package by this name
                if !self.added_packages_by_names.contains_key(link.get_target()) {
                    continue;
                }

                let mut constraint = link.get_constraint().clone();
                if platform_requirement_filter.is_ignored(link.get_target().as_bstr())? {
                    continue;
                } else if let Some(ignore_list_filter) = platform_requirement_filter
                    .as_any()
                    .downcast_ref::<IgnoreListPlatformRequirementFilter>(
                ) {
                    let fallback = constraint.clone();
                    constraint = ignore_list_filter
                        .filter_constraint(link.get_target().as_bstr(), constraint, false)
                        .unwrap_or(fallback);
                }

                let conflicts: Vec<PackageInterfaceHandle> = self
                    .pool
                    .borrow_mut()
                    .what_provides(bstr::BStr::new(link.get_target()), Some(&constraint))
                    .into_iter()
                    .collect();

                for conflict in conflicts.iter() {
                    // define the conflict rule for regular packages, for alias packages it's only needed if the name
                    // matches the conflict exactly, otherwise the name match is by provide/replace which means the
                    // package which this is an alias of will conflict anyway, so no need to create additional rules
                    let conflict_is_alias = conflict.as_alias().is_some();
                    let conflict_name_matches = conflict.get_name() == link.get_target();
                    if !conflict_is_alias || conflict_name_matches {
                        let rule = self.create_rule2_literals(
                            package.clone(),
                            conflict.clone(),
                            rule::RULE_PACKAGE_CONFLICT,
                            rule::ReasonData::Link(link.clone()),
                        );
                        self.add_rule(RuleSet::TYPE_PACKAGE, rule.map(Rule::TwoLiterals));
                    }
                }
            }
        }

        let names_packages: Vec<(BString, Vec<PackageInterfaceHandle>)> = self
            .added_packages_by_names
            .iter()
            .map(|(k, v)| (k.clone(), v.to_vec()))
            .collect();

        for (name, packages) in names_packages {
            if packages.len() > 1 {
                let reason = rule::RULE_PACKAGE_SAME_NAME;
                let rule = self.create_multi_conflict_rule(
                    &packages,
                    reason,
                    rule::ReasonData::String(name),
                );
                self.add_rule(RuleSet::TYPE_PACKAGE, Some(rule));
            }
        }

        Ok(())
    }

    fn add_rules_for_request(
        &mut self,
        request: &Request,
        platform_requirement_filter: &dyn PlatformRequirementFilterInterface,
    ) -> anyhow::Result<()> {
        for package in request.get_fixed_packages().values() {
            // Locked package was dropped from this pool by a policy filter list
            // (e.g. malware). Solver::checkForFilterListRemovedLockedPackages
            // surfaces a SolverProblemsException for it; here we simply skip
            // adding rules for the now-missing pool member.
            //
            // We must dispatch on the filter-list-removed map directly rather
            // than `$package->id === -1` because the package object retains a
            // stale positive id from any prior Pool it was part of (Pool only
            // re-assigns ids for packages it actually contains, so removed
            // entries keep their previous id).
            if request.is_locked_package(package.clone())
                && self
                    .pool
                    .borrow()
                    .get_policy_removal_reason(
                        package.get_name().as_bstr(),
                        package.get_version().as_bstr(),
                    )
                    .is_some_and(|reason| reason.get_type() == PolicyRemovalReason::FILTER_LIST)
            {
                continue;
            }

            if package.get_id() == -1 {
                // fixed package was not added to the pool as it did not pass the stability requirements, this is fine
                if self
                    .pool
                    .borrow()
                    .is_unacceptable_fixed_or_locked_package(package.clone())
                {
                    continue;
                }

                // otherwise, looks like a bug
                return Err(LogicException::new(bformat!(
                    "Fixed package {} was not added to solver pool.",
                    package.get_pretty_string()
                ))
                .into());
            }

            self.add_rules_for_package(package.clone(), platform_requirement_filter)?;

            let rule = self.create_install_one_of_rule(
                std::slice::from_ref(package),
                rule::RULE_FIXED,
                rule::ReasonData::Fixed {
                    package: package.clone(),
                },
            );
            self.add_rule(RuleSet::TYPE_REQUEST, Some(Rule::Generic(rule)));
        }

        for (package_name, constraint) in request.get_requires().iter() {
            let mut constraint = constraint.clone();
            if platform_requirement_filter.is_ignored(package_name.as_bstr())? {
                continue;
            } else if let Some(ignore_list_filter) = platform_requirement_filter
                .as_any()
                .downcast_ref::<IgnoreListPlatformRequirementFilter>(
            ) {
                let fallback = constraint.clone();
                constraint = ignore_list_filter
                    .filter_constraint(package_name.as_bstr(), constraint, true)
                    .unwrap_or(fallback);
            }

            let packages: Vec<PackageInterfaceHandle> = self
                .pool
                .borrow_mut()
                .what_provides(package_name.as_bstr(), Some(&constraint))
                .into_iter()
                .collect();
            if !packages.is_empty() {
                for package in &packages {
                    self.add_rules_for_package(package.clone(), platform_requirement_filter)?;
                }

                let literals: Vec<i64> = packages.iter().map(|p| p.get_id()).collect();
                let rule = GenericRule::new(
                    literals,
                    rule::RULE_ROOT_REQUIRE,
                    rule::ReasonData::RootRequire {
                        package_name: package_name.clone(),
                        constraint: constraint.clone(),
                    },
                );
                self.add_rule(RuleSet::TYPE_REQUEST, Some(Rule::Generic(rule)));
            }
        }

        Ok(())
    }

    fn add_rules_for_root_aliases(
        &mut self,
        platform_requirement_filter: &dyn PlatformRequirementFilterInterface,
    ) -> anyhow::Result<()> {
        let packages: Vec<PackageInterfaceHandle> = self.pool.borrow().get_packages().to_vec();
        for package in &packages {
            // ensure that rules for root alias packages and aliases of packages which were loaded are also loaded
            // even if the alias itself isn't required, otherwise a package could be installed without its alias which
            // leads to unexpected behavior
            let is_not_added = !self.added_map.contains_key(&package.get_id());
            let as_alias = package.as_alias();
            if is_not_added
                && let Some(alias_pkg) = as_alias
                && (alias_pkg.is_root_package_alias()
                    || self
                        .added_map
                        .contains_key(&alias_pkg.get_alias_of().get_id()))
            {
                self.add_rules_for_package(package.clone(), platform_requirement_filter)?;
            }
        }

        Ok(())
    }

    pub fn get_rules_for(
        &mut self,
        request: &Request,
        platform_requirement_filter: Option<std::rc::Rc<dyn PlatformRequirementFilterInterface>>,
    ) -> anyhow::Result<RuleSet> {
        let platform_requirement_filter = platform_requirement_filter
            .unwrap_or_else(PlatformRequirementFilterFactory::ignore_nothing);

        self.add_rules_for_request(request, &*platform_requirement_filter)?;

        self.add_rules_for_root_aliases(&*platform_requirement_filter)?;

        self.add_conflict_rules(&*platform_requirement_filter)?;

        // Remove references to packages
        self.added_map = IndexMap::new();
        self.added_packages_by_names = IndexMap::new();

        let rules = std::mem::take(&mut self.rules);

        Ok(rules)
    }
}
