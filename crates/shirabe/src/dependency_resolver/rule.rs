//! ref: composer/src/Composer/DependencyResolver/Rule.php sha1:ce0121febc35a59ccbb6f03a272b0181369012c2

use crate::dependency_resolver::{
    GenericRule, MultiConflictRule, Pool, Problem, Request, Rule2Literals,
};
use crate::package::version::VersionParser;
use crate::package::{BasePackageHandle, Link};
use crate::repository::{PlatformRepository, RepositoryInterface, RepositorySet};
use bstr::{BStr, BString, ByteSlice as _, ByteVec as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    LogicException, PhpDisplay, PhpMixed, RuntimeException, ToPhpString, array_keys, array_shift,
    bformat, bwrite, implode,
};
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

#[derive(Debug)]
pub enum ReasonData {
    Link(Link),
    BasePackage(BasePackageHandle),
    String(BString),
    Int(i64),
    RootRequire {
        package_name: BString,
        constraint: AnyConstraint,
    },
    /// `array{package: BasePackage}`, the reason data of both `RULE_FIXED` and
    /// `RULE_LOCKED_FILTER_LIST_REMOVED`.
    Fixed {
        package: BasePackageHandle,
    },
}

// reason constants and // their reason data contents
pub const RULE_ROOT_REQUIRE: i64 = 2;
pub const RULE_FIXED: i64 = 3;
pub const RULE_PACKAGE_CONFLICT: i64 = 6;
pub const RULE_PACKAGE_REQUIRES: i64 = 7;
pub const RULE_PACKAGE_SAME_NAME: i64 = 10;
pub const RULE_LEARNED: i64 = 12;
pub const RULE_PACKAGE_ALIAS: i64 = 13;
pub const RULE_PACKAGE_INVERSE_ALIAS: i64 = 14;
pub const RULE_LOCKED_FILTER_LIST_REMOVED: i64 = 15;

// bitfield defs
pub const BITFIELD_TYPE: i64 = 0;
pub const BITFIELD_REASON: i64 = 8;
pub const BITFIELD_DISABLED: i64 = 16;

#[derive(Debug)]
pub enum Rule {
    Generic(GenericRule),
    MultiConflict(MultiConflictRule),
    TwoLiterals(Rule2Literals),
}

impl Rule {
    fn base(&self) -> &RuleBase {
        match self {
            Rule::Generic(r) => r.base(),
            Rule::MultiConflict(r) => r.base(),
            Rule::TwoLiterals(r) => r.base(),
        }
    }

    fn base_mut(&mut self) -> &mut RuleBase {
        match self {
            Rule::Generic(r) => r.base_mut(),
            Rule::MultiConflict(r) => r.base_mut(),
            Rule::TwoLiterals(r) => r.base_mut(),
        }
    }

    fn bitfield(&self) -> i64 {
        self.base().bitfield
    }

    fn bitfield_mut(&mut self) -> &mut i64 {
        &mut self.base_mut().bitfield
    }

    fn reason_data(&self) -> &ReasonData {
        &self.base().reason_data
    }

    pub fn get_literals(&self) -> Vec<i64> {
        match self {
            Rule::Generic(r) => r.get_literals().clone(),
            Rule::MultiConflict(r) => r.get_literals().clone(),
            // PHP Rule2Literals::getLiterals returns [$literal1, $literal2].
            Rule::TwoLiterals(r) => vec![r.literal1, r.literal2],
        }
    }

    pub fn get_hash(&self) -> anyhow::Result<PhpMixed> {
        match self {
            Rule::Generic(r) => Ok(PhpMixed::Int(r.get_hash()?)),
            Rule::MultiConflict(r) => Ok(PhpMixed::Int(r.get_hash()?)),
            Rule::TwoLiterals(r) => Ok(PhpMixed::string(r.get_hash())),
        }
    }

    pub fn equals(&self, rule: &Rule) -> bool {
        match self {
            Rule::Generic(r) => r.equals(rule),
            Rule::MultiConflict(r) => r.equals(rule),
            Rule::TwoLiterals(r) => r.equals(rule),
        }
    }

    pub fn is_assertion(&self) -> bool {
        match self {
            Rule::Generic(r) => r.is_assertion(),
            Rule::MultiConflict(r) => r.is_assertion(),
            Rule::TwoLiterals(r) => r.is_assertion(),
        }
    }

    pub fn is_multi_conflict_rule(&self) -> bool {
        matches!(self, Rule::MultiConflict(_))
    }

    pub fn as_multi_conflict(&self) -> Option<&MultiConflictRule> {
        match self {
            Rule::MultiConflict(r) => Some(r),
            _ => None,
        }
    }

    pub fn get_reason(&self) -> i64 {
        (self.bitfield() & (255 << BITFIELD_REASON)) >> BITFIELD_REASON
    }

    pub fn get_reason_data(&self) -> &ReasonData {
        self.reason_data()
    }

    pub fn get_required_package(&self) -> Option<BString> {
        match self.get_reason() {
            r if r == RULE_ROOT_REQUIRE => match self.get_reason_data() {
                ReasonData::RootRequire { package_name, .. } => Some(package_name.clone()),
                _ => None,
            },
            r if r == RULE_FIXED || r == RULE_LOCKED_FILTER_LIST_REMOVED => {
                match self.get_reason_data() {
                    ReasonData::Fixed { package } => Some(package.get_name()),
                    _ => None,
                }
            }
            r if r == RULE_PACKAGE_REQUIRES => match self.get_reason_data() {
                ReasonData::Link(link) => Some(BString::from(link.get_target())),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn set_type(&mut self, r#type: i64) {
        *self.bitfield_mut() =
            (self.bitfield() & !(255i64 << BITFIELD_TYPE)) | ((255 & r#type) << BITFIELD_TYPE);
    }

    pub fn get_type(&self) -> i64 {
        (self.bitfield() & (255 << BITFIELD_TYPE)) >> BITFIELD_TYPE
    }

    pub fn disable(&mut self) -> anyhow::Result<()> {
        if let Rule::MultiConflict(_) = self {
            return Err(RuntimeException::new(BString::from("Disabling multi conflict rules is not possible. Please contact composer at https://github.com/composer/composer to let us debug what lead to this situation."))
            .into());
        }
        *self.bitfield_mut() =
            (self.bitfield() & !(255i64 << BITFIELD_DISABLED)) | (1i64 << BITFIELD_DISABLED);
        Ok(())
    }

    pub fn enable(&mut self) {
        *self.bitfield_mut() &= !(255i64 << BITFIELD_DISABLED);
    }

    pub fn is_disabled(&self) -> bool {
        0 != ((self.bitfield() & (255 << BITFIELD_DISABLED)) >> BITFIELD_DISABLED)
    }

    pub fn is_enabled(&self) -> bool {
        0 == ((self.bitfield() & (255 << BITFIELD_DISABLED)) >> BITFIELD_DISABLED)
    }

    pub fn is_caused_by_lock(
        &self,
        _repository_set: &RepositorySet,
        request: &Request,
        pool: &Pool,
    ) -> bool {
        if self.get_reason() == RULE_PACKAGE_REQUIRES
            && let ReasonData::Link(link) = self.get_reason_data()
        {
            if PlatformRepository::is_platform_package(link.get_target()) {
                return false;
            }
            if let Some(locked_repo) = request.get_locked_repository() {
                let packages = locked_repo
                    .get_packages()
                    .expect("LockArrayRepository::get_packages() never fails");
                for package in packages {
                    let p = package.clone();
                    if p.get_name() == link.get_target() {
                        if pool.is_unacceptable_fixed_or_locked_package(p.clone()) {
                            return true;
                        }
                        if !link
                            .get_constraint()
                            .matches(&SimpleConstraint::new("=", p.get_version(), None).into())
                        {
                            return true;
                        }
                        // required package was locked but has been unlocked and still matches
                        if !request.is_locked_package(p) {
                            return true;
                        }
                        break;
                    }
                }
            }
        }

        if self.get_reason() == RULE_ROOT_REQUIRE
            && let ReasonData::RootRequire {
                package_name,
                constraint,
            } = self.get_reason_data()
        {
            if PlatformRepository::is_platform_package(package_name) {
                return false;
            }
            if let Some(locked_repo) = request.get_locked_repository() {
                let packages = locked_repo
                    .get_packages()
                    .expect("LockArrayRepository::get_packages() never fails");
                for package in packages {
                    let p = package.clone();
                    if p.get_name() == *package_name {
                        if pool.is_unacceptable_fixed_or_locked_package(p.clone()) {
                            return true;
                        }
                        if !constraint
                            .matches(&SimpleConstraint::new("=", p.get_version(), None).into())
                        {
                            return true;
                        }
                        break;
                    }
                }
            }
        }

        false
    }

    pub fn get_source_package(&self, pool: &Pool) -> anyhow::Result<BasePackageHandle> {
        let literals = self.get_literals();

        match self.get_reason() {
            r if r == RULE_PACKAGE_CONFLICT => {
                let mut package1 =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(literals[0]));
                let mut package2 =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(literals[1]));

                let reason_data = self.get_reason_data();
                // swap literals if they are not in the right order with package2 being the conflicter
                if let ReasonData::Link(link) = reason_data
                    && link.get_source() == package1.get_name()
                {
                    std::mem::swap(&mut package1, &mut package2);
                }

                Ok(package2)
            }

            r if r == RULE_PACKAGE_REQUIRES => {
                let source_literal = literals[0];
                let source_package =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(source_literal));

                Ok(source_package)
            }

            _ => Err(LogicException::new(BString::from("Not implemented")).into()),
        }
    }

    pub fn get_pretty_string(
        &self,
        repository_set: &RepositorySet,
        request: &Request,
        pool: &mut Pool,
        is_verbose: bool,
        installed_map: &IndexMap<BString, BasePackageHandle>,
        _learned_pool: &Vec<Vec<std::rc::Rc<std::cell::RefCell<Rule>>>>,
    ) -> anyhow::Result<BString> {
        let mut literals = self.get_literals();

        Ok(match self.get_reason() {
            r if r == RULE_ROOT_REQUIRE => {
                let reason_data = self.get_reason_data();
                let (package_name, constraint): (&BStr, &AnyConstraint) = match reason_data {
                    ReasonData::RootRequire {
                        package_name,
                        constraint,
                    } => (package_name.as_bstr(), constraint),
                    _ => return Ok(BString::default()),
                };

                let packages = pool.what_provides(package_name, Some(constraint));
                if packages.is_empty() {
                    return Ok(bformat!(
                        "No package found to satisfy root composer.json require {package_name} {}",
                        constraint.get_pretty_string()
                    ));
                }

                let packages_non_alias: Vec<BasePackageHandle> = packages
                    .iter()
                    .filter(|p| p.as_alias().is_none())
                    .cloned()
                    .collect();
                if packages_non_alias.len() == 1 {
                    let package = &packages_non_alias[0];
                    if request.is_locked_package(package.clone()) {
                        return Ok(bformat!(
                            "{} is locked to version {} and an update of this package was not requested.",
                            package.get_pretty_name(),
                            package.get_pretty_version()
                        ));
                    }
                }

                bformat!(
                    "Root composer.json requires {package_name} {} -> satisfiable by {}.",
                    constraint.get_pretty_string(),
                    self.format_packages_unique_from_packages(
                        pool,
                        packages.to_vec(),
                        is_verbose,
                        Some(constraint),
                        false
                    )
                )
            }

            r if r == RULE_FIXED => {
                let package_in = match self.get_reason_data() {
                    ReasonData::Fixed { package } => package.clone(),
                    _ => return Ok(BString::default()),
                };
                let package = self.deduplicate_default_branch_alias(package_in);

                if request.is_locked_package(package.clone()) {
                    return Ok(bformat!(
                        "{} is locked to version {} and an update of this package was not requested.",
                        package.get_pretty_name(),
                        package.get_pretty_version()
                    ));
                }

                bformat!(
                    "{} is present at version {} and cannot be modified by Composer",
                    package.get_pretty_name(),
                    package.get_pretty_version()
                )
            }

            r if r == RULE_LOCKED_FILTER_LIST_REMOVED => {
                let package_in = match self.get_reason_data() {
                    ReasonData::Fixed { package } => package.clone(),
                    _ => return Ok(BString::default()),
                };
                let package = self.deduplicate_default_branch_alias(package_in);
                bformat!(
                    "{} {} was removed by a dependency policy (e.g. malware) and cannot be installed.",
                    package.get_pretty_name(),
                    package.get_pretty_version()
                )
            }

            r if r == RULE_PACKAGE_CONFLICT => {
                let mut package1 =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(literals[0]));
                let mut package2 =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(literals[1]));

                let mut conflict_target = package1.get_pretty_string();
                let reason_data = self.get_reason_data();

                let link = match reason_data {
                    ReasonData::Link(l) => l,
                    _ => return Ok(BString::default()),
                };
                // swap literals if they are not in the right order with package2 being the conflicter
                if link.get_source() == package1.get_name() {
                    std::mem::swap(&mut package1, &mut package2);
                    conflict_target = bformat!(
                        "{} {}",
                        package1.get_pretty_name(),
                        link.get_pretty_constraint()?
                    );
                }

                // if the conflict is not directly against the package but something it provides/replaces,
                // we try to find that link to display a better message
                if link.get_target() != package1.get_name() {
                    let mut provide_type: Option<&BStr> = None;
                    let mut provided: Option<BString> = None;
                    for provide in package1.get_provides().values() {
                        if provide.get_target() == link.get_target() {
                            provide_type = Some(BStr::new("provides"));
                            provided = Some(BString::from(provide.get_pretty_constraint()?));
                            break;
                        }
                    }
                    for replace in package1.get_replaces().values() {
                        if replace.get_target() == link.get_target() {
                            provide_type = Some(BStr::new("replaces"));
                            provided = Some(BString::from(replace.get_pretty_constraint()?));
                            break;
                        }
                    }
                    if let Some(pt) = provide_type {
                        conflict_target = bformat!(
                            "{} {} ({} {pt} {} {})",
                            link.get_target(),
                            link.get_pretty_constraint()?,
                            package1.get_pretty_string(),
                            link.get_target(),
                            provided.unwrap_or_default()
                        );
                    }
                }

                bformat!(
                    "{} conflicts with {conflict_target}.",
                    package2.get_pretty_string()
                )
            }

            r if r == RULE_PACKAGE_REQUIRES => {
                assert!(!literals.is_empty());
                let source_literal = array_shift(&mut literals).unwrap();
                let source_package =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(source_literal));
                let reason_data = self.get_reason_data();
                let link = match reason_data {
                    ReasonData::Link(l) => l,
                    _ => return Ok(BString::default()),
                };

                let mut requires: Vec<BasePackageHandle> = vec![];
                for literal in &literals {
                    requires.push(pool.literal_to_package(*literal));
                }

                let text = link.get_pretty_string(source_package);
                if !requires.is_empty() {
                    bformat!(
                        "{text} -> satisfiable by {}.",
                        self.format_packages_unique_from_packages(
                            pool,
                            requires,
                            is_verbose,
                            Some(link.get_constraint()),
                            false,
                        )
                    )
                } else {
                    let reason = Problem::get_missing_package_reason(
                        repository_set,
                        request,
                        pool,
                        is_verbose,
                        link.get_target(),
                        Some(link.get_constraint()),
                    )?;

                    return Ok(bformat!("{text} -> {}", reason.1));
                }
            }

            r if r == RULE_PACKAGE_SAME_NAME => {
                let mut package_names: IndexMap<BString, bool> = IndexMap::new();
                for literal in &literals {
                    let package = pool.literal_to_package(*literal);
                    package_names.insert(package.get_name(), true);
                }
                let replaced_name = match self.get_reason_data() {
                    ReasonData::String(s) => s.clone(),
                    _ => BString::default(),
                };

                if package_names.len() > 1 {
                    let reason = if !package_names.contains_key(&replaced_name) {
                        bformat!(
                            "They {} replace {replaced_name} and thus cannot coexist.",
                            if literals.len() == 2 { "both" } else { "all" }
                        )
                    } else {
                        let mut replacer_names = package_names.clone();
                        replacer_names.shift_remove(&replaced_name);
                        let replacer_names = array_keys(&replacer_names);

                        let mut reason_str = if replacer_names.len() == 1 {
                            bformat!("{} replaces ", replacer_names[0])
                        } else {
                            bformat!("[{}] replace ", implode(", ", &replacer_names))
                        };
                        bwrite!(
                            reason_str,
                            "{replaced_name} and thus cannot coexist with it."
                        );
                        reason_str
                    };

                    let mut installed_packages: Vec<BasePackageHandle> = vec![];
                    let mut removable_packages: Vec<BasePackageHandle> = vec![];
                    for literal in &literals {
                        if installed_map.contains_key(literal.abs().to_php_string().as_bytes()) {
                            installed_packages.push(pool.literal_to_package(*literal));
                        } else {
                            removable_packages.push(pool.literal_to_package(*literal));
                        }
                    }

                    if !installed_packages.is_empty() && !removable_packages.is_empty() {
                        return Ok(bformat!(
                            "{} cannot be installed as that would require removing {}. {reason}",
                            self.format_packages_unique_from_packages(
                                pool,
                                removable_packages,
                                is_verbose,
                                None,
                                true,
                            ),
                            self.format_packages_unique_from_packages(
                                pool,
                                installed_packages,
                                is_verbose,
                                None,
                                true,
                            )
                        ));
                    }

                    return Ok(bformat!(
                        "Only one of these can be installed: {}. {reason}",
                        self.format_packages_unique_from_literals(
                            pool, &literals, is_verbose, None, true
                        )
                    ));
                }

                bformat!(
                    "You can only install one version of a package, so only one of these can be installed: {}.",
                    self.format_packages_unique_from_literals(
                        pool, &literals, is_verbose, None, true
                    )
                )
            }
            r if r == RULE_LEARNED => {
                // @TODO currently still generates way too much output to be helpful, and in some cases can even lead to endless recursion
                // (PHP commented-out alternative code preserved)
                let learned_string = " (conflict analysis result)";

                let rule_text = if literals.len() == 1 {
                    pool.literal_to_pretty_string(literals[0], installed_map)
                } else {
                    let mut groups: IndexMap<BString, Vec<BasePackageHandle>> = IndexMap::new();
                    for literal in &literals {
                        let package = pool.literal_to_package(*literal);
                        let group = if installed_map
                            .contains_key(package.id().to_php_string().as_bytes())
                        {
                            if *literal > 0 { "keep" } else { "remove" }
                        } else {
                            if *literal > 0 {
                                "install"
                            } else {
                                "don't install"
                            }
                        };

                        groups
                            .entry(group.to_php_string())
                            .or_default()
                            .push(self.deduplicate_default_branch_alias(package.clone()));
                    }
                    let mut rule_texts: Vec<BString> = vec![];
                    for (group, packages) in &groups {
                        rule_texts.push(bformat!(
                            "{group}{} {}",
                            if packages.len() > 1 { " one of" } else { "" },
                            self.format_packages_unique_from_packages(
                                pool,
                                packages.to_vec(),
                                is_verbose,
                                None,
                                false,
                            )
                        ));
                    }

                    implode(" | ", &rule_texts)
                };

                bformat!("Conclusion: {rule_text}{learned_string}")
            }
            r if r == RULE_PACKAGE_ALIAS => {
                let alias_package = pool.literal_to_package(literals[0]);

                // avoid returning content like "9999999-dev is an alias of dev-master" as it is useless
                if alias_package.get_version() == VersionParser::DEFAULT_BRANCH_ALIAS {
                    return Ok(BString::default());
                }
                let package =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(literals[1]));

                bformat!(
                    "{} is an alias of {} and thus requires it to be installed too.",
                    alias_package.get_pretty_string(),
                    package.get_pretty_string()
                )
            }
            r if r == RULE_PACKAGE_INVERSE_ALIAS => {
                // inverse alias rules work the other way around than above
                let alias_package = pool.literal_to_package(literals[1]);

                // avoid returning content like "9999999-dev is an alias of dev-master" as it is useless
                if alias_package.get_version() == VersionParser::DEFAULT_BRANCH_ALIAS {
                    return Ok(BString::default());
                }
                let package =
                    self.deduplicate_default_branch_alias(pool.literal_to_package(literals[0]));

                bformat!(
                    "{} is an alias of {} and must be installed with it.",
                    alias_package.get_pretty_string(),
                    package.get_pretty_string()
                )
            }
            _ => {
                let mut rule_text = BString::default();
                for (i, literal) in literals.iter().enumerate() {
                    if i != 0 {
                        rule_text.push(b'|');
                    }
                    rule_text.push_str(pool.literal_to_pretty_string(*literal, installed_map));
                }

                bformat!("({rule_text})")
            }
        })
    }

    // Corresponds the variant formatPackagesUnique() that takes an array of BasePackages.
    fn format_packages_unique_from_packages(
        &self,
        pool: &Pool,
        packages: Vec<BasePackageHandle>,
        is_verbose: bool,
        constraint: Option<&AnyConstraint>,
        use_removed_version_group: bool,
    ) -> BString {
        Problem::get_package_list(
            &packages,
            is_verbose,
            Some(pool),
            constraint,
            use_removed_version_group,
        )
    }

    // Corresponds the variant formatPackagesUnique() that takes an array of integers.
    fn format_packages_unique_from_literals(
        &self,
        pool: &Pool,
        literals: &[i64],
        is_verbose: bool,
        constraint: Option<&AnyConstraint>,
        use_removed_version_group: bool,
    ) -> BString {
        let mut packages: Vec<BasePackageHandle> = vec![];
        for literal in literals {
            packages.push(pool.literal_to_package(*literal));
        }
        Problem::get_package_list(
            &packages,
            is_verbose,
            Some(pool),
            constraint,
            use_removed_version_group,
        )
    }

    fn deduplicate_default_branch_alias(&self, package: BasePackageHandle) -> BasePackageHandle {
        if let Some(alias_pkg) = package.as_alias()
            && alias_pkg.get_pretty_version() == VersionParser::DEFAULT_BRANCH_ALIAS
        {
            return alias_pkg.get_alias_of().into();
        }

        package
    }
}

impl PhpDisplay for Rule {
    fn fmt(&self, out: &mut BString) {
        match self {
            Rule::Generic(r) => r.fmt(out),
            Rule::MultiConflict(r) => r.fmt(out),
            Rule::TwoLiterals(r) => r.fmt(out),
        }
    }
}

#[derive(Debug)]
pub struct RuleBase {
    bitfield: i64,
    request: Option<Request>,
    reason_data: ReasonData,
}

impl RuleBase {
    pub const BITFIELD_DISABLED: i64 = BITFIELD_DISABLED;
    pub const BITFIELD_REASON: i64 = BITFIELD_REASON;
    pub const BITFIELD_TYPE: i64 = BITFIELD_TYPE;

    pub fn new(reason: i64, reason_data: ReasonData) -> Self {
        let bitfield =
            (0i64 << BITFIELD_DISABLED) | (reason << BITFIELD_REASON) | (255i64 << BITFIELD_TYPE);
        Self {
            bitfield,
            request: None,
            reason_data,
        }
    }

    pub fn is_disabled(&self) -> bool {
        0 != ((self.bitfield & (255 << BITFIELD_DISABLED)) >> BITFIELD_DISABLED)
    }
}
