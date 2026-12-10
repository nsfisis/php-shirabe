//! ref: composer/src/Composer/DependencyResolver/SecurityAdvisoryPoolFilter.php sha1:30f92e309d3db6c457dbb31138a76d6bbc5b87d5

use crate::advisory::{AnySecurityAdvisory, Auditor};
use crate::dependency_resolver::{Pool, Request};
use crate::io::{IOInterface, IOInterfaceWrite as _};
use crate::package::BasePackageHandle;
use crate::policy::{ListPolicyConfig as _, PolicyConfig};
use crate::repository::{PlatformRepository, RepositoryInterfaceHandle, RepositorySet};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::bformat;
use shirabe_semver::constraint::SimpleConstraint;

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
            if package.as_root().is_none()
                && !PlatformRepository::is_platform_package(package.get_name())
                && !request.is_locked_package(package.clone())
            {
                packages_for_advisories.push(package.clone());
            }
        }

        let ignore_list_for_blocking = advisories.get_ignore_list_for_operation(BStr::new("block"));
        let ignore_unreachable_update = self.policy_config.ignore_unreachable.update;

        let mut all_advisories = repo_set.get_matching_security_advisories(
            packages_for_advisories.clone(),
            true,
            ignore_unreachable_update,
        )?;
        if self
            .auditor
            .needs_complete_advisory_load(&all_advisories.advisories, &ignore_list_for_blocking)
        {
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
                &advisories.get_ignore_severity_for_operation(BStr::new("block")),
            )
            .advisories;

        let ignore_abandoned_for_blocking =
            abandoned.get_flat_ignore_for_operation(BStr::new("block"));

        let mut packages: Vec<BasePackageHandle> = vec![];
        let mut security_removed_versions: IndexMap<
            BString,
            IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
        > = IndexMap::new();
        let mut abandoned_removed_versions: IndexMap<BString, IndexMap<BString, BString>> =
            IndexMap::new();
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
                for package_name in package.get_names(false) {
                    abandoned_removed_versions
                        .entry(package_name)
                        .or_default()
                        .insert(
                            bstr::BString::from(&package.get_version()[..]),
                            bstr::BString::from(&package.get_pretty_version()[..]),
                        );
                }
                continue;
            }

            let matching_advisories = self.get_matching_advisories(package.clone(), &advisory_map);
            if !matching_advisories.is_empty() {
                for package_name in package.get_names(false) {
                    security_removed_versions
                        .entry(package_name)
                        .or_default()
                        .insert(
                            bstr::BString::from(&package.get_version()[..]),
                            matching_advisories.clone(),
                        );
                }

                continue;
            }

            packages.push(package.clone());
        }

        Ok(Pool::new(
            packages,
            pool.get_unacceptable_fixed_or_locked_packages().clone(),
            pool.get_all_removed_versions().clone(),
            pool.get_all_removed_versions_by_package().clone(),
            security_removed_versions,
            abandoned_removed_versions,
            IndexMap::new(),
        ))
    }

    fn get_matching_advisories(
        &self,
        package: BasePackageHandle,
        advisory_map: &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
    ) -> Vec<std::rc::Rc<AnySecurityAdvisory>> {
        if package.is_dev() {
            return vec![];
        }

        let mut matching_advisories = vec![];
        for package_name in package.get_names(false) {
            if !advisory_map.contains_key(&package_name) {
                continue;
            }

            let package_constraint =
                SimpleConstraint::new("==", package.get_version(), None).into();
            for advisory in &advisory_map[&package_name] {
                if advisory.affected_versions().matches(&package_constraint) {
                    matching_advisories.push(advisory.clone());
                }
            }
        }

        matching_advisories
    }
}
