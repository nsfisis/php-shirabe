//! ref: composer/src/Composer/Command/CreateProjectCommand.php sha1:8a32c725052cb8086f38cd960a74c52b257acb0b

use crate::advisory::Auditor;
use crate::command::{
    BaseCommand, BaseCommandData, CompletionTrait, base_command_complete, base_command_initialize,
};
use crate::composer::composer_full;
use crate::config::{Config, ConfigSourceInterface, JsonConfigSource};
use crate::console::ProgramStatus;
use crate::console::input::{InputArgument, InputOption, SuggestedValues};
use crate::delegate_base_command_trait_impls_to_inner;
use crate::dependency_resolver::PolicyRemovalReason;
use crate::dependency_resolver::operation::InstallOperation;
use crate::event_dispatcher::EventFlags;
use crate::factory::Factory;
use crate::filter::platform_requirement_filter::{
    IgnoreAllPlatformRequirementFilter, PlatformRequirementFilterFactory,
    PlatformRequirementFilterInterface,
};
use crate::installer::{Installer, ProjectInstaller, SuggestedPackagesReporter};
use crate::io::{ConsoleIO, DEBUG, IOInterface, IOInterfaceWrite};
use crate::json::JsonFile;
use crate::package::version::{ShowWarnings, VersionParser, VersionSelector};
use crate::package::{DisplayMode, STABILITIES, SUPPORTED_LINK_TYPES, stability_priority};
use crate::plugin::PluginBlockedException;
use crate::repository::{
    CompositeRepository, InstalledArrayRepository, InstalledRepositoryInterfaceHandle,
    PlatformRepository, RepositoryFactory, RepositoryInterfaceHandle, RepositorySet,
};
use crate::script::ScriptEvents;
use crate::signal::SignalSubscription;
use crate::util::{Filesystem, Platform, ProcessExecutor};
use bstr::{B, BStr, BString, ByteSlice as _};
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PhpMixed, RuntimeException, UnexpectedValueException,
    array_pop, bformat, chdir, error_message, explode, explode_with_limit, file_exists, getcwd,
    impl_php_class, implode, is_dir, is_file, mkdir, path_from_bytes, path_to_bytes, preg_match,
    realpath, rtrim_chars, strtolower, unlink,
};
use shirabe_symfony_console::command::Command;
use shirabe_symfony_console::input::{InputInterface, InputInterfaceByName, InputValue};
use shirabe_symfony_console::output::OutputInterface;
use shirabe_symfony_finder::Finder;

/// Install a package as new project into new directory.
#[derive(Debug)]
pub struct CreateProjectCommand {
    base_command_data: BaseCommandData,

    suggested_packages_reporter:
        std::cell::RefCell<Option<std::rc::Rc<std::cell::RefCell<SuggestedPackagesReporter>>>>,
}

impl_php_class!(
    CreateProjectCommand,
    r"Composer\Command\CreateProjectCommand"
);

impl Default for CreateProjectCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl CreateProjectCommand {
    pub fn new() -> Self {
        let command = CreateProjectCommand {
            base_command_data: BaseCommandData::new(None),
            suggested_packages_reporter: std::cell::RefCell::new(None),
        };
        command
            .configure()
            .expect("CreateProjectCommand::configure uses static, valid metadata");
        command
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn install_project(
        &self,
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        package_name: Option<BString>,
        directory: Option<std::path::PathBuf>,
        package_version: Option<BString>,
        stability: Option<BString>,
        mut prefer_source: bool,
        mut prefer_dist: bool,
        install_dev_packages: bool,
        repositories: Option<PhpMixed>,
        disable_plugins: bool,
        disable_scripts: bool,
        no_progress: bool,
        no_install: bool,
        platform_requirement_filter: Option<std::rc::Rc<dyn PlatformRequirementFilterInterface>>,
        secure_http: bool,
        add_repository: bool,
        required_packages: Vec<BString>,
    ) -> anyhow::Result<i64> {
        let old_cwd = Platform::get_cwd(false)?;

        let repositories: Option<Vec<BString>> = match repositories {
            Some(PhpMixed::Null) | None => None,
            Some(PhpMixed::List(list)) => Some(
                list.into_iter()
                    .filter_map(|v| v.as_string().map(BString::from))
                    .collect(),
            ),
            Some(PhpMixed::Array(map)) => Some(
                map.into_iter()
                    .filter_map(|(_, v)| v.as_string().map(BString::from))
                    .collect(),
            ),
            Some(other) => Some(vec![BString::from(other.as_string().unwrap_or_default())]),
        };

        let platform_requirement_filter = platform_requirement_filter
            .unwrap_or_else(PlatformRequirementFilterFactory::ignore_nothing);

        // we need to manually load the configuration to pass the auth credentials to the io interface!
        io.load_configuration(&config)?;

        *self.suggested_packages_reporter.borrow_mut() = Some(std::rc::Rc::new(
            std::cell::RefCell::new(SuggestedPackagesReporter::new(io.clone())),
        ));

        let installed_from_vcs = if let Some(package_name) = package_name.as_ref() {
            self.install_root_package(
                input.clone(),
                io.clone(),
                &config,
                package_name.as_bstr(),
                platform_requirement_filter.clone(),
                directory,
                package_version,
                stability,
                prefer_source,
                prefer_dist,
                install_dev_packages,
                repositories.as_ref(),
                disable_plugins,
                disable_scripts,
                no_progress,
                secure_http,
            )
            .await?
        } else {
            false
        };

        let mut composer_handle = self.create_composer_instance(
            input.clone(),
            io.clone(),
            None,
            disable_plugins,
            Some(disable_scripts),
        )?;
        let mut flush_lock_file = false;

        // add the repository to the composer.json and use it for the install run later
        if let Some(repos) = repositories.as_ref()
            && add_repository
        {
            for (index, repo) in repos.iter().enumerate() {
                let config = composer_full(&composer_handle).get_config();
                let repo_config =
                    RepositoryFactory::config_from_string(io.clone(), &config, repo, true)?;
                let composer_json_repositories_config = composer_full(&composer_handle)
                    .get_config()
                    .get_repositories();
                let name = RepositoryFactory::generate_repository_name(
                    &PhpMixed::Int(index as i64),
                    &repo_config,
                    &composer_json_repositories_config,
                );
                let config_source = JsonConfigSource::new(
                    std::rc::Rc::new(JsonFile::new("composer.json", None, None)?),
                    false,
                );

                let is_packagist_disabled = (repo_config.contains_key(B("packagist"))
                    && repo_config.len() == 1
                    && repo_config.get(B("packagist")).and_then(|v| v.as_bool()) == Some(false))
                    || (repo_config.contains_key(B("packagist.org"))
                        && repo_config.len() == 1
                        && repo_config
                            .get(B("packagist.org"))
                            .and_then(|v| v.as_bool())
                            == Some(false));
                if is_packagist_disabled {
                    config_source.add_repository(
                        bstr::BStr::new("packagist.org"),
                        PhpMixed::Bool(false),
                        false,
                    )?;
                } else {
                    config_source.add_repository(
                        bstr::BStr::new(&name),
                        PhpMixed::Array(
                            repo_config
                                .iter()
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                        ),
                        false,
                    )?;
                }
                flush_lock_file = true;

                composer_handle = self.create_composer_instance(
                    input.clone(),
                    io.clone(),
                    None,
                    disable_plugins,
                    None,
                )?;
            }
        }

        // add packages to be installed in package.json
        if !required_packages.is_empty() {
            let config_source = JsonConfigSource::new(
                std::rc::Rc::new(JsonFile::new("composer.json", None, None)?),
                false,
            );
            flush_lock_file = true;

            for name_colon_constraint in &required_packages {
                let mut name_colon_constraint_exploded = explode(":", name_colon_constraint);
                if name_colon_constraint_exploded.len() < 2 {
                    name_colon_constraint_exploded.push(BString::from("*"));
                }

                config_source.add_link(
                    BStr::new("require"),
                    name_colon_constraint_exploded[0].as_bstr(),
                    name_colon_constraint_exploded[1].as_bstr(),
                )?;
            }

            composer_handle = self.create_composer_instance(
                input.clone(),
                io.clone(),
                None,
                disable_plugins,
                None,
            )?;
        }

        if flush_lock_file && is_file("composer.lock") {
            unlink("composer.lock")?;
        }

        let composer = composer_full(&composer_handle);

        let process = composer
            .get_loop()
            .get_process_executor()
            .map(std::rc::Rc::clone);
        let fs = Filesystem::new(process);

        // dispatch event
        composer.get_event_dispatcher().dispatch_script(
            ScriptEvents::POST_ROOT_PACKAGE_INSTALL,
            install_dev_packages,
            vec![],
            EventFlags::default(),
        )?;

        // use the new config including the newly installed project
        let config = composer.get_config();
        let (ps, pd) = self.get_preferred_install_options(&config, input.clone(), false)?;
        prefer_source = ps;
        prefer_dist = pd;

        // install dependencies of the created project
        if !no_install {
            composer
                .get_installation_manager()
                .set_output_progress(!no_progress);

            let optimize_autoloader = config.get_strict_bool("optimize-autoloader")?;
            let class_map_authoritative = config.get_strict_bool("classmap-authoritative")?;
            let apcu_autoloader = config.get_strict_bool("apcu-autoloader")?;
            let policy_config = self.create_policy_config(&config, Some(input.clone()))?;
            let audit_config = self.create_audit_config(input.clone())?;

            let mut installer = Installer::create(io.clone(), &composer_handle);
            installer
                .set_prefer_source(prefer_source)
                .set_prefer_dist(prefer_dist)
                .set_dev_mode(install_dev_packages)
                .set_platform_requirement_filter(platform_requirement_filter.clone())
                .set_suggested_packages_reporter(
                    self.suggested_packages_reporter
                        .borrow()
                        .as_ref()
                        .unwrap()
                        .clone(),
                )
                .set_optimize_autoloader(optimize_autoloader)
                .set_class_map_authoritative(class_map_authoritative)
                .set_apcu_autoloader(apcu_autoloader, None)
                .set_policy_config(policy_config)
                .set_audit_config(audit_config);

            if !composer.get_locker().is_locked() {
                installer.set_update(true);
            }

            if disable_plugins {
                installer.disable_plugins();
            }

            match installer.run().await {
                Ok(status) => {
                    if 0 != status {
                        return Ok(status);
                    }
                }
                Err(e) => {
                    if e.is_instanceof::<PluginBlockedException>() {
                        io.write_error("<error>Hint: To allow running the config command recommended below before dependencies are installed, run create-project with --no-install.</error>");
                        io.write_error(bformat!("<error>You can then cd into {}, configure allow-plugins, and finally run a shirabe install to complete the process.</error>", getcwd().unwrap_or_default()));
                    }
                    return Err(e);
                }
            }
        }

        let mut has_vcs = installed_from_vcs;
        let remove_vcs = !input.borrow().get_option("keep-vcs")?.as_bool().unwrap_or(false)
            && installed_from_vcs
            && (input.borrow().get_option("remove-vcs")?.as_bool().unwrap_or(false)
                || !io.is_interactive()
                || io.ask_confirmation(
                    "<info>Do you want to remove the existing VCS (.git, .svn..) history?</info> [<comment>y,n</comment>]? ",
                    true,
                )?);
        if remove_vcs {
            let mut finder = Finder::new();
            finder
                .depth(0)
                .directories()
                .r#in(&Platform::get_cwd(false)?)
                .ignore_vcs(false)
                .ignore_dot_files(false);
            for vcs_name in [
                ".svn",
                "_svn",
                "CVS",
                "_darcs",
                ".arch-params",
                ".monotone",
                ".bzr",
                ".git",
                ".hg",
                ".fslckout",
                "_FOSSIL_",
            ]
            .iter()
            {
                finder.name(BStr::new(vcs_name));
            }

            // PHP: try { $dirs = iterator_to_array($finder); ... } catch (\Exception $e) { ... }
            let dirs: Vec<std::path::PathBuf> = finder.iter().collect();
            drop(finder);
            let mut had_error: Option<anyhow::Error> = None;
            for dir in &dirs {
                if !fs.remove_directory(dir)? {
                    had_error =
                        Some(RuntimeException::new(bformat!("Could not remove {dir}")).into());
                    break;
                }
            }
            if let Some(e) = had_error {
                io.write_error(bformat!(
                    "<error>An error occurred while removing the VCS metadata: {}</error>",
                    error_message(&e)
                ));
            }

            has_vcs = false;
        }

        // rewriting self.version dependencies with explicit version numbers if the package's vcs metadata is gone
        if !has_vcs {
            let package = composer.get_package();
            let config_source = JsonConfigSource::new(
                std::rc::Rc::new(JsonFile::new("composer.json", None, None)?),
                false,
            );
            for (r#type, meta) in SUPPORTED_LINK_TYPES.iter() {
                for link in package.get_links_for_type(meta.method).values() {
                    if link.get_pretty_constraint()? == "self.version" {
                        config_source.add_link(
                            bstr::BStr::new(r#type),
                            link.get_target(),
                            package.get_pretty_version().as_bstr(),
                        )?;
                    }
                }
            }
        }

        // dispatch event
        composer.get_event_dispatcher().dispatch_script(
            ScriptEvents::POST_CREATE_PROJECT_CMD,
            install_dev_packages,
            vec![],
            EventFlags::default(),
        )?;

        chdir(&old_cwd)?;

        Ok(0)
    }

    #[allow(clippy::too_many_arguments)]
    async fn install_root_package(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        io: std::rc::Rc<dyn IOInterface>,
        config: &std::rc::Rc<Config>,
        package_name: &BStr,
        platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface>,
        directory: Option<std::path::PathBuf>,
        mut package_version: Option<BString>,
        mut stability: Option<BString>,
        prefer_source: bool,
        prefer_dist: bool,
        _install_dev_packages: bool,
        repositories: Option<&Vec<BString>>,
        disable_plugins: bool,
        disable_scripts: bool,
        no_progress: bool,
        secure_http: bool,
    ) -> anyhow::Result<bool> {
        let parser: VersionParser = VersionParser::new();
        let requirements = parser.parse_name_version_pairs(vec![BString::from(package_name)])?;
        let name = strtolower(
            requirements[0]
                .get(bstr::B("name"))
                .map(|s| s.as_bstr())
                .unwrap_or_default(),
        );
        if package_version.is_none() && requirements[0].contains_key(bstr::B("version")) {
            package_version = requirements[0].get(bstr::B("version")).cloned();
        }

        // if no directory was specified, use the 2nd part of the package name
        let mut directory = match directory {
            None => {
                let mut parts = explode_with_limit("/", &name, 2);
                Platform::get_cwd(false)?
                    .join(path_from_bytes(&array_pop(&mut parts).unwrap_or_default()))
            }
            Some(directory) => directory,
        };
        directory = path_from_bytes(&rtrim_chars(path_to_bytes(&directory), "/\\")).to_path_buf();

        let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));
        let fs = std::rc::Rc::new(Filesystem::new(Some(process)));
        if !fs.is_absolute_path(&directory) {
            directory = Platform::get_cwd(false)?.join(&directory);
        }
        if directory.as_os_str().is_empty() {
            return Err(UnexpectedValueException::new(BString::from(
                "Got an empty target directory, something went wrong",
            ))
            .into());
        }

        // set the base dir to ensure $config->all() below resolves the correct absolute paths to vendor-dir etc
        config.set_base_dir(Some(BString::from(path_to_bytes(&directory))));
        if !secure_http {
            let mut merge_map: indexmap::IndexMap<BString, PhpMixed> = indexmap::IndexMap::new();
            let mut inner_map: indexmap::IndexMap<BString, PhpMixed> = indexmap::IndexMap::new();
            inner_map.insert("secure-http".into(), PhpMixed::Bool(false));
            merge_map.insert("config".into(), PhpMixed::Array(inner_map));
            config.merge(&merge_map, Config::SOURCE_COMMAND);
        }

        io.write_error(bformat!(
            "<info>Creating a \"{package_name}\" project at \"{}\"</info>",
            fs.find_shortest_path(&Platform::get_cwd(false)?, &directory, true, false)?
        ));

        if file_exists(&directory) {
            if !is_dir(&directory) {
                return Err(InvalidArgumentException::new(bformat!(
                    "Cannot create project directory at \"{directory}\", it exists as a file."
                ))
                .into());
            }
            if !fs.is_dir_empty(&directory) {
                return Err(InvalidArgumentException::new(bformat!(
                    "Project directory \"{directory}\" is not empty."
                ))
                .into());
            }
        }

        if stability.is_none() {
            if package_version.is_none() {
                stability = Some("stable".into());
            } else {
                let matched = preg_match(
                    bformat!(
                        "{{^[^,\\s]*?@({})$}}i",
                        implode("|", &STABILITIES.keys().copied().collect::<Vec<_>>())
                    ),
                    package_version
                        .as_ref()
                        .map(|v| v.as_bstr())
                        .unwrap_or_default(),
                );
                if let Some(matched) = matched {
                    stability = Some(BString::from(matched.get(1).unwrap_or_default()));
                } else {
                    stability = Some(VersionParser::parse_stability(
                        package_version.clone().unwrap_or_default(),
                    ));
                }
            }
        }

        let stability =
            VersionParser::normalize_stability(stability.unwrap_or_default()).unwrap_or_default();

        if stability_priority(&stability).is_none() {
            return Err(InvalidArgumentException::new(bformat!(
                "Invalid stability provided ({stability}), must be one of: {}",
                implode(", ", &STABILITIES.keys().copied().collect::<Vec<_>>())
            ))
            .into());
        }

        let composer_handle = self.create_composer_instance(
            input.clone(),
            io.clone(),
            Some(config.all(0)?),
            disable_plugins,
            Some(disable_scripts),
        )?;
        let composer = composer_full(&composer_handle);
        let config = composer.get_config();
        // set the base dir here again on the new config instance, as otherwise in case the vendor dir is defined in an env var for example it would still override the value set above by $config->all()
        config.set_base_dir(Some(BString::from(path_to_bytes(&directory))));
        let rm = composer.get_repository_manager();

        let mut repository_set = RepositorySet::new(
            &stability,
            indexmap::IndexMap::new(),
            vec![],
            indexmap::IndexMap::new(),
            indexmap::IndexMap::new(),
            indexmap::IndexMap::new(),
        );
        if let Some(repositories) = repositories {
            for repo in repositories {
                let mut repo_config =
                    RepositoryFactory::config_from_string(io.clone(), &config, repo, true)?;
                let is_packagist_disabled = (repo_config.contains_key(B("packagist"))
                    && repo_config.len() == 1
                    && repo_config.get(B("packagist")).and_then(|v| v.as_bool()) == Some(false))
                    || (repo_config.contains_key(B("packagist.org"))
                        && repo_config.len() == 1
                        && repo_config
                            .get(B("packagist.org"))
                            .and_then(|v| v.as_bool())
                            == Some(false));
                if is_packagist_disabled {
                    continue;
                }

                // disable symlinking for the root package by default as that most likely makes no sense
                let is_path_type =
                    repo_config.get(B("type")).and_then(|v| v.as_string()) == Some("path".into());
                let has_symlink_option = repo_config
                    .get(B("options"))
                    .and_then(|v| match v {
                        PhpMixed::Array(m) => Some(m.contains_key(B("symlink"))),
                        _ => None,
                    })
                    .unwrap_or(false);
                if is_path_type && !has_symlink_option {
                    let options_entry = repo_config
                        .entry("options".into())
                        .or_insert(PhpMixed::Array(indexmap::IndexMap::new()));
                    if let PhpMixed::Array(options_map) = options_entry {
                        options_map.insert("symlink".into(), PhpMixed::Bool(false));
                    }
                }

                repository_set.add_repository(RepositoryFactory::create_repo(
                    io.clone(),
                    &config,
                    repo_config.clone(),
                    Some(&*rm),
                )?)?;
            }
        } else {
            repository_set.add_repository(RepositoryInterfaceHandle::new(
                CompositeRepository::new(
                    RepositoryFactory::default_repos(
                        Some(io.clone()),
                        Some(config.clone()),
                        Some(&*rm),
                    )?
                    .into_iter()
                    .map(|(_, v)| v)
                    .collect(),
                ),
            ))?;
        }

        let platform_overrides = config.get_map("platform")?;
        let platform_repo = PlatformRepository::new(vec![], platform_overrides, None, None)?;

        let cooldown = self.get_blocking_cooldown_policy(&config, Some(input.clone()))?;

        // find the latest version if there are multiple
        let repository_set = std::rc::Rc::new(std::cell::RefCell::new(repository_set));
        let mut version_selector = VersionSelector::new(
            repository_set.clone(),
            Some(&platform_repo),
            cooldown.clone(),
        )?;
        let package = version_selector.find_best_candidate(
            bstr::BStr::new(&name),
            package_version.as_ref().map(BString::as_ref),
            bstr::BStr::new(&stability),
            Some(platform_requirement_filter.clone()),
            0,
            Some(io.clone()),
            ShowWarnings::Always,
        )?;

        if package.is_none() {
            let error_message = bformat!(
                "Could not find package {name} with {}",
                if let Some(v) = package_version.as_ref() {
                    bformat!("version {v}")
                } else {
                    bformat!("stability {stability}")
                }
            );
            let is_ignore_all = platform_requirement_filter
                .as_any()
                .downcast_ref::<IgnoreAllPlatformRequirementFilter>()
                .is_some();
            if !is_ignore_all
                && version_selector
                    .find_best_candidate(
                        bstr::BStr::new(&name),
                        package_version.as_ref().map(BString::as_ref),
                        bstr::BStr::new(&stability),
                        Some(PlatformRequirementFilterFactory::ignore_all()),
                        0,
                        None,
                        ShowWarnings::Always,
                    )?
                    .is_some()
            {
                return Err(InvalidArgumentException::new(bformat!("{error_message} in a version installable using your PHP version, PHP extensions and Composer version."))
                .into());
            }
            if cooldown.is_some()
                && VersionSelector::new(repository_set, Some(&platform_repo), None)?
                    .find_best_candidate(
                        bstr::BStr::new(&name),
                        package_version.as_ref().map(BString::as_ref),
                        bstr::BStr::new(&stability),
                        Some(platform_requirement_filter.clone()),
                        0,
                        None,
                        ShowWarnings::Always,
                    )?
                    .is_some()
            {
                return Err(InvalidArgumentException::new(bformat!(
                    "{error_message} that is past the cooldown period configured in \"policy.cooldown\". {}",
                    PolicyRemovalReason::COOLDOWN_REMEDY
                ))
                .into());
            }

            return Err(InvalidArgumentException::new(bformat!("{error_message}.")).into());
        }
        let mut package = package.unwrap();

        // handler Ctrl+C aborts gracefully
        let _ = mkdir(&directory, 0o777, true);
        let real_dir = realpath(&directory);
        let signals = real_dir.as_ref().map(|_| SignalSubscription::new());
        let abort_on_signal = |signals: &SignalSubscription| {
            io.write_error_with_verbosity(
                bformat!("Received {}, aborting", signals.last_signal().as_str()),
                DEBUG,
            );
            let fs = Filesystem::new(None);
            fs.remove_directory(
                real_dir
                    .as_ref()
                    .expect("subscribed only when realpath succeeded"),
            )
            .ok();
            if let Some(console_io) = ConsoleIO::from_io(&*self.get_io()) {
                console_io.write_program_status(ProgramStatus::idle(None));
            }
            signals.exit_with_last_signal();
        };

        // avoid displaying 9999999-dev as version if default-branch was selected
        if let Some(alias) = package.as_alias()
            && package.get_pretty_version() == VersionParser::DEFAULT_BRANCH_ALIAS
        {
            package = alias.get_alias_of().into();
        }

        io.write_error(bformat!(
            "<info>Installing {} ({})</info>",
            package.get_name(),
            package.get_full_pretty_version(false, DisplayMode::SourceRefIfDev)
        ));

        if disable_plugins {
            io.write_error("<info>Plugins have been disabled.</info>");
        }

        if let Some(alias) = package.as_alias() {
            package = alias.get_alias_of().into();
        }

        let dm = composer.get_download_manager();
        dm.set_prefer_source(prefer_source);
        dm.set_prefer_dist(prefer_dist);

        let project_installer = ProjectInstaller::new(&directory, dm.clone(), fs);
        let installation_manager = composer.get_installation_manager();
        installation_manager.set_output_progress(!no_progress);
        installation_manager.add_installer(std::rc::Rc::new(project_installer));
        let installed_repo =
            InstalledRepositoryInterfaceHandle::new(InstalledArrayRepository::new()?);
        let executed = installation_manager
            .execute(
                &installed_repo,
                vec![std::rc::Rc::new(
                    InstallOperation::new(package.clone()).into(),
                )],
                true,
                true,
                false,
            )
            .await;
        if let Some(signals) = &signals
            && signals.is_triggered()
        {
            abort_on_signal(signals);
        }
        executed?;
        installation_manager.notify_installs(io.clone()).await;

        // collect suggestions
        self.suggested_packages_reporter
            .borrow()
            .as_ref()
            .unwrap()
            .borrow_mut()
            .add_suggestions_from_package(package.clone());

        let installed_from_vcs = package
            .get_installation_source()
            .is_some_and(|s| s == "source");

        io.write_error(bformat!("<info>Created project in {directory}</info>"));
        chdir(&directory)?;

        // ensure that the env var being set does not interfere with create-project
        // as it is probably not meant to be used here, so we do not use it if a composer.json can be found
        // in the project
        if file_exists(path_from_bytes(&bformat!("{directory}/composer.json")))
            && Platform::get_env("COMPOSER").is_some()
        {
            Platform::clear_env("COMPOSER")?;
        }

        Platform::put_env("COMPOSER_ROOT_VERSION", package.get_pretty_version())?;

        if let Some(signals) = &signals
            && signals.is_triggered()
        {
            abort_on_signal(signals);
        }

        // once the root project is fully initialized, we do not need to wipe everything on user abort anymore even if it happens during deps install
        drop(signals);

        Ok(installed_from_vcs)
    }
}

#[async_trait::async_trait(?Send)]
impl Command for CreateProjectCommand {
    fn configure(&self) -> anyhow::Result<()> {
        self.set_name("create-project".into())?;
        self.set_description("Creates new project from a package into given directory".into());
        self.set_definition(&[
                InputArgument::with_suggested_values("package", Some(InputArgument::OPTIONAL), "Package name to be installed", None, self.suggest_available_package(99)).unwrap().into(),
                InputArgument::new("directory", Some(InputArgument::OPTIONAL), "Directory where the files should be created", None).unwrap().into(),
                InputArgument::new("version", Some(InputArgument::OPTIONAL), "Version, will default to latest", None).unwrap().into(),
                InputOption::new("stability", Some("s".into()), Some(InputOption::VALUE_REQUIRED), "Minimum-stability allowed (unless a version is specified).", None).unwrap().into(),
                InputOption::new("prefer-source", None, Some(InputOption::VALUE_NONE), "Forces installation from package sources when possible, including VCS information.", None).unwrap().into(),
                InputOption::new("prefer-dist", None, Some(InputOption::VALUE_NONE), "Forces installation from package dist (default behavior).", None).unwrap().into(),
                InputOption::with_suggested_values("prefer-install", None, Some(InputOption::VALUE_REQUIRED), "Forces installation from package dist|source|auto (auto chooses source for dev versions, dist for the rest).", None, self.suggest_prefer_install()).unwrap().into(),
                InputOption::new("repository", None, Some(InputOption::VALUE_REQUIRED | InputOption::VALUE_IS_ARRAY), "Add custom repositories to look the package up, either by URL or using JSON arrays", None).unwrap().into(),
                InputOption::new("repository-url", None, Some(InputOption::VALUE_REQUIRED), "DEPRECATED: Use --repository instead.", None).unwrap().into(),
                InputOption::new("add-repository", None, Some(InputOption::VALUE_NONE), "Add the custom repository in the composer.json. If a lock file is present it will be deleted and an update will be run instead of install.", None).unwrap().into(),
                InputOption::new("require", None, Some(InputOption::VALUE_REQUIRED | InputOption::VALUE_IS_ARRAY), "Require additional package(s) to composer.json after installing the project. If a lock file is present it will be deleted and an update will be run instead of install.", None).unwrap().into(),
                InputOption::new("dev", None, Some(InputOption::VALUE_NONE), "Enables installation of require-dev packages (enabled by default, only present for BC).", None).unwrap().into(),
                InputOption::new("no-dev", None, Some(InputOption::VALUE_NONE), "Disables installation of require-dev packages.", None).unwrap().into(),
                InputOption::new("no-custom-installers", None, Some(InputOption::VALUE_NONE), "DEPRECATED: Use no-plugins instead.", None).unwrap().into(),
                InputOption::new("no-scripts", None, Some(InputOption::VALUE_NONE), "Whether to prevent execution of all defined scripts in the root package.", None).unwrap().into(),
                InputOption::new("no-progress", None, Some(InputOption::VALUE_NONE), "Do not output download progress.", None).unwrap().into(),
                InputOption::new("no-secure-http", None, Some(InputOption::VALUE_NONE), "Disable the secure-http config option temporarily while installing the root package. Use at your own risk. Using this flag is a bad idea.", None).unwrap().into(),
                InputOption::new("keep-vcs", None, Some(InputOption::VALUE_NONE), "Whether to prevent deleting the vcs folder.", None).unwrap().into(),
                InputOption::new("remove-vcs", None, Some(InputOption::VALUE_NONE), "Whether to force deletion of the vcs folder without prompting.", None).unwrap().into(),
                InputOption::new("no-install", None, Some(InputOption::VALUE_NONE), "Whether to skip installation of the package dependencies.", None).unwrap().into(),
                InputOption::new("no-audit", None, Some(InputOption::VALUE_NONE), "Whether to skip auditing of the installed package dependencies (can also be set via the COMPOSER_NO_AUDIT=1 env var).", None).unwrap().into(),
                InputOption::with_suggested_values("audit-format", None, Some(InputOption::VALUE_REQUIRED), "Audit output format. Must be \"table\", \"plain\", \"json\" or \"summary\".", Some(InputValue::from(Auditor::FORMAT_SUMMARY)), SuggestedValues::List(Auditor::FORMATS.iter().map(|s| (*s).to_owned()).collect())).unwrap().into(),
                InputOption::new("no-security-blocking", None, Some(InputOption::VALUE_NONE), "DEPRECATED: use --no-blocking instead. Allows installing packages with security advisories, that are abandoned or that are still in the cooldown period (can also be set via the COMPOSER_NO_SECURITY_BLOCKING=1 env var).", None).unwrap().into(),
                InputOption::new("no-blocking", None, Some(InputOption::VALUE_NONE), "Disables all policy blocking during this command, including the cooldown period (can also be set via the COMPOSER_NO_BLOCKING=1 env var).", None).unwrap().into(),
            InputOption::new("no-cooldown", None, Some(InputOption::VALUE_NONE), "Disables the cooldown policy blocking during this command, other policies still apply.", None).unwrap().into(),
                InputOption::new("ignore-platform-req", None, Some(InputOption::VALUE_REQUIRED | InputOption::VALUE_IS_ARRAY), "Ignore a specific platform requirement (php & ext- packages).", None).unwrap().into(),
                InputOption::new("ignore-platform-reqs", None, Some(InputOption::VALUE_NONE), "Ignore all platform requirements (php & ext- packages).", None).unwrap().into(),
                InputOption::new("ask", None, Some(InputOption::VALUE_NONE), "Whether to ask for project directory.", None).unwrap().into(),
            ]);
        self.set_help(
                "The <info>create-project</info> command creates a new project from a given\n\
                package into a new directory. If executed without params and in a directory\n\
                with a composer.json file it installs the packages for the current project.\n\n\
                You can use this command to bootstrap new projects or setup a clean\n\
                version-controlled installation for developers of your project.\n\n\
                <info>shirabe create-project vendor/project target-directory [version]</info>\n\n\
                You can also specify the version with the package name using = or : as separator.\n\n\
                <info>shirabe create-project vendor/project:version target-directory</info>\n\n\
                To install unstable packages, either specify the version you want, or use the\n\
                --stability=dev (where dev can be one of RC, beta, alpha or dev).\n\n\
                To setup a developer workable version you should create the project using the source\n\
                controlled code by appending the <info>'--prefer-source'</info> flag.\n\n\
                To install a package from another repository than the default one you\n\
                can pass the <info>'--repository=https://myrepository.org'</info> flag.\n\n\
                Read more at https://getcomposer.org/doc/03-cli.md#create-project".into()
            );
        Ok(())
    }

    async fn execute(
        &self,
        input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        _output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<i64> {
        let config = std::rc::Rc::new(Factory::create_config(None, None)?);
        let io: std::rc::Rc<dyn IOInterface> = self.get_io();

        let (prefer_source, prefer_dist) =
            self.get_preferred_install_options(&config, input.clone(), true)?;

        if input.borrow().get_option("dev")?.as_bool().unwrap_or(false) {
            io.write_error("<warning>You are using the deprecated option \"dev\". Dev packages are installed by default now.</warning>");
        }
        if input
            .borrow()
            .get_option("no-custom-installers")?
            .as_bool()
            .unwrap_or(false)
        {
            io.write_error("<warning>You are using the deprecated option \"no-custom-installers\". Use \"no-plugins\" instead.</warning>");
            input
                .borrow_mut()
                .set_option("no-plugins", InputValue::Bool(true));
        }

        if input.borrow().is_interactive()
            && input.borrow().get_option("ask")?.as_bool().unwrap_or(false)
        {
            let package = input.borrow().get_argument("package")?;
            if package.is_null() {
                return Err(RuntimeException::new(BString::from(
                    "Not enough arguments (missing: \"package\").",
                ))
                .into());
            }
            let mut parts =
                explode_with_limit("/", strtolower(package.as_string().unwrap_or_default()), 2);
            let prompt = bformat!(
                "New project directory [<comment>{}</comment>]: ",
                array_pop(&mut parts).unwrap_or_default()
            );
            input
                .borrow_mut()
                .set_argument("directory", io.ask(prompt, InputValue::Null)?);
        }

        let repository_opt = input.borrow().get_option("repository")?;
        let repository_url_opt = input.borrow().get_option("repository-url")?;
        let repositories: Option<PhpMixed> =
            if repository_opt.as_array().is_some_and(|l| !l.is_empty()) {
                Some(repository_opt.into())
            } else {
                Some(repository_url_opt.into())
            };

        self.install_project(
            io,
            config,
            input.clone(),
            input
                .borrow()
                .get_argument("package")?
                .as_string()
                .map(BString::from),
            input
                .borrow()
                .get_argument("directory")?
                .as_string()
                .map(|s| path_from_bytes(s).to_path_buf()),
            input
                .borrow()
                .get_argument("version")?
                .as_string()
                .map(BString::from),
            input
                .borrow()
                .get_option("stability")?
                .as_string()
                .map(BString::from),
            prefer_source,
            prefer_dist,
            !input
                .borrow()
                .get_option("no-dev")?
                .as_bool()
                .unwrap_or(false),
            repositories,
            input
                .borrow()
                .get_option("no-plugins")?
                .as_bool()
                .unwrap_or(false),
            input
                .borrow()
                .get_option("no-scripts")?
                .as_bool()
                .unwrap_or(false),
            input
                .borrow()
                .get_option("no-progress")?
                .as_bool()
                .unwrap_or(false),
            input
                .borrow()
                .get_option("no-install")?
                .as_bool()
                .unwrap_or(false),
            Some(self.get_platform_requirement_filter(input.clone())?),
            !input
                .borrow()
                .get_option("no-secure-http")?
                .as_bool()
                .unwrap_or(false),
            input
                .borrow()
                .get_option("add-repository")?
                .as_bool()
                .unwrap_or(false),
            input
                .borrow()
                .get_option("require")?
                .as_array()
                .map(<[BString]>::to_vec)
                .unwrap_or_default(),
        )
        .await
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

impl BaseCommand for CreateProjectCommand {
    fn base_command_data(&self) -> &BaseCommandData {
        &self.base_command_data
    }

    delegate_base_command_trait_impls_to_inner!(base_command_data);
}
