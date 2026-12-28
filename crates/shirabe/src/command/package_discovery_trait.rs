//! ref: composer/src/Composer/Command/PackageDiscoveryTrait.php sha1:2e46c6a39575ada101839416dc4316627a525937

use crate::command::BaseCommand;
use crate::composer::composer_full;
use crate::dependency_resolver::PolicyRemovalReason;
use crate::factory::Factory;
use crate::filter::platform_requirement_filter::{
    IgnoreAllPlatformRequirementFilter, PlatformRequirementFilterFactory,
};
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::package::PackageInterfaceHandle;
use crate::package::version::{ShowWarnings, VersionParser, VersionSelector};
use crate::policy::CooldownPolicyConfig;
use crate::repository::{
    AbandonedInfo, CompositeRepository, FindPackageConstraint, PlatformRepository,
    PlatformRepositoryHandle, ProviderInfo, RepositoryFactory, RepositoryInterface,
    RepositoryInterfaceHandle, RepositorySet, SEARCH_FULLTEXT, SearchResult,
};
use crate::util::Filesystem;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    Catch as _, Exception, InvalidArgumentException, LogicException, PHP_EOL, PhpMixed,
    ToPhpString, array_keys, array_slice, asort, bformat, date_time_immutable_now, explode,
    file_get_contents, implode, in_array_strict, intval, is_array, is_file, is_numeric,
    json_decode_assoc, levenshtein, php_regex, preg_is_match, preg_match, sprintf, strlen, strpos,
    strtolower, trim, utf8_text,
};
use shirabe_symfony_console::input::{InputInterface, InputInterfaceByName, InputValue};
use shirabe_symfony_console::output::OutputInterface;

pub trait PackageDiscoveryTrait: BaseCommand {
    fn get_repos_mut(&self) -> std::cell::RefMut<'_, Option<RepositoryInterfaceHandle>>;
    fn get_repository_sets_mut(
        &self,
    ) -> std::cell::RefMut<'_, IndexMap<BString, std::rc::Rc<std::cell::RefCell<RepositorySet>>>>;

    fn get_repos(&self) -> RepositoryInterfaceHandle {
        if self.get_repos_mut().is_none() {
            // PHP: array_merge([new PlatformRepository], RepositoryFactory::defaultReposWithDefaultManager($this->getIO()))
            let mut repos: Vec<RepositoryInterfaceHandle> = vec![RepositoryInterfaceHandle::new(
                PlatformRepository::new(vec![], IndexMap::new(), None, None)
                    .expect("PlatformRepository::new should not fail"),
            )];
            let io_owned: std::rc::Rc<dyn IOInterface> = self.get_io();
            for (_, repo) in RepositoryFactory::default_repos_with_default_manager(io_owned)
                .unwrap()
                .into_iter()
            {
                repos.push(repo);
            }
            *self.get_repos_mut() = Some(RepositoryInterfaceHandle::new(CompositeRepository::new(
                repos,
            )));
        }

        self.get_repos_mut().as_ref().unwrap().clone()
    }

    fn get_repository_set(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        minimum_stability: Option<&BStr>,
    ) -> anyhow::Result<std::rc::Rc<std::cell::RefCell<RepositorySet>>> {
        let key = minimum_stability.unwrap_or(BStr::new("default")).to_owned();

        if !self.get_repository_sets_mut().contains_key(&key) {
            let stability = minimum_stability
                .map(BString::from)
                .unwrap_or_else(|| self.get_minimum_stability(input));
            let mut repository_set = RepositorySet::new(
                &stability,
                IndexMap::new(),
                vec![],
                IndexMap::new(),
                IndexMap::new(),
                IndexMap::new(),
            );
            let repos = self.get_repos();
            repository_set.add_repository(repos)?;
            self.get_repository_sets_mut().insert(
                key.clone(),
                std::rc::Rc::new(std::cell::RefCell::new(repository_set)),
            );
        }

        Ok(self.get_repository_sets_mut().get(&key).unwrap().clone())
    }

    fn get_minimum_stability(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    ) -> BString {
        if input.borrow().has_option("stability") {
            return VersionParser::normalize_stability(
                input
                    .borrow()
                    .get_option("stability")
                    .expect("get_minimum_stability returns BString, not anyhow::Result; stability option is guaranteed present by the has_option guard above")
                    .as_string()
                    .map(BString::from)
                    .unwrap_or_else(|| BString::from("stable")),
            )
            .unwrap_or_default();
        }

        let file = Factory::get_composer_file().unwrap_or_default();
        if is_file(&file) && Filesystem::is_readable(&file) {
            let contents = file_get_contents(&file).unwrap_or_default();
            let composer = json_decode_assoc(&contents).unwrap_or(PhpMixed::Null);
            if is_array(&composer)
                && let Some(arr) = composer.as_array()
                && let Some(ms) = arr.get(B("minimum-stability"))
                && let Some(s) = ms.as_string()
            {
                return VersionParser::normalize_stability(s).unwrap_or_default();
            }
        }

        BString::from("stable")
    }

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    fn determine_requirements(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        _output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        mut requires: Vec<BString>,
        platform_repo: Option<&PlatformRepositoryHandle>,
        preferred_stability: &BStr,
        use_best_version_constraint: bool,
        fixed: bool,
    ) -> anyhow::Result<Vec<BString>> {
        if !requires.is_empty() {
            for package in &requires {
                if strtolower(package) == "as" {
                    return Err(InvalidArgumentException::new(bformat!(
                        "Cannot use \"{package}\" as a separate argument. Quote the inline alias as one argument, e.g. \"vendor/package:dev-main as 1.2.x-dev\"."
                    ))
                    .into());
                }
            }

            let requires_norm = self.normalize_requirements(requires.clone())?;
            let mut result: Vec<BString> = vec![];
            let io = self.get_io();

            for mut requirement in requires_norm {
                let requirement_field = |requirement: &IndexMap<BString, BString>, key: &BStr| {
                    requirement.get(B(key)).cloned().unwrap_or_default()
                };
                if requirement.contains_key(B("version"))
                    && preg_is_match(
                        php_regex!(r"{^\d+(\.\d+)?$}"),
                        requirement_field(&requirement, BStr::new("version")),
                    )
                {
                    io.write_error(bformat!("<warning>The \"{}\" constraint for \"{}\" appears too strict and will likely not match what you want. See https://getcomposer.org/constraints</warning>", requirement_field(&requirement, BStr::new("version")), requirement_field(&requirement, BStr::new("name"))));
                }

                if !requirement.contains_key(B("version")) {
                    // determine the best version automatically
                    let (name, version): (BString, BString) = self
                        .find_best_version_and_name_for_package(
                            io.clone(),
                            input.clone(),
                            requirement_field(&requirement, BStr::new("name")).as_ref(),
                            platform_repo,
                            preferred_stability,
                            fixed,
                        )?;

                    // replace package name from packagist.org
                    requirement.insert("name".into(), name);

                    if use_best_version_constraint {
                        requirement.insert("version".into(), version.clone());
                        io.write_error(bformat!(
                            "Using version <info>{version}</info> for <info>{}</info>",
                            requirement_field(&requirement, BStr::new("name"))
                        ));
                    } else {
                        requirement.insert("version".into(), "guess".into());
                    }
                }

                result.push(bformat!(
                    "{} {}",
                    requirement_field(&requirement, BStr::new("name")),
                    requirement_field(&requirement, BStr::new("version"))
                ));
            }

            return Ok(result);
        }

        let version_parser = VersionParser::new();

        // Collect existing packages
        let composer = self.try_composer(None, None);
        let repository_manager = composer.as_ref().map(|c| c.get_repository_manager());
        let installed_repo = repository_manager
            .as_ref()
            .map(|rm| rm.get_local_repository());
        let mut existing_packages: Vec<BString> = vec![];
        if let Some(repo) = &installed_repo {
            for package in repo.get_packages()? {
                existing_packages.push(package.get_name());
            }
        }
        // PHP: unset($composer, $installedRepo);
        drop(installed_repo);
        drop(repository_manager);
        drop(composer);

        let io = self.get_io();
        loop {
            let package_input = io.ask("Search for a package: ", InputValue::Null)?;
            let mut package = match package_input.as_string() {
                Some(s) => BString::from(s),
                None => break,
            };
            let mut matches: Vec<SearchResult> =
                self.get_repos()
                    .search(package.clone(), SEARCH_FULLTEXT, None)?;

            if !matches.is_empty() {
                // Remove existing packages from search results.
                matches.retain(|found_package| {
                    !in_array_strict(
                        found_package.name.clone(),
                        &existing_packages
                            .iter()
                            .map(|s| PhpMixed::string(s.clone()))
                            .collect::<Vec<_>>(),
                    )
                });
                // PHP: $matches = array_values($matches); — already a Vec in Rust
                let mut exact_match = false;
                for r#match in &matches {
                    if r#match.name == package {
                        exact_match = true;
                        break;
                    }
                }

                // no match, prompt which to pick
                if !exact_match {
                    let providers: IndexMap<BString, ProviderInfo> =
                        self.get_repos().get_providers(package.clone())?;
                    if !providers.is_empty() {
                        // PHP: array_unshift($matches, ['name' => $package, 'description' => '']);
                        matches.insert(
                            0,
                            SearchResult {
                                name: package.clone(),
                                description: Some(BString::default()),
                                abandoned: None,
                                url: None,
                            },
                        );
                    }

                    let mut choices: Vec<BString> = vec![];
                    for (position, found_package) in matches.iter().enumerate() {
                        let mut abandoned = BString::default();
                        if let Some(ai) = &found_package.abandoned {
                            let replacement = match ai {
                                AbandonedInfo::Replacement(r) => {
                                    bformat!("Use {r} instead")
                                }
                                AbandonedInfo::Abandoned => {
                                    BString::from("No replacement was suggested")
                                }
                            };
                            abandoned = bformat!("<warning>Abandoned. {replacement}.</warning>");
                        }

                        choices.push(sprintf(
                            " <info>%5s</info> %s %s",
                            &[
                                PhpMixed::string(bformat!("[{position}]")),
                                PhpMixed::string(found_package.name.clone()),
                                PhpMixed::string(abandoned),
                            ],
                        ));
                    }

                    io.write_error("");
                    io.write_error(bformat!(
                        "Found <info>{}</info> packages matching <info>{package}</info>",
                        matches.len() as i64
                    ));
                    io.write_error("");

                    for choice in &choices {
                        io.write_error(choice);
                    }
                    io.write_error("");

                    let matches_clone = matches.clone();
                    let version_parser_clone = version_parser.clone();
                    let validator: Box<dyn Fn(InputValue) -> anyhow::Result<InputValue>> = Box::new(
                        move |selection_mixed: InputValue| -> anyhow::Result<InputValue> {
                            let selection =
                                BString::from(selection_mixed.as_string().unwrap_or_default());
                            if selection.is_empty() {
                                return Ok(InputValue::Bool(false));
                            }

                            if is_numeric(&PhpMixed::string(selection.clone())) {
                                let idx = intval(&PhpMixed::string(selection.clone())) as usize;
                                if let Some(p) = matches_clone.get(idx) {
                                    return Ok(InputValue::String(p.name.clone()));
                                }
                            }

                            if let Some(m) = preg_match(
                                php_regex!(r"{^\s*(?P<name>[\S/]+)(?:\s+(?P<version>\S+))?\s*$}"),
                                &selection,
                            ) {
                                if let Some(v) = m.name("version").map(BString::from) {
                                    // parsing `acme/example ~2.3`
                                    // validate version constraint
                                    version_parser_clone.parse_constraints(&v)?;

                                    return Ok(InputValue::String(bformat!(
                                        "{} {v}",
                                        m.name("name").unwrap_or_default()
                                    )));
                                }

                                // parsing `acme/example`
                                return Ok(InputValue::String(BString::from(
                                    m.name("name").unwrap_or_default(),
                                )));
                            }

                            Err(Exception::new(BString::from("Not a valid selection")).into())
                        },
                    );

                    package = io
                        .ask_and_validate(
                            "Enter package # to add, or the complete package name if it is not listed: ",
                            validator,
                            Some(3),
                            InputValue::from(""),
                        )?
                        .as_string()
                        .map(BString::from)
                        .unwrap_or_default();
                }

                // no constraint yet, determine the best version automatically
                if !package.is_empty() && strpos(&package, " ").is_none() {
                    let validator: Box<dyn Fn(InputValue) -> anyhow::Result<InputValue>> =
                        Box::new(|input_mixed: InputValue| -> anyhow::Result<InputValue> {
                            let input = trim(input_mixed.as_string().unwrap_or_default());
                            if strlen(&input) > 0 {
                                Ok(InputValue::String(input))
                            } else {
                                Ok(InputValue::Bool(false))
                            }
                        });

                    let constraint_mixed = io.ask_and_validate(
                        "Enter the version constraint to require (or leave blank to use the latest version): ",
                        validator,
                        Some(3),
                        InputValue::from(""),
                    )?;

                    let constraint: BString = match &constraint_mixed {
                        InputValue::Bool(false) => {
                            let (_name, c): (BString, BString) = self
                                .find_best_version_and_name_for_package(
                                    io.clone(),
                                    input.clone(),
                                    package.as_ref(),
                                    platform_repo,
                                    preferred_stability,
                                    fixed,
                                )?;

                            io.write_error(bformat!(
                                "Using version <info>{c}</info> for <info>{package}</info>"
                            ));

                            c
                        }
                        InputValue::String(s) => s.clone(),
                        _ => BString::default(),
                    };

                    package = bformat!("{package} {constraint}");
                }

                if !package.is_empty() {
                    requires.push(package.clone());
                    existing_packages.push(explode(" ", &package)[0].clone());
                }
            }
        }

        Ok(requires)
    }

    /// The cooldown to apply while picking a version, or null when it would not block the resulting update
    fn get_cooldown_policy_config(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
    ) -> anyhow::Result<Option<CooldownPolicyConfig>> {
        let config = match self.try_composer(None, None) {
            Some(composer) => composer_full(&composer).get_config().clone(),
            None => std::rc::Rc::new(Factory::create_config(Some(self.get_io()), None)?),
        };

        self.get_blocking_cooldown_policy(&config, Some(input))
    }

    /// Given a package name, this determines the best version to use in the require key.
    ///
    /// This returns a version with the ~ operator prefixed when possible.
    fn find_best_version_and_name_for_package(
        &self,
        io: std::rc::Rc<dyn IOInterface>,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        name: &BStr,
        platform_repo: Option<&PlatformRepositoryHandle>,
        preferred_stability: &BStr,
        fixed: bool,
    ) -> anyhow::Result<(BString, BString)> {
        // handle ignore-platform-reqs flag if present
        let platform_requirement_filter = if input.borrow().has_option("ignore-platform-reqs")
            && input.borrow().has_option("ignore-platform-req")
        {
            self.get_platform_requirement_filter(input.clone())?
        } else {
            PlatformRequirementFilterFactory::ignore_nothing()
        };

        // find the latest version allowed in this repo set
        let repo_set = self.get_repository_set(input.clone(), None)?;
        let cooldown = self.get_cooldown_policy_config(input.clone())?;
        let mut version_selector = match platform_repo {
            Some(handle) => {
                VersionSelector::new(repo_set.clone(), Some(&**handle), cooldown.clone())?
            }
            None => VersionSelector::new(repo_set.clone(), None, cooldown.clone())?,
        };
        let effective_minimum_stability = self.get_minimum_stability(input.clone());

        let package = version_selector.find_best_candidate(
            name,
            None,
            preferred_stability,
            Some(platform_requirement_filter.clone()),
            0,
            Some(io.clone()),
            ShowWarnings::Always,
        )?;

        if package.is_none() {
            // platform packages can not be found in the pool in versions other than the local platform's has
            // so if platform reqs are ignored we just take the user's word for it
            if platform_requirement_filter.is_ignored(name)? {
                return Ok((BString::from(name), BString::from("*")));
            }

            // Check if it is a virtual package provided by others
            let providers = repo_set.borrow().get_providers(name)?;
            if !providers.is_empty() {
                let mut constraint = BString::from("*");
                if input.borrow().is_interactive() {
                    let providers_count = providers.len();

                    let validator: Box<dyn Fn(InputValue) -> anyhow::Result<InputValue>> = Box::new(
                        move |value_mixed: InputValue| -> anyhow::Result<InputValue> {
                            let value = BString::from(value_mixed.as_string().unwrap_or_default());
                            let parser = VersionParser::new();
                            parser.parse_constraints(&value)?;

                            Ok(InputValue::String(value))
                        },
                    );
                    constraint = self
                        .get_io()
                        .ask_and_validate(
                            bformat!("Package \"<info>{name}</info>\" does not exist but is provided by {providers_count} packages. Which version constraint would you like to use? [<info>*</info>] "),
                            validator,
                            Some(3),
                            InputValue::from("*"),
                        )?
                        .as_string()
                        .map(BString::from)
                        .unwrap_or_default();
                }

                return Ok((BString::from(name), constraint));
            }

            // The diagnostics below ask what would match with a constraint relaxed, which the cooldown must not hide
            let mut unfiltered_selector = VersionSelector::new(
                repo_set.clone(),
                platform_repo.map(|handle| &**handle),
                None,
            )?;

            // Check whether the cooldown withheld every version
            if let Some(cooldown) = &cooldown
                && unfiltered_selector
                    .find_best_candidate(
                        name,
                        None,
                        preferred_stability,
                        Some(platform_requirement_filter.clone()),
                        0,
                        None,
                        ShowWarnings::Always,
                    )?
                    .is_some()
            {
                let wait = match version_selector.get_first_clearing_withheld_candidate() {
                    Some(withheld) => bformat!(
                        " (version {} becomes available in {})",
                        withheld.package.get_pretty_version(),
                        cooldown.format_time_until_available(
                            &withheld.release_date,
                            &date_time_immutable_now(),
                            false
                        )
                    ),
                    None => BString::default(),
                };

                return Err(InvalidArgumentException::new(bformat!(
                    "All versions of package {name} are still in the cooldown period configured in \"policy.cooldown\"{wait}. {}",
                    PolicyRemovalReason::COOLDOWN_REMEDY
                ))
                .into());
            }

            // Check whether the package requirements were the problem
            let is_ignore_all = platform_requirement_filter
                .as_ref()
                .as_any()
                .downcast_ref::<IgnoreAllPlatformRequirementFilter>()
                .is_some();
            if !is_ignore_all {
                let candidate = unfiltered_selector.find_best_candidate(
                    name,
                    None,
                    preferred_stability,
                    Some(PlatformRequirementFilterFactory::ignore_all()),
                    0,
                    None,
                    ShowWarnings::Always,
                )?;
                if let Some(candidate) = candidate {
                    return Err(InvalidArgumentException::new(bformat!("Package {name} has requirements incompatible with your PHP version, PHP extensions and Composer version{}", self.get_platform_exception_details(
                            candidate,
                            platform_repo,
                        )?))
                    .into());
                }
            }
            // Check whether the minimum stability was the problem but the package exists
            let package_at_unacceptable = unfiltered_selector.find_best_candidate(
                name,
                None,
                preferred_stability,
                Some(platform_requirement_filter.clone()),
                RepositorySet::ALLOW_UNACCEPTABLE_STABILITIES,
                None,
                ShowWarnings::Always,
            )?;
            if let Some(package) = package_at_unacceptable {
                // we must first verify if a valid package would be found in a lower priority repository
                let all_repos_package = unfiltered_selector.find_best_candidate(
                    name,
                    None,
                    preferred_stability,
                    Some(platform_requirement_filter.clone()),
                    RepositorySet::ALLOW_SHADOWED_REPOSITORIES,
                    None,
                    ShowWarnings::Always,
                )?;
                if let Some(all_repos_package) = all_repos_package {
                    return Err(InvalidArgumentException::new(bformat!("Package {name} exists in {} and {} which has a higher repository priority. The packages from the higher priority repository do not match your minimum-stability and are therefore not installable. That repository is canonical so the lower priority repo's packages are not installable. See https://getcomposer.org/repoprio for details and assistance.", all_repos_package
                            .get_repository()
                            .map(|r| r.get_repo_name())
                            .transpose()?
                            .unwrap_or_default(), package
                            .get_repository()
                            .map(|r| r.get_repo_name())
                            .transpose()?
                            .unwrap_or_default()))
                    .into());
                }

                return Err(InvalidArgumentException::new(bformat!("Could not find a version of package {name} matching your minimum-stability ({effective_minimum_stability}). Require it with an explicit version constraint allowing its desired stability."))
                .into());
            }
            // Check whether the PHP version was the problem for all versions
            if !is_ignore_all {
                let candidate = unfiltered_selector.find_best_candidate(
                    name,
                    None,
                    preferred_stability,
                    Some(PlatformRequirementFilterFactory::ignore_all()),
                    RepositorySet::ALLOW_UNACCEPTABLE_STABILITIES,
                    None,
                    ShowWarnings::Always,
                )?;
                if let Some(candidate) = candidate {
                    let mut additional = BString::default();
                    let no_match = unfiltered_selector.find_best_candidate(
                        name,
                        None,
                        preferred_stability,
                        Some(PlatformRequirementFilterFactory::ignore_all()),
                        0,
                        None,
                        ShowWarnings::Always,
                    )?;
                    if no_match.is_none() {
                        additional = bformat!("{PHP_EOL}{PHP_EOL}Additionally, the package was only found with a stability of \"{}\" while your minimum stability is \"{effective_minimum_stability}\".", candidate.get_stability())
                        .to_owned();
                    }

                    return Err(InvalidArgumentException::new(bformat!("Could not find package {name} in any version matching your PHP version, PHP extensions and Composer version{}{additional}", self.get_platform_exception_details(
                            candidate,
                            platform_repo,
                        )?))
                    .into());
                }
            }

            // Check for similar names/typos
            let similar = self.find_similar(name)?;
            if !similar.is_empty() {
                if in_array_strict(
                    BString::from(name),
                    &similar
                        .iter()
                        .map(|s| PhpMixed::string(s.clone()))
                        .collect::<Vec<_>>(),
                ) {
                    return Err(InvalidArgumentException::new(bformat!("Could not find package {name}. It was however found via repository search, which indicates a consistency issue with the repository."))
                    .into());
                }

                if input.borrow().is_interactive() {
                    let result_mixed = io.select(
                        bformat!("<error>Could not find package {name}.</error>\nPick one of these or leave empty to abort:"),
                        similar
                            .iter()
                            .enumerate()
                            .map(|(index, similar)| (index.to_php_string(), similar.clone()))
                            .collect(),
                        InputValue::Bool(false),
                        Some(1),
                        "No package named \"%s\" is installed.",
                        false,
                    )?;
                    if let Some(idx_str) = result_mixed.as_string()
                        && let Some(idx) =
                            utf8_text(idx_str).and_then(|text| text.parse::<usize>().ok())
                        && let Some(selected) = similar.get(idx)
                    {
                        return self.find_best_version_and_name_for_package(
                            io.clone(),
                            input,
                            selected.as_ref(),
                            platform_repo,
                            preferred_stability,
                            fixed,
                        );
                    }
                }

                return Err(InvalidArgumentException::new(bformat!(
                    "Could not find package {name}.\n\nDid you mean {}?\n    {}",
                    if similar.len() > 1 {
                        "one of these"
                    } else {
                        "this"
                    },
                    implode("\n    ", &similar)
                ))
                .into());
            }

            return Err(InvalidArgumentException::new(bformat!("Could not find a matching version of package {name}. Check the package spelling, your version constraint and that the package is available in a stability which matches your minimum-stability ({effective_minimum_stability})."))
            .into());
        }

        let package = package.unwrap();
        Ok((
            package.get_pretty_name(),
            if fixed {
                package.get_pretty_version()
            } else {
                version_selector.find_recommended_require_version(package)?
            },
        ))
    }

    fn find_similar(&self, package: &BStr) -> anyhow::Result<Vec<BString>> {
        let results: Vec<SearchResult> = match (|| -> anyhow::Result<Vec<SearchResult>> {
            if self.get_repos_mut().is_none() {
                return Err(LogicException::new(BString::from(
                    "findSimilar was called before $this->repos was initialized",
                ))
                .into());
            }
            self.get_repos_mut()
                .as_ref()
                .unwrap()
                .search(BString::from(package), 0, None)
        })() {
            Ok(r) => r,
            Err(e) => {
                // PHP: if ($e instanceof \LogicException) throw $e;
                if e.is_instanceof::<LogicException>() {
                    return Err(e);
                }

                // ignore search errors
                return Ok(vec![]);
            }
        };
        let mut similar_packages: IndexMap<BString, i64> = IndexMap::new();

        let composer_for_installed = self.require_composer(None, None)?;
        let repository_manager = composer_for_installed.get_repository_manager().clone();
        let installed_repo = repository_manager.get_local_repository();

        for result in &results {
            if installed_repo
                .find_package(
                    result.name.as_bstr(),
                    FindPackageConstraint::String(BString::from("*")),
                )?
                .is_some()
            {
                // Ignore installed package
                continue;
            }
            similar_packages.insert(result.name.clone(), levenshtein(package, &result.name));
        }
        asort(&mut similar_packages);

        Ok(array_keys(&array_slice(&similar_packages, 0, Some(5))))
    }

    fn get_platform_exception_details(
        &self,
        candidate: PackageInterfaceHandle,
        platform_repo: Option<&PlatformRepositoryHandle>,
    ) -> anyhow::Result<BString> {
        let mut details: Vec<BString> = vec![];
        let platform_repo = match platform_repo {
            None => return Ok(BString::default()),
            Some(p) => p,
        };

        for link in candidate.get_requires().values() {
            if !PlatformRepository::is_platform_package(link.get_target()) {
                continue;
            }
            let platform_pkg = platform_repo.find_package(
                link.get_target().as_bstr(),
                FindPackageConstraint::String(BString::from("*")),
            )?;
            let platform_pkg = match platform_pkg {
                None => {
                    if platform_repo.is_platform_package_disabled(link.get_target().as_bstr()) {
                        details.push(bformat!("{} {} requires {} {} but it is disabled by your platform config. Enable it again with \"shirabe config platform.{} --unset\".", candidate.get_pretty_name(), candidate.get_pretty_version(), link.get_target(), link.get_pretty_constraint()?, link.get_target()));
                    } else {
                        details.push(bformat!(
                            "{} {} requires {} {} but it is not present.",
                            candidate.get_pretty_name(),
                            candidate.get_pretty_version(),
                            link.get_target(),
                            link.get_pretty_constraint()?
                        ));
                    }
                    continue;
                }
                Some(p) => p,
            };
            if !link
                .get_constraint()
                .matches(&shirabe_semver::constraint::AnyConstraint::Simple(
                    shirabe_semver::constraint::SimpleConstraint::new(
                        "==",
                        platform_pkg.get_version(),
                        None,
                    ),
                ))
            {
                let mut platform_pkg_version = platform_pkg.get_pretty_version().to_owned();
                let platform_extra = platform_pkg.get_extra();
                let has_config_platform = platform_extra.contains_key(B("config.platform"));
                let is_complete = platform_pkg.as_complete().is_some();
                if has_config_platform && is_complete {
                    platform_pkg_version = bformat!(
                        "{platform_pkg_version} ({})",
                        platform_pkg
                            .as_complete()
                            .unwrap()
                            .get_description()
                            .unwrap_or_default()
                    );
                }
                details.push(bformat!("{} {} requires {} {} which does not match your installed version {platform_pkg_version}.", candidate.get_pretty_name(), candidate.get_pretty_version(), link.get_target(), link.get_pretty_constraint()?));
            }
        }

        if details.is_empty() {
            return Ok(BString::default());
        }

        Ok(bformat!(
            ":{PHP_EOL}  - {}",
            implode(bformat!("{PHP_EOL}  - "), &details)
        )
        .to_owned())
    }
}
