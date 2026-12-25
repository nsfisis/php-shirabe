//! ref: composer/src/Composer/Command/UpdateCommand.php sha1:f784ae8112b83e498fb439aab6a585808818d813

use crate::advisory::Auditor;
use crate::command::{
    BaseCommand, BaseCommandData, BumpCommand, CompletionTrait, FAILURE, base_command_complete,
    base_command_initialize,
};
use crate::composer::{PartialComposerHandle, composer_full};
use crate::config::BumpAfterUpdate;
use crate::console::input::{InputArgument, InputOption, SuggestedValues};
use crate::delegate_base_command_trait_impls_to_inner;
use crate::dependency_resolver::UpdateAllowTransitiveDeps;
use crate::dependency_resolver::operation::AnyOperation;
use crate::installer::Installer;
use crate::io::{ConsoleIO, IOInterface, IOInterfaceWrite};
use crate::package::loader::RootPackageLoader;
use crate::package::version::{ShowWarnings, VersionParser, VersionSelector};
use crate::package::{PackageInterfaceHandle, base_package};
use crate::plugin::{CommandEvent, PluginEvents};
use crate::repository::{
    CanonicalPackagesTrait, CompositeRepository, PlatformRepository, RepositoryInterfaceHandle,
    RepositorySet, RootAliasInput,
};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, RuntimeException, array_filter, array_intersect,
    array_merge_map, array_search_in_vec, bformat, impl_php_class, php_regex, preg_is_match,
    preg_match, preg_replace, strtolower,
};
use shirabe_semver::Intervals;
use shirabe_semver::constraint::MultiConstraint;
use shirabe_symfony_console::command::Command;
use shirabe_symfony_console::formatter::OutputFormatter;
use shirabe_symfony_console::helper::{Cell, Table};
use shirabe_symfony_console::input::{InputInterface, InputInterfaceByName, InputValue};
use shirabe_symfony_console::output::OutputInterface;

#[derive(Debug)]
pub struct UpdateCommand {
    base_command_data: BaseCommandData,
}

impl_php_class!(UpdateCommand, r"Composer\Command\UpdateCommand");

impl Default for UpdateCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateCommand {
    pub fn new() -> Self {
        let command = UpdateCommand {
            base_command_data: BaseCommandData::new(None),
        };
        command
            .configure()
            .expect("UpdateCommand::configure uses static, valid metadata");
        command
    }

    fn get_packages_interactively(
        &self,
        io: std::rc::Rc<dyn IOInterface>,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        composer: &PartialComposerHandle,
        packages: Vec<BString>,
    ) -> anyhow::Result<Vec<BString>> {
        if !input.borrow().is_interactive() {
            return Err(InvalidArgumentException::new(BString::from(
                "--interactive cannot be used in non-interactive terminals.",
            ))
            .into());
        }

        let composer_ref = composer_full(composer);
        let platform_req_filter = self.get_platform_requirement_filter(input);
        let stability_flags = composer_ref.get_package().get_stability_flags();
        let requires = array_merge_map(
            (*composer_ref.get_package().get_requires()).clone(),
            (*composer_ref.get_package().get_dev_requires()).clone(),
        );

        let filter: Option<BString> = if !packages.is_empty() {
            Some(base_package::package_names_to_regexp(
                &packages,
                BStr::new("%s"),
            ))
        } else {
            None
        };

        io.write_error("<info>Loading packages that can be updated...</info>");
        let mut autocompleter_values: IndexMap<BString, BString> = IndexMap::new();
        let installed_packages: Vec<PackageInterfaceHandle> =
            if composer_ref.get_locker().is_locked() {
                let locked_repo = composer_ref.get_locker().get_locked_repository(true)?;
                locked_repo.get_canonical_packages()?
            } else {
                composer_ref
                    .get_repository_manager()
                    .get_local_repository()
                    .get_packages()?
            };
        let mut version_selector = self.create_version_selector(composer)?;
        for package in &installed_packages {
            if let Some(filter) = &filter
                && !preg_is_match(filter, package.get_name())
            {
                continue;
            }
            let current_version = package.get_pretty_version();
            let constraint = requires
                .get(&package.get_name())
                .map(|link| link.get_pretty_constraint())
                .transpose()?;
            let stability = match stability_flags.get(&package.get_name()) {
                Some(flag) => base_package::STABILITIES
                    .iter()
                    .find(|&(_, v)| v == flag)
                    .map(|(k, _)| BString::from(*k))
                    .unwrap_or_default(),
                None => composer_ref.get_package().get_minimum_stability(),
            };
            let latest_version = version_selector.find_best_candidate(
                bstr::BStr::new(&package.get_name()),
                constraint,
                bstr::BStr::new(&stability),
                None,
                0,
                None,
                ShowWarnings::Always,
            )?;
            let _ = &platform_req_filter;
            if let Some(latest) = latest_version
                && (package.get_version() != latest.get_version() || latest.is_dev())
            {
                autocompleter_values.insert(
                    package.get_name(),
                    bformat!(
                        "<comment>{current_version}</comment> => <comment>{}</comment>",
                        latest.get_pretty_version()
                    ),
                );
            }
        }
        if installed_packages.is_empty() {
            for (req, _constraint) in requires.iter() {
                if PlatformRepository::is_platform_package(req) {
                    continue;
                }
                autocompleter_values.insert(BString::from(req.as_bstr()), BString::default());
            }
        }

        if autocompleter_values.is_empty() {
            return Err(RuntimeException::new(BString::from(
                "Could not find any package with new versions available",
            ))
            .into());
        }

        let select_result = io.select(
            "Select packages: (Select more than one value separated by comma) ",
            autocompleter_values,
            InputValue::Bool(false),
            Some(1),
            "No package named \"%s\" is installed.",
            true,
        )?;
        let InputValue::Array(packages) = select_result else {
            panic!("a multiselect answer is a list, not {:?}", select_result);
        };

        let mut table = Table::new(output);
        table.set_headers(vec!["Selected packages".into()]);
        for package in &packages {
            table.add_row(
                vec![Cell::from(OutputFormatter::escape(ConsoleIO::sanitize(
                    package, true,
                ))?)]
                .into(),
            );
        }
        table.render()?;

        if io.ask_confirmation(
            bformat!("Would you like to continue and update the above package{} [<comment>yes</comment>]? ", if 1 == packages.len() { "" } else { "s" }),
            true,
        )? {
            return Ok(packages);
        }

        Err(RuntimeException::new(BString::from("Installation aborted.")).into())
    }

    fn create_version_selector(
        &self,
        composer: &PartialComposerHandle,
    ) -> anyhow::Result<VersionSelector> {
        let composer = composer_full(composer);
        let root_aliases: Vec<RootAliasInput> = composer
            .get_package()
            .get_aliases()
            .iter()
            .map(|alias| RootAliasInput {
                package: alias.get(bstr::B("package")).cloned().unwrap_or_default(),
                version: alias.get(bstr::B("version")).cloned().unwrap_or_default(),
                alias: alias.get(bstr::B("alias")).cloned().unwrap_or_default(),
                alias_normalized: alias
                    .get(bstr::B("alias_normalized"))
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect();
        let mut repository_set = RepositorySet::new(
            composer.get_package().get_minimum_stability(),
            std::rc::Rc::unwrap_or_clone(composer.get_package().get_stability_flags()),
            root_aliases,
            std::rc::Rc::unwrap_or_clone(composer.get_package().get_references()),
            IndexMap::new(),
            IndexMap::new(),
        );
        let repositories: Vec<RepositoryInterfaceHandle> = composer
            .get_repository_manager()
            .get_repositories()
            .iter()
            .filter(|repository| !repository.is::<PlatformRepository>())
            .cloned()
            .collect();
        repository_set.add_repository(RepositoryInterfaceHandle::new(CompositeRepository::new(
            repositories,
        )))?;

        VersionSelector::new(
            std::rc::Rc::new(std::cell::RefCell::new(repository_set)),
            None,
            None,
        )
    }
}

#[async_trait::async_trait(?Send)]
impl Command for UpdateCommand {
    fn configure(&self) -> anyhow::Result<()> {
        self.set_name("update".into())?;
        self.set_aliases(vec!["u".into(), "upgrade".into()])?;
        self.set_description("Updates your dependencies to the latest version according to composer.json, and updates the composer.lock file".into());
        self.set_definition(&[
            InputArgument::with_suggested_values("packages", Some(InputArgument::IS_ARRAY | InputArgument::OPTIONAL), "Packages that should be updated, if not provided all packages are.", None, self.suggest_installed_package(false, false)).unwrap().into(),
            InputOption::new("with", None, Some(InputOption::VALUE_IS_ARRAY | InputOption::VALUE_REQUIRED), "Temporary version constraint to add, e.g. foo/bar:1.0.0 or foo/bar=1.0.0", None).unwrap().into(),
            InputOption::new("prefer-source", None, Some(InputOption::VALUE_NONE), "Forces installation from package sources when possible, including VCS information.", None).unwrap().into(),
            InputOption::new("prefer-dist", None, Some(InputOption::VALUE_NONE), "Forces installation from package dist (default behavior).", None).unwrap().into(),
            InputOption::with_suggested_values("prefer-install", None, Some(InputOption::VALUE_REQUIRED), "Forces installation from package dist|source|auto (auto chooses source for dev versions, dist for the rest).", None, self.suggest_prefer_install()).unwrap().into(),
            InputOption::new("dry-run", None, Some(InputOption::VALUE_NONE), "Outputs the operations but will not execute anything (implicitly enables --verbose).", None).unwrap().into(),
            InputOption::new("dev", None, Some(InputOption::VALUE_NONE), "DEPRECATED: Enables installation of require-dev packages (enabled by default, only present for BC).", None).unwrap().into(),
            InputOption::new("no-dev", None, Some(InputOption::VALUE_NONE), "Disables installation of require-dev packages.", None).unwrap().into(),
            InputOption::new("lock", None, Some(InputOption::VALUE_NONE), "Overwrites the lock file hash to suppress warning about the lock file being out of date without updating package versions. Package metadata like mirrors and URLs are updated if they changed.", None).unwrap().into(),
            InputOption::new("no-install", None, Some(InputOption::VALUE_NONE), "Skip the install step after updating the composer.lock file.", None).unwrap().into(),
            InputOption::new("no-audit", None, Some(InputOption::VALUE_NONE), "Skip the audit step after updating the composer.lock file (can also be set via the COMPOSER_NO_AUDIT=1 env var).", None).unwrap().into(),
            InputOption::with_suggested_values("audit-format", None, Some(InputOption::VALUE_REQUIRED), "Audit output format. Must be \"table\", \"plain\", \"json\", or \"summary\".", Some(InputValue::from(Auditor::FORMAT_SUMMARY)), SuggestedValues::List(Auditor::FORMATS.iter().map(|s| (*s).to_owned()).collect())).unwrap().into(),
            InputOption::new("no-security-blocking", None, Some(InputOption::VALUE_NONE), "DEPRECATED: use --no-blocking instead. Allows installing packages with security advisories, that are abandoned or that are still in the cooldown period (can also be set via the COMPOSER_NO_SECURITY_BLOCKING=1 env var).", None).unwrap().into(),
            InputOption::new("no-blocking", None, Some(InputOption::VALUE_NONE), "Disables all policy blocking during this command, including the cooldown period (can also be set via the COMPOSER_NO_BLOCKING=1 env var).", None).unwrap().into(),
            InputOption::new("no-cooldown", None, Some(InputOption::VALUE_NONE), "Disables the cooldown policy blocking during this command, other policies still apply.", None).unwrap().into(),
            InputOption::new("no-autoloader", None, Some(InputOption::VALUE_NONE), "Skips autoloader generation", None).unwrap().into(),
            InputOption::new("no-suggest", None, Some(InputOption::VALUE_NONE), "DEPRECATED: This flag does not exist anymore.", None).unwrap().into(),
            InputOption::new("no-progress", None, Some(InputOption::VALUE_NONE), "Do not output download progress.", None).unwrap().into(),
            InputOption::new("with-dependencies", Some("w".into()), Some(InputOption::VALUE_NONE), "Update also dependencies of packages in the argument list, except those which are root requirements (can also be set via the COMPOSER_WITH_DEPENDENCIES=1 env var).", None).unwrap().into(),
            InputOption::new("with-all-dependencies", Some("W".into()), Some(InputOption::VALUE_NONE), "Update also dependencies of packages in the argument list, including those which are root requirements (can also be set via the COMPOSER_WITH_ALL_DEPENDENCIES=1 env var).", None).unwrap().into(),
            InputOption::new("verbose", Some("v|vv|vvv".into()), Some(InputOption::VALUE_NONE), "Shows more details including new commits pulled in when updating packages.", None).unwrap().into(),
            InputOption::new("optimize-autoloader", Some("o".into()), Some(InputOption::VALUE_NONE), "Optimize autoloader during autoloader dump.", None).unwrap().into(),
            InputOption::new("classmap-authoritative", Some("a".into()), Some(InputOption::VALUE_NONE), "Autoload classes from the classmap only. Implicitly enables `--optimize-autoloader`.", None).unwrap().into(),
            InputOption::new("strict-psr-autoloader", None, Some(InputOption::VALUE_NONE), "Return a failed status code (6) if PSR-4 or PSR-0 mapping errors are present. Requires --optimize-autoloader or --classmap-authoritative to work.", None).unwrap().into(),
            InputOption::new("apcu-autoloader", None, Some(InputOption::VALUE_NONE), "Use APCu to cache found/not-found classes.", None).unwrap().into(),
            InputOption::new("apcu-autoloader-prefix", None, Some(InputOption::VALUE_REQUIRED), "Use a custom prefix for the APCu autoloader cache. Implicitly enables --apcu-autoloader", None).unwrap().into(),
            InputOption::new("ignore-platform-req", None, Some(InputOption::VALUE_REQUIRED | InputOption::VALUE_IS_ARRAY), "Ignore a specific platform requirement (php & ext- packages).", None).unwrap().into(),
            InputOption::new("ignore-platform-reqs", None, Some(InputOption::VALUE_NONE), "Ignore all platform requirements (php & ext- packages).", None).unwrap().into(),
            InputOption::new("prefer-stable", None, Some(InputOption::VALUE_NONE), "Prefer stable versions of dependencies (can also be set via the COMPOSER_PREFER_STABLE=1 env var).", None).unwrap().into(),
            InputOption::new("prefer-lowest", None, Some(InputOption::VALUE_NONE), "Prefer lowest versions of dependencies (can also be set via the COMPOSER_PREFER_LOWEST=1 env var).", None).unwrap().into(),
            InputOption::new("minimal-changes", Some("m".into()), Some(InputOption::VALUE_NONE), "Only perform absolutely necessary changes to dependencies. If packages cannot be kept at their currently locked version they are updated. For partial updates the allow-listed packages are always updated fully. (can also be set via the COMPOSER_MINIMAL_CHANGES=1 env var).", None).unwrap().into(),
            InputOption::new("patch-only", None, Some(InputOption::VALUE_NONE), "Only allow patch version updates for currently installed dependencies.", None).unwrap().into(),
            InputOption::new("interactive", Some("i".into()), Some(InputOption::VALUE_NONE), "Interactive interface with autocompletion to select the packages to update.", None).unwrap().into(),
            InputOption::new("root-reqs", None, Some(InputOption::VALUE_NONE), "Restricts the update to your first degree dependencies.", None).unwrap().into(),
            InputOption::with_suggested_values("bump-after-update", None, Some(InputOption::VALUE_OPTIONAL), "Runs bump after performing the update.", Some(InputValue::Bool(false)), SuggestedValues::List(vec![BString::from("dev"), BString::from("no-dev"), BString::from("all")])).unwrap().into(),
        ]);
        self.set_help(
            "The <info>update</info> command reads the composer.json file from the\n\
            current directory, processes it, and updates, removes or installs all the\n\
            dependencies.\n\n\
            <info>shirabe update</info>\n\n\
            To limit the update operation to a few packages, you can list the package(s)\n\
            you want to update as such:\n\n\
            <info>shirabe update vendor/package1 foo/mypackage [...]</info>\n\n\
            You may also use an asterisk (*) pattern to limit the update operation to package(s)\n\
            from a specific vendor:\n\n\
            <info>shirabe update vendor/package1 foo/* [...]</info>\n\n\
            To run an update with more restrictive constraints you can use:\n\n\
            <info>shirabe update --with vendor/package:1.0.*</info>\n\n\
            To run a partial update with more restrictive constraints you can use the shorthand:\n\n\
            <info>shirabe update vendor/package:1.0.*</info>\n\n\
            To select packages names interactively with auto-completion use <info>-i</info>.\n\n\
            Read more at https://getcomposer.org/doc/03-cli.md#update--u--upgrade\n".into(),
        );
        Ok(())
    }

    async fn execute(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<i64> {
        let io = self.get_io().clone();
        if input.borrow().get_option("dev")?.as_bool().unwrap_or(false) {
            io.write_error("<warning>You are using the deprecated option \"--dev\". It has no effect and will break in Composer 3.</warning>");
        }
        if input
            .borrow()
            .get_option("no-suggest")?
            .as_bool()
            .unwrap_or(false)
        {
            io.write_error("<warning>You are using the deprecated option \"--no-suggest\". It has no effect and will break in Composer 3.</warning>");
        }

        let composer_handle = self.require_composer(None, None)?;
        let composer = composer_full(&composer_handle);

        // Composer warns here that it runs slower without the curl extension. Shirabe does not use
        // curl for its own downloads, so there is nothing to warn about.

        let mut packages: Vec<BString> = input
            .borrow()
            .get_argument("packages")?
            .as_array()
            .map(<[BString]>::to_vec)
            .unwrap_or_default();
        let mut reqs: IndexMap<BString, BString> = self.format_requirements(
            input
                .borrow()
                .get_option("with")?
                .as_array()
                .map(<[BString]>::to_vec)
                .unwrap_or_default(),
        )?;

        // extract --with shorthands from the allowlist
        if !packages.is_empty() {
            let allowlist_packages_with_requirements: Vec<BString> =
                array_filter(&packages, |pkg: &BString| -> bool {
                    preg_is_match(php_regex!(r"{\S+[ =:]\S+}"), pkg)
                });
            for (package, constraint) in
                self.format_requirements(allowlist_packages_with_requirements.clone())?
            {
                reqs.insert(package, constraint);
            }

            // replace the foo/bar:req by foo/bar in the allowlist
            for package in &allowlist_packages_with_requirements {
                let package_name = preg_replace(php_regex!(r"{^([^ =:]+)[ =:].*$}"), "$1", package);
                if let Some(idx) = array_search_in_vec(package, &packages) {
                    packages[idx] = package_name;
                }
            }
        }

        let root_package = composer.get_package();
        root_package.set_references(RootPackageLoader::extract_references(
            &reqs,
            std::rc::Rc::unwrap_or_clone(root_package.get_references()),
        ));
        root_package.set_stability_flags(RootPackageLoader::extract_stability_flags(
            &reqs,
            root_package.get_minimum_stability().as_bstr(),
            std::rc::Rc::unwrap_or_clone(root_package.get_stability_flags()),
        ));

        let parser = VersionParser::new();
        let mut temporary_constraints: IndexMap<BString, _> = IndexMap::new();
        let root_requirements = array_merge_map(
            (*root_package.get_requires()).clone(),
            (*root_package.get_dev_requires()).clone(),
        );
        for (package, constraint) in reqs.iter() {
            let package = strtolower(package);
            let parsed_constraint = parser.parse_constraints(constraint)?;

            // handling wildcard packages will only work for root requirements, not for transient dependencies
            if package.contains_str("*") {
                let package_filter_regex = base_package::package_name_to_regexp(&package);
                for (root_requirement_package_name, root_requirement) in &root_requirements {
                    if !preg_is_match(&package_filter_regex, root_requirement_package_name) {
                        continue;
                    }

                    temporary_constraints.insert(
                        root_requirement_package_name.clone(),
                        parsed_constraint.clone(),
                    );
                    if !Intervals::have_intersections(
                        &parsed_constraint,
                        root_requirement.get_constraint(),
                    )? {
                        io.write_error(bformat!("<error>The temporary constraint \"{constraint}\" for \"{package}\" matching \"{root_requirement_package_name}\" must be a subset of the constraint in your composer.json ({})</error>", root_requirement.get_pretty_constraint()?));

                        return Ok(FAILURE);
                    }
                }
            } else {
                temporary_constraints.insert(package.clone(), parsed_constraint.clone());
                if let Some(root_req) = root_requirements.get(&package)
                    && !Intervals::have_intersections(
                        &parsed_constraint,
                        root_req.get_constraint(),
                    )?
                {
                    io.write_error(bformat!("<error>The temporary constraint \"{constraint}\" for \"{package}\" must be a subset of the constraint in your composer.json ({})</error>", root_req.get_pretty_constraint()?));
                    io.write(bformat!("<info>Run `shirabe require {package}` or `shirabe require {package}:{constraint}` instead to replace the constraint</info>"));

                    return Ok(FAILURE);
                }
            }
        }

        if input
            .borrow()
            .get_option("patch-only")?
            .as_bool()
            .unwrap_or(false)
        {
            if !composer.get_locker().is_locked() {
                return Err(InvalidArgumentException::new(BString::from(
                    "patch-only can only be used with a lock file present",
                ))
                .into());
            }
            for package in composer
                .get_locker()
                .get_locked_repository(true)?
                .get_canonical_packages()?
            {
                if package.is_dev() {
                    continue;
                }
                let version = package.get_version();
                let matches = preg_match(php_regex!(r"{^(\d+\.\d+\.\d+)}"), &version);
                let Some(matches) = matches else {
                    continue;
                };
                let constraint = parser
                    .parse_constraints(bformat!("~{}", matches.get(1).unwrap_or_default()))?;
                if let Some(existing) = temporary_constraints.get(&package.get_name()) {
                    temporary_constraints.insert(
                        package.get_name(),
                        MultiConstraint::create(vec![existing.clone(), constraint], true, None)?,
                    );
                } else {
                    temporary_constraints.insert(package.get_name(), constraint);
                }
            }
        }

        if input
            .borrow()
            .get_option("interactive")?
            .as_bool()
            .unwrap_or(false)
        {
            packages = self.get_packages_interactively(
                io.clone(),
                input.clone(),
                output.clone(),
                &composer_handle,
                packages,
            )?;
        }

        if input
            .borrow()
            .get_option("root-reqs")?
            .as_bool()
            .unwrap_or(false)
        {
            let mut requires: Vec<BString> = root_package.get_requires().keys().cloned().collect();
            if !input
                .borrow()
                .get_option("no-dev")?
                .as_bool()
                .unwrap_or(false)
            {
                requires.extend(root_package.get_dev_requires().keys().cloned());
            }

            if !packages.is_empty() {
                packages = array_intersect(&packages, &requires);
            } else {
                packages = requires;
            }
        }

        // the arguments lock/nothing/mirrors are not package names but trigger a mirror update instead
        // they are further mutually exclusive with listing actual package names
        let filtered_packages: Vec<BString> =
            array_filter(&packages, |package: &BString| -> bool {
                package != "lock" && package != "nothing" && package != "mirrors"
            });
        let update_mirrors = input
            .borrow()
            .get_option("lock")?
            .as_bool()
            .unwrap_or(false)
            || filtered_packages.len() != packages.len();
        packages = filtered_packages;

        if update_mirrors && !packages.is_empty() {
            io.write_error("<error>You cannot simultaneously update only a selection of packages and regenerate the lock file metadata.</error>");

            return Ok(-1);
        }

        let command_event =
            CommandEvent::new(PluginEvents::COMMAND, "update", input.clone(), output);
        let command_event_name = command_event.get_name().to_owned();
        composer.get_event_dispatcher().dispatch(
            Some(command_event_name.as_ref()),
            Some(std::rc::Rc::new(command_event)),
        )?;

        composer.get_installation_manager().set_output_progress(
            !input
                .borrow()
                .get_option("no-progress")?
                .as_bool()
                .unwrap_or(false),
        );

        let mut install = Installer::create(io.clone(), &composer_handle);

        let config = composer.get_config();
        let (prefer_source, prefer_dist) =
            self.get_preferred_install_options(&config, input.clone(), false)?;

        let optimize = input
            .borrow()
            .get_option("optimize-autoloader")?
            .as_bool()
            .unwrap_or(false)
            || config.get_truthy("optimize-autoloader")?;
        let authoritative = input
            .borrow()
            .get_option("classmap-authoritative")?
            .as_bool()
            .unwrap_or(false)
            || config.get_truthy("classmap-authoritative")?;
        let strict_psr_autoloader = input
            .borrow()
            .get_option("strict-psr-autoloader")?
            .as_bool()
            .unwrap_or(false)
            || config.get_bool("strict-psr-autoloader");
        let apcu_prefix: Option<BString> = input
            .borrow()
            .get_option("apcu-autoloader-prefix")?
            .as_string()
            .map(BStr::to_owned);
        let apcu = apcu_prefix.is_some()
            || input
                .borrow()
                .get_option("apcu-autoloader")?
                .as_bool()
                .unwrap_or(false)
            || config.get_truthy("apcu-autoloader")?;
        let minimal_changes = input
            .borrow()
            .get_option("minimal-changes")?
            .as_bool()
            .unwrap_or(false)
            || config.get_truthy("update-with-minimal-changes")?;

        if strict_psr_autoloader && !optimize && !authoritative {
            return Err(InvalidArgumentException::new(BString::from(
                "--strict-psr-autoloader mode only works with optimized autoloader, use --optimize-autoloader or --classmap-authoritative if you want a strict return value.",
            ))
            .into());
        }

        let mut update_allow_transitive_dependencies = UpdateAllowTransitiveDeps::UpdateOnlyListed;
        if input
            .borrow()
            .get_option("with-all-dependencies")?
            .as_bool()
            .unwrap_or(false)
        {
            update_allow_transitive_dependencies =
                UpdateAllowTransitiveDeps::UpdateListedWithTransitiveDeps;
        } else if input
            .borrow()
            .get_option("with-dependencies")?
            .as_bool()
            .unwrap_or(false)
        {
            update_allow_transitive_dependencies =
                UpdateAllowTransitiveDeps::UpdateListedWithTransitiveDepsNoRootRequire;
        }

        install
            .set_dry_run(
                input
                    .borrow()
                    .get_option("dry-run")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_verbose(
                input
                    .borrow()
                    .get_option("verbose")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_prefer_source(prefer_source)
            .set_prefer_dist(prefer_dist)
            .set_dev_mode(
                !input
                    .borrow()
                    .get_option("no-dev")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_dump_autoloader(
                !input
                    .borrow()
                    .get_option("no-autoloader")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_optimize_autoloader(optimize)
            .set_class_map_authoritative(authoritative)
            .set_strict_psr_autoloader(strict_psr_autoloader)
            .set_apcu_autoloader(apcu, apcu_prefix)
            .set_update(true)
            .set_install(
                !input
                    .borrow()
                    .get_option("no-install")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_update_mirrors(update_mirrors)
            .set_update_allow_list(packages.clone())
            .set_update_allow_transitive_dependencies(update_allow_transitive_dependencies)?
            .set_platform_requirement_filter(self.get_platform_requirement_filter(input.clone())?)
            .set_prefer_stable(
                input
                    .borrow()
                    .get_option("prefer-stable")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_prefer_lowest(
                input
                    .borrow()
                    .get_option("prefer-lowest")?
                    .as_bool()
                    .unwrap_or(false),
            )
            .set_temporary_constraints(temporary_constraints)
            .set_policy_config(
                self.create_policy_config(&composer.get_config(), Some(input.clone()))?,
            )
            .set_audit_config(self.create_audit_config(input.clone())?)
            .set_minimal_update(minimal_changes);

        if input
            .borrow()
            .get_option("no-plugins")?
            .as_bool()
            .unwrap_or(false)
        {
            install.disable_plugins();
        }

        let mut result = install.run().await?;

        if result == 0
            && !input
                .borrow()
                .get_option("lock")?
                .as_bool()
                .unwrap_or(false)
        {
            let bump_after_update_option: PhpMixed =
                input.borrow().get_option("bump-after-update")?.into();
            // PHP: false === $bumpAfterUpdate (strict)
            let bump_after_update = if matches!(bump_after_update_option, PhpMixed::Bool(false)) {
                composer.get_config().get_bump_after_update()?
            } else {
                BumpAfterUpdate::from_value(&bump_after_update_option)
            };

            if bump_after_update != BumpAfterUpdate::Disabled {
                let mut updated_packages: Vec<BString> = vec![];
                let lock_transaction = install.get_lock_transaction();
                if let Some(lock_transaction) = lock_transaction {
                    for operation in lock_transaction.get_operations() {
                        if let AnyOperation::Install(operation) = &**operation {
                            updated_packages.push(operation.get_package().get_name());
                        } else if let AnyOperation::Update(operation) = &**operation {
                            updated_packages.push(operation.get_target_package().get_name());
                        }
                    }
                }

                if !updated_packages.is_empty() {
                    io.write_error("<info>Bumping dependencies</info>");
                    let bump_command = BumpCommand::new();
                    bump_command.set_composer(composer_handle.clone());
                    result = bump_command.do_bump(
                        io.clone(),
                        bump_after_update == BumpAfterUpdate::Dev,
                        bump_after_update == BumpAfterUpdate::NoDev,
                        input
                            .borrow()
                            .get_option("dry-run")?
                            .as_bool()
                            .unwrap_or(false),
                        updated_packages,
                        BString::from("--bump-after-update=dev"),
                    )?;
                }
            }
        }

        Ok(result)
    }

    fn initialize(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<()> {
        base_command_initialize(self, input, output)
    }

    fn complete(
        &self,
        input: &shirabe_symfony_console::completion::CompletionInput,
        suggestions: &mut shirabe_symfony_console::completion::CompletionSuggestions,
    ) -> anyhow::Result<()> {
        base_command_complete(self, input, suggestions)
    }

    shirabe_symfony_console::delegate_command_trait_impls_to_inner!(base_command_data);
}

impl BaseCommand for UpdateCommand {
    fn base_command_data(&self) -> &BaseCommandData {
        &self.base_command_data
    }

    delegate_base_command_trait_impls_to_inner!(base_command_data);
}
