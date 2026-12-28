//! ref: composer/src/Composer/Installer.php sha1:1f3e3b36fac73b053dbdce44ca1637315aff564e

mod binary_installer;
mod binary_presence_interface;
mod installation_manager;
mod installer_event;
mod installer_events;
mod installer_interface;
mod library_installer;
mod metapackage_installer;
mod noop_installer;
mod package_event;
mod package_events;
mod plugin_installer;
mod project_installer;
mod suggested_packages_reporter;

pub use binary_installer::*;
pub use binary_presence_interface::*;
pub use installation_manager::*;
pub use installer_event::*;
pub use installer_events::*;
pub use installer_interface::*;
pub use library_installer::*;
pub use metapackage_installer::*;
pub use noop_installer::*;
pub use package_event::*;
pub use package_events::*;
pub use plugin_installer::*;
pub use project_installer::*;
pub use suggested_packages_reporter::*;

use crate::advisory::{AuditConfig, Auditor};
use crate::autoload::AutoloadGeneratorInterface;
use crate::composer;
use crate::composer::{PartialComposerHandle, composer_full};
use crate::config::Config;
use crate::console::GithubActionError;
use crate::dependency_resolver::operation::AnyOperation;
use crate::dependency_resolver::{
    AnyTransaction, CooldownPoolFilter, DefaultPolicy, FilterListPoolFilter, LocalRepoTransaction,
    LockTransaction, PolicyInterface, PoolOptimizer, Request, SecurityAdvisoryPoolFilter, Solver,
    UpdateAllowTransitiveDeps,
};
use crate::downloader::{DownloadManagerInterface, TransportException};
use crate::event_dispatcher::{EventDispatcherInterface, EventFlags};
use crate::filter::platform_requirement_filter::{
    IgnoreListPlatformRequirementFilter, PlatformRequirementFilterFactory,
    PlatformRequirementFilterInterface,
};
use crate::filter_list::FilterListAuditor;
use crate::filter_list::filter_list_provider::FilterListProviderSet;
use crate::io::{IOInterface, IOInterfaceWrite, io_interface};
use crate::json::JsonFile;
use crate::package::dumper::ArrayDumper;
use crate::package::loader::{ArrayLoader, LoaderInterface};
use crate::package::version::VersionParser;
use crate::package::{
    AliasPackageHandle, CompleteAliasPackageHandle, DisplayMode, Link, LockerInterface,
    PackageInterfaceHandle, RootPackageInterfaceHandle, base_package,
};
use crate::policy::{ListPolicyConfig as _, PolicyConfig, list_policy_config};
use crate::repository::{
    ArrayRepository, CanonicalPackagesTrait, CompositeRepository, InstalledArrayRepository,
    InstalledRepository, InstalledRepositoryInterfaceHandle, LockArrayRepositoryHandle,
    PlatformRepository, PlatformRepositoryHandle, RepositoryInterface, RepositoryInterfaceHandle,
    RepositoryManagerInterface, RepositorySet, RootAliasInput, RootPackageRepository,
};
use crate::script::ScriptEvents;
use crate::util::Platform;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    AnyThrowable, Catch as _, PhpClass as _, PhpMixed, RuntimeException, ToPhpString, array_map,
    array_unique, bformat, implode, intval, is_dir, is_numeric, path_from_bytes, strcmp, strpos,
    strtolower, touch, usort,
};
use shirabe_seld_json_lint::ParsingException;
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};
use shirabe_symfony_console::formatter::OutputFormatter;

#[derive(Debug)]
pub struct Installer {
    io: std::rc::Rc<dyn IOInterface>,
    config: std::rc::Rc<Config>,
    package: RootPackageInterfaceHandle,
    // TODO can we get rid of the below and just use the package itself?
    fixed_root_package: RootPackageInterfaceHandle,
    download_manager: std::rc::Rc<dyn DownloadManagerInterface>,
    repository_manager: std::rc::Rc<dyn RepositoryManagerInterface>,
    locker: std::rc::Rc<dyn LockerInterface>,
    installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
    event_dispatcher: std::rc::Rc<dyn EventDispatcherInterface>,
    autoload_generator: std::rc::Rc<dyn AutoloadGeneratorInterface>,
    prefer_source: bool,
    prefer_dist: bool,
    optimize_autoloader: bool,
    class_map_authoritative: bool,
    strict_psr_autoloader: bool,
    apcu_autoloader: bool,
    apcu_autoloader_prefix: Option<BString>,
    dev_mode: bool,
    dry_run: bool,
    download_only: bool,
    verbose: bool,
    update: bool,
    install: bool,
    dump_autoloader: bool,
    run_scripts: bool,
    prefer_stable: bool,
    prefer_lowest: bool,
    minimal_update: bool,
    write_lock: bool,
    execute_operations: bool,
    audit: bool,
    error_on_audit: bool,
    audit_format: BString,
    audit_config: Option<AuditConfig>,
    policy_config: Option<PolicyConfig>,
    ignored_types: Vec<BString>,
    allowed_types: Option<Vec<BString>>,
    update_mirrors: bool,
    update_allow_list: Option<Vec<BString>>,
    update_allow_transitive_dependencies: UpdateAllowTransitiveDeps,
    suggested_packages_reporter: std::rc::Rc<std::cell::RefCell<SuggestedPackagesReporter>>,
    platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface>,
    additional_fixed_repository: Option<RepositoryInterfaceHandle>,
    temporary_constraints: IndexMap<BString, AnyConstraint>,
    lock_transaction: Option<LockTransaction>,
}

impl Installer {
    pub const ERROR_NONE: i64 = 0; // no error/success state
    pub const ERROR_GENERIC_FAILURE: i64 = 1;
    pub const ERROR_NO_LOCK_FILE_FOR_PARTIAL_UPDATE: i64 = 3;
    pub const ERROR_LOCK_FILE_INVALID: i64 = 4;
    // used/declared in SolverProblemsException, carried over here for completeness
    pub const ERROR_DEPENDENCY_RESOLUTION_FAILED: i64 = 2;
    pub const ERROR_AUDIT_FAILED: i64 = 5;
    pub const ERROR_PSR_AUTOLOAD_VIOLATION: i64 = 6;
    // technically exceptions are thrown with various status codes >400, but the process exit code is normalized to 100
    pub const ERROR_TRANSPORT_EXCEPTION: i64 = 100;

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        package: RootPackageInterfaceHandle,
        download_manager: std::rc::Rc<dyn DownloadManagerInterface>,
        repository_manager: std::rc::Rc<dyn RepositoryManagerInterface>,
        locker: std::rc::Rc<dyn LockerInterface>,
        installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
        event_dispatcher: std::rc::Rc<dyn EventDispatcherInterface>,
        autoload_generator: std::rc::Rc<dyn AutoloadGeneratorInterface>,
    ) -> Self {
        let suggested_packages_reporter = std::rc::Rc::new(std::cell::RefCell::new(
            SuggestedPackagesReporter::new(io.clone()),
        ));
        let platform_requirement_filter = PlatformRequirementFilterFactory::ignore_nothing();
        let write_lock = config.get_bool("lock");

        Self {
            io,
            config,
            package: package.clone(),
            fixed_root_package: package,
            download_manager,
            repository_manager,
            locker,
            installation_manager,
            event_dispatcher,
            autoload_generator,
            prefer_source: false,
            prefer_dist: false,
            optimize_autoloader: false,
            class_map_authoritative: false,
            strict_psr_autoloader: false,
            apcu_autoloader: false,
            apcu_autoloader_prefix: None,
            dev_mode: false,
            dry_run: false,
            download_only: false,
            verbose: false,
            update: false,
            install: true,
            dump_autoloader: true,
            run_scripts: true,
            prefer_stable: false,
            prefer_lowest: false,
            minimal_update: false,
            write_lock,
            execute_operations: true,
            audit: true,
            error_on_audit: false,
            audit_format: Auditor::FORMAT_SUMMARY.to_owned(),
            audit_config: None,
            policy_config: None,
            ignored_types: vec!["php-ext".into(), "php-ext-zend".into()],
            allowed_types: None,
            update_mirrors: false,
            update_allow_list: None,
            update_allow_transitive_dependencies: UpdateAllowTransitiveDeps::UpdateOnlyListed,
            suggested_packages_reporter,
            platform_requirement_filter,
            additional_fixed_repository: None,
            temporary_constraints: IndexMap::new(),
            lock_transaction: None,
        }
    }

    /// Run installation (or update)
    #[tracing::instrument(skip_all)]
    pub async fn run(&mut self) -> anyhow::Result<i64> {
        // Composer disables GC to save CPU cycles, but Shirabe does not as Rust has no GC.
        // It is possible to disable GC in PHP via RPC, but it might not be effective.

        if self.update_allow_list.is_some() && self.update_mirrors {
            return Err(RuntimeException::new(BString::from(
                "The installer options updateMirrors and updateAllowList are mutually exclusive.",
            ))
            .into());
        }

        let is_fresh_install = self.repository_manager.get_local_repository().is_fresh()?;

        // Force update if there is no lock file present
        if !self.update && !self.locker.is_locked() {
            let update_fallback_message = "Updating dependencies to latest instead of installing from lock file. See https://getcomposer.org/install for more information.";
            if !self.write_lock {
                // Print more specific warning message when creating the lock file is disabled in config, but still notify the user that the update command is used
                self.io.write_error(bformat!(
                    "<warning>Lockfile creation is disabled in config. {update_fallback_message}</warning>"
                ));
            } else {
                self.io.write_error(bformat!(
                    "<warning>No composer.lock file present. {update_fallback_message}</warning>"
                ));
            }
            self.update = true;
        }

        // surface the actual install/update operation in telemetry, even when the outer command is a
        // plugin/script or a command like require/remove that runs the installer (see StreamContextFactory)
        composer::set_running_operation(Some(
            if self.update { "update" } else { "install" }.into(),
        ))?;

        if self.dry_run {
            self.verbose = true;
            self.run_scripts = false;
            self.execute_operations = false;
            self.write_lock = false;
            self.dump_autoloader = false;
            let repository_manager = self.repository_manager.clone();
            self.mock_local_repositories(&*repository_manager)?;
        }

        if self.download_only {
            self.dump_autoloader = false;
        }

        if self.update && !self.install {
            self.dump_autoloader = false;
        }

        if self.run_scripts {
            Platform::put_env("COMPOSER_DEV_MODE", if self.dev_mode { "1" } else { "0" })?;

            // dispatch pre event
            // should we treat this more strictly as running an update and then running an install, triggering events multiple times?
            let event_name = if self.update {
                ScriptEvents::PRE_UPDATE_CMD
            } else {
                ScriptEvents::PRE_INSTALL_CMD
            };
            self.event_dispatcher.dispatch_script(
                event_name,
                self.dev_mode,
                vec![],
                EventFlags::default(),
            )?;
        }

        self.download_manager.set_prefer_source(self.prefer_source);
        self.download_manager.set_prefer_dist(self.prefer_dist);

        let local_repo = self.repository_manager.get_local_repository();

        let install = self.install;
        let res_result: anyhow::Result<i64> = if self.update {
            self.do_update(local_repo, install).await
        } else {
            self.do_install(local_repo, false).await
        };

        let res = match res_result {
            Ok(r) => {
                if r != 0 {
                    return Ok(r);
                }
                r
            }
            Err(e) => {
                if self.execute_operations
                    && self.install
                    && self.config.get_truthy("notify-on-install")?
                {
                    self.installation_manager
                        .notify_installs(self.io.clone())
                        .await;
                }
                return Err(e);
            }
        };
        let _ = res;

        if self.execute_operations && self.install && self.config.get_truthy("notify-on-install")? {
            self.installation_manager
                .notify_installs(self.io.clone())
                .await;
        }

        if self.update {
            let locked_repository_handle: RepositoryInterfaceHandle =
                self.locker.get_locked_repository(self.dev_mode)?.into();
            let installed_repo = InstalledRepository::new(vec![
                locked_repository_handle,
                self.create_platform_repo(false)?.into(),
                RepositoryInterfaceHandle::new(RootPackageRepository::new(
                    RootPackageInterfaceHandle::dup(&self.package),
                )),
            ]);
            if is_fresh_install {
                self.suggested_packages_reporter
                    .borrow_mut()
                    .add_suggestions_from_package(self.package.clone().into());
            }
            self.suggested_packages_reporter
                .borrow()
                .output_minimalistic(Some(&installed_repo), None)?;
        }

        // Find abandoned packages and warn user
        let locked_repository = self.locker.get_locked_repository(true)?;
        let packages = locked_repository.get_canonical_packages()?;
        for package in packages {
            let complete = match package.as_complete_package() {
                Some(p) if p.is_abandoned() => p,
                _ => continue,
            };

            let replacement = if let Some(repl) = complete.get_replacement_package() {
                bformat!("Use {} instead", OutputFormatter::escape(&repl)?)
            } else {
                BString::from("No replacement was suggested")
            };

            self.io.write_error(bformat!("<warning>Package {} is abandoned, you should avoid using it. {replacement}.</warning>", complete.get_pretty_name()));
        }

        if self.dump_autoloader {
            // write autoloader
            if self.optimize_autoloader {
                self.io
                    .write_error("<info>Generating optimized autoload files</info>");
            } else {
                self.io
                    .write_error("<info>Generating autoload files</info>");
            }

            self.autoload_generator
                .set_class_map_authoritative(self.class_map_authoritative);
            self.autoload_generator
                .set_apcu(self.apcu_autoloader, self.apcu_autoloader_prefix.clone());
            self.autoload_generator.set_run_scripts(self.run_scripts);
            self.autoload_generator
                .set_platform_requirement_filter(self.platform_requirement_filter.clone());
            let local_repo_handle = self.repository_manager.get_local_repository();
            let class_map = self.autoload_generator.dump(
                &self.config,
                local_repo_handle,
                self.package.clone(),
                self.installation_manager.clone(),
                BStr::new("composer"),
                self.optimize_autoloader,
                None,
                Some(self.locker.clone()),
                false,
            )?;

            if self.strict_psr_autoloader && !class_map.get_psr_violations().is_empty() {
                return Ok(Self::ERROR_PSR_AUTOLOAD_VIOLATION);
            }
        }

        if self.install && self.execute_operations {
            // force binaries re-generation in case they are missing
            let repository_manager = self.repository_manager.clone();
            for package in repository_manager.get_local_repository().get_packages()? {
                self.installation_manager
                    .ensure_binaries_presence(package.clone())?;
            }
        }

        let fund_env = Platform::get_env("COMPOSER_FUND");
        let mut show_funding = true;
        if let Some(ref s) = fund_env {
            let mixed = PhpMixed::string(s.clone());
            if is_numeric(&mixed) {
                show_funding = intval(&mixed) != 0;
            }
        }

        if show_funding {
            let mut funding_count: i64 = 0;
            let repository_manager = self.repository_manager.clone();
            for package in repository_manager.get_local_repository().get_packages()? {
                if let Some(cp) = package.as_complete()
                    && package.as_alias().is_none()
                    && !cp.get_funding().is_empty()
                {
                    funding_count += 1;
                }
            }
            if funding_count > 0 {
                self.io.write_error(bformat!(
                    "<info>{funding_count} package{} you are using {} looking for funding.</info>",
                    (if 1 == funding_count { "" } else { "s" }),
                    (if 1 == funding_count { "is" } else { "are" })
                ));
                self.io
                    .write_error("<info>Use the `shirabe fund` command to find out more!</info>");
            }
        }

        if self.run_scripts {
            // dispatch post event
            let event_name = if self.update {
                ScriptEvents::POST_UPDATE_CMD
            } else {
                ScriptEvents::POST_INSTALL_CMD
            };
            self.event_dispatcher.dispatch_script(
                event_name,
                self.dev_mode,
                vec![],
                EventFlags::default(),
            )?;
        }

        let audit_config = self.get_audit_config()?.clone();

        if audit_config.audit {
            let (packages, target) = if self.update && !self.install {
                // aliases are included as a branch alias version can match advisories which the dev-* branch cannot
                (locked_repository.get_packages()?, "locked")
            } else {
                (
                    self.repository_manager
                        .get_local_repository()
                        .get_packages()?,
                    "installed",
                )
            };
            if !packages.is_empty() {
                let auditor = Auditor::new(None);
                let mut repo_set = RepositorySet::new(
                    "stable",
                    IndexMap::new(),
                    vec![],
                    IndexMap::new(),
                    IndexMap::new(),
                    IndexMap::new(),
                );
                let repository_manager = self.repository_manager.clone();
                for repo in repository_manager.get_repositories() {
                    repo_set.add_repository(repo.clone())?;
                }

                let policy_config = self.get_policy_config()?.clone();
                let audit_result = (|| -> anyhow::Result<i64> {
                    let filter_list_provider_set = if policy_config.enabled {
                        Some(FilterListProviderSet::create(
                            &policy_config,
                            self.repository_manager.get_repositories(),
                            self.repository_manager.get_http_downloader(),
                        )?)
                    } else {
                        None
                    };

                    auditor.audit(
                        &self.io,
                        &repo_set,
                        &policy_config,
                        packages,
                        audit_config.audit_format.as_bstr(),
                        true,
                        filter_list_provider_set.as_ref(),
                    )
                })();
                match audit_result {
                    Ok(n) => {
                        return Ok(if n > 0 && self.error_on_audit {
                            Self::ERROR_AUDIT_FAILED
                        } else {
                            0
                        });
                    }
                    Err(e) => {
                        if let Some(te) = e.catch::<TransportException>() {
                            self.io
                                .error(bformat!("Failed to audit {target} packages."), &[]);
                            if self.io.is_verbose() {
                                self.io.error(
                                    bformat!(
                                        "[{}] {}",
                                        AnyThrowable::of(&e)
                                            .expect("a TransportException was caught")
                                            .php_class_name(),
                                        te.get_message()
                                    ),
                                    &[],
                                );
                            }
                        } else {
                            return Err(e);
                        }
                    }
                }
            } else {
                self.io
                    .write_error(bformat!("No {target} packages - skipping audit."));
            }
        }

        Ok(0)
    }

    #[tracing::instrument(skip_all)]
    async fn do_update(
        &mut self,
        local_repo: RepositoryInterfaceHandle,
        do_install: bool,
    ) -> anyhow::Result<i64> {
        let platform_repo = self.create_platform_repo(true)?;
        let aliases = self.get_root_aliases(true);

        let mut locked_repository: Option<LockArrayRepositoryHandle> = None;

        let try_load_locked =
            || -> anyhow::Result<Result<Option<LockArrayRepositoryHandle>, anyhow::Error>> {
                if self.locker.is_locked() {
                    match self.locker.get_locked_repository(true) {
                        Ok(r) => Ok(Ok(Some(r))),
                        Err(e) if e.is_instanceof::<ParsingException>() => Ok(Err(e)),
                        Err(e) => Err(e),
                    }
                } else {
                    Ok(Ok(None))
                }
            };

        match try_load_locked()? {
            Ok(r) => locked_repository = r,
            Err(e) => {
                if self.update_allow_list.is_some() || self.update_mirrors {
                    // in case we are doing a partial update or updating mirrors, the lock file is needed so we error
                    return Err(e);
                }
                // otherwise, ignoring parse errors as the lock file will be regenerated from scratch when
                // doing a full update
            }
        }

        if (self.update_allow_list.is_some() || self.update_mirrors) && locked_repository.is_none()
        {
            self.io.write_error_with_verbosity(bformat!("<error>Cannot update {} without a lock file present. Run `shirabe update` to generate a lock file.</error>", if self.update_mirrors {
                        "lock file information"
                    } else {
                        "only a partial set of packages"
                    }), io_interface::QUIET);

            return Ok(Self::ERROR_NO_LOCK_FILE_FOR_PARTIAL_UPDATE);
        }

        self.io
            .write_error("<info>Loading composer repositories with package information</info>");

        // creating repository set
        let mut repository_set =
            self.create_repository_set(true, &platform_repo, &aliases, None)?;
        let repository_manager = self.repository_manager.clone();
        let repositories = repository_manager.get_repositories();
        for repository in repositories {
            repository_set.add_repository(repository.clone())?;
        }
        if let Some(ref lr) = locked_repository {
            repository_set.add_repository(lr.clone().into())?;
        }

        let fixed_root_package = self.fixed_root_package.clone();
        let mut request = self.create_request(
            fixed_root_package,
            &platform_repo,
            locked_repository.as_ref(),
        )?;
        self.require_packages_for_update(&mut request, locked_repository.as_ref(), true)?;

        // pass the allow list into the request, so the pool builder can apply it
        if let Some(ref allow_list) = self.update_allow_list {
            request.set_update_allow_list(
                allow_list.clone(),
                self.update_allow_transitive_dependencies,
            );
        }

        let policy = self.create_policy(true, Some(&request))?;
        let pool = std::rc::Rc::new(std::cell::RefCell::new(repository_set.create_pool(
            &mut request,
            self.io.clone(),
            Some(self.event_dispatcher.clone()),
            self.create_pool_optimizer(policy.clone()),
            self.ignored_types.clone(),
            self.allowed_types.clone(),
            self.create_security_audit_pool_filter()?,
            self.create_filter_list_pool_filter(list_policy_config::BLOCK_SCOPE_UPDATE)?,
            self.create_cooldown_pool_filter()?,
        )?));

        self.io.write_error("<info>Updating dependencies</info>");

        // solve dependencies
        let mut solver: Option<Solver> =
            Some(Solver::new(policy.clone(), pool.clone(), self.io.clone()));
        let rule_set_size;
        match solver
            .as_mut()
            .unwrap()
            .solve(&request, Some(self.platform_requirement_filter.clone()))?
        {
            Ok(t) => {
                self.lock_transaction = Some(t);
                rule_set_size = solver.as_ref().unwrap().get_rule_set_size();
                solver = None;
            }
            Err(e) => {
                let err =
                    "Your requirements could not be resolved to an installable set of packages.";
                let pretty_problem = e.get_pretty_string(
                    &repository_set,
                    &request,
                    &mut pool.borrow_mut(),
                    self.io.is_verbose(),
                    false,
                )?;

                self.io.write_error_with_verbosity(
                    bformat!("<error>{err}</error>"),
                    io_interface::QUIET,
                );
                self.io.write_error(&pretty_problem);
                if !self.dev_mode {
                    self.io.write_error_with_verbosity("<warning>Running update with --no-dev does not mean require-dev is ignored, it just means the packages will not be installed. If dev requirements are blocking the update you have to resolve those problems.</warning>", io_interface::QUIET);
                }

                let mut ghe = GithubActionError::new(self.io.clone());
                ghe.emit(bformat!("{err}\n{pretty_problem}").as_bstr(), None, None);

                return Ok(std::cmp::max(Self::ERROR_GENERIC_FAILURE, e.get_code()));
            }
        }
        let _ = solver;

        self.io.write_error_with_verbosity(
            bformat!(
                "Analyzed {} packages to resolve dependencies",
                pool.borrow().get_packages().len()
            ),
            io_interface::VERBOSE,
        );
        self.io.write_error_with_verbosity(
            bformat!("Analyzed {rule_set_size} rules to resolve dependencies"),
            io_interface::VERBOSE,
        );

        // the policy caches results per pool address, which may get recycled, so drop it with the pool
        drop(pool);
        drop(policy);

        if self
            .lock_transaction
            .as_ref()
            .unwrap()
            .get_operations()
            .is_empty()
        {
            self.io.write_error("Nothing to modify in lock file");

            if self.minimal_update
                && self.update_allow_list.is_none()
                && self.locker.is_fresh().unwrap_or(false)
            {
                self.io.write_error("<warning>The --minimal-changes option should be used with package arguments or after modifying composer.json requirements, otherwise it will likely not yield any dependency changes.</warning>");
            }
        }

        let policy = self.create_policy(true, Some(&request))?;
        let mut lock_transaction = self.lock_transaction.take().unwrap();
        let exit_code = self.extract_dev_packages(
            &mut lock_transaction,
            &platform_repo,
            &aliases,
            policy,
            locked_repository.as_ref(),
        );
        self.lock_transaction = Some(lock_transaction);
        let exit_code = exit_code?;
        if exit_code != 0 {
            return Ok(exit_code);
        }

        shirabe_semver::CompilingMatcher::clear();

        // write lock
        let platform_reqs = self.extract_platform_requirements(&self.package.get_requires())?;
        let platform_dev_reqs =
            self.extract_platform_requirements(&self.package.get_dev_requires())?;

        let mut installs_updates: Vec<std::rc::Rc<AnyOperation>> = vec![];
        let mut uninstalls: Vec<std::rc::Rc<AnyOperation>> = vec![];
        if !self
            .lock_transaction
            .as_ref()
            .unwrap()
            .get_operations()
            .is_empty()
        {
            let mut install_names: Vec<BString> = vec![];
            let mut update_names: Vec<BString> = vec![];
            let mut uninstall_names: Vec<BString> = vec![];
            for operation in self.lock_transaction.as_ref().unwrap().get_operations() {
                if let AnyOperation::Install(io) = &**operation {
                    installs_updates.push(operation.clone());
                    install_names.push(bformat!(
                        "{}:{}",
                        io.get_package().get_pretty_name(),
                        io.get_package()
                            .get_full_pretty_version(true, DisplayMode::SourceRefIfDev)
                    ));
                } else if let AnyOperation::Update(uo) = &**operation {
                    // when mirrors/metadata from a package gets updated we do not want to list it as an
                    // update in the output as it is only an internal lock file metadata update
                    if self.update_mirrors
                        && uo.get_initial_package().get_name() == uo.get_target_package().get_name()
                        && uo.get_initial_package().get_version()
                            == uo.get_target_package().get_version()
                    {
                        continue;
                    }

                    installs_updates.push(operation.clone());
                    update_names.push(bformat!(
                        "{}:{}",
                        uo.get_target_package().get_pretty_name(),
                        uo.get_target_package()
                            .get_full_pretty_version(true, DisplayMode::SourceRefIfDev)
                    ));
                } else if let AnyOperation::Uninstall(uo) = &**operation {
                    uninstalls.push(operation.clone());
                    uninstall_names.push(uo.get_package().get_pretty_name());
                }
            }

            if self.config.get_bool("lock") {
                self.io.write_error(bformat!(
                    "<info>Lock file operations: {} install{}, {} update{}, {} removal{}</info>",
                    (install_names.len() as i64),
                    (if 1 == install_names.len() { "" } else { "s" }),
                    (update_names.len() as i64),
                    (if 1 == update_names.len() { "" } else { "s" }),
                    (uninstalls.len() as i64),
                    (if 1 == uninstalls.len() { "" } else { "s" })
                ));
                if !install_names.is_empty() {
                    self.io.write_error_with_verbosity(
                        bformat!("Installs: {}", implode(", ", &install_names)),
                        io_interface::VERBOSE,
                    );
                }
                if !update_names.is_empty() {
                    self.io.write_error_with_verbosity(
                        bformat!("Updates: {}", implode(", ", &update_names)),
                        io_interface::VERBOSE,
                    );
                }
                if !uninstalls.is_empty() {
                    self.io.write_error_with_verbosity(
                        bformat!("Removals: {}", implode(", ", &uninstall_names)),
                        io_interface::VERBOSE,
                    );
                }
            }
        }

        let sort_by_name = |a: &std::rc::Rc<AnyOperation>, b: &std::rc::Rc<AnyOperation>| -> i64 {
            strcmp(
                a.get_target_package().get_name(),
                b.get_target_package().get_name(),
            )
        };
        usort(&mut uninstalls, &sort_by_name);
        usort(&mut installs_updates, &sort_by_name);

        let mut merged: Vec<std::rc::Rc<AnyOperation>> = uninstalls;
        merged.extend(installs_updates);
        for operation in &merged {
            // collect suggestions
            if let AnyOperation::Install(io) = &**operation {
                self.suggested_packages_reporter
                    .borrow_mut()
                    .add_suggestions_from_package(io.get_package());
            }

            // output op if lock file is enabled, but alias op only in debug verbosity
            if self.config.get_bool("lock")
                && (strpos(operation.get_operation_type(), "Alias").is_none() || self.io.is_debug())
            {
                let mut source_repo = BString::default();
                if self.io.is_very_verbose()
                    && strpos(operation.get_operation_type(), "Alias").is_none()
                {
                    let operation_pkg = operation.get_target_package();
                    if let Some(repo) = operation_pkg.get_repository() {
                        source_repo = bformat!(" from {}", repo.get_repo_name()?);
                    }
                }
                self.io
                    .write_error(bformat!("  - {}{source_repo}", operation.show(true)));
            }
        }

        // Convert aliases (Vec<IndexMap<BString, BString>>) into Vec<IndexMap<BString, PhpMixed>>
        let aliases_php_mixed: Vec<IndexMap<BString, PhpMixed>> = self
            .lock_transaction
            .as_ref()
            .unwrap()
            .get_aliases(aliases.clone())
            .into_iter()
            .map(|m| {
                m.into_iter()
                    .map(|(k, v)| (k, PhpMixed::string(v)))
                    .collect::<IndexMap<BString, PhpMixed>>()
            })
            .collect();
        let platform_overrides: IndexMap<BString, PhpMixed> = self
            .config
            .get_map_or_empty("platform")?
            .into_iter()
            .collect();
        let updated_lock = self.locker.set_lock_data(
            self.lock_transaction
                .as_ref()
                .unwrap()
                .get_new_lock_packages(false, self.update_mirrors),
            Some(
                self.lock_transaction
                    .as_ref()
                    .unwrap()
                    .get_new_lock_packages(true, self.update_mirrors),
            ),
            platform_reqs,
            platform_dev_reqs,
            aliases_php_mixed,
            self.package.get_minimum_stability().as_ref(),
            std::rc::Rc::unwrap_or_clone(self.package.get_stability_flags()),
            self.prefer_stable || self.package.get_prefer_stable(),
            self.prefer_lowest,
            platform_overrides,
            self.write_lock && self.execute_operations,
        )?;
        if updated_lock && self.write_lock && self.execute_operations {
            self.io.write_error("<info>Writing lock file</info>");
        }

        if do_install {
            // TODO ensure lock is used from locker as-is, since it may not have been written to disk in case of executeOperations == false
            return self.do_install(local_repo, true).await;
        }

        Ok(0)
    }

    /// Run the solver a second time on top of the existing update result with only the current result set in the pool
    /// and see what packages would get removed if we only had the non-dev packages in the solver request
    fn extract_dev_packages(
        &mut self,
        lock_transaction: &mut LockTransaction,
        platform_repo: &PlatformRepositoryHandle,
        aliases: &[IndexMap<BString, BString>],
        policy: std::rc::Rc<dyn PolicyInterface>,
        locked_repository: Option<&LockArrayRepositoryHandle>,
    ) -> anyhow::Result<i64> {
        if self.package.get_dev_requires().is_empty() {
            return Ok(0);
        }

        let result_repo = ArrayRepository::new(vec![])?;
        let loader = ArrayLoader::new(None, true);
        let dumper = ArrayDumper::new();
        for pkg in lock_transaction.get_new_lock_packages(false, false) {
            let loaded = loader.load(
                dumper.dump(pkg.clone())?,
                Some(BString::from("Composer\\Package\\CompletePackage")),
            )?;
            result_repo.add_package(loaded)?;
        }

        let mut repository_set = self.create_repository_set(true, platform_repo, aliases, None)?;
        repository_set.add_repository(RepositoryInterfaceHandle::new(result_repo))?;

        let mut request =
            self.create_request(self.fixed_root_package.clone(), platform_repo, None)?;
        self.require_packages_for_update(&mut request, locked_repository, false)?;

        let pool = std::rc::Rc::new(std::cell::RefCell::new(
            repository_set.create_pool_with_all_packages()?,
        ));

        let mut solver: Option<Solver> = Some(Solver::new(policy, pool.clone(), self.io.clone()));
        let non_dev_lock_transaction: LockTransaction;
        match solver
            .as_mut()
            .unwrap()
            .solve(&request, Some(self.platform_requirement_filter.clone()))?
        {
            Ok(t) => {
                non_dev_lock_transaction = t;
                solver = None;
            }
            Err(e) => {
                let err = "Unable to find a compatible set of packages based on your non-dev requirements alone.";
                let pretty_problem = e.get_pretty_string(
                    &repository_set,
                    &request,
                    &mut pool.borrow_mut(),
                    self.io.is_verbose(),
                    true,
                )?;

                self.io.write_error_with_verbosity(
                    bformat!("<error>{err}</error>"),
                    io_interface::QUIET,
                );
                self.io.write_error(
                    "Your requirements can be resolved successfully when require-dev packages are present.",
                );
                self.io.write_error(
                    "You may need to move packages from require-dev or some of their dependencies to require.",
                );
                self.io.write_error(&pretty_problem);

                let mut ghe = GithubActionError::new(self.io.clone());
                ghe.emit(bformat!("{err}\n{pretty_problem}").as_bstr(), None, None);

                return Ok(e.get_code());
            }
        }
        let _ = solver;

        lock_transaction.set_non_dev_packages(&non_dev_lock_transaction);

        Ok(0)
    }

    /// Whether the function is called as part of an update command or independently
    async fn do_install(
        &mut self,
        local_repo: RepositoryInterfaceHandle,
        already_solved: bool,
    ) -> anyhow::Result<i64> {
        if !already_solved
            && self
                .locker
                .get_lock_data()?
                .get(B("content-hash"))
                .and_then(|content_hash| content_hash.as_string())
                == Some(JsonFile::CONFLICTED_CONTENT_HASH)
        {
            self.io.write_error_with_verbosity(
                bformat!("<error>{}</error>", JsonFile::CONFLICTED_CONTENT_HASH),
                io_interface::QUIET,
            );

            return Ok(Self::ERROR_LOCK_FILE_INVALID);
        }

        if self.config.get_bool("lock") {
            self.io.write_error(bformat!(
                "<info>Installing dependencies from lock file{}</info>",
                if self.dev_mode {
                    " (including require-dev)"
                } else {
                    ""
                }
            ));
        }

        let locked_repository = self.locker.get_locked_repository(self.dev_mode)?;

        // verify that the lock file works with the current platform repository
        // we can skip this part if we're doing this as the second step after an update
        if !already_solved {
            self.io.write_error(
                "<info>Verifying lock file contents can be installed on current platform.</info>",
            );

            let platform_repo = self.create_platform_repo(false)?;
            // creating repository set
            let policy = self.create_policy(false, None)?;
            // use aliases from lock file only, so empty root aliases here
            let mut repository_set =
                self.create_repository_set(false, &platform_repo, &[], Some(&*locked_repository))?;
            repository_set.add_repository(locked_repository.clone().into())?;

            // creating requirements request
            let fixed_root_package = self.fixed_root_package.clone();
            let mut request =
                self.create_request(fixed_root_package, &platform_repo, Some(&locked_repository))?;

            if !self.locker.is_fresh()? {
                self.io.write_error_with_verbosity("<warning>Warning: The lock file is not up to date with the latest changes in composer.json. You may be getting outdated dependencies. It is recommended that you run `shirabe update` or `shirabe update <package name>`.</warning>", io_interface::QUIET);
            }

            let package_for_missing = self.package.clone();
            let missing_requirement_info = self
                .locker
                .get_missing_requirement_info(package_for_missing, self.dev_mode)?;
            if !missing_requirement_info.is_empty() {
                self.io
                    .write_error(implode("\n", &missing_requirement_info));

                if !self.config.get_truthy("allow-missing-requirements")? {
                    return Ok(Self::ERROR_LOCK_FILE_INVALID);
                }
            }

            for package in locked_repository.get_packages()? {
                request.fix_locked_package(package.clone());
            }

            let mut root_requires = (*self.package.get_requires()).clone();
            if self.dev_mode {
                for (k, v) in self.package.get_dev_requires().iter() {
                    root_requires.insert(k.clone(), v.clone());
                }
            }
            for (_key, link) in root_requires.iter() {
                if PlatformRepository::is_platform_package(link.get_target()) {
                    request.require_name(
                        bstr::BStr::new(link.get_target()),
                        Some(link.get_constraint().clone()),
                    )?;
                }
            }

            for link in self
                .locker
                .get_platform_requirements(self.dev_mode)?
                .into_values()
            {
                if !root_requires.contains_key(link.get_target()) {
                    request.require_name(
                        bstr::BStr::new(link.get_target()),
                        Some(link.get_constraint().clone()),
                    )?;
                }
            }
            drop(root_requires);

            let pool = std::rc::Rc::new(std::cell::RefCell::new(repository_set.create_pool(
                &mut request,
                self.io.clone(),
                Some(self.event_dispatcher.clone()),
                None,
                self.ignored_types.clone(),
                self.allowed_types.clone(),
                None,
                self.create_filter_list_pool_filter(list_policy_config::BLOCK_SCOPE_INSTALL)?,
                None,
            )?));

            // solve dependencies
            let mut solver: Option<Solver> =
                Some(Solver::new(policy, pool.clone(), self.io.clone()));
            match solver
                .as_mut()
                .unwrap()
                .solve(&request, Some(self.platform_requirement_filter.clone()))?
            {
                Ok(lock_transaction) => {
                    solver = None;

                    // installing the locked packages on this platform resulted in lock modifying operations, there wasn't a conflict, but the lock file as-is seems to not work on this system
                    if !lock_transaction.get_operations().is_empty() {
                        self.io.write_error_with_verbosity("<error>Your lock file cannot be installed on this system without changes. Please run shirabe update.</error>", io_interface::QUIET);

                        return Ok(Self::ERROR_LOCK_FILE_INVALID);
                    }
                }
                Err(e) => {
                    let err = "Your lock file does not contain a compatible set of packages. Please run shirabe update.";
                    let pretty_problem = e.get_pretty_string(
                        &repository_set,
                        &request,
                        &mut pool.borrow_mut(),
                        self.io.is_verbose(),
                        false,
                    )?;

                    self.io.write_error_with_verbosity(
                        bformat!("<error>{err}</error>"),
                        io_interface::QUIET,
                    );
                    self.io.write_error(&pretty_problem);

                    let mut ghe = GithubActionError::new(self.io.clone());
                    ghe.emit(bformat!("{err}\n{pretty_problem}").as_bstr(), None, None);

                    return Ok(std::cmp::max(Self::ERROR_GENERIC_FAILURE, e.get_code()));
                }
            }
            let _ = solver;
        }

        // TODO in how far do we need to do anything here to ensure dev packages being updated to latest in lock without version change are treated correctly?
        let local_repo_transaction = std::rc::Rc::new(AnyTransaction::LocalRepoTransaction(
            LocalRepoTransaction::new(
                &*locked_repository,
                local_repo.as_installed_repository_interface().unwrap(),
            )?,
        ));
        self.event_dispatcher.dispatch_installer_event(
            InstallerEvents::PRE_OPERATIONS_EXEC,
            self.dev_mode,
            self.execute_operations,
            local_repo_transaction.clone(),
        )?;

        let mut installs: Vec<BString> = vec![];
        let mut updates: Vec<BString> = vec![];
        let mut uninstalls: Vec<BString> = vec![];
        for operation in local_repo_transaction.get_operations() {
            if let AnyOperation::Install(io) = &**operation {
                installs.push(bformat!(
                    "{}:{}",
                    io.get_package().get_pretty_name(),
                    io.get_package()
                        .get_full_pretty_version(true, DisplayMode::SourceRefIfDev)
                ));
            } else if let AnyOperation::Update(uo) = &**operation {
                updates.push(bformat!(
                    "{}:{}",
                    uo.get_target_package().get_pretty_name(),
                    uo.get_target_package()
                        .get_full_pretty_version(true, DisplayMode::SourceRefIfDev)
                ));
            } else if let AnyOperation::Uninstall(uo) = &**operation {
                uninstalls.push(uo.get_package().get_pretty_name());
            }
        }

        if installs.is_empty() && updates.is_empty() && uninstalls.is_empty() {
            self.io.write_error("Nothing to install, update or remove");
        } else {
            self.io.write_error(bformat!(
                "<info>Package operations: {} install{}, {} update{}, {} removal{}</info>",
                (installs.len() as i64),
                (if 1 == installs.len() { "" } else { "s" }),
                (updates.len() as i64),
                (if 1 == updates.len() { "" } else { "s" }),
                (uninstalls.len() as i64),
                (if 1 == uninstalls.len() { "" } else { "s" })
            ));
            if !installs.is_empty() {
                self.io.write_error_with_verbosity(
                    bformat!("Installs: {}", implode(", ", &installs)),
                    io_interface::VERBOSE,
                );
            }
            if !updates.is_empty() {
                self.io.write_error_with_verbosity(
                    bformat!("Updates: {}", implode(", ", &updates)),
                    io_interface::VERBOSE,
                );
            }
            if !uninstalls.is_empty() {
                self.io.write_error_with_verbosity(
                    bformat!("Removals: {}", implode(", ", &uninstalls)),
                    io_interface::VERBOSE,
                );
            }
        }

        if self.execute_operations {
            local_repo.set_dev_package_names(self.locker.get_dev_package_names()?)?;
            self.installation_manager
                .execute(
                    &InstalledRepositoryInterfaceHandle::from_repository_handle(&local_repo),
                    local_repo_transaction.get_operations().clone(),
                    self.dev_mode,
                    self.run_scripts,
                    self.download_only,
                )
                .await?;

            // see https://github.com/composer/composer/issues/2764
            if !local_repo_transaction.get_operations().is_empty() {
                let vendor_dir = BString::from(self.config.get_path("vendor-dir")?.as_bstr());
                let vendor_dir = path_from_bytes(&vendor_dir);
                if is_dir(vendor_dir) {
                    // suppress errors as this fails sometimes on OSX for no apparent reason
                    // see https://github.com/composer/composer/issues/4070#issuecomment-129792748
                    let _ = touch(vendor_dir);
                }
            }
        } else {
            for operation in local_repo_transaction.get_operations() {
                // output op, but alias op only in debug verbosity
                if strpos(operation.get_operation_type(), "Alias").is_none() || self.io.is_debug() {
                    self.io
                        .write_error(bformat!("  - {}", operation.show(false)));
                }
            }
        }

        Ok(0)
    }

    fn create_platform_repo(
        &mut self,
        for_update: bool,
    ) -> anyhow::Result<PlatformRepositoryHandle> {
        let platform_overrides: IndexMap<BString, PhpMixed> = if for_update {
            self.config
                .get_map_or_empty("platform")?
                .into_iter()
                .collect()
        } else {
            self.locker
                .get_platform_overrides()
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k, PhpMixed::string(v)))
                .collect()
        };

        Ok(PlatformRepositoryHandle::new(PlatformRepository::new(
            vec![],
            platform_overrides,
            None,
            None,
        )?))
    }

    fn create_repository_set(
        &mut self,
        for_update: bool,
        platform_repo: &PlatformRepositoryHandle,
        root_aliases: &[IndexMap<BString, BString>],
        locked_repository: Option<&dyn RepositoryInterface>,
    ) -> anyhow::Result<RepositorySet> {
        let minimum_stability: BString;
        let mut stability_flags: IndexMap<BString, i64>;

        let requires: IndexMap<BString, AnyConstraint>;
        if for_update {
            minimum_stability = self.package.get_minimum_stability();
            stability_flags = std::rc::Rc::unwrap_or_clone(self.package.get_stability_flags());

            // Convert Link map merge into ConstraintInterface map for use later
            let mut req_links: IndexMap<BString, Link> = IndexMap::new();
            for (k, v) in self.package.get_requires().iter() {
                req_links.insert(bstr::BString::from(&k.clone()[..]), v.clone());
            }
            for (k, v) in self.package.get_dev_requires().iter() {
                req_links.insert(bstr::BString::from(&k.clone()[..]), v.clone());
            }
            // Translate to constraint map for downstream uniform handling.
            let mut tmp: IndexMap<BString, AnyConstraint> = IndexMap::new();
            for (k, link) in req_links {
                tmp.insert(k, link.get_constraint().clone());
            }
            requires = tmp;
        } else {
            minimum_stability = self.locker.get_minimum_stability().unwrap_or_default();
            stability_flags = self.locker.get_stability_flags().unwrap_or_default();

            let mut tmp: IndexMap<BString, AnyConstraint> = IndexMap::new();
            for package in locked_repository.unwrap().get_packages()? {
                let constraint = SimpleConstraint::new(
                    "=",
                    package.get_version(),
                    Some(package.get_pretty_version()),
                );
                tmp.insert(
                    bstr::BString::from(&package.get_name()[..]),
                    constraint.into(),
                );
            }
            requires = tmp;
        }

        let mut root_requires: IndexMap<BString, AnyConstraint> = IndexMap::new();
        for (req, mut constraint) in requires {
            // skip platform requirements from the root package to avoid filtering out existing platform packages
            if self.platform_requirement_filter.is_ignored(req.as_bstr())? {
                continue;
            } else if let Some(filter) = self
                .platform_requirement_filter
                .as_any()
                .downcast_ref::<IgnoreListPlatformRequirementFilter>()
            {
                constraint = filter
                    .filter_constraint(req.as_bstr(), constraint, false)
                    .unwrap_or_else(|_| {
                        SimpleConstraint::new("=", BString::default(), None).into()
                    });
            }
            root_requires.insert(req, constraint);
        }

        self.fixed_root_package = RootPackageInterfaceHandle::dup(&self.package);
        self.fixed_root_package.set_requires(IndexMap::new())?;
        self.fixed_root_package.set_dev_requires(IndexMap::new())?;

        stability_flags.insert(
            bstr::BString::from(&self.package.get_name()[..]),
            base_package::stability_priority(VersionParser::parse_stability(
                self.package.get_version(),
            ))
            .expect("parse_stability returns a known stability"),
        );

        let root_aliases_input: Vec<RootAliasInput> = root_aliases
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
            &minimum_stability,
            stability_flags,
            root_aliases_input,
            std::rc::Rc::unwrap_or_clone(self.package.get_references()),
            root_requires,
            self.temporary_constraints.clone(),
        );
        repository_set.add_repository(RepositoryInterfaceHandle::new(
            RootPackageRepository::new(self.fixed_root_package.clone()),
        ))?;
        repository_set.add_repository(platform_repo.clone().into())?;
        if let Some(ref additional_fixed_repository) = self.additional_fixed_repository {
            // allow using installed repos if needed to avoid warnings about installed repositories being used in the RepositorySet
            // see https://github.com/composer/composer/pull/9574
            let additional_fixed_repositories: Vec<RepositoryInterfaceHandle> =
                match additional_fixed_repository
                    .as_any()
                    .downcast_ref::<CompositeRepository>()
                {
                    Some(composite) => composite.get_repositories().to_vec(),
                    None => vec![additional_fixed_repository.clone()],
                };
            for additional_fixed_repository in &additional_fixed_repositories {
                if additional_fixed_repository.is::<InstalledRepository>() {
                    repository_set.allow_installed_repositories(true);
                    break;
                }
            }

            let _ = repository_set.add_repository(additional_fixed_repository.clone());
        }

        Ok(repository_set)
    }

    fn create_policy(
        &mut self,
        for_update: bool,
        request: Option<&Request>,
    ) -> anyhow::Result<std::rc::Rc<dyn PolicyInterface>> {
        let mut prefer_stable: Option<bool> = None;
        let mut prefer_lowest: Option<bool> = None;
        if !for_update {
            prefer_stable = self.locker.get_prefer_stable().unwrap_or(None);
            prefer_lowest = self.locker.get_prefer_lowest().unwrap_or(None);
        }
        // old lock file without prefer stable/lowest will return null
        // so in this case we use the composer.json info
        if prefer_stable.is_none() {
            prefer_stable = Some(self.prefer_stable || self.package.get_prefer_stable());
        }
        if prefer_lowest.is_none() {
            prefer_lowest = Some(self.prefer_lowest);
        }

        let mut preferred_versions: Option<IndexMap<BString, BString>> = None;
        if for_update
            && self.minimal_update
            && let Some(request) = request
            && let Some(locked_repo) = request.get_locked_repository()
        {
            let mut versions: IndexMap<BString, BString> = IndexMap::new();
            for pkg in locked_repo.get_packages()? {
                if pkg.as_alias().is_some()
                    || request.is_in_update_allow_list(bstr::BStr::new(&pkg.get_name()))
                {
                    continue;
                }
                versions.insert(
                    bstr::BString::from(&pkg.get_name()[..]),
                    bstr::BString::from(&pkg.get_version()[..]),
                );
            }
            preferred_versions = Some(versions);
        }

        Ok(std::rc::Rc::new(DefaultPolicy::new(
            prefer_stable.unwrap(),
            prefer_lowest.unwrap(),
            preferred_versions,
        )))
    }

    fn create_request(
        &self,
        root_package: RootPackageInterfaceHandle,
        platform_repo: &PlatformRepositoryHandle,
        locked_repository: Option<&LockArrayRepositoryHandle>,
    ) -> anyhow::Result<Request> {
        let mut request = Request::new(locked_repository.cloned());

        let root_package_handle: PackageInterfaceHandle = root_package.clone().into();
        request.fix_package(root_package_handle.clone());
        if let Some(alias) = root_package_handle.as_root_alias_package() {
            request.fix_package(alias.get_alias_of().into());
        }

        let mut fixed_packages = platform_repo.get_packages()?;
        if let Some(ref additional_fixed_repository) = self.additional_fixed_repository {
            fixed_packages.extend(additional_fixed_repository.get_packages()?);
        }

        // fix the version of all platform packages + additionally installed packages
        // to prevent the solver trying to remove or update those
        // TODO why not replaces?
        let provided = root_package.get_provides();
        for package in fixed_packages {
            // skip platform packages that are provided by the root package
            let pkg_repo_is_platform = package
                .get_repository()
                .is_some_and(|r| r.is::<PlatformRepository>());
            let name = package.get_name();
            if !pkg_repo_is_platform
                || !provided.contains_key(&name)
                || !provided
                    .get(&name)
                    .unwrap()
                    .get_constraint()
                    .matches(&SimpleConstraint::new("=", package.get_version(), None).into())
            {
                request.fix_package(package);
            }
        }

        Ok(request)
    }

    fn require_packages_for_update(
        &mut self,
        request: &mut Request,
        locked_repository: Option<&LockArrayRepositoryHandle>,
        include_dev_requires: bool,
    ) -> anyhow::Result<()> {
        // if we're updating mirrors we want to keep exactly the same versions installed which are in the lock file, but we want current remote metadata
        if self.update_mirrors {
            let excluded_packages: indexmap::IndexSet<BString> = if !include_dev_requires {
                let names = self.locker.get_dev_package_names()?;
                names.into_iter().collect()
            } else {
                indexmap::IndexSet::new()
            };

            for locked_package in locked_repository.unwrap().get_canonical_packages()? {
                // exclude alias packages here as for root aliases, both alias and aliased are
                // present in the lock repo and we only want to require the aliased version
                if locked_package.as_alias().is_none()
                    && !excluded_packages.contains(bstr::B(&locked_package.get_name()))
                {
                    request.require_name(
                        bstr::BStr::new(&locked_package.get_name()),
                        Some(
                            SimpleConstraint::new("==", locked_package.get_version(), None).into(),
                        ),
                    )?;
                }
            }
        } else {
            let mut links = (*self.package.get_requires()).clone();
            if include_dev_requires {
                for (k, v) in self.package.get_dev_requires().iter() {
                    links.insert(k.clone(), v.clone());
                }
            }
            for (_key, link) in links.iter() {
                request.require_name(
                    bstr::BStr::new(link.get_target()),
                    Some(link.get_constraint().clone()),
                )?;
            }
        }
        Ok(())
    }

    fn get_root_aliases(&mut self, for_update: bool) -> Vec<IndexMap<BString, BString>> {
        if for_update {
            self.package.get_aliases().to_vec()
        } else {
            self.locker.get_aliases().unwrap_or_default()
        }
    }

    fn extract_platform_requirements(
        &self,
        links: &IndexMap<BString, Link>,
    ) -> anyhow::Result<IndexMap<BString, BString>> {
        let mut platform_reqs: IndexMap<BString, BString> = IndexMap::new();
        for (_key, link) in links {
            if PlatformRepository::is_platform_package(link.get_target()) {
                platform_reqs.insert(
                    bstr::BString::from(link.get_target()),
                    bstr::BString::from(link.get_pretty_constraint()?),
                );
            }
        }

        Ok(platform_reqs)
    }

    /// Replace local repositories with InstalledArrayRepository instances
    ///
    /// This is to prevent any accidental modification of the existing repos on disk
    fn mock_local_repositories(&self, rm: &dyn RepositoryManagerInterface) -> anyhow::Result<()> {
        let mut packages: IndexMap<BString, PackageInterfaceHandle> = IndexMap::new();
        for package in rm.get_local_repository().get_packages()? {
            packages.insert(
                package.to_php_string(),
                PackageInterfaceHandle::dup(&package),
            );
        }
        let keys: Vec<BString> = packages.keys().cloned().collect();
        for key in keys {
            let package_clone = packages.get(&key).unwrap().clone();
            if let Some(alias_pkg) = package_clone.as_alias() {
                let alias_key = alias_pkg.get_alias_of().to_php_string();
                let aliased = packages.get(&alias_key).unwrap().clone();
                let version = alias_pkg.get_version();
                let pretty_version = alias_pkg.get_pretty_version();
                // PHP: $packages[$key] = new $className($packages[$alias], $package->getVersion(), $package->getPrettyVersion());
                let new_alias_package: PackageInterfaceHandle =
                    if package_clone.as_complete_alias_package().is_some() {
                        let complete = aliased.as_complete_package().expect(
                            "CompleteAliasPackage requires aliasOf to be a real CompletePackage",
                        );
                        CompleteAliasPackageHandle::new(complete, version, pretty_version)?.into()
                    } else {
                        let real = aliased
                            .as_package()
                            .expect("AliasPackage requires aliasOf to be a real Package");
                        AliasPackageHandle::new(real, version, pretty_version)?.into()
                    };
                packages.insert(key, new_alias_package);
            }
        }
        rm.set_local_repository(RepositoryInterfaceHandle::new(
            InstalledArrayRepository::new_with_packages(packages.into_values().collect())
                .expect("InstalledArrayRepository::new_with_packages should not fail"),
        ));

        Ok(())
    }

    fn create_pool_optimizer(
        &self,
        policy: std::rc::Rc<dyn PolicyInterface>,
    ) -> Option<PoolOptimizer> {
        // Not the best architectural decision here, would need to be able
        // to configure from the outside of Installer but this is only
        // a debugging tool and should never be required in any other use case
        if Platform::get_env("COMPOSER_POOL_OPTIMIZER").is_some_and(|v| v == "0") {
            self.io.write_with_verbosity(
                "Pool Optimizer was disabled for debugging purposes.",
                io_interface::DEBUG,
            );

            return None;
        }

        Some(PoolOptimizer::new(policy))
    }

    fn get_policy_config(&mut self) -> anyhow::Result<&PolicyConfig> {
        if self.policy_config.is_none() {
            self.policy_config = Some(PolicyConfig::from_config(&self.config)?);
        }

        Ok(self.policy_config.as_ref().unwrap())
    }

    fn get_audit_config(&mut self) -> anyhow::Result<&AuditConfig> {
        if self.audit_config.is_none() {
            self.audit_config = Some(AuditConfig::new(self.audit, self.audit_format.clone()));
        }

        Ok(self.audit_config.as_ref().unwrap())
    }

    fn create_security_audit_pool_filter(
        &mut self,
    ) -> anyhow::Result<Option<SecurityAdvisoryPoolFilter>> {
        let update_mirrors = self.update_mirrors;
        let io = self.io.clone();
        let policy_config = self.get_policy_config()?;

        if policy_config.enabled
            && policy_config.advisories.should_block(BStr::new("update"))
            && !update_mirrors
        {
            return Ok(Some(SecurityAdvisoryPoolFilter::new(
                Auditor::new(None),
                policy_config.clone(),
                io,
            )));
        }

        Ok(None)
    }

    fn create_filter_list_pool_filter(
        &mut self,
        block_scope: &BStr,
    ) -> anyhow::Result<Option<FilterListPoolFilter>> {
        let policy_config = self.get_policy_config()?;

        if !policy_config.enabled {
            return Ok(None);
        }

        let has_update_lists = !policy_config
            .get_active_block_filter_lists(list_policy_config::BLOCK_SCOPE_UPDATE)
            .is_empty();
        let has_install_lists = !policy_config
            .get_active_block_filter_lists(list_policy_config::BLOCK_SCOPE_INSTALL)
            .is_empty();

        if block_scope == list_policy_config::BLOCK_SCOPE_INSTALL && !has_install_lists {
            return Ok(None);
        }

        // For UPDATE scope we may also need install-scope lists for locked
        // packages (so a malware-flagged dependency in the lock file is still
        // blocked during a partial update / `update mirrors`).
        if block_scope == list_policy_config::BLOCK_SCOPE_UPDATE
            && !has_update_lists
            && !has_install_lists
        {
            return Ok(None);
        }

        Ok(Some(FilterListPoolFilter::new(
            policy_config.clone(),
            FilterListAuditor::new(),
            self.repository_manager.get_http_downloader(),
            block_scope,
            self.repository_manager.get_repositories(),
            self.io.clone(),
        )))
    }

    fn create_cooldown_pool_filter(&mut self) -> anyhow::Result<Option<CooldownPoolFilter>> {
        let update_mirrors = self.update_mirrors;
        let policy_config = self.get_policy_config()?;

        // Cooldown blocks during update/require only for now, and is skipped when
        // only refreshing mirror/dist information (no version changes happen then)
        if policy_config.enabled
            && policy_config
                .cooldown
                .should_block(list_policy_config::BLOCK_SCOPE_UPDATE)
            && !update_mirrors
        {
            return Ok(Some(CooldownPoolFilter::new(
                policy_config.cooldown.clone(),
                None,
            )));
        }

        Ok(None)
    }

    /// Create Installer
    pub fn create(io: std::rc::Rc<dyn IOInterface>, composer: &PartialComposerHandle) -> Self {
        let composer = composer_full(composer);
        Self::new(
            io,
            composer.get_config(),
            composer.get_package().clone(),
            composer.get_download_manager(),
            composer.get_repository_manager(),
            composer.get_locker(),
            composer.get_installation_manager(),
            composer.get_event_dispatcher(),
            composer.get_autoload_generator(),
        )
    }

    /// Packages of those types are ignored, by default php-ext and php-ext-zend are ignored
    pub fn set_ignored_types(&mut self, types: Vec<BString>) -> &mut Self {
        self.ignored_types = types;

        self
    }

    /// Only packages of those types are allowed if set to non-null
    pub fn set_allowed_types(&mut self, types: Option<Vec<BString>>) -> &mut Self {
        self.allowed_types = types;

        self
    }

    pub fn set_additional_fixed_repository(
        &mut self,
        additional_fixed_repository: RepositoryInterfaceHandle,
    ) -> &mut Self {
        self.additional_fixed_repository = Some(additional_fixed_repository);

        self
    }

    pub fn set_temporary_constraints(
        &mut self,
        constraints: IndexMap<BString, AnyConstraint>,
    ) -> &mut Self {
        self.temporary_constraints = constraints;

        self
    }

    /// Whether to run in drymode or not
    pub fn set_dry_run(&mut self, dry_run: bool) -> &mut Self {
        self.dry_run = dry_run;

        self
    }

    /// Checks, if this is a dry run (simulation mode).
    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    /// Whether to download only or not.
    pub fn set_download_only(&mut self, download_only: bool) -> &mut Self {
        self.download_only = download_only;

        self
    }

    /// prefer source installation
    pub fn set_prefer_source(&mut self, prefer_source: bool) -> &mut Self {
        self.prefer_source = prefer_source;

        self
    }

    /// prefer dist installation
    pub fn set_prefer_dist(&mut self, prefer_dist: bool) -> &mut Self {
        self.prefer_dist = prefer_dist;

        self
    }

    /// Whether or not generated autoloader are optimized
    pub fn set_optimize_autoloader(&mut self, optimize_autoloader: bool) -> &mut Self {
        self.optimize_autoloader = optimize_autoloader;
        if !self.optimize_autoloader {
            // Force classMapAuthoritative off when not optimizing the
            // autoloader
            self.set_class_map_authoritative(false);
        }

        self
    }

    /// Whether or not generated autoloader considers the class map
    /// authoritative.
    pub fn set_class_map_authoritative(&mut self, class_map_authoritative: bool) -> &mut Self {
        self.class_map_authoritative = class_map_authoritative;
        if self.class_map_authoritative {
            // Force optimizeAutoloader when classmap is authoritative
            self.set_optimize_autoloader(true);
        }

        self
    }

    /// Whether or not generated autoloader considers APCu caching.
    pub fn set_apcu_autoloader(
        &mut self,
        apcu_autoloader: bool,
        apcu_autoloader_prefix: Option<BString>,
    ) -> &mut Self {
        self.apcu_autoloader = apcu_autoloader;
        self.apcu_autoloader_prefix = apcu_autoloader_prefix;

        self
    }

    /// Whether or not to be strict about PSR violations.
    pub fn set_strict_psr_autoloader(&mut self, strict_psr: bool) -> &mut Self {
        self.strict_psr_autoloader = strict_psr;

        self
    }

    /// update packages
    pub fn set_update(&mut self, update: bool) -> &mut Self {
        self.update = update;

        self
    }

    /// Allows disabling the install step after an update
    pub fn set_install(&mut self, install: bool) -> &mut Self {
        self.install = install;

        self
    }

    /// enables dev packages
    pub fn set_dev_mode(&mut self, dev_mode: bool) -> &mut Self {
        self.dev_mode = dev_mode;

        self
    }

    /// set whether to run autoloader or not
    ///
    /// This is disabled implicitly when enabling dryRun
    pub fn set_dump_autoloader(&mut self, dump_autoloader: bool) -> &mut Self {
        self.dump_autoloader = dump_autoloader;

        self
    }

    /// set the config instance
    pub fn set_config(&mut self, config: std::rc::Rc<Config>) -> &mut Self {
        self.config = config;

        self
    }

    /// run in verbose mode
    pub fn set_verbose(&mut self, verbose: bool) -> &mut Self {
        self.verbose = verbose;

        self
    }

    /// Checks, if running in verbose mode.
    pub fn is_verbose(&self) -> bool {
        self.verbose
    }

    pub fn set_platform_requirement_filter(
        &mut self,
        platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface>,
    ) -> &mut Self {
        self.platform_requirement_filter = platform_requirement_filter;

        self
    }

    /// Update the lock file to the exact same versions and references but use current remote metadata like URLs and mirror info
    pub fn set_update_mirrors(&mut self, update_mirrors: bool) -> &mut Self {
        self.update_mirrors = update_mirrors;

        self
    }

    /// restrict the update operation to a few packages, all other packages
    /// that are already installed will be kept at their current version
    pub fn set_update_allow_list(&mut self, packages: Vec<BString>) -> &mut Self {
        if packages.is_empty() {
            self.update_allow_list = None;
        } else {
            let lowered: Vec<BString> = array_map(|s: &BString| strtolower(s), &packages);
            let unique: Vec<BString> = array_unique(&lowered);
            self.update_allow_list = Some(unique);
        }

        self
    }

    /// Should dependencies of packages marked for update be updated?
    ///
    /// Depending on the chosen constant this will either only update the directly named packages, all transitive
    /// dependencies which are not root requirement or all transitive dependencies including root requirements
    pub fn set_update_allow_transitive_dependencies(
        &mut self,
        update_allow_transitive_dependencies: UpdateAllowTransitiveDeps,
    ) -> anyhow::Result<&mut Self> {
        self.update_allow_transitive_dependencies = update_allow_transitive_dependencies;

        Ok(self)
    }

    /// Should packages be preferred in a stable version when updating?
    pub fn set_prefer_stable(&mut self, prefer_stable: bool) -> &mut Self {
        self.prefer_stable = prefer_stable;

        self
    }

    /// Should packages be preferred in a lowest version when updating?
    pub fn set_prefer_lowest(&mut self, prefer_lowest: bool) -> &mut Self {
        self.prefer_lowest = prefer_lowest;

        self
    }

    /// Only relevant for partial updates (with setUpdateAllowList), if this is enabled currently locked versions will be preferred for packages which are not in the allowlist
    ///
    /// This reduces the update to
    pub fn set_minimal_update(&mut self, minimal_update: bool) -> &mut Self {
        self.minimal_update = minimal_update;

        self
    }

    /// Should the lock file be updated when updating?
    ///
    /// This is disabled implicitly when enabling dryRun
    pub fn set_write_lock(&mut self, write_lock: bool) -> &mut Self {
        self.write_lock = write_lock;

        self
    }

    /// Should the operations (package install, update and removal) be executed on disk?
    ///
    /// This is disabled implicitly when enabling dryRun
    pub fn set_execute_operations(&mut self, execute_operations: bool) -> &mut Self {
        self.execute_operations = execute_operations;

        self
    }

    /// Should exit with status code 5 on audit error
    pub fn set_error_on_audit(&mut self, error_on_audit: bool) -> &mut Self {
        self.error_on_audit = error_on_audit;

        self
    }

    /// Sets a custom AuditConfig to override the default configuration from Config
    pub fn set_audit_config(&mut self, audit_config: AuditConfig) -> &mut Self {
        self.audit_config = Some(audit_config);

        self
    }

    /// Sets a custom PolicyConfig to override the default configuration from Config.
    ///
    /// Used by commands that need to alter policy at runtime (e.g. --no-blocking
    /// disabling blocking for malware/custom lists in addition to advisories).
    pub fn set_policy_config(&mut self, policy_config: PolicyConfig) -> &mut Self {
        self.policy_config = Some(policy_config);

        self
    }

    /// Disables plugins.
    ///
    /// Call this if you want to ensure that third-party code never gets
    /// executed. The default is to automatically install, and execute
    /// custom third-party installers.
    pub fn disable_plugins(&mut self) -> &mut Self {
        // TODO(plugin): plugin disabling is part of the plugin API
        self.installation_manager.disable_plugins();

        self
    }

    pub fn set_suggested_packages_reporter(
        &mut self,
        suggested_packages_reporter: std::rc::Rc<std::cell::RefCell<SuggestedPackagesReporter>>,
    ) -> &mut Self {
        self.suggested_packages_reporter = suggested_packages_reporter;

        self
    }

    pub fn get_lock_transaction(&self) -> Option<&LockTransaction> {
        self.lock_transaction.as_ref()
    }
}
