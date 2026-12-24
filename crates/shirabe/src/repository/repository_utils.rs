//! ref: composer/src/Composer/Repository/RepositoryUtils.php sha1:90c4fce24a5723a224db813f94b58c3bf7791815

use crate::package::{BasePackageHandle, Link, PackageInterfaceHandle};
use crate::repository::{
    CompositeRepository, FilterRepository, InstalledRepository, RepositoryInterfaceHandle,
};
use bstr::BString;
use indexmap::{IndexMap, IndexSet};

pub struct RepositoryUtils;

impl RepositoryUtils {
    pub fn filter_required_packages(
        packages: &[BasePackageHandle],
        requirer: PackageInterfaceHandle,
        include_require_dev: bool,
        mut bucket: Vec<BasePackageHandle>,
    ) -> Vec<BasePackageHandle> {
        let mut packages_by_name: IndexMap<BString, Vec<usize>> = IndexMap::new();
        for (index, package) in packages.iter().enumerate() {
            for name in package.get_names(true) {
                packages_by_name.entry(name).or_default().push(index);
            }
        }

        Self::collect_required_packages(
            packages,
            &packages_by_name,
            requirer,
            include_require_dev,
            &mut bucket,
        );

        bucket
    }

    fn collect_required_packages(
        packages: &[BasePackageHandle],
        packages_by_name: &IndexMap<BString, Vec<usize>>,
        requirer: PackageInterfaceHandle,
        include_require_dev: bool,
        bucket: &mut Vec<BasePackageHandle>,
    ) {
        let mut requires: IndexMap<BString, Link> = (*requirer.get_requires()).clone();
        if include_require_dev {
            requires.extend(
                requirer
                    .get_dev_requires()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }

        // visit in `packages` order to keep the output order stable
        let mut matches: IndexSet<usize> = requires
            .keys()
            .filter_map(|name| packages_by_name.get(name))
            .flatten()
            .copied()
            .collect();
        matches.sort_unstable();

        for index in matches {
            let candidate = &packages[index];
            if !bucket.iter().any(|b| b.ptr_eq(candidate)) {
                bucket.push(candidate.clone());
                Self::collect_required_packages(
                    packages,
                    packages_by_name,
                    candidate.clone(),
                    false,
                    bucket,
                );
            }
        }
    }

    pub fn flatten_repositories(
        repo: RepositoryInterfaceHandle,
        unwrap_filter_repos: bool,
    ) -> Vec<RepositoryInterfaceHandle> {
        let mut repos = Vec::new();
        Self::collect_flattened_repositories(repo, unwrap_filter_repos, &mut repos);

        repos
    }

    fn collect_flattened_repositories(
        repo: RepositoryInterfaceHandle,
        unwrap_filter_repos: bool,
        repos: &mut Vec<RepositoryInterfaceHandle>,
    ) {
        let repo: RepositoryInterfaceHandle = if unwrap_filter_repos {
            let unwrapped = {
                repo.as_any()
                    .downcast_ref::<FilterRepository>()
                    .map(|filter_repo| filter_repo.get_repository())
            };
            unwrapped.unwrap_or(repo)
        } else {
            repo
        };

        // PHP `InstalledRepository extends CompositeRepository`, so it must flatten too. The Rust
        // port embeds the CompositeRepository instead of inheriting it, so the downcast is tried
        // explicitly here.
        let nested = {
            repo.as_any()
                .downcast_ref::<CompositeRepository>()
                .map(|composite_repo| composite_repo.get_repositories().to_vec())
                .or_else(|| {
                    repo.as_any()
                        .downcast_ref::<InstalledRepository>()
                        .map(|installed_repo| installed_repo.get_repositories().to_vec())
                })
        };
        let Some(nested) = nested else {
            repos.push(repo);

            return;
        };

        for r in nested {
            Self::collect_flattened_repositories(r, unwrap_filter_repos, repos);
        }
    }
}
