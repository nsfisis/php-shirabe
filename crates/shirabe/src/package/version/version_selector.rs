//! ref: composer/src/Composer/Package/Version/VersionSelector.php sha1:36c7f32777e1839718d4b94051958fa7a58a6410

use crate::dependency_resolver::PolicyRemovalReason;
use crate::filter::platform_requirement_filter::{
    IgnoreAllPlatformRequirementFilter, IgnoreListPlatformRequirementFilter,
    PlatformRequirementFilterFactory, PlatformRequirementFilterInterface,
};
use crate::io::{IOInterface, IOInterfaceWrite, io_interface};
use crate::package::dumper::ArrayDumper;
use crate::package::loader::ArrayLoader;
use crate::package::version::VersionParser;
use crate::package::{PackageInterfaceHandle, base_package};
use crate::policy::{CooldownPolicyConfig, ListPolicyConfig as _};
use crate::repository::{PlatformRepository, RepositoryInterface, RepositorySetInterface};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_shim::{
    CmpOp, DATE_ATOM, PhpTruthy as _, UnexpectedValueException, bformat, date_time_immutable_now,
    display_to_bytes, explode, explode_with_limit, implode, php_regex, preg_is_match, preg_replace,
    str_replace, strtolower, version_compare,
};
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

/// PHP `$showWarnings` (`true` or a `callable(PackageInterface): bool`) as passed to
/// `VersionSelector::findBestCandidate`.
pub enum ShowWarnings {
    Always,
    Predicate(Box<dyn Fn(&PackageInterfaceHandle) -> bool>),
}

/// A candidate withheld by the cooldown.
#[derive(Debug, Clone)]
pub struct WithheldCandidate {
    pub package: PackageInterfaceHandle,
    pub release_date: chrono::DateTime<chrono::FixedOffset>,
}

#[derive(Debug)]
pub struct VersionSelector {
    repository_set: std::rc::Rc<std::cell::RefCell<dyn RepositorySetInterface>>,
    platform_constraints: IndexMap<BString, Vec<AnyConstraint>>,
    parser: Option<VersionParser>,
    cooldown: Option<CooldownPolicyConfig>,
    first_clearing_withheld_candidate: Option<WithheldCandidate>,
    withheld_candidates: Vec<WithheldCandidate>,
    platform_rejected_candidates: Vec<PackageInterfaceHandle>,
}

impl VersionSelector {
    /// `platform_repo`: If passed in, the versions found will be filtered against their requirements to eliminate any not matching the current platform packages
    /// `cooldown`: If passed in, versions still within the configured cooldown are skipped
    pub fn new(
        repository_set: std::rc::Rc<std::cell::RefCell<dyn RepositorySetInterface>>,
        platform_repo: Option<&PlatformRepository>,
        cooldown: Option<CooldownPolicyConfig>,
    ) -> anyhow::Result<Self> {
        let mut platform_constraints: IndexMap<BString, Vec<AnyConstraint>> = IndexMap::new();
        if let Some(platform_repo) = platform_repo {
            for package in platform_repo.get_packages()? {
                let constraint = SimpleConstraint::new("==", package.get_version(), None);
                platform_constraints
                    .entry(package.get_name())
                    .or_default()
                    .push(constraint.into());
            }
        }
        Ok(Self {
            repository_set,
            platform_constraints,
            parser: None,
            cooldown,
            first_clearing_withheld_candidate: None,
            withheld_candidates: vec![],
            platform_rejected_candidates: vec![],
        })
    }

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    pub fn find_best_candidate(
        &mut self,
        package_name: &BStr,
        target_package_version: Option<&BStr>,
        preferred_stability: &BStr,
        platform_requirement_filter: Option<std::rc::Rc<dyn PlatformRequirementFilterInterface>>,
        repo_set_flags: i64,
        io: Option<std::rc::Rc<dyn IOInterface>>,
        show_warnings: ShowWarnings,
    ) -> anyhow::Result<Option<PackageInterfaceHandle>> {
        let Some(min_priority) = base_package::stability_priority(preferred_stability) else {
            return Err(UnexpectedValueException::new(bformat!(
                "Expected a valid stability name as 3rd argument, got {preferred_stability}"
            ))
            .into());
        };

        let platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface> =
            match platform_requirement_filter {
                Some(f) => f,
                None => PlatformRequirementFilterFactory::ignore_nothing(),
            };

        let constraint = match target_package_version.filter(|v| v.is_truthy()) {
            Some(v) => Some(self.get_parser().parse_constraints(v)?),
            None => None,
        };
        let mut candidates = self.repository_set.borrow().find_packages(
            strtolower(package_name).as_bstr(),
            constraint,
            repo_set_flags,
        )?;

        candidates.sort_by(|a, b| {
            // BasePackage::get_stability_priority() is not forwarded by the handle; compute it
            // directly from the stability name.
            let a_priority = base_package::stability_priority(a.get_stability()).unwrap();
            let b_priority = base_package::stability_priority(b.get_stability()).unwrap();

            if min_priority < a_priority && b_priority < a_priority {
                return std::cmp::Ordering::Greater;
            }
            if min_priority < a_priority && a_priority < b_priority {
                return std::cmp::Ordering::Less;
            }
            if min_priority >= a_priority && min_priority < b_priority {
                return std::cmp::Ordering::Less;
            }

            if version_compare(b.get_version(), a.get_version(), CmpOp::Gt) {
                std::cmp::Ordering::Greater
            } else if version_compare(b.get_version(), a.get_version(), CmpOp::Lt) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        });

        self.first_clearing_withheld_candidate = None;
        self.withheld_candidates = vec![];
        self.platform_rejected_candidates = vec![];
        if let Some(cooldown) = self
            .cooldown
            .clone()
            .filter(|cooldown| cooldown.has_cooldown() && cooldown.block())
        {
            candidates = self.filter_cooldown_candidates(
                &cooldown,
                candidates,
                io.as_ref(),
                &show_warnings,
            )?;
        }

        let is_ignore_all = platform_requirement_filter
            .as_ref()
            .as_any()
            .downcast_ref::<IgnoreAllPlatformRequirementFilter>()
            .is_some();

        let package: Option<PackageInterfaceHandle>;
        if !self.platform_constraints.is_empty() && !is_ignore_all {
            let mut already_warned_names: IndexMap<BString, bool> = IndexMap::new();
            let mut already_seen_names: IndexMap<BString, bool> = IndexMap::new();
            let mut found_package: Option<PackageInterfaceHandle> = None;

            for pkg in candidates.iter() {
                let reqs = pkg.get_requires();
                let mut skip = false;
                'reqs: for (name, link) in reqs.iter() {
                    if !PlatformRepository::is_platform_package(name)
                        || platform_requirement_filter.is_ignored(name.as_bstr())?
                    {
                        continue;
                    }
                    let reason;
                    if let Some(provided_constraints) =
                        self.platform_constraints.get(name.as_bstr())
                    {
                        for provided_constraint in provided_constraints {
                            if link.get_constraint().matches(provided_constraint) {
                                continue 'reqs;
                            }
                            let list_filter_opt = platform_requirement_filter
                                .as_ref()
                                .as_any()
                                .downcast_ref::<IgnoreListPlatformRequirementFilter>(
                            );
                            if let Some(list_filter) = list_filter_opt
                                && list_filter.is_upper_bound_ignored(name.as_bstr())?
                            {
                                let filtered_constraint = list_filter.filter_constraint(
                                    name.as_bstr(),
                                    link.get_constraint().clone(),
                                    false,
                                )?;
                                if filtered_constraint.matches(provided_constraint) {
                                    continue 'reqs;
                                }
                            }
                        }
                        reason = "is not satisfied by your platform";
                    } else {
                        reason = "is missing from your platform";
                    }

                    let is_latest_version =
                        !already_seen_names.contains_key(pkg.get_name().as_bstr());
                    already_seen_names.insert(pkg.get_name(), true);
                    if let Some(ref io) = io {
                        let should_warn = match &show_warnings {
                            ShowWarnings::Always => true,
                            ShowWarnings::Predicate(f) => f(pkg),
                        };
                        if should_warn {
                            let warn_key = bformat!("{}/{}", pkg.get_name(), link.get_target());
                            let is_first_warning = !already_warned_names.contains_key(&warn_key);
                            already_warned_names.insert(warn_key, true);
                            let latest = if is_latest_version {
                                "'s latest version"
                            } else {
                                ""
                            };
                            io.write_error_with_verbosity(
                                bformat!("<warning>Cannot use {}{latest} {} as it {} {} {} which {reason}.</>", pkg.get_pretty_name(), pkg.get_pretty_version(), link.get_description(), link.get_target(), link.get_pretty_constraint()?),
                                if is_first_warning {
                                    io_interface::NORMAL
                                } else {
                                    io_interface::VERBOSE
                                },
                            );
                        }
                    }

                    skip = true;
                }

                if skip {
                    self.platform_rejected_candidates.push(pkg.clone());
                    continue;
                }

                found_package = Some(pkg.clone());
                break;
            }
            package = found_package;
        } else {
            package = if !candidates.is_empty() {
                Some(candidates.remove(0))
            } else {
                None
            };
        }

        let package = match package {
            None => return Ok(None),
            Some(p) => p,
        };

        let package = if let Some(alias) = package.as_alias() {
            if alias.get_version() == VersionParser::DEFAULT_BRANCH_ALIAS {
                alias.get_alias_of().into()
            } else {
                package
            }
        } else {
            package
        };

        Ok(Some(package))
    }

    /// Returns the candidate withheld by the cooldown in the last findBestCandidate() call that becomes available first
    pub fn get_first_clearing_withheld_candidate(&self) -> Option<&WithheldCandidate> {
        self.first_clearing_withheld_candidate.as_ref()
    }

    /// Returns every candidate withheld by the cooldown in the last findBestCandidate() call, in candidate order
    pub fn get_withheld_candidates(&self) -> &[WithheldCandidate] {
        &self.withheld_candidates
    }

    /// Returns every candidate skipped for its platform requirements in the last findBestCandidate() call, in candidate order
    pub fn get_platform_rejected_candidates(&self) -> &[PackageInterfaceHandle] {
        &self.platform_rejected_candidates
    }

    /// Drops candidates still inside the cooldown so the selected version is one the solver will accept
    fn filter_cooldown_candidates(
        &mut self,
        cooldown: &CooldownPolicyConfig,
        candidates: Vec<PackageInterfaceHandle>,
        io: Option<&std::rc::Rc<dyn IOInterface>>,
        show_warnings: &ShowWarnings,
    ) -> anyhow::Result<Vec<PackageInterfaceHandle>> {
        let now = date_time_immutable_now();
        let mut already_seen_names: IndexSet<BString> = IndexSet::new();
        let mut accepted_names: IndexSet<BString> = IndexSet::new();
        let mut result = vec![];

        for pkg in candidates {
            // decide on the aliased package, as the pool filter does
            let target: PackageInterfaceHandle = match pkg.as_alias() {
                Some(alias) => alias.get_alias_of().into(),
                None => pkg.clone(),
            };
            if target.is_dev() || cooldown.is_ignored(&target, BStr::new("block")) {
                accepted_names.insert(pkg.get_name());
                result.push(pkg);
                continue;
            }

            cooldown.assert_published_time_provided(&target)?;
            let Some(release_date) = cooldown
                .get_effective_date(&target)
                .filter(|release_date| cooldown.is_within_cooldown(release_date, &now))
            else {
                accepted_names.insert(pkg.get_name());
                result.push(pkg);
                continue;
            };

            let candidate = WithheldCandidate {
                package: pkg.clone(),
                release_date,
            };
            if self
                .first_clearing_withheld_candidate
                .as_ref()
                .is_none_or(|first| release_date < first.release_date)
            {
                self.first_clearing_withheld_candidate = Some(candidate.clone());
            }
            self.withheld_candidates.push(candidate);

            // ranked below a usable candidate (e.g. an LTS backport), so withholding it does not affect the pick
            if accepted_names.contains(&pkg.get_name()) {
                continue;
            }

            let is_latest_version = already_seen_names.insert(pkg.get_name());
            if let Some(io) = io
                && match show_warnings {
                    ShowWarnings::Always => true,
                    ShowWarnings::Predicate(show_warnings) => show_warnings(&pkg),
                }
            {
                let reason = PolicyRemovalReason::cooldown(
                    pkg.get_name(),
                    pkg.get_pretty_version(),
                    display_to_bytes(release_date.format(DATE_ATOM)),
                    cooldown.format_time_until_available(&release_date, &now, false),
                    if target.get_published_date().is_some() {
                        "published-time".into()
                    } else {
                        "time".into()
                    },
                );
                io.write_error_with_verbosity(
                    bformat!(
                        "<warning>Cannot use {}{} {} as it {} {}.</>",
                        pkg.get_pretty_name(),
                        if is_latest_version {
                            "'s latest version"
                        } else {
                            ""
                        },
                        pkg.get_pretty_version(),
                        reason.get_verb(false),
                        reason.get_description()
                    ),
                    if is_latest_version {
                        io_interface::NORMAL
                    } else {
                        io_interface::VERBOSE
                    },
                );
            }
        }

        Ok(result)
    }

    pub fn find_recommended_require_version(
        &mut self,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<BString> {
        if package.get_name().starts_with(b"ext-") {
            let php = shirabe_php_rpc::get_php_version()?;
            let php_version = bformat!("{}.{}.{}", php.major, php.minor, php.release);
            let package_version = package.get_version();
            let ext_parts = explode_with_limit(".", package_version, 4);
            let ext_version = implode(".", &ext_parts[..3.min(ext_parts.len())]);
            if php_version.as_bytes() == ext_version.as_slice() {
                return Ok("*".into());
            }
        }

        let version = package.get_version();
        if !package.is_dev() {
            return self.transform_version(
                version.as_bstr(),
                package.get_pretty_version().as_bstr(),
                package.get_stability().as_bstr(),
            );
        }

        let loader = ArrayLoader::new(Some(self.get_parser().clone()), false);
        let dumper = ArrayDumper::new();
        let extra = loader.get_branch_alias(&dumper.dump(package.clone())?)?;
        if let Some(extra) = extra
            && extra != VersionParser::DEFAULT_BRANCH_ALIAS
        {
            let new_extra = preg_replace(
                php_regex!(r"{^(\d+\.\d+\.\d+)(\.9999999)-dev$}"),
                "$1.0",
                &extra,
            );
            if new_extra != extra {
                let new_extra = str_replace(".9999999", ".0", &new_extra);
                return self.transform_version(
                    new_extra.as_bstr(),
                    new_extra.as_bstr(),
                    BStr::new("dev"),
                );
            }
        }

        Ok(package.get_pretty_version())
    }

    fn transform_version(
        &self,
        version: &BStr,
        pretty_version: &BStr,
        stability: &BStr,
    ) -> anyhow::Result<BString> {
        let mut semantic_version_parts = explode(".", version);

        if semantic_version_parts.len() == 4
            && preg_is_match(php_regex!(r"{^\d+\D?}"), &semantic_version_parts[3])
        {
            if semantic_version_parts[0] == "0" {
                semantic_version_parts.truncate(3);
            } else {
                semantic_version_parts.truncate(2);
            }
            let version = implode(".", &semantic_version_parts);

            let version = if stability != "stable" {
                bformat!("{version}@{stability}")
            } else {
                version
            };

            Ok(bformat!("^{version}"))
        } else {
            Ok(pretty_version.into())
        }
    }

    fn get_parser(&mut self) -> &VersionParser {
        if self.parser.is_none() {
            self.parser = Some(VersionParser::new());
        }
        self.parser.as_ref().unwrap()
    }
}
