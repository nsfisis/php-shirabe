//! ref: composer/src/Composer/DependencyResolver/FilterListPoolFilter.php sha1:b3526efa8e8710f616b45abb2b804b661a714518

use crate::dependency_resolver::{Pool, Request};
use crate::filter_list::filter_list_provider::FilterListProviderSet;
use crate::filter_list::{CollectedFilterLists, FilterListAuditor, FilterListEntry};
use crate::io::{IOInterface, IOInterfaceWrite as _};
use crate::package::BasePackageHandle;
use crate::policy::PolicyConfig;
use crate::policy::list_policy_config::{BLOCK_SCOPE_INSTALL, BLOCK_SCOPE_UPDATE};
use crate::repository::{PlatformRepository, RepositoryInterface as _, RepositoryInterfaceHandle};
use crate::util::HttpDownloader;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::bformat;

#[derive(Debug)]
pub struct FilterListPoolFilter {
    policy_config: PolicyConfig,
    filter_list_auditor: FilterListAuditor,
    http_downloader: std::rc::Rc<HttpDownloader>,
    /// One of the `ListPolicyConfig::BLOCK_SCOPE_*` values
    block_scope: BString,
    /// Repositories consulted for filter list discovery
    repositories: Vec<RepositoryInterfaceHandle>,
    io: std::rc::Rc<dyn IOInterface>,
}

impl FilterListPoolFilter {
    pub fn new(
        policy_config: PolicyConfig,
        filter_list_auditor: FilterListAuditor,
        http_downloader: std::rc::Rc<HttpDownloader>,
        block_scope: &BStr,
        repositories: Vec<RepositoryInterfaceHandle>,
        io: std::rc::Rc<dyn IOInterface>,
    ) -> Self {
        Self {
            policy_config,
            filter_list_auditor,
            http_downloader,
            block_scope: block_scope.to_owned(),
            repositories,
            io,
        }
    }

    #[tracing::instrument(skip_all)]
    pub fn filter(&self, pool: Pool, request: &Request) -> anyhow::Result<Pool> {
        let block_scope = BStr::new(&self.block_scope);

        // During UPDATE scope, packages that are locked are about to be installed
        // and must also be checked against install-scope filter lists (e.g. malware).
        let check_locked_against_install = block_scope == BLOCK_SCOPE_UPDATE;

        let configured_scope_list_names = self
            .policy_config
            .get_active_block_filter_list_names(block_scope);
        let install_scope_list_names = if check_locked_against_install {
            self.policy_config
                .get_active_block_filter_list_names(BLOCK_SCOPE_INSTALL)
        } else {
            vec![]
        };

        let mut union_list_names: Vec<BString> = vec![];
        for list_name in configured_scope_list_names
            .iter()
            .chain(install_scope_list_names.iter())
        {
            if !union_list_names.contains(list_name) {
                union_list_names.push(list_name.clone());
            }
        }
        if union_list_names.is_empty() {
            return Ok(pool);
        }

        // One fetch per provider for the union of both scopes' active lists.
        // Conservative ignoreUnreachable: only suppress transport errors when
        // both scopes opt in — otherwise the stricter scope wins.
        let mut ignore_unreachable = self
            .policy_config
            .ignore_unreachable
            .for_block_scope(block_scope);
        if check_locked_against_install {
            ignore_unreachable = ignore_unreachable
                && self
                    .policy_config
                    .ignore_unreachable
                    .for_block_scope(BLOCK_SCOPE_INSTALL);
        }

        let provider_set = FilterListProviderSet::create(
            &self.policy_config,
            self.repositories.clone(),
            self.http_downloader.clone(),
        )?;
        let fetch_result = self.fetch_filter_list_map(
            &pool,
            &provider_set,
            &union_list_names,
            ignore_unreachable,
        )?;
        let union_map = fetch_result.filter;
        if !fetch_result.unreachable_repos.is_empty() {
            self.warn_unreachable(&fetch_result.unreachable_repos);
        }

        if union_map.is_empty() {
            return Ok(pool);
        }

        let configured_scope_map =
            Self::filter_map_by_list_names(&union_map, &configured_scope_list_names);
        let install_scope_map = if check_locked_against_install {
            Self::filter_map_by_list_names(&union_map, &install_scope_list_names)
        } else {
            IndexMap::new()
        };

        let locked_name_version_map = if check_locked_against_install {
            self.build_locked_name_version_map(request)?
        } else {
            IndexMap::new()
        };

        let mut packages: Vec<BasePackageHandle> = vec![];
        let mut filter_list_removed_versions: IndexMap<
            BString,
            IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>,
        > = IndexMap::new();
        for package in pool.get_packages() {
            if !Self::is_filterable(package) {
                packages.push(package.clone());
                continue;
            }

            let matching_entries = if check_locked_against_install
                && self.is_locked_equivalent(package, request, &locked_name_version_map)
            {
                self.filter_list_auditor.get_matching_block_entries(
                    package.as_rc().as_package_interface(),
                    &install_scope_map,
                    &self.policy_config,
                    BLOCK_SCOPE_INSTALL,
                )
            } else {
                self.filter_list_auditor.get_matching_block_entries(
                    package.as_rc().as_package_interface(),
                    &configured_scope_map,
                    &self.policy_config,
                    block_scope,
                )
            };

            if !matching_entries.is_empty() {
                for package_name in package.get_names(false) {
                    filter_list_removed_versions
                        .entry(package_name)
                        .or_default()
                        .insert(package.get_version(), matching_entries.clone());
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
            pool.get_all_security_removed_package_versions().clone(),
            pool.get_all_abandoned_removed_package_versions().clone(),
            filter_list_removed_versions,
        ))
    }

    fn fetch_filter_list_map(
        &self,
        pool: &Pool,
        provider_set: &FilterListProviderSet,
        list_names: &[BString],
        ignore_unreachable: bool,
    ) -> anyhow::Result<CollectedFilterLists> {
        let mut packages_for_filter: Vec<BasePackageHandle> = vec![];
        for package in pool.get_packages() {
            if !Self::is_filterable(package) {
                continue;
            }

            packages_for_filter.push(package.clone());
        }

        self.filter_list_auditor.collect_filter_lists(
            &packages_for_filter,
            provider_set,
            list_names,
            ignore_unreachable,
        )
    }

    fn warn_unreachable(&self, unreachable_repos: &[BString]) {
        self.io.write_error("<warning>Filter list data could not be fetched from some sources (ignored per policy.ignore-unreachable); matches may be incomplete:</warning>");
        for repo in unreachable_repos {
            self.io.write_error(bformat!("  - {repo}"));
        }
    }

    /// Restrict a packageName => listName => entries map to the given list names.
    ///
    /// Used to split a single union-fetched filter map into per-scope maps that
    /// `FilterListAuditor::matchingEntries()` can safely consume. The auditor's
    /// non-ignored-package code path does not re-filter entries by active list,
    /// so each map MUST only contain entries from lists active for its scope.
    fn filter_map_by_list_names(
        map: &IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>>,
        list_names: &[BString],
    ) -> IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        if list_names.is_empty() {
            return IndexMap::new();
        }

        let mut filtered: IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> =
            IndexMap::new();
        for (package_name, entries_by_list) in map {
            for (list_name, entries) in entries_by_list {
                if list_names.contains(list_name) {
                    filtered
                        .entry(package_name.clone())
                        .or_default()
                        .insert(list_name.clone(), entries.clone());
                }
            }
        }

        filtered
    }

    fn is_filterable(package: &BasePackageHandle) -> bool {
        package.as_root().is_none() && !PlatformRepository::is_platform_package(package.get_name())
    }

    /// Build a name => normalized-version-set lookup of the locked repository.
    ///
    /// Identity-based detection (`isLockedPackage`) only fires for packages the
    /// solver explicitly locked via `Request::lockPackage()` — that covers
    /// partial updates with an allow list, but NOT `update mirrors`, which
    /// pins packages via `requireName(==version)` and loads fresh package
    /// instances from configured repos. Matching by name + normalized version
    /// recognises those pool packages as locked-equivalent too.
    fn build_locked_name_version_map(
        &self,
        request: &Request,
    ) -> anyhow::Result<IndexMap<BString, IndexMap<BString, bool>>> {
        let mut map: IndexMap<BString, IndexMap<BString, bool>> = IndexMap::new();
        if let Some(locked_repository) = request.get_locked_repository() {
            for locked_package in locked_repository.get_packages()? {
                map.entry(locked_package.get_name())
                    .or_default()
                    .insert(locked_package.get_version(), true);
            }
        }

        Ok(map)
    }

    fn is_locked_equivalent(
        &self,
        package: &BasePackageHandle,
        request: &Request,
        locked_name_version_map: &IndexMap<BString, IndexMap<BString, bool>>,
    ) -> bool {
        if request.is_locked_package(package.clone()) {
            return true;
        }

        locked_name_version_map
            .get(&package.get_name())
            .is_some_and(|versions| versions.contains_key(&package.get_version()))
    }
}
