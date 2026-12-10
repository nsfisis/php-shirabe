//! ref: composer/src/Composer/Repository/CompositeRepository.php sha1:55f276e36006b7a24174ba58edb714faf74318f9

use crate::io::{IOInterface, IOInterfaceWrite as _, io_interface};
use crate::package::{BasePackageHandle, PackageInterfaceHandle};
use crate::repository::{
    FindPackageConstraint, LoadPackagesResult, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceHandle, SearchResult,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpProp, bformat, impl_php_class, implode};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct CompositeRepository {
    repositories: PhpProp<std::rc::Rc<Vec<RepositoryInterfaceHandle>>>,
}

impl CompositeRepository {
    pub fn new(repositories: Vec<RepositoryInterfaceHandle>) -> Self {
        let this = Self {
            repositories: PhpProp::new(std::rc::Rc::new(vec![])),
        };
        for repo in repositories {
            this.add_repository(repo);
        }
        this
    }

    pub fn get_repositories(&self) -> std::rc::Rc<Vec<RepositoryInterfaceHandle>> {
        self.repositories.cloned()
    }

    pub fn remove_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        for repository in self.repositories.cloned().iter() {
            if let Some(writable) = repository.as_writable_repository_interface() {
                writable.remove_package(package.clone())?;
            }
        }
        Ok(())
    }

    pub fn search4(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
        io: Option<&dyn IOInterface>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        let mut matches = vec![];
        for repository in self.repositories.cloned().iter() {
            let results = repository.search(query.clone(), mode, r#type.clone())?;
            if let Some(io) = io {
                io.write_error_with_verbosity(
                    bformat!(
                        "Searched {}, found <info>{}</info> result(s)",
                        repository.get_repo_name()?,
                        results.len()
                    ),
                    io_interface::VERY_VERBOSE,
                );
            }
            matches.extend(results);
        }
        Ok(matches)
    }

    pub fn add_repository(&self, repository: RepositoryInterfaceHandle) {
        let nested = repository
            .as_any()
            .downcast_ref::<CompositeRepository>()
            .map(|composite| composite.get_repositories());
        if let Some(nested) = nested {
            for repo in nested.iter() {
                self.add_repository(repo.clone());
            }
        } else {
            self.repositories
                .update(|repositories| std::rc::Rc::make_mut(repositories).push(repository));
        }
    }
}

impl_php_class!(
    CompositeRepository,
    r"Composer\Repository\CompositeRepository"
);

impl RepositoryInterface for CompositeRepository {
    fn count(&self) -> anyhow::Result<usize> {
        let mut total = 0;
        for repository in self.repositories.cloned().iter() {
            total += repository.count()?;
        }

        Ok(total)
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        let names: Vec<BString> = self
            .repositories
            .cloned()
            .iter()
            .map(|r| r.get_repo_name())
            .collect::<anyhow::Result<_>>()?;
        Ok(bformat!("composite repo ({})", implode(", ", &names)))
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        for repository in self.repositories.cloned().iter() {
            if repository.has_package(package.clone())? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        for repository in self.repositories.cloned().iter() {
            let package = repository.find_package(name, constraint.clone())?;
            if package.is_some() {
                return Ok(package);
            }
        }
        Ok(None)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        let mut packages = vec![];
        for repository in self.repositories.cloned().iter() {
            packages.extend(repository.find_packages(name, constraint.clone())?);
        }
        Ok(packages)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        let mut packages = vec![];
        for repository in self.repositories.cloned().iter() {
            packages.extend(repository.get_packages()?);
        }
        Ok(packages)
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        let mut all_packages = IndexMap::new();
        let mut all_names_found = vec![];

        for repository in self.repositories.cloned().iter() {
            let name_map_cloned: IndexMap<BString, Option<AnyConstraint>> = package_name_map
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let result = repository.load_packages(
                name_map_cloned,
                acceptable_stabilities.clone(),
                stability_flags.clone(),
                already_loaded.clone(),
            )?;
            all_packages.extend(result.packages);
            all_names_found.extend(result.names_found);
        }

        let mut seen = indexmap::IndexSet::new();
        let unique_names: Vec<BString> = all_names_found
            .into_iter()
            .filter(|s| seen.insert(s.clone()))
            .collect();

        Ok(LoadPackagesResult {
            packages: all_packages,
            names_found: unique_names,
        })
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        self.search4(query, mode, r#type, None)
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        let mut results = IndexMap::new();
        for repository in self.repositories.cloned().iter() {
            results.extend(repository.get_providers(package_name.clone())?);
        }
        Ok(results)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
