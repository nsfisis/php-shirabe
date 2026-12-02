//! ref: composer/src/Composer/Repository/ArrayRepository.php sha1:c86c028d65ef36490532e1351fb7bc2d0aac0ab6

use crate::package::version::{StabilityFilter, VersionParser};
use crate::package::{
    AliasPackageHandle, BasePackageHandle, CompleteAliasPackageHandle, PackageHandle,
    PackageInterfaceHandle,
};
use crate::repository::{
    AbandonedInfo, FindPackageConstraint, LoadPackagesResult, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle, SEARCH_FULLTEXT, SEARCH_VENDOR,
    SearchResult,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    PhpProp, ToPhpString, bformat, explode_with_limit, impl_php_class, implode, php_regex,
    preg_is_match, preg_quote, preg_split, strtolower,
};
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

/// A repository implementation that simply stores packages in an array
#[derive(Debug)]
pub struct ArrayRepository {
    pub(crate) packages: PhpProp<Option<std::rc::Rc<Vec<BasePackageHandle>>>>,

    pub(crate) package_map: PhpProp<Option<std::rc::Rc<IndexMap<BString, BasePackageHandle>>>>,

    /// Weak reference to the outermost repository handle wrapping this `ArrayRepository`,
    /// injected via `set_self_handle`. Used to wire package -> repository back-references.
    self_weak: PhpProp<Option<RepositoryInterfaceWeakHandle>>,
}

impl ArrayRepository {
    pub(crate) fn get_packages_internal(&self) -> Vec<BasePackageHandle> {
        if !self.is_initialized() {
            self.initialize();
        }

        self.packages
            .cloned()
            .expect("initialize failed to initialize the packages array")
            .to_vec()
    }

    pub(crate) fn find_package_internal(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        let name = strtolower(name);

        let constraint: AnyConstraint = match constraint {
            FindPackageConstraint::Constraint(c) => c,
            FindPackageConstraint::String(s) => {
                let version_parser = VersionParser::new();
                version_parser.parse_constraints(&s).unwrap()
            }
        };

        for package in self.get_packages_internal() {
            if name == package.get_name() {
                let pkg_constraint =
                    SimpleConstraint::new("==", BString::from(&package.get_version()[..]), None);
                if constraint.matches(&pkg_constraint.into()) {
                    return Ok(Some(package));
                }
            }
        }

        Ok(None)
    }

    fn find_packages_internal(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        // normalize name
        let name = strtolower(name);
        let mut packages = vec![];

        let constraint: Option<AnyConstraint> = match constraint {
            None => None,
            Some(FindPackageConstraint::Constraint(c)) => Some(c),
            Some(FindPackageConstraint::String(s)) => {
                let version_parser = VersionParser::new();
                Some(version_parser.parse_constraints(&s).unwrap())
            }
        };

        for package in self.get_packages_internal() {
            if name == package.get_name()
                && (constraint.is_none()
                    || constraint.as_ref().unwrap().matches(
                        &SimpleConstraint::new(
                            "==",
                            BString::from(&package.get_version()[..]),
                            None,
                        )
                        .into(),
                    ))
            {
                packages.push(package);
            }
        }

        Ok(packages)
    }

    pub fn new(packages: Vec<PackageInterfaceHandle>) -> anyhow::Result<Self> {
        let this = Self {
            packages: PhpProp::new(None),
            package_map: PhpProp::new(None),
            self_weak: PhpProp::new(None),
        };
        for package in packages {
            this.add_package(package)?;
        }
        Ok(this)
    }

    /// Adds a new package to the repository
    pub fn add_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        if !self.is_initialized() {
            self.initialize();
        }
        // PHP: $package->setRepository($this). The back-reference is wired only once this
        // repository (or its outermost wrapper) has been put behind a RepositoryInterfaceHandle;
        // packages added during construction are wired later in set_self_handle.
        if let Some(handle) = self
            .self_weak
            .cloned()
            .as_ref()
            .and_then(std::rc::Weak::upgrade)
        {
            package.set_repository(RepositoryInterfaceHandle::from_rc(handle))?;
        }

        let aliased_package: Option<PackageHandle> =
            package.as_alias().map(|alias| alias.get_alias_of());

        self.packages.update(|packages| {
            std::rc::Rc::make_mut(packages.as_mut().expect("packages initialized")).push(package)
        });

        if let Some(aliased_package) = aliased_package {
            // PHP: if ($aliasedPackage->getRepository() === null) $this->addPackage($aliasedPackage);
            if aliased_package.get_repository().is_none() {
                self.add_package(aliased_package.into())?;
            }
        }

        // invalidate package map cache
        self.package_map.set(None);
        Ok(())
    }

    fn create_alias_package(
        &self,
        package: BasePackageHandle,
        alias: BString,
        pretty_alias: BString,
    ) -> anyhow::Result<BasePackageHandle> {
        let mut package = package;
        while let Some(alias_pkg) = package.as_alias() {
            package = alias_pkg.get_alias_of().into();
        }

        if let Some(complete) = package.as_complete_package() {
            Ok(CompleteAliasPackageHandle::new(complete, alias, pretty_alias)?.into())
        } else {
            let real = package
                .as_package()
                .expect("non-alias package must be a real Package");
            Ok(AliasPackageHandle::new(real, alias, pretty_alias)?.into())
        }
    }

    /// Removes package from repository.
    pub fn remove_package(&self, package: PackageInterfaceHandle) {
        let package_id = package.get_unique_name();

        let packages = self.packages.cloned().expect("packages initialized");
        for (key, repo_package) in packages.iter().enumerate() {
            if package_id == repo_package.get_unique_name() {
                // PHP: array_splice($this->packages, $key, 1)
                self.packages.update(|packages| {
                    std::rc::Rc::make_mut(packages.as_mut().expect("packages initialized"))
                        .remove(key);
                });

                // invalidate package map cache
                self.package_map.set(None);

                return;
            }
        }
    }

    /// Initializes the packages array. Mostly meant as an extension point.
    pub(crate) fn initialize(&self) {
        self.packages.set(Some(std::rc::Rc::new(vec![])));
    }

    /// Shared body of `RepositoryInterface::count`.
    pub(crate) fn base_count(&self) -> usize {
        if !self.is_initialized() {
            self.initialize();
        }

        self.packages.cloned().expect("packages initialized").len()
    }

    /// Resets the packages cache so the next access re-runs `initialize`.
    pub(crate) fn reset_packages(&self) {
        self.packages.set(None);
    }

    pub(crate) fn is_initialized(&self) -> bool {
        self.packages.cloned().is_some()
    }
}

impl_php_class!(ArrayRepository, r"Composer\Repository\ArrayRepository");

impl RepositoryInterface for ArrayRepository {
    /// Returns the number of packages in this repository
    fn count(&self) -> anyhow::Result<usize> {
        Ok(self.base_count())
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        let count = self.base_count();
        Ok(bformat!(
            "array repo (defining {count} package{})",
            if count > 1 { "s" } else { "" }
        ))
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        let packages = self.get_packages_internal();

        let mut result: IndexMap<BString, BasePackageHandle> = IndexMap::new();
        let mut names_found: IndexMap<BString, bool> = IndexMap::new();
        for package in &packages {
            if package_name_map.contains_key(&package.get_name()) {
                let constraint_opt = package_name_map.get(&package.get_name()).unwrap();
                let constraint_matches = match constraint_opt {
                    None => true,
                    Some(c) => c.matches(
                        &SimpleConstraint::new(
                            "==",
                            BString::from(&package.get_version()[..]),
                            None,
                        )
                        .into(),
                    ),
                };
                if constraint_matches
                    && StabilityFilter::is_package_acceptable(
                        &acceptable_stabilities,
                        &stability_flags,
                        &package.get_names(true).to_vec(),
                        bstr::BStr::new(&package.get_stability()),
                    )
                    && !already_loaded
                        .get(&package.get_name())
                        .map(|v| v.contains_key(&package.get_version()))
                        .unwrap_or(false)
                {
                    // add selected packages which match stability requirements
                    result.insert(package.ptr_id().to_php_string(), package.clone());
                    // add the aliased package for packages where the alias matches
                    if let Some(alias) = package.as_alias() {
                        let aliased = alias.get_alias_of();
                        if !result.contains_key(aliased.ptr_id().to_php_string().as_slice()) {
                            result.insert(aliased.ptr_id().to_php_string(), aliased.into());
                        }
                    }
                }

                names_found.insert(bstr::BString::from(&package.get_name()[..]), true);
            }
        }

        // add aliases of packages that were selected, even if the aliases did not match
        for package in &packages {
            if let Some(alias) = package.as_alias() {
                let aliased = alias.get_alias_of();
                if result.contains_key(aliased.ptr_id().to_php_string().as_slice()) {
                    result.insert(package.ptr_id().to_php_string(), package.clone());
                }
            }
        }

        Ok(LoadPackagesResult {
            names_found: names_found.into_keys().collect(),
            packages: result,
        })
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        self.find_package_internal(name, constraint)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.find_packages_internal(name, constraint)
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        let regex = if mode == SEARCH_FULLTEXT {
            let parts = preg_split(php_regex!("{\\s+}"), preg_quote(&query, None));
            bformat!("{{(?:{})}}i", implode("|", &parts))
        } else {
            // vendor/name searches expect the caller to have preg_quoted the query
            let parts = preg_split(php_regex!("{\\s+}"), &query);
            bformat!("{{(?:{})}}i", implode("|", &parts))
        };

        let mut matches: IndexMap<BString, SearchResult> = IndexMap::new();
        for package in self.get_packages_internal() {
            let mut name = BString::from(&package.get_name()[..]);
            if mode == SEARCH_VENDOR {
                // PHP: [$name] = explode('/', $name);
                name = explode_with_limit("/", &name, 2).swap_remove(0);
            }
            if matches.contains_key(&name) {
                continue;
            }
            if let Some(t) = &r#type
                && package.get_type() != *t
            {
                continue;
            }

            let complete = package.as_complete();

            let fulltext_match = mode == SEARCH_FULLTEXT
                && complete.is_some()
                && preg_is_match(
                    &regex,
                    bformat!(
                        "{} {}",
                        implode(" ", &complete.as_ref().unwrap().get_keywords()),
                        complete
                            .as_ref()
                            .unwrap()
                            .get_description()
                            .unwrap_or_default()
                    ),
                );

            if preg_is_match(&regex, &name) || fulltext_match {
                if mode == SEARCH_VENDOR {
                    matches.insert(
                        name.clone(),
                        SearchResult {
                            name,
                            description: None,
                            abandoned: None,
                            url: None,
                        },
                    );
                } else {
                    let description = complete.as_ref().and_then(|c| c.get_description());
                    let abandoned = if let Some(c) = &complete {
                        if c.is_abandoned() {
                            // PHP: $package->getReplacementPackage() ?: true
                            match c.get_replacement_package() {
                                Some(s) if !s.is_empty() => {
                                    Some(AbandonedInfo::Replacement(bstr::BString::from(&s[..])))
                                }
                                _ => Some(AbandonedInfo::Abandoned),
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    matches.insert(
                        name.clone(),
                        SearchResult {
                            name: bstr::BString::from(&package.get_pretty_name()[..]),
                            description,
                            abandoned,
                            url: None,
                        },
                    );
                }
            }
        }

        Ok(matches.into_values().collect())
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        let package_map = match self.package_map.cloned() {
            Some(package_map) => package_map,
            None => {
                let mut map: IndexMap<BString, BasePackageHandle> = IndexMap::new();
                for repo_package in self.get_packages_internal() {
                    map.insert(
                        bstr::BString::from(&repo_package.get_unique_name()[..]),
                        repo_package,
                    );
                }
                let map = std::rc::Rc::new(map);
                self.package_map.set(Some(map.clone()));
                map
            }
        };

        Ok(package_map.contains_key(&package.get_unique_name()))
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        let mut result: IndexMap<BString, ProviderInfo> = IndexMap::new();

        'candidates: for candidate in self.get_packages_internal() {
            if result.contains_key(&candidate.get_name()) {
                continue;
            }
            for link in candidate.get_provides().values() {
                if package_name == link.get_target() {
                    let complete = candidate.as_complete();
                    let description = complete.and_then(|c| c.get_description());
                    result.insert(
                        bstr::BString::from(&candidate.get_name()[..]),
                        ProviderInfo {
                            name: bstr::BString::from(&candidate.get_name()[..]),
                            description,
                            r#type: bstr::BString::from(&candidate.get_type()[..]),
                        },
                    );
                    continue 'candidates;
                }
            }
        }

        Ok(result)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        Ok(self.get_packages_internal())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        self.self_weak.set(Some(weak.clone()));
        // Wire back-references for packages added before this repository was wrapped in a handle
        // (e.g. those passed to ArrayRepository::new). Reads the field directly to avoid
        // triggering lazy initialization in wrapper repositories.
        if let Some(handle) = weak.upgrade() {
            let handle = RepositoryInterfaceHandle::from_rc(handle);
            let pkgs: Vec<BasePackageHandle> = self
                .packages
                .cloned()
                .map(|v| v.to_vec())
                .unwrap_or_default();
            for pkg in pkgs {
                let _ = pkg.set_repository(handle.clone());
            }
        }
    }
}
