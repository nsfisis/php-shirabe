//! ref: composer/src/Composer/DependencyResolver/Problem.php sha1:619a6cb79902ad0fdf4985586ef54549e0b282d7

use crate::advisory::AnySecurityAdvisory;
use crate::dependency_resolver::{PolicyRemovalReason, Pool, Request, Rule, rule};
use crate::package::version::VersionParser;
use crate::package::{BasePackageHandle, Link};
use crate::repository::{
    LockArrayRepository, PlatformRepository, ProviderInfo, RepositoryInterfaceHandle, RepositorySet,
};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_shim::{
    CmpOp, PhpMixed, ToPhpString, bformat, bwrite, extension_loaded, implode, loosely_compare,
    php_regex, preg_is_match, preg_match, preg_replace, spl_object_id, sprintf, str_replace,
    stripos, strpos, strtolower, substr, substr_count, version_compare,
};
use shirabe_semver::constraint::{AnyConstraint, MultiConstraint, SimpleConstraint};

/// Represents a problem detected while solving dependencies
#[derive(Debug)]
pub struct Problem {
    /// A map containing the id of each rule part of this problem as a key
    reason_seen: IndexMap<i64, bool>,

    /// A set of reasons for the problem, each is a rule or a root require and a rule
    reasons: IndexMap<i64, Vec<std::rc::Rc<std::cell::RefCell<Rule>>>>,

    section: i64,
}

impl Default for Problem {
    fn default() -> Self {
        Self::new()
    }
}

impl Problem {
    pub fn new() -> Self {
        Self {
            reason_seen: IndexMap::new(),
            reasons: IndexMap::new(),
            section: 0,
        }
    }

    /// Add a rule as a reason
    pub fn add_rule(&mut self, rule: std::rc::Rc<std::cell::RefCell<Rule>>) {
        let id = spl_object_id(rule.clone());
        self.add_reason(id, rule);
    }

    /// Retrieve all reasons for this problem
    pub fn get_reasons(&self) -> &IndexMap<i64, Vec<std::rc::Rc<std::cell::RefCell<Rule>>>> {
        &self.reasons
    }

    /// A human readable textual representation of the problem's reasons
    pub fn get_pretty_string(
        &self,
        repository_set: &RepositorySet,
        request: &Request,
        pool: &mut Pool,
        is_verbose: bool,
        installed_map: &IndexMap<i64, BasePackageHandle>,
        learned_pool: &Vec<Vec<std::rc::Rc<std::cell::RefCell<Rule>>>>,
    ) -> anyhow::Result<BString> {
        // TODO doesn't this entirely defeat the purpose of the problem sections? what's the point of sections?
        let mut reasons: Vec<std::rc::Rc<std::cell::RefCell<Rule>>> = Vec::new();
        for section_rules in self.reasons.values().rev() {
            for rule in section_rules {
                reasons.push(rule.clone());
            }
        }

        if reasons.len() == 1 {
            let rule = reasons[0].clone();
            let rule_ref = rule.borrow();

            if rule_ref.get_reason() == rule::RULE_ROOT_REQUIRE {
                let reason_data = rule_ref.get_reason_data();
                let (package_name, constraint): (BString, Option<&AnyConstraint>) =
                    match reason_data {
                        rule::ReasonData::RootRequire {
                            package_name,
                            constraint,
                        } => (package_name.clone(), Some(constraint)),
                        _ => (BString::default(), None),
                    };

                let packages = pool.compute_what_provides(package_name.as_ref(), constraint);
                if packages.is_empty() {
                    let missing = Self::get_missing_package_reason(
                        repository_set,
                        request,
                        pool,
                        is_verbose,
                        package_name.as_ref(),
                        constraint,
                    )?;
                    return Ok(bformat!("\n    {}", implode("", &[missing.0, missing.1])));
                }
            } else if rule_ref.get_reason() == rule::RULE_LOCKED_FILTER_LIST_REMOVED {
                // Solver::checkForFilterListRemovedLockedPackages emits these
                // for locked packages that the policy filter list dropped from
                // the pool (typically malware blocked at install time).
                let package = match rule_ref.get_reason_data() {
                    rule::ReasonData::Fixed { package } => package.clone(),
                    _ => unreachable!(),
                };
                let missing = Self::get_missing_locked_package_reason(pool, package);
                return Ok(bformat!("\n    {}", implode("", &[missing.0, missing.1])));
            }
        }

        reasons.sort_by(|rule1, rule2| {
            let rule1_prio = self.get_rule_priority(&rule1.borrow());
            let rule2_prio = self.get_rule_priority(&rule2.borrow());
            if rule1_prio != rule2_prio {
                return rule2_prio.cmp(&rule1_prio);
            }

            // PHP: getSortableString(...) <=> getSortableString(...). RULE_LEARNED keys are
            // '-'-joined literal ids (e.g. "-95"), which PHP's <=> compares numerically when both
            // sides are numeric strings rather than byte-by-byte.
            loosely_compare(
                self.get_sortable_string(pool, &rule1.borrow()),
                self.get_sortable_string(pool, &rule2.borrow()),
            )
        });

        Ok(bformat!(
            "{}{}",
            Self::format_deduplicated_rules(
                &reasons,
                BStr::new("    "),
                repository_set,
                request,
                pool,
                is_verbose,
                installed_map,
                learned_pool,
            )?,
            Self::format_policy_excluded_conflict_alternatives(
                &reasons,
                repository_set,
                pool,
                is_verbose
            )?
        ))
    }

    /// Explain when a policy removed versions that the reported conflicts do not exclude
    fn format_policy_excluded_conflict_alternatives(
        reasons: &[std::rc::Rc<std::cell::RefCell<Rule>>],
        repository_set: &RepositorySet,
        pool: &Pool,
        is_verbose: bool,
    ) -> anyhow::Result<BString> {
        let mut root_constraints: IndexMap<BString, AnyConstraint> = IndexMap::new();
        let mut require_constraints: IndexMap<BString, Vec<AnyConstraint>> = IndexMap::new();
        let mut conflict_constraints: IndexMap<BString, Vec<AnyConstraint>> = IndexMap::new();
        for rule in reasons {
            let rule = rule.borrow();
            match (rule.get_reason(), rule.get_reason_data()) {
                (
                    rule::RULE_ROOT_REQUIRE,
                    rule::ReasonData::RootRequire {
                        package_name,
                        constraint,
                    },
                ) => {
                    root_constraints.insert(package_name.clone(), constraint.clone());
                }
                (rule::RULE_PACKAGE_REQUIRES, rule::ReasonData::Link(link)) => {
                    require_constraints
                        .entry(link.get_target().to_owned())
                        .or_default()
                        .push(link.get_constraint().clone());
                }
                (rule::RULE_PACKAGE_CONFLICT, rule::ReasonData::Link(link)) => {
                    conflict_constraints
                        .entry(link.get_target().to_owned())
                        .or_default()
                        .push(link.get_constraint().clone());
                }
                _ => {}
            }
        }

        let mut messages = BString::default();
        for (name, constraints) in &conflict_constraints {
            if !root_constraints.contains_key(name) && !require_constraints.contains_key(name) {
                continue;
            }

            let mut removals: IndexMap<BString, std::rc::Rc<PolicyRemovalReason>> = IndexMap::new();
            for (version, reason) in
                pool.get_policy_removed_versions(name.as_bstr(), root_constraints.get(name))
            {
                // removals recorded under a replaced name carry the replacer's version
                if reason.get_package_name() != name {
                    continue;
                }

                let package_version = SimpleConstraint::new("==", version.clone(), None).into();
                let matches = |constraint: &AnyConstraint| constraint.matches(&package_version);
                if constraints.iter().any(matches)
                    || require_constraints
                        .get(name)
                        .is_some_and(|constraints| !constraints.iter().any(matches))
                {
                    continue;
                }

                removals.insert(version, reason);
            }

            if removals.is_empty() {
                continue;
            }

            let plural = removals.len() > 1;
            let versions: IndexMap<BString, BString> = removals
                .iter()
                .map(|(version, reason)| (version.clone(), reason.get_pretty_version().to_owned()))
                .collect();
            let pretty_versions = if is_verbose {
                versions.into_values().collect()
            } else {
                Self::condense_version_list(&versions, 1, 16)
            };
            // only the conflicts in the problem are checked, those of the removed versions themselves are unknown
            bwrite!(
                messages,
                "\n    - {name}[{}] {} the requirements and {} not excluded by the conflicts above, but {} not loaded, {}",
                implode(", ", &pretty_versions),
                if plural { "match" } else { "matches" },
                if plural { "are" } else { "is" },
                if plural { "were" } else { "was" },
                Self::format_policy_removal_reasons(removals, plural, repository_set)?
            );
        }

        Ok(messages)
    }

    fn get_sortable_string(&self, pool: &Pool, rule: &Rule) -> BString {
        match rule.get_reason() {
            rule::RULE_ROOT_REQUIRE => match rule.get_reason_data() {
                rule::ReasonData::RootRequire { package_name, .. } => package_name.clone(),
                _ => BString::default(),
            },
            rule::RULE_FIXED | rule::RULE_LOCKED_FILTER_LIST_REMOVED => {
                match rule.get_reason_data() {
                    rule::ReasonData::Fixed { package } => package.get_unique_name(),
                    _ => BString::default(),
                }
            }
            rule::RULE_PACKAGE_CONFLICT | rule::RULE_PACKAGE_REQUIRES => {
                let source = rule.get_source_package(pool).unwrap();
                let link_pretty = match rule.get_reason_data() {
                    rule::ReasonData::Link(link) => link.get_pretty_string(source.clone()),
                    _ => BString::default(),
                };
                bformat!("{}//{link_pretty}", source.get_unique_name())
            }
            rule::RULE_PACKAGE_SAME_NAME
            | rule::RULE_PACKAGE_ALIAS
            | rule::RULE_PACKAGE_INVERSE_ALIAS => match rule.get_reason_data() {
                rule::ReasonData::String(s) => s.clone(),
                rule::ReasonData::BasePackage(p) => p.to_php_string(),
                _ => unreachable!(),
            },
            rule::RULE_LEARNED => implode(
                "-",
                &rule
                    .get_literals()
                    .iter()
                    .map(|l| l.to_php_string())
                    .collect::<Vec<_>>(),
            ),
            _ => {
                panic!("Unknown rule type: {}", rule.get_reason());
            }
        }
    }

    fn get_rule_priority(&self, rule: &Rule) -> i64 {
        match rule.get_reason() {
            rule::RULE_FIXED | rule::RULE_LOCKED_FILTER_LIST_REMOVED => 3,
            rule::RULE_ROOT_REQUIRE => 2,
            rule::RULE_PACKAGE_CONFLICT | rule::RULE_PACKAGE_REQUIRES => 1,
            rule::RULE_PACKAGE_SAME_NAME
            | rule::RULE_LEARNED
            | rule::RULE_PACKAGE_ALIAS
            | rule::RULE_PACKAGE_INVERSE_ALIAS => 0,
            _ => {
                panic!("Unknown rule type: {}", rule.get_reason());
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    pub fn format_deduplicated_rules(
        rules: &Vec<std::rc::Rc<std::cell::RefCell<Rule>>>,
        indent: &BStr,
        repository_set: &RepositorySet,
        request: &Request,
        pool: &mut Pool,
        is_verbose: bool,
        installed_map: &IndexMap<i64, BasePackageHandle>,
        learned_pool: &Vec<Vec<std::rc::Rc<std::cell::RefCell<Rule>>>>,
    ) -> anyhow::Result<BString> {
        let mut messages: Vec<BString> = Vec::new();
        let mut templates: IndexMap<BString, IndexMap<BString, IndexMap<BString, BString>>> =
            IndexMap::new();
        let parser = VersionParser::new();
        for rule in rules {
            let rule_ref = rule.borrow();
            let message = rule_ref.get_pretty_string(
                repository_set,
                request,
                pool,
                is_verbose,
                installed_map,
                learned_pool,
            )?;
            let matched = if matches!(
                rule_ref.get_reason(),
                rule::RULE_PACKAGE_REQUIRES | rule::RULE_PACKAGE_CONFLICT
            ) {
                preg_match(
                    php_regex!(
                        r"{^(?P<package>\S+) (?P<version>\S+) (?P<type>requires|conflicts)}"
                    ),
                    &message,
                )
            } else {
                None
            };
            if let Some(m) = matched {
                let pkg_key = BString::from(m.get(1).unwrap_or_default());
                let m2 = BString::from(m.get(2).unwrap_or_default());
                let escaped_message = str_replace("%", "%%", &message);
                let template = preg_replace(php_regex!(r"{^\S+ \S+ }"), "%s%s ", &escaped_message);
                messages.push(template.clone());
                let version_key = parser.normalize(&m2, Some(b"")).unwrap_or_default();
                templates
                    .entry(template.clone())
                    .or_default()
                    .entry(pkg_key.clone())
                    .or_default()
                    .insert(version_key, m2.clone());
                let source_package = rule_ref.get_source_package(pool).unwrap();
                for (version, pretty_version) in
                    pool.get_removed_versions_by_package(source_package.ptr_id())
                {
                    templates
                        .get_mut(&template)
                        .unwrap()
                        .get_mut(&pkg_key)
                        .unwrap()
                        .insert(version, pretty_version);
                }
            } else if !message.is_empty() {
                messages.push(message);
            }
        }

        let mut result: Vec<BString> = Vec::new();
        // array_unique preserves first-seen order
        let mut unique_messages: Vec<BString> = Vec::new();
        {
            let mut seen: IndexMap<BString, bool> = IndexMap::new();
            for m in &messages {
                if !seen.contains_key(m) {
                    seen.insert(m.clone(), true);
                    unique_messages.push(m.clone());
                }
            }
        }
        for message in &unique_messages {
            if templates.contains_key(message) {
                let entry = templates.get(message).unwrap().clone();
                for (package, mut versions) in entry {
                    // uksort($versions, 'version_compare')
                    let mut keys: Vec<BString> = versions.keys().cloned().collect();
                    keys.sort_by(|a, b| {
                        if version_compare(a, b, CmpOp::Lt) {
                            std::cmp::Ordering::Less
                        } else if version_compare(a, b, CmpOp::Gt) {
                            std::cmp::Ordering::Greater
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    });
                    let mut sorted: IndexMap<BString, BString> = IndexMap::new();
                    for k in &keys {
                        sorted.insert(k.clone(), versions.shift_remove(k).unwrap());
                    }
                    versions = sorted;

                    let versions_list: Vec<BString> = if !is_verbose {
                        Self::condense_version_list(&versions, 1, 16)
                    } else {
                        versions.values().cloned().collect()
                    };
                    if versions_list.len() > 1 {
                        // remove the s from requires/conflicts to correct grammar
                        let message_var = preg_replace(
                            php_regex!(r"{^(%s%s (?:require|conflict))s}"),
                            "$1",
                            message,
                        );
                        result.push(sprintf(
                            &message_var,
                            &[
                                PhpMixed::string(package.clone()),
                                PhpMixed::string(bformat!("[{}]", implode(", ", &versions_list))),
                            ],
                        ));
                    } else {
                        let first = versions_list.first().cloned().unwrap_or_default();
                        result.push(sprintf(
                            message,
                            &[
                                PhpMixed::string(package.clone()),
                                PhpMixed::string(bformat!(" {first}")),
                            ],
                        ));
                    }
                }
            } else {
                result.push(message.clone());
            }
        }

        Ok(bformat!(
            "\n{indent}- {}",
            implode(bformat!("\n{indent}- "), &result)
        ))
    }

    pub fn is_caused_by_lock(
        &self,
        repository_set: &RepositorySet,
        request: &Request,
        pool: &Pool,
    ) -> bool {
        for section_rules in self.reasons.values() {
            for rule in section_rules {
                if rule
                    .borrow()
                    .is_caused_by_lock(repository_set, request, pool)
                {
                    return true;
                }
            }
        }

        false
    }

    /// Store a reason descriptor but ignore duplicates
    fn add_reason(&mut self, id: i64, reason: std::rc::Rc<std::cell::RefCell<Rule>>) {
        // TODO: if a rule is part of a problem description in two sections, isn't this going to remove a message
        // that is important to understand the issue?

        if !self.reason_seen.contains_key(&id) {
            self.reason_seen.insert(id, true);
            self.reasons.entry(self.section).or_default().push(reason);
        }
    }

    pub fn next_section(&mut self) {
        self.section += 1;
    }

    pub fn get_missing_package_reason(
        repository_set: &RepositorySet,
        request: &Request,
        pool: &mut Pool,
        is_verbose: bool,
        package_name: &BStr,
        constraint: Option<&AnyConstraint>,
    ) -> anyhow::Result<(BString, BString)> {
        if PlatformRepository::is_platform_package(package_name) {
            // handle php/php-*/hhvm
            if stripos(package_name, "php") == Some(0) || package_name == "hhvm" {
                let version = Self::get_platform_package_version(
                    pool,
                    package_name,
                    shirabe_php_rpc::get_php_version()?.version.as_ref(),
                )?;

                let msg = bformat!(
                    "- Root composer.json requires {package_name}{} but ",
                    Self::constraint_to_text(constraint)
                );

                if package_name == "hhvm" && !pool.what_provides(package_name, None).is_empty() {
                    return Ok((
                        msg,
                        BString::from("your HHVM version does not satisfy that requirement."),
                    ));
                }

                if package_name == "hhvm" {
                    return Ok((
                        msg,
                        BString::from(
                            "HHVM was not detected on this machine, make sure it is in your PATH.",
                        ),
                    ));
                }

                if version.is_none() {
                    return Ok((
                        msg,
                        bformat!(
                            "the {package_name} package is disabled by your platform config. Enable it again with \"shirabe config platform.{package_name} --unset\"."
                        ),
                    ));
                }

                return Ok((
                    msg,
                    bformat!(
                        "your {package_name} version ({}) does not satisfy that requirement.",
                        version.unwrap()
                    ),
                ));
            }

            // handle php extensions
            if stripos(package_name, "ext-") == Some(0) {
                if strpos(package_name, " ").is_some() {
                    return Ok((
                        BString::from("- "),
                        bformat!(
                            "PHP extension {package_name} should be required as {}.",
                            str_replace(" ", "-", package_name)
                        ),
                    ));
                }

                let ext = substr(package_name, 4, None);
                let msg = bformat!(
                    "- Root composer.json requires PHP extension {package_name}{} but ",
                    Self::constraint_to_text(constraint)
                );

                let runtime_version = shirabe_php_rpc::phpversion(&ext)?;
                let effective_version = match runtime_version {
                    None => BString::from("0"),
                    Some(v) => v,
                };
                let version = Self::get_platform_package_version(
                    pool,
                    package_name,
                    effective_version.as_ref(),
                )?;
                if version.is_none() {
                    let providers_str_opt =
                        Self::get_providers_list(repository_set, package_name, 5)?;
                    let providers_str = match providers_str_opt {
                        Some(ps) => bformat!(
                            "\n\n      Alternatively you can require one of these packages that provide the extension (or parts of it):\n      <warning>Keep in mind that the suggestions are automated and may not be valid or safe to use</warning>\n{ps}"
                        ),
                        None => BString::default(),
                    };

                    if extension_loaded(&ext) {
                        return Ok((
                            msg,
                            bformat!(
                                "the {package_name} package is disabled by your platform config. Enable it again with \"shirabe config platform.{package_name} --unset\".{providers_str}"
                            ),
                        ));
                    }

                    return Ok((
                        msg,
                        bformat!(
                            "it is missing from your system. Install or enable PHP's {ext} extension.{providers_str}"
                        ),
                    ));
                }

                return Ok((
                    msg,
                    bformat!("it has the wrong version installed ({}).", version.unwrap()),
                ));
            }

            // handle linked libs
            if stripos(package_name, "lib-") == Some(0) {
                if strtolower(package_name) == "lib-icu" {
                    let error = if extension_loaded("intl") {
                        "it has the wrong version installed, try upgrading the intl extension."
                    } else {
                        "it is missing from your system, make sure the intl extension is loaded."
                    };

                    return Ok((
                        bformat!(
                            "- Root composer.json requires linked library {package_name}{} but ",
                            Self::constraint_to_text(constraint)
                        ),
                        BString::from(error),
                    ));
                }

                let providers_str_opt = Self::get_providers_list(repository_set, package_name, 5)?;
                let providers_str = match providers_str_opt {
                    Some(ps) => bformat!(
                        "\n\n      Alternatively you can require one of these packages that provide the library (or parts of it):\n      <warning>Keep in mind that the suggestions are automated and may not be valid or safe to use</warning>\n{ps}"
                    ),
                    None => BString::default(),
                };

                return Ok((
                    bformat!(
                        "- Root composer.json requires linked library {package_name}{} but ",
                        Self::constraint_to_text(constraint)
                    ),
                    bformat!(
                        "it has the wrong version installed or is missing from your system, make sure to load the extension providing it.{providers_str}"
                    ),
                ));
            }
        }

        let mut locked_package: Option<BasePackageHandle> = None;
        for package in request.get_locked_packages() {
            if package.get_name() == package_name {
                locked_package = Some(package.clone());
                if pool.is_unacceptable_fixed_or_locked_package(package.clone()) {
                    return Ok((
                        BString::from("- "),
                        bformat!(
                            "{} is fixed to {} (lock file version) by a partial update but that version is rejected by your minimum-stability. Make sure you list it as an argument for the update command.",
                            package.get_pretty_name(),
                            package.get_pretty_version()
                        ),
                    ));
                }
                break;
            }
        }

        if let Some(c) = constraint
            && c.is_constraint()
            && c.get_operator() == Some(CmpOp::Eq)
            && preg_is_match(php_regex!(r"{^dev-.*#.*}"), c.get_pretty_string())
        {
            let new_constraint = preg_replace(
                php_regex!(r"{ +as +([^,\s|]+)$}"),
                "",
                c.get_pretty_string(),
            );
            let packages = repository_set.find_packages(
                package_name,
                Some(
                    MultiConstraint::new(
                        vec![
                            AnyConstraint::Simple(SimpleConstraint::new(
                                "==",
                                new_constraint.clone(),
                                None,
                            )),
                            AnyConstraint::Simple(SimpleConstraint::new(
                                "==",
                                str_replace("#", "+", &new_constraint),
                                None,
                            )),
                        ],
                        false,
                        None,
                    )
                    .into(),
                ),
                0,
            )?;
            if !packages.is_empty() {
                return Ok((
                    bformat!(
                        "- Root composer.json requires {package_name}{}, ",
                        Self::constraint_to_text(constraint)
                    ),
                    bformat!(
                        "found {}. The # character in branch names is replaced by a + character. Make sure to require it as \"{}\".",
                        Self::get_package_list(
                            &packages,
                            is_verbose,
                            Some(pool),
                            constraint,
                            false
                        ),
                        str_replace("#", "+", c.get_pretty_string())
                    ),
                ));
            }
        }

        // first check if the actual requested package is found in normal conditions
        // if so it must mean it is rejected by another constraint than the one given here
        let packages = repository_set.find_packages(package_name, constraint.cloned(), 0)?;
        if !packages.is_empty() {
            let root_reqs = repository_set.get_root_requires();
            if root_reqs.contains_key(package_name)
                && !packages.iter().any(|p| {
                    root_reqs[package_name]
                        .matches(&SimpleConstraint::new("==", p.get_version(), None).into())
                })
            {
                return Ok((
                    bformat!(
                        "- Root composer.json requires {package_name}{}, ",
                        Self::constraint_to_text(constraint)
                    ),
                    bformat!(
                        "found {} but {} with your root composer.json require ({}).",
                        Self::get_package_list(
                            &packages,
                            is_verbose,
                            Some(pool),
                            constraint,
                            false
                        ),
                        if Self::has_multiple_names(&packages) {
                            "these conflict"
                        } else {
                            "it conflicts"
                        },
                        root_reqs[package_name].get_pretty_string()
                    ),
                ));
            }

            let temp_reqs = repository_set.get_temporary_constraints();
            let first_pkg = packages.first().unwrap();
            for name in first_pkg.get_names(true) {
                if temp_reqs.contains_key(&name)
                    && !packages.iter().any(|p| {
                        temp_reqs[&name]
                            .matches(&SimpleConstraint::new("==", p.get_version(), None).into())
                    })
                {
                    return Ok((
                        bformat!(
                            "- Root composer.json requires {name}{}, ",
                            Self::constraint_to_text(constraint)
                        ),
                        bformat!(
                            "found {} but {} with your temporary update constraint ({name}:{}).",
                            Self::get_package_list(
                                &packages,
                                is_verbose,
                                Some(pool),
                                constraint,
                                false
                            ),
                            if Self::has_multiple_names(&packages) {
                                "these conflict"
                            } else {
                                "it conflicts"
                            },
                            temp_reqs[&name].get_pretty_string()
                        ),
                    ));
                }
            }

            if let Some(ref lp) = locked_package {
                let fixed_constraint =
                    AnyConstraint::from(SimpleConstraint::new("==", lp.get_version(), None));
                if !packages.iter().any(|p| {
                    fixed_constraint
                        .matches(&SimpleConstraint::new("==", p.get_version(), None).into())
                }) {
                    return Ok((
                        bformat!(
                            "- Root composer.json requires {package_name}{}, ",
                            Self::constraint_to_text(constraint)
                        ),
                        bformat!(
                            "found {} but the package is fixed to {} (lock file version) by a partial update and that version does not match. Make sure you list it as an argument for the update command.",
                            Self::get_package_list(
                                &packages,
                                is_verbose,
                                Some(pool),
                                constraint,
                                false
                            ),
                            lp.get_pretty_version()
                        ),
                    ));
                }
            }

            let policy_removals = pool.get_policy_removed_versions(package_name, constraint);
            if !policy_removals.is_empty() {
                return Ok((
                    bformat!(
                        "- Root composer.json requires {package_name}{}, ",
                        Self::constraint_to_text(constraint)
                    ),
                    bformat!(
                        "found {} but these were not loaded, {}",
                        Self::get_package_list(
                            &packages,
                            is_verbose,
                            Some(pool),
                            constraint,
                            false
                        ),
                        Self::format_policy_removal_reasons(policy_removals, true, repository_set)?
                    ),
                ));
            }

            if !packages.iter().any(|p| {
                !p.get_repository()
                    .is_some_and(|r| r.is::<LockArrayRepository>())
            }) {
                return Ok((
                    bformat!(
                        "- Root composer.json requires {package_name}{}, ",
                        Self::constraint_to_text(constraint)
                    ),
                    bformat!(
                        "found {} in the lock file but not in remote repositories, make sure you avoid updating this package to keep the one from the lock file.",
                        Self::get_package_list(
                            &packages,
                            is_verbose,
                            Some(pool),
                            constraint,
                            false
                        )
                    ),
                ));
            }

            return Ok((
                bformat!(
                    "- Root composer.json requires {package_name}{}, ",
                    Self::constraint_to_text(constraint)
                ),
                bformat!(
                    "found {} but these were not loaded, likely because {} with another require.",
                    Self::get_package_list(&packages, is_verbose, Some(pool), constraint, false),
                    if Self::has_multiple_names(&packages) {
                        "they conflict"
                    } else {
                        "it conflicts"
                    }
                ),
            ));
        }

        // check if the package is found when bypassing stability checks
        let packages = repository_set.find_packages(
            package_name,
            constraint.cloned(),
            RepositorySet::ALLOW_UNACCEPTABLE_STABILITIES,
        )?;
        if !packages.is_empty() {
            // we must first verify if a valid package would be found in a lower priority repository
            let all_repos_packages = repository_set.find_packages(
                package_name,
                constraint.cloned(),
                RepositorySet::ALLOW_SHADOWED_REPOSITORIES,
            )?;
            if !all_repos_packages.is_empty() {
                return Self::compute_check_for_lower_prio_repo(
                    pool,
                    is_verbose,
                    package_name,
                    &packages,
                    &all_repos_packages,
                    BStr::new("minimum-stability"),
                    constraint,
                );
            }

            return Ok((
                bformat!(
                    "- Root composer.json requires {package_name}{}, ",
                    Self::constraint_to_text(constraint)
                ),
                bformat!(
                    "found {} but {} not match your minimum-stability.",
                    Self::get_package_list(&packages, is_verbose, Some(pool), constraint, false),
                    if Self::has_multiple_names(&packages) {
                        "these do"
                    } else {
                        "it does"
                    }
                ),
            ));
        }

        // check if the package is found when bypassing the constraint and stability checks
        let packages = repository_set.find_packages(
            package_name,
            None,
            RepositorySet::ALLOW_UNACCEPTABLE_STABILITIES,
        )?;
        if !packages.is_empty() {
            // we must first verify if a valid package would be found in a lower priority repository
            let all_repos_packages = repository_set.find_packages(
                package_name,
                constraint.cloned(),
                RepositorySet::ALLOW_SHADOWED_REPOSITORIES,
            )?;
            if !all_repos_packages.is_empty() {
                return Self::compute_check_for_lower_prio_repo(
                    pool,
                    is_verbose,
                    package_name,
                    &packages,
                    &all_repos_packages,
                    BStr::new("constraint"),
                    constraint,
                );
            }

            let mut suffix = BString::default();
            if let Some(c) = constraint
                && c.is_constraint()
                && c.get_version() == "dev-master"
            {
                for candidate in &packages {
                    if matches!(
                        candidate.get_version().as_slice(),
                        b"dev-default" | b"dev-main"
                    ) {
                        suffix = bformat!(
                            " Perhaps dev-master was renamed to {}?",
                            candidate.get_pretty_version()
                        );
                        break;
                    }
                }
            }

            // check if the root package is a name match and hint the dependencies on root troubleshooting article
            let all_repos_packages = &packages;
            let top_package = all_repos_packages.first();
            if let Some(tp) = top_package
                && tp.as_root().is_some()
            {
                suffix = BString::from(
                    " See https://getcomposer.org/dep-on-root for details and assistance.",
                );
            }

            return Ok((
                bformat!(
                    "- Root composer.json requires {package_name}{}, ",
                    Self::constraint_to_text(constraint)
                ),
                bformat!(
                    "found {} but {} not match the constraint.{suffix}",
                    Self::get_package_list(&packages, is_verbose, Some(pool), constraint, false),
                    if Self::has_multiple_names(&packages) {
                        "these do"
                    } else {
                        "it does"
                    }
                ),
            ));
        }

        if !preg_is_match(php_regex!(r"{^[A-Za-z0-9_./-]+$}"), package_name) {
            let illegal_chars = preg_replace(php_regex!(r"{[A-Za-z0-9_./-]+}"), "", package_name);

            return Ok((
                bformat!("- Root composer.json requires {package_name}, it "),
                bformat!(
                    "could not be found, it looks like its name is invalid, \"{illegal_chars}\" is not allowed in package names."
                ),
            ));
        }

        let providers_str = Self::get_providers_list(repository_set, package_name, 15)?;
        if let Some(ps) = providers_str {
            return Ok((
                bformat!(
                    "- Root composer.json requires {package_name}{}, it ",
                    Self::constraint_to_text(constraint)
                ),
                bformat!(
                    "could not be found in any version, but the following packages provide it:\n{ps}      Consider requiring one of these to satisfy the {package_name} requirement."
                ),
            ));
        }

        Ok((
            bformat!("- Root composer.json requires {package_name}, it "),
            BString::from(
                "could not be found in any version, there may be a typo in the package name.",
            ),
        ))
    }

    /// Build the user-facing explanation for a locked package the pool dropped.
    ///
    /// Used for problems emitted by Solver::checkForFilterListRemovedLockedPackages.
    /// Root and platform packages are filtered out before they can land in the
    /// filter-list-removed map, so any package that reaches this method came
    /// from the locked repository (composer install, or partial composer update
    /// with kept locked deps) — hence the "(in the lock file)" hint in the prefix.
    pub fn get_missing_locked_package_reason(
        pool: &Pool,
        package: BasePackageHandle,
    ) -> (BString, BString) {
        let prefix = bformat!(
            "- Package {} {} (in the lock file) ",
            package.get_name(),
            package.get_pretty_version()
        );

        if let Some(reason) = pool.get_policy_removal_reason(
            package.get_name().as_bstr(),
            package.get_version().as_bstr(),
        ) {
            return (
                prefix,
                bformat!(
                    "was not loaded, because it {}",
                    Self::format_policy_removal_sentence(reason, false)
                ),
            );
        }

        panic!("Filter list removed locked package must have version removed from pool.");
    }

    pub fn get_package_list(
        packages: &Vec<BasePackageHandle>,
        is_verbose: bool,
        pool: Option<&Pool>,
        constraint: Option<&AnyConstraint>,
        use_removed_version_group: bool,
    ) -> BString {
        struct PreparedEntry {
            name: BString,
            versions: IndexMap<BString, BString>,
        }
        let mut prepared: IndexMap<BString, PreparedEntry> = IndexMap::new();
        let mut has_default_branch: IndexMap<BString, bool> = IndexMap::new();
        for package in packages {
            let pkg_name = package.get_name();
            let entry = prepared
                .entry(pkg_name.clone())
                .or_insert_with(|| PreparedEntry {
                    name: package.get_pretty_name(),
                    versions: IndexMap::new(),
                });
            entry.name = package.get_pretty_name();
            let alias_suffix = if let Some(alias) = package.as_alias() {
                bformat!(" (alias of {})", alias.get_alias_of().get_pretty_version())
            } else {
                BString::default()
            };
            entry.versions.insert(
                package.get_version(),
                bformat!("{}{alias_suffix}", package.get_pretty_version()),
            );
            if let Some(pool) = pool
                && let Some(constraint) = constraint
            {
                for (version, pretty_version) in
                    pool.get_removed_versions(pkg_name.as_ref(), constraint)
                {
                    entry.versions.insert(version, pretty_version);
                }
            }
            if let Some(pool) = pool
                && use_removed_version_group
            {
                for (version, pretty_version) in
                    pool.get_removed_versions_by_package(package.ptr_id())
                {
                    entry.versions.insert(version, pretty_version);
                }
            }
            if package.is_default_branch() {
                has_default_branch.insert(pkg_name, true);
            }
        }

        let mut prepared_strings: Vec<BString> = Vec::new();
        for (name, mut package) in prepared {
            // remove the implicit default branch alias to avoid cruft in the display
            if package
                .versions
                .contains_key(B(VersionParser::DEFAULT_BRANCH_ALIAS))
                && has_default_branch.contains_key(&name)
            {
                package
                    .versions
                    .shift_remove(B(VersionParser::DEFAULT_BRANCH_ALIAS));
            }

            // uksort($package['versions'], 'version_compare')
            let mut keys: Vec<BString> = package.versions.keys().cloned().collect();
            keys.sort_by(|a, b| {
                if version_compare(a, b, CmpOp::Lt) {
                    std::cmp::Ordering::Less
                } else if version_compare(a, b, CmpOp::Gt) {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            });
            let mut sorted: IndexMap<BString, BString> = IndexMap::new();
            for k in &keys {
                sorted.insert(k.clone(), package.versions.shift_remove(k).unwrap());
            }
            package.versions = sorted;

            let version_list: Vec<BString> = if !is_verbose {
                Self::condense_version_list(&package.versions, 4, 16)
            } else {
                package.versions.values().cloned().collect()
            };
            prepared_strings.push(bformat!(
                "{}[{}]",
                package.name,
                implode(", ", &version_list)
            ));
        }

        implode(", ", &prepared_strings)
    }

    fn get_platform_package_version(
        pool: &mut Pool,
        package_name: &BStr,
        version: &BStr,
    ) -> anyhow::Result<Option<BString>> {
        let available = pool.what_provides(package_name, None);

        if !available.is_empty() {
            let mut selected: Option<&BasePackageHandle> = None;
            for pkg in &available {
                if pkg
                    .get_repository()
                    .is_some_and(|r| r.is::<PlatformRepository>())
                {
                    selected = Some(pkg);
                    break;
                }
            }
            if selected.is_none() {
                selected = available.first();
            }
            let selected = selected.unwrap();

            // must be a package providing/replacing and not a real platform package
            if selected.get_name() != package_name {
                let provides: Vec<Link> = selected.get_provides().values().cloned().collect();
                let replaces: Vec<Link> = selected.get_replaces().values().cloned().collect();
                for link in provides.iter().chain(replaces.iter()) {
                    if link.get_target() == package_name {
                        return Ok(Some(bformat!(
                            "{} {}d by {}",
                            link.get_pretty_constraint()?,
                            substr(link.get_description(), 0, Some(-1)),
                            selected.get_pretty_string()
                        )));
                    }
                }
            }

            let mut version: BString = selected.get_pretty_version();
            let extra = selected.get_extra();
            if selected.as_complete().is_some()
                && extra.contains_key(B("config.platform"))
                && extra[B("config.platform")].as_bool() == Some(true)
            {
                let description: BString = selected
                    .as_complete()
                    .and_then(|c| c.get_description())
                    .unwrap_or_default();
                version = bformat!("{version}; {}", str_replace("Package ", "", &description));
            }
            return Ok(Some(version));
        }

        let _ = version;
        Ok(None)
    }

    fn condense_version_list(
        versions: &IndexMap<BString, BString>,
        max: i64,
        max_dev: i64,
    ) -> Vec<BString> {
        if (versions.len() as i64) <= max {
            return versions.values().cloned().collect();
        }

        let mut filtered: Vec<BString> = Vec::new();
        let mut by_major: IndexMap<BString, Vec<BString>> = IndexMap::new();
        for (version, pretty) in versions {
            if stripos(version, "dev-") == Some(0) {
                by_major
                    .entry(BString::from("dev"))
                    .or_default()
                    .push(pretty.clone());
            } else {
                let key = preg_replace(php_regex!(r"{^(\d+)\..*}"), "$1", version);
                by_major.entry(key).or_default().push(pretty.clone());
            }
        }
        for (major_version, versions_for_major) in by_major {
            let max_versions = if major_version == "dev" { max_dev } else { max };
            if (versions_for_major.len() as i64) > max_versions {
                // output only 1st and last versions
                filtered.push(versions_for_major[0].clone());
                filtered.push(BString::from("..."));
                filtered.push(versions_for_major[versions_for_major.len() - 1].clone());
            } else {
                for v in versions_for_major {
                    filtered.push(v);
                }
            }
        }

        filtered
    }

    fn has_multiple_names(packages: &Vec<BasePackageHandle>) -> bool {
        let mut name: Option<BString> = None;
        for package in packages {
            if name.is_none() || name.is_some_and(|n| n == package.get_name()) {
                name = Some(package.get_name());
            } else {
                return true;
            }
        }

        false
    }

    fn compute_check_for_lower_prio_repo(
        pool: &Pool,
        is_verbose: bool,
        package_name: &BStr,
        higher_repo_packages: &Vec<BasePackageHandle>,
        all_repos_packages: &Vec<BasePackageHandle>,
        reason: &BStr,
        constraint: Option<&AnyConstraint>,
    ) -> anyhow::Result<(BString, BString)> {
        let mut next_repo_packages: Vec<BasePackageHandle> = Vec::new();
        let mut next_repo: Option<RepositoryInterfaceHandle> = None;
        for package in all_repos_packages {
            let pkg_repo = package.get_repository();
            let same_repo = match (&next_repo, &pkg_repo) {
                (None, _) => true,
                (Some(nr), Some(pr)) => nr.ptr_eq(pr),
                _ => false,
            };
            if same_repo {
                next_repo_packages.push(package.clone());
                next_repo = pkg_repo;
            } else {
                break;
            }
        }
        let next_repo = next_repo.expect("next_repo must be set");

        if !higher_repo_packages.is_empty() {
            let top_package = higher_repo_packages.first().unwrap();
            if top_package.as_root().is_some() {
                return Ok((
                    bformat!(
                        "- Root composer.json requires {package_name}{}, it is ",
                        Self::constraint_to_text(constraint)
                    ),
                    bformat!(
                        "satisfiable by {} from {} but {} {} is the root package and cannot be modified. See https://getcomposer.org/dep-on-root for details and assistance.",
                        Self::get_package_list(
                            &next_repo_packages,
                            is_verbose,
                            Some(pool),
                            constraint,
                            false
                        ),
                        next_repo.get_repo_name()?,
                        top_package.get_pretty_name(),
                        top_package.get_pretty_version()
                    ),
                ));
            }
        }

        if next_repo.is::<LockArrayRepository>() {
            let singular = higher_repo_packages.len() == 1;

            let mut suggestion = bformat!(
                "Make sure you either fix the {reason} or avoid updating this package to keep the one present in the lock file ({}).",
                Self::get_package_list(
                    &next_repo_packages,
                    is_verbose,
                    Some(pool),
                    constraint,
                    false
                )
            );
            // symlinked path repos cannot be locked so do not suggest keeping it locked
            if next_repo_packages[0].get_dist_type() == Some(BString::from("path")) {
                let transport_options = next_repo_packages[0].get_transport_options();
                if !transport_options.contains_key(B("symlink"))
                    || transport_options[B("symlink")].as_bool() != Some(false)
                {
                    suggestion = bformat!(
                        "Make sure you fix the {reason} as packages installed from symlinked path repos are updated even in partial updates and the one from the lock file can thus not be used."
                    );
                }
            }

            return Ok((
                bformat!(
                    "- Root composer.json requires {package_name}{}, ",
                    Self::constraint_to_text(constraint)
                ),
                bformat!(
                    "found {} but {} not match your {reason} and {} therefore not installable. {suggestion}",
                    Self::get_package_list(
                        higher_repo_packages,
                        is_verbose,
                        Some(pool),
                        constraint,
                        false
                    ),
                    if singular { "it does" } else { "these do" },
                    if singular { "is" } else { "are" }
                ),
            ));
        }

        Ok((
            bformat!(
                "- Root composer.json requires {package_name}{}, it is ",
                Self::constraint_to_text(constraint)
            ),
            bformat!(
                "satisfiable by {} from {} but {} from {} has higher repository priority. The packages from the higher priority repository do not match your {reason} and are therefore not installable. That repository is canonical so the lower priority repo's packages are not installable. See https://getcomposer.org/repoprio for details and assistance.",
                Self::get_package_list(
                    &next_repo_packages,
                    is_verbose,
                    Some(pool),
                    constraint,
                    false
                ),
                next_repo.get_repo_name()?,
                Self::get_package_list(
                    higher_repo_packages,
                    is_verbose,
                    Some(pool),
                    constraint,
                    false
                ),
                higher_repo_packages
                    .first()
                    .and_then(|p| p.get_repository())
                    .map(|r| r.get_repo_name())
                    .transpose()?
                    .unwrap_or_default()
            ),
        ))
    }

    /// Turns a constraint into text usable in a sentence describing a request
    fn constraint_to_text(constraint: Option<&AnyConstraint>) -> BString {
        if let Some(c) = constraint
            && c.is_constraint()
            && c.get_operator() == Some(CmpOp::Eq)
            && !c.get_version().starts_with(b"dev-")
        {
            if !preg_is_match(php_regex!(r"{^\d+(?:\.\d+)*$}"), c.get_pretty_string()) {
                return bformat!(" {} (exact version match)", c.get_pretty_string());
            }

            let mut versions = vec![c.get_pretty_string()];
            let mut i = 3 - substr_count(&versions[0], ".");
            while i > 0 {
                let last = versions.last().unwrap().clone();
                versions.push(bformat!("{last}.0"));
                i -= 1;
            }

            let last = versions.last().unwrap().clone();
            let detail = if versions.len() > 1 {
                bformat!(
                    "{} or {last}",
                    (implode(", ", &versions[..versions.len() - 1]))
                )
            } else {
                versions[0].clone()
            };
            return bformat!(" {} (exact version match: {detail})", c.get_pretty_string());
        }

        match constraint {
            Some(c) => bformat!(" {}", c.get_pretty_string()),
            None => BString::default(),
        }
    }

    fn get_providers_list(
        repository_set: &RepositorySet,
        package_name: &BStr,
        max_providers: i64,
    ) -> anyhow::Result<Option<BString>> {
        let providers = repository_set.get_providers(package_name)?;
        if !providers.is_empty() {
            let provider_count = providers.len() as i64;
            let slice: Vec<ProviderInfo> = if provider_count > max_providers + 1 {
                providers
                    .values()
                    .take(max_providers as usize)
                    .cloned()
                    .collect::<Vec<_>>()
            } else {
                providers.values().cloned().collect::<Vec<_>>()
            };
            let mut providers_str = implode(
                "",
                &slice
                    .iter()
                    .map(|p| {
                        let description = match &p.description {
                            Some(d) if !d.is_empty() => {
                                bformat!(" {}", substr(d, 0, Some(100)))
                            }
                            _ => BString::default(),
                        };

                        bformat!("      - {}{description}\n", p.name)
                    })
                    .collect::<Vec<_>>(),
            );
            if provider_count > max_providers + 1 {
                bwrite!(
                    providers_str,
                    "      ... and {} more.\n",
                    provider_count - max_providers
                );
            }

            return Ok(Some(providers_str));
        }

        Ok(None)
    }

    /// Returns the reason as the end of a sentence starting with "because they"/"because it", followed by the remedies
    fn format_policy_removal_sentence(reason: &PolicyRemovalReason, plural: bool) -> BString {
        let remedy = reason.get_remedy();

        bformat!(
            "{} {}.{}{remedy} To turn the feature off entirely, you can set {} to false.",
            reason.get_verb(plural),
            reason.get_description(),
            if remedy.is_empty() { "" } else { " " },
            reason.get_off_switch()
        )
    }

    /// Explains why policies removed the versions, as "because ..." followed by the remedies
    ///
    /// When several policies removed different versions, one sentence would attribute every reason to
    /// every version, so the versions are then listed grouped by their own reason
    ///
    /// `removals`: normalized version => reason, in version order
    fn format_policy_removal_reasons(
        removals: IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>,
        plural: bool,
        repository_set: &RepositorySet,
    ) -> anyhow::Result<BString> {
        let removals = Self::load_complete_advisories(removals, repository_set)?;

        let policies: IndexSet<&BStr> = removals.values().map(|reason| reason.get_type()).collect();
        if policies.len() == 1 {
            return Ok(bformat!(
                "because {}{}",
                if plural { "they " } else { "it " },
                Self::format_policy_removal_sentence(
                    &PolicyRemovalReason::combine(removals.values().map(std::rc::Rc::as_ref)),
                    plural
                )
            ));
        }

        let mut versions_by_reason: IndexMap<BString, IndexSet<BString>> = IndexMap::new();
        let mut remedies: IndexSet<BString> = IndexSet::new();
        let mut off_switches: IndexSet<BString> = IndexSet::new();
        for reason in removals.values() {
            versions_by_reason
                .entry(reason.get_description())
                .or_default()
                .insert(reason.get_pretty_version().to_owned());
            let remedy = reason.get_remedy();
            if !remedy.is_empty() {
                remedies.insert(remedy);
            }
            off_switches.insert(reason.get_off_switch());
        }

        let mut lines: Vec<BString> = vec![];
        for (description, versions) in versions_by_reason {
            lines.push(bformat!(
                "{}: {description}",
                implode(", ", &versions.into_iter().collect::<Vec<_>>())
            ));
        }

        remedies.insert(bformat!(
            "To turn a policy off entirely, you can set {} to false.",
            implode(" or ", &off_switches.into_iter().collect::<Vec<_>>())
        ));

        Ok(bformat!(
            "because:\n      - {}\n      {}",
            implode("\n      - ", &lines),
            implode(" ", &remedies.into_iter().collect::<Vec<_>>())
        ))
    }

    /// The pool may only hold partial advisories, load the complete ones to link to their details
    ///
    /// `removals`: normalized version => reason
    fn load_complete_advisories(
        mut removals: IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>,
        repository_set: &RepositorySet,
    ) -> anyhow::Result<IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>> {
        let mut versions_by_name: IndexMap<BString, Vec<AnyConstraint>> = IndexMap::new();
        for (version, reason) in &removals {
            if reason.get_type() == PolicyRemovalReason::ADVISORIES {
                versions_by_name
                    .entry(reason.get_package_name().to_owned())
                    .or_default()
                    .push(SimpleConstraint::new("==", version.clone(), None).into());
            }
        }

        let mut packages = Vec::new();
        for (name, constraints) in versions_by_name {
            packages.extend(repository_set.find_packages(
                name.as_bstr(),
                Some(MultiConstraint::create(constraints, false, None)?),
                0,
            )?);
        }

        if packages.is_empty() {
            return Ok(removals);
        }

        let mut complete_advisories: IndexMap<BString, std::rc::Rc<AnySecurityAdvisory>> =
            IndexMap::new();
        for advisories in repository_set
            .get_matching_security_advisories(packages, false, true)?
            .advisories
            .into_values()
        {
            for advisory in advisories {
                complete_advisories.insert(advisory.advisory_id().to_owned(), advisory);
            }
        }

        if complete_advisories.is_empty() {
            return Ok(removals);
        }

        for reason in removals.values_mut() {
            if reason.get_type() == PolicyRemovalReason::ADVISORIES {
                *reason = std::rc::Rc::new(PolicyRemovalReason::advisories(
                    reason.get_package_name().to_owned(),
                    reason.get_pretty_version().to_owned(),
                    reason
                        .get_advisories()
                        .iter()
                        .map(|advisory| {
                            complete_advisories
                                .get(advisory.advisory_id())
                                .unwrap_or(advisory)
                                .clone()
                        })
                        .collect(),
                ));
            }
        }

        Ok(removals)
    }
}
