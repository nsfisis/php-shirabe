//! ref: composer/src/Composer/DependencyResolver/SecurityAdvisoryPoolFilter.php sha1:7fa29d0b678854a26392718872149ef85f9ebaf9

use crate::advisory::{AnySecurityAdvisory, Auditor};
use crate::dependency_resolver::{PolicyRemovalReason, Pool, Request};
use crate::io::{IOInterface, IOInterfaceWrite as _};
use crate::package::BasePackageHandle;
use crate::policy::{ListPolicyConfig as _, PolicyConfig};
use crate::repository::{PlatformRepository, RepositoryInterfaceHandle, RepositorySet};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{CmpOp, bformat};
use shirabe_semver::CompilingMatcher;

#[derive(Debug)]
pub struct SecurityAdvisoryPoolFilter {
    auditor: Auditor,
    policy_config: PolicyConfig,
    io: std::rc::Rc<dyn IOInterface>,
}

impl SecurityAdvisoryPoolFilter {
    pub fn new(
        auditor: Auditor,
        policy_config: PolicyConfig,
        io: std::rc::Rc<dyn IOInterface>,
    ) -> Self {
        Self {
            auditor,
            policy_config,
            io,
        }
    }

    #[tracing::instrument(skip_all)]
    pub fn filter(
        &self,
        pool: Pool,
        repositories: Vec<RepositoryInterfaceHandle>,
        request: &Request,
    ) -> anyhow::Result<Pool> {
        let advisories = &self.policy_config.advisories;
        let abandoned = &self.policy_config.abandoned;

        if !advisories.block() {
            return Ok(pool);
        }

        let mut repo_set = RepositorySet::new(
            "stable",
            IndexMap::new(),
            vec![],
            IndexMap::new(),
            IndexMap::new(),
            IndexMap::new(),
        );
        for repo in repositories {
            repo_set.add_repository(repo)?;
        }

        let mut packages_for_advisories: Vec<BasePackageHandle> = vec![];
        for package in pool.get_packages() {
            let package = Self::get_advisory_target(package.clone());
            if package.as_root().is_none()
                && !PlatformRepository::is_platform_package(package.get_name())
                && !request.is_locked_package(package.clone())
            {
                packages_for_advisories.push(package);
            }
        }

        let ignore_list_for_blocking = advisories.get_ignore_list_for_operation(BStr::new("block"));
        let ignore_severity_for_blocking =
            advisories.get_ignore_severity_for_operation(BStr::new("block"));
        let ignore_unreachable_update = self.policy_config.ignore_unreachable.update;

        let mut all_advisories = repo_set.get_matching_security_advisories(
            packages_for_advisories.clone(),
            true,
            ignore_unreachable_update,
        )?;
        if self.auditor.needs_complete_advisory_load(
            &all_advisories.advisories,
            &ignore_list_for_blocking,
            &ignore_severity_for_blocking,
        ) {
            all_advisories = repo_set.get_matching_security_advisories(
                packages_for_advisories.clone(),
                false,
                ignore_unreachable_update,
            )?;
        }

        if ignore_unreachable_update && !all_advisories.unreachable_repos.is_empty() {
            self.io.write_error("<warning>Security advisory data could not be fetched from some repositories (ignored per policy.ignore-unreachable); matches may be incomplete:</warning>");
            for repo in &all_advisories.unreachable_repos {
                self.io.write_error(bformat!("  - {repo}"));
            }
        }

        let advisory_map = self
            .auditor
            .process_advisories(
                all_advisories.advisories,
                &ignore_list_for_blocking,
                &ignore_severity_for_blocking,
            )
            .advisories;

        let ignore_abandoned_for_blocking =
            abandoned.get_flat_ignore_for_operation(BStr::new("block"));

        let mut packages: Vec<BasePackageHandle> = vec![];
        let mut policy_removed_versions = pool.get_all_policy_removed_versions().clone();
        for package in pool.get_packages() {
            if abandoned.block()
                && !self
                    .auditor
                    .filter_abandoned_packages(
                        std::slice::from_ref(package),
                        &ignore_abandoned_for_blocking,
                    )?
                    .is_empty()
            {
                Pool::record_policy_removal(
                    &mut policy_removed_versions,
                    package,
                    std::rc::Rc::new(PolicyRemovalReason::abandoned(
                        package.get_name(),
                        package.get_pretty_version(),
                    )),
                );
                continue;
            }

            let matching_advisories = self.get_matching_advisories(package.clone(), &advisory_map);
            if !matching_advisories.is_empty() {
                Pool::record_policy_removal(
                    &mut policy_removed_versions,
                    package,
                    std::rc::Rc::new(PolicyRemovalReason::advisories(
                        package.get_name(),
                        package.get_pretty_version(),
                        matching_advisories,
                    )),
                );

                continue;
            }

            packages.push(package.clone());
        }

        Ok(Pool::new(
            packages,
            pool.get_unacceptable_fixed_or_locked_packages().clone(),
            pool.get_all_removed_versions().clone(),
            pool.get_all_removed_versions_by_package().clone(),
            policy_removed_versions,
        ))
    }

    fn get_matching_advisories(
        &self,
        package: BasePackageHandle,
        advisory_map: &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
    ) -> Vec<std::rc::Rc<AnySecurityAdvisory>> {
        let package = Self::get_advisory_target(package);

        if RepositorySet::is_unversioned_branch(&package) {
            return vec![];
        }

        let version = package.get_version();
        let mut matching_advisories = vec![];

        for package_name in package.get_names(false) {
            if !advisory_map.contains_key(&package_name) {
                continue;
            }

            for advisory in &advisory_map[&package_name] {
                if CompilingMatcher::r#match(advisory.affected_versions(), CmpOp::Eq, &version) {
                    matching_advisories.push(advisory.clone());
                }
            }
        }

        matching_advisories
    }

    /// A root alias version is chosen by the root package author and says nothing about the actual code, so advisories are checked against the aliased package
    fn get_advisory_target(package: BasePackageHandle) -> BasePackageHandle {
        if let Some(alias) = package.as_alias()
            && alias.is_root_package_alias()
        {
            return alias.get_alias_of().into();
        }

        package
    }
}
