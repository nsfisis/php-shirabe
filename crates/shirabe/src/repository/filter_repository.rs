//! ref: composer/src/Composer/Repository/FilterRepository.php sha1:38a2155df4e33274cce4ce5bf023710314c7dba3

use crate::filter_list::FilterListEntry;
use crate::package::{BasePackageHandle, PackageInterfaceHandle, base_package};
use crate::repository::{
    AdvisoryProviderInterface, FilterListProviderInterface, FindPackageConstraint,
    LoadPackagesResult, ProviderInfo, RepositoryInterface, RepositoryInterfaceHandle, SearchResult,
    SecurityAdvisoryResult,
};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, bformat, impl_php_class, preg_is_match,
};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug)]
pub struct FilterRepository {
    only: Option<BString>,
    exclude: Option<BString>,
    canonical: bool,
    repo: RepositoryInterfaceHandle,
}

impl FilterRepository {
    pub fn new(
        repo: RepositoryInterfaceHandle,
        options: IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<Self> {
        let mut only: Option<BString> = None;
        let mut exclude: Option<BString> = None;
        let mut canonical = true;

        if let Some(only_val) = options.get(B("only")) {
            match only_val {
                PhpMixed::List(list) => {
                    let names: Vec<BString> = list
                        .iter()
                        .filter_map(|v| {
                            if let PhpMixed::String(s) = v {
                                Some(s.clone())
                            } else {
                                None
                            }
                        })
                        .collect();
                    only = Some(base_package::package_names_to_regexp(
                        &names,
                        BStr::new("{^(?:%s)$}iD"),
                    ));
                }
                _ => {
                    return Err(InvalidArgumentException::new(bformat!(
                        "\"only\" key for repository {} should be an array",
                        repo.get_repo_name()?
                    ))
                    .into());
                }
            }
        }
        if let Some(exclude_val) = options.get(B("exclude")) {
            match exclude_val {
                PhpMixed::List(list) => {
                    let names: Vec<BString> = list
                        .iter()
                        .filter_map(|v| {
                            if let PhpMixed::String(s) = v {
                                Some(s.clone())
                            } else {
                                None
                            }
                        })
                        .collect();
                    exclude = Some(base_package::package_names_to_regexp(
                        &names,
                        BStr::new("{^(?:%s)$}iD"),
                    ));
                }
                _ => {
                    return Err(InvalidArgumentException::new(bformat!(
                        "\"exclude\" key for repository {} should be an array",
                        repo.get_repo_name()?
                    ))
                    .into());
                }
            }
        }
        if exclude.is_some() && only.is_some() {
            return Err(InvalidArgumentException::new(bformat!(
                "Only one of \"only\" and \"exclude\" can be specified for repository {}",
                repo.get_repo_name()?
            ))
            .into());
        }
        if let Some(canonical_val) = options.get(B("canonical")) {
            match canonical_val {
                PhpMixed::Bool(b) => {
                    canonical = *b;
                }
                _ => {
                    return Err(InvalidArgumentException::new(bformat!(
                        "\"canonical\" key for repository {} should be a boolean",
                        repo.get_repo_name()?
                    ))
                    .into());
                }
            }
        }

        Ok(Self {
            only,
            exclude,
            canonical,
            repo,
        })
    }

    pub fn get_repository(&self) -> RepositoryInterfaceHandle {
        self.repo.clone()
    }

    fn is_allowed(&self, name: &BStr) -> bool {
        if self.only.is_none() && self.exclude.is_none() {
            return true;
        }

        if let Some(only) = &self.only {
            return preg_is_match(only, name);
        }

        if self.exclude.is_none() {
            return true;
        }

        !preg_is_match(self.exclude.as_ref().unwrap(), name)
    }
}

impl_php_class!(FilterRepository, r"Composer\Repository\FilterRepository");

impl RepositoryInterface for FilterRepository {
    fn count(&self) -> anyhow::Result<usize> {
        if self.repo.count()? > 0 {
            Ok(self
                .repo
                .get_packages()?
                .iter()
                .filter(|p| self.is_allowed(bstr::BStr::new(&p.get_name())))
                .count())
        } else {
            Ok(0)
        }
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        if !self.is_allowed(package.get_name().as_bstr()) {
            return Ok(false);
        }

        self.repo.has_package(package)
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        if !self.is_allowed(name) {
            return Ok(None);
        }

        self.repo.find_package(name, constraint)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        if !self.is_allowed(name) {
            return Ok(Vec::new());
        }

        self.repo.find_packages(name, constraint)
    }

    fn load_packages(
        &self,
        mut package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        package_name_map.retain(|name, _| self.is_allowed(name.as_bstr()));

        if package_name_map.is_empty() {
            return Ok(LoadPackagesResult {
                names_found: Vec::new(),
                packages: IndexMap::new(),
            });
        }

        let mut result = self.repo.load_packages(
            package_name_map,
            acceptable_stabilities,
            stability_flags,
            already_loaded,
        )?;
        if !self.canonical {
            result.names_found = Vec::new();
        }

        Ok(result)
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        let mut result = Vec::new();

        for package in self.repo.search(query, mode, r#type)? {
            if self.is_allowed(package.name.as_bstr()) {
                result.push(package);
            }
        }

        Ok(result)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        let mut result = Vec::new();
        for package in self.repo.get_packages()? {
            if self.is_allowed(bstr::BStr::new(&package.get_name())) {
                result.push(package);
            }
        }

        Ok(result)
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        let mut result = IndexMap::new();
        for (name, provider) in self.repo.get_providers(package_name)? {
            if self.is_allowed(provider.name.as_bstr()) {
                result.insert(name, provider);
            }
        }

        Ok(result)
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        self.repo.get_repo_name()
    }

    fn as_advisory_provider(&self) -> Option<&dyn AdvisoryProviderInterface> {
        // FilterRepository is itself an advisory provider (it filters), but only meaningfully so
        // when the wrapped repository provides advisories.
        if self.repo.as_advisory_provider().is_some() {
            Some(self)
        } else {
            None
        }
    }

    fn as_filter_list_provider(&self) -> Option<&dyn FilterListProviderInterface> {
        Some(self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl AdvisoryProviderInterface for FilterRepository {
    fn has_security_advisories(&self) -> anyhow::Result<bool> {
        if let Some(advisory_repo) = self.repo.as_advisory_provider() {
            advisory_repo.has_security_advisories()
        } else {
            Ok(false)
        }
    }

    fn get_security_advisories(
        &self,
        mut package_constraint_map: IndexMap<BString, AnyConstraint>,
        allow_partial_advisories: bool,
    ) -> anyhow::Result<SecurityAdvisoryResult> {
        package_constraint_map.retain(|name, _| self.is_allowed(name.as_bstr()));
        if let Some(advisory_repo) = self.repo.as_advisory_provider() {
            advisory_repo.get_security_advisories(package_constraint_map, allow_partial_advisories)
        } else {
            Ok(SecurityAdvisoryResult {
                names_found: Vec::new(),
                advisories: IndexMap::new(),
            })
        }
    }
}

impl FilterListProviderInterface for FilterRepository {
    fn has_filter(&self) -> anyhow::Result<bool> {
        let Some(filter_repo) = self.repo.as_filter_list_provider() else {
            return Ok(false);
        };

        filter_repo.has_filter()
    }

    fn get_filter(
        &self,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        configured_lists: &[BString],
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        let Some(filter_repo) = self.repo.as_filter_list_provider() else {
            return Ok(IndexMap::new());
        };

        let mut package_constraint_map = package_constraint_map.clone();
        package_constraint_map.retain(|name, _| self.is_allowed(name.as_bstr()));

        filter_repo.get_filter(&package_constraint_map, configured_lists)
    }

    fn get_filter_lists(&self) -> anyhow::Result<Vec<BString>> {
        let Some(filter_repo) = self.repo.as_filter_list_provider() else {
            return Ok(Vec::new());
        };

        filter_repo.get_filter_lists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::ArrayRepository;

    #[test]
    fn only_matches_the_bytes_of_a_non_utf8_name() {
        let mut options: IndexMap<BString, PhpMixed> = IndexMap::new();
        options.insert(
            "only".into(),
            PhpMixed::List(vec![PhpMixed::string(b"caf\xE9/*".as_slice())]),
        );
        let repository = FilterRepository::new(
            RepositoryInterfaceHandle::new(ArrayRepository::new(vec![]).unwrap()),
            options,
        )
        .unwrap();

        assert!(repository.is_allowed(BStr::new(b"caf\xE9/pkg")));
        assert!(!repository.is_allowed(BStr::new("caf\u{FFFD}/pkg")));
    }
}
