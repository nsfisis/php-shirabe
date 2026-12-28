//! ref: composer/src/Composer/FilterList/FilterListProvider/FilterListProviderSet.php sha1:41fa4a9b22e9c91406c3fa8b4cadb1b63b570d6b

use crate::downloader::TransportException;
use crate::filter_list::FilterListEntry;
use crate::filter_list::filter_list_provider::UrlSourceFilterListProvider;
use crate::package::PackageInterfaceHandle;
use crate::policy::PolicyConfig;
use crate::repository::{FilterListProviderInterface, RepositoryInterfaceHandle};
use crate::util::HttpDownloader;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_shim::{AnyThrowable, Catch as _, ksort};
use shirabe_semver::constraint::{AnyConstraint, MultiConstraint, SimpleConstraint};

/// A `FilterListProviderInterface` the set holds: a repository that implements it, or a source.
#[derive(Debug)]
pub enum FilterListProvider {
    Repository(RepositoryInterfaceHandle),
    Source(std::rc::Rc<UrlSourceFilterListProvider>),
}

impl FilterListProvider {
    fn get(&self) -> &dyn FilterListProviderInterface {
        match self {
            FilterListProvider::Repository(repository) => repository
                .as_filter_list_provider()
                .expect("only filter list providers are added"),
            FilterListProvider::Source(source) => &**source,
        }
    }
}

/// `getMatchingFilterLists()`'s `array{filter: ..., unreachableRepos: ...}`.
#[derive(Debug)]
pub struct MatchingFilterLists {
    pub filter: IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>,
    pub unreachable_repos: Vec<BString>,
}

#[derive(Debug)]
pub struct FilterListProviderSet {
    providers: Vec<FilterListProvider>,
    /// Each is a `TransportException`, or a subclass of it.
    unreachable_repo_exceptions: Vec<AnyThrowable>,
}

impl FilterListProviderSet {
    pub fn new(
        repositories: Vec<RepositoryInterfaceHandle>,
        sources: Vec<FilterListProvider>,
    ) -> anyhow::Result<Self> {
        let mut providers = sources;
        let mut unreachable_repo_exceptions = Vec::new();
        for repository in repositories {
            let has_filter = match repository.as_filter_list_provider() {
                Some(provider) => provider.has_filter(),
                None => Ok(false),
            };
            match has_filter {
                Ok(true) => providers.push(FilterListProvider::Repository(repository)),
                Ok(false) => {}
                Err(e) if e.is_instanceof::<TransportException>() => {
                    unreachable_repo_exceptions.push(
                        e.downcast::<AnyThrowable>()
                            .expect("an instance of a PHP class is carried by an AnyThrowable"),
                    );
                }
                Err(e) => return Err(e),
            }
        }

        Ok(Self {
            providers,
            unreachable_repo_exceptions,
        })
    }

    pub fn create(
        config: &PolicyConfig,
        repositories: Vec<RepositoryInterfaceHandle>,
        http_downloader: std::rc::Rc<HttpDownloader>,
    ) -> anyhow::Result<Self> {
        let mut sources = Vec::new();
        for list_config in config.get_custom_lists_with_sources().values() {
            sources.extend(list_config.sources.iter().cloned());
        }

        Self::new(
            repositories,
            sources
                .into_iter()
                .map(|source| {
                    FilterListProvider::Source(std::rc::Rc::new(UrlSourceFilterListProvider::new(
                        http_downloader.clone(),
                        source,
                    )))
                })
                .collect(),
        )
    }

    pub fn get_matching_filter_lists(
        &self,
        packages: &[PackageInterfaceHandle],
        configured_lists: &[BString],
        ignore_unreachable: bool,
    ) -> anyhow::Result<MatchingFilterLists> {
        let mut constraints_by_name: IndexMap<BString, IndexMap<BString, AnyConstraint>> =
            IndexMap::new();
        for package in packages {
            // ignore root alias versions as they are not actual package versions and should not matter when it comes to vulnerabilities
            if let Some(alias) = package.as_alias()
                && alias.is_root_package_alias()
            {
                continue;
            }
            // key by version so duplicate versions collapse and the resulting OR constraint stays flat
            // (nesting one MultiConstraint per version produces trees deep enough to blow the stack, see composer/semver#177)
            let version = BString::from(&package.get_version()[..]);
            constraints_by_name
                .entry(BString::from(&package.get_name()[..]))
                .or_default()
                .insert(
                    version.clone(),
                    SimpleConstraint::new("=", version, None).into(),
                );
        }

        let mut map: IndexMap<BString, AnyConstraint> = IndexMap::new();
        for (name, constraints) in constraints_by_name {
            map.insert(
                name,
                MultiConstraint::create(constraints.into_values().collect(), false, None)?,
            );
        }

        let mut unreachable_repos = Vec::new();
        let filter = self.get_filter_list_entries_for_constraints(
            &map,
            configured_lists,
            ignore_unreachable,
            &mut unreachable_repos,
        )?;

        Ok(MatchingFilterLists {
            filter,
            unreachable_repos,
        })
    }

    /// `$unreachableRepos`: array to store messages about unreachable repositories
    fn get_filter_list_entries_for_constraints(
        &self,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        configured_lists: &[BString],
        ignore_unreachable: bool,
        unreachable_repos: &mut Vec<BString>,
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        for e in &self.unreachable_repo_exceptions {
            if !ignore_unreachable {
                return Err(e.clone().into());
            }

            unreachable_repos.push(e.get_message().to_owned());
        }

        let mut filters: IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>> = IndexMap::new();
        for provider in &self.providers {
            let provider = provider.get();
            let provider_lists = provider.get_filter_lists()?;
            let relevant_lists: Vec<BString> = configured_lists
                .iter()
                .filter(|list| provider_lists.contains(list))
                .cloned()
                .collect();
            if relevant_lists.is_empty() {
                continue;
            }

            let attempt = (|| -> anyhow::Result<()> {
                let repo_filter = provider.get_filter(package_constraint_map, &relevant_lists)?;

                for (list_name, entries) in repo_filter {
                    if !configured_lists.contains(&list_name)
                        || !provider_lists.contains(&list_name)
                    {
                        continue;
                    }

                    for entry in entries {
                        let Some(package_constraint) =
                            package_constraint_map.get(&entry.package_name)
                        else {
                            continue;
                        };

                        if !entry.constraint.matches(package_constraint) {
                            continue;
                        }

                        filters.entry(list_name.clone()).or_default().push(entry);
                    }
                }

                Ok(())
            })();

            if let Err(e) = attempt {
                let Some(transport_exception) = e.catch::<TransportException>() else {
                    return Err(e);
                };
                if !ignore_unreachable {
                    return Err(e);
                }
                unreachable_repos.push(transport_exception.get_message().to_owned());
            }
        }

        ksort(&mut filters);

        Ok(filters)
    }
}
