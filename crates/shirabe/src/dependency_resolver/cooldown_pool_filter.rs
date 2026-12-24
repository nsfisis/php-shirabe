//! ref: composer/src/Composer/DependencyResolver/CooldownPoolFilter.php sha1:acd9ad5ddd7339b0780127ef982db706ab5f340b

use crate::dependency_resolver::{PolicyRemovalReason, Pool, Request};
use crate::package::PackageInterfaceHandle;
use crate::policy::{CooldownPolicyConfig, ListPolicyConfig as _};
use crate::repository::PlatformRepository;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{DATE_ATOM, bformat, date_time_immutable_now, display_to_bytes};

/// Withholds package versions published more recently than the configured cooldown period.
///
/// Unlike the list-based policies (advisories/malware/custom lists) this filter is purely
/// time-based and has no remote sources to fetch, so it is wired as a dedicated pool filter
/// rather than through FilterListPoolFilter.
#[derive(Debug)]
pub struct CooldownPoolFilter {
    config: CooldownPolicyConfig,
    now: chrono::DateTime<chrono::FixedOffset>,
    /// Repository name => "name (version)" of versions judged without a repository-provided publication date
    unverified_versions: IndexMap<BString, Vec<BString>>,
}

impl CooldownPoolFilter {
    pub fn new(
        config: CooldownPolicyConfig,
        now: Option<chrono::DateTime<chrono::FixedOffset>>,
    ) -> Self {
        Self {
            config,
            now: now.unwrap_or_else(date_time_immutable_now),
            unverified_versions: IndexMap::new(),
        }
    }

    /// Filter packages from the pool that have not yet cleared the cooldown
    #[tracing::instrument(skip_all)]
    pub fn filter(&mut self, pool: Pool, request: &Request) -> anyhow::Result<Pool> {
        if !self.config.has_cooldown() || !self.config.block() {
            return Ok(pool);
        }

        self.unverified_versions = IndexMap::new();

        let mut packages = vec![];
        let mut policy_removed_versions = pool.get_all_policy_removed_versions().clone();

        for package in pool.get_packages() {
            // An alias shares the release date of the package it aliases but reports its own
            // stability, so decide on the aliased package to keep the pair consistent
            let target: PackageInterfaceHandle = match package.as_alias() {
                Some(alias) => alias.get_alias_of().into(),
                None => package.clone(),
            };

            // Skip filtering for packages that should always be allowed through:
            // 1. Root packages
            // 2. Platform packages (php, ext-*, lib-*, etc.)
            // 3. Locked packages kept by a partial update
            // 4. Dev versions (mutable, no stable release date concept)
            // 5. Ignored packages (matching configured policy.cooldown.ignore rules)
            if target.as_root().is_some()
                || PlatformRepository::is_platform_package(target.get_name())
                || request.is_locked_package(package.clone())
                || request.is_locked_package(target.clone())
                || target.is_dev()
                || self.config.is_ignored(&target, BStr::new("block"))
            {
                packages.push(package.clone());
                continue;
            }

            // A Composer repository has to vouch for the publication date, see the policy config
            self.config.assert_published_time_provided(&target)?;

            // Nothing vouches for the date of this version, keep track so the user learns the protection is weaker
            if target.get_published_date().is_none()
                && package.as_alias().is_none()
                && let Some(repository) = target.get_repository()
            {
                self.unverified_versions
                    .entry(repository.get_repo_name()?)
                    .or_default()
                    .push(bformat!(
                        "{} ({})",
                        package.get_pretty_name(),
                        package.get_pretty_version()
                    ));
            }

            // 6. Packages without release date (conservative - don't block unverifiable)
            let Some(release_date) = self.config.get_effective_date(&target) else {
                packages.push(package.clone());
                continue;
            };

            // Check if package is old enough
            if !self.config.is_within_cooldown(&release_date, &self.now) {
                packages.push(package.clone());
                continue;
            }

            // Package is too new - filter it out and track for error messages
            Pool::record_policy_removal(
                &mut policy_removed_versions,
                package,
                std::rc::Rc::new(PolicyRemovalReason::cooldown(
                    package.get_name(),
                    package.get_pretty_version(),
                    display_to_bytes(release_date.format(DATE_ATOM)),
                    self.config
                        .format_time_until_available(&release_date, &self.now, false),
                    if target.get_published_date().is_some() {
                        "published-time".into()
                    } else {
                        "time".into()
                    },
                )),
            );
        }

        Ok(Pool::new(
            packages,
            pool.get_unacceptable_fixed_or_locked_packages().clone(),
            pool.get_all_removed_versions().clone(),
            pool.get_all_removed_versions_by_package().clone(),
            policy_removed_versions,
        ))
    }

    /// Versions the last filter() run had to judge by the package-supplied time field, or by no date at
    /// all, grouped by the name of the repository they came from
    pub fn get_unverified_versions(&self) -> &IndexMap<BString, Vec<BString>> {
        &self.unverified_versions
    }
}
