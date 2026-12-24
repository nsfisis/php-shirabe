//! ref: composer/src/Composer/Repository/VcsRepository.php sha1:9c00a387b58ed828499a0564b697ccc27b4fc863

use crate::config::Config;
use crate::downloader::TransportException;
use crate::event_dispatcher::EventDispatcher;
use crate::exception::SecurityException;
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::package::loader::{
    ArrayLoader, InvalidPackageException, LoaderInterface, ValidatingArrayLoader,
};
use crate::package::version::VersionParser;
use crate::package::{BasePackageHandle, PackageInterfaceHandle, package_names_to_regexp};
use crate::repository::vcs::{VcsDriverInterface, VcsDriverKind};
use crate::repository::{
    ArrayRepository, ConfigurableRepositoryInterface, FindPackageConstraint,
    InvalidRepositoryException, LoadPackagesResult, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceWeakHandle, SearchResult, VersionCacheInterface, VersionCacheResult,
};
use crate::util::{HttpDownloader, Platform, ProcessExecutor, Url};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PhpClass, PhpMixed, PhpProp, ToPhpString, bformat,
    error_message, impl_php_class, php_regex, preg_is_match, preg_replace, str_replace, strpos,
    strtolower,
};
use shirabe_semver::constraint::SimpleConstraint;
use shirabe_symfony_console::formatter::OutputFormatter;

// TODO(port): the driver registration should be refactored later.
#[derive(Debug)]
pub struct VcsRepository {
    inner: ArrayRepository,
    url: BString,
    package_name: PhpProp<Option<BString>>,
    is_verbose: bool,
    is_very_verbose: bool,
    io: std::rc::Rc<dyn IOInterface>,
    config: std::rc::Rc<Config>,
    version_parser: PhpProp<Option<VersionParser>>,
    r#type: BString,
    loader: PhpProp<Option<std::rc::Rc<dyn LoaderInterface>>>,
    repo_config: IndexMap<BString, PhpMixed>,
    http_downloader: std::rc::Rc<HttpDownloader>,
    process_executor: std::rc::Rc<ProcessExecutor>,
    branch_error_occurred: PhpProp<bool>,
    drivers: IndexMap<BString, VcsDriverKind>,
    // TODO(plugin): the VCS drivers still take `&mut self`, so the driver is kept in a RefCell and a
    // call back into the same driver while one of its methods runs panics.
    driver: PhpProp<Option<std::rc::Rc<std::cell::RefCell<Box<dyn VcsDriverInterface>>>>>,
    /// Kind of the resolved `driver`, used by `get_repo_name` to recover the driver type
    /// (PHP `array_search(get_class($driver), $this->drivers)`).
    driver_kind: PhpProp<Option<VcsDriverKind>>,
    version_cache: Option<Box<dyn VersionCacheInterface>>,
    empty_references: PhpProp<std::rc::Rc<Vec<BString>>>,
    version_transport_exceptions:
        PhpProp<std::rc::Rc<IndexMap<BString, IndexMap<BString, TransportException>>>>,
    only_branches_regex: Option<BString>,
    exclude_branches_regex: Option<BString>,
    root_required_branches: PhpProp<std::rc::Rc<IndexMap<BString, Vec<BString>>>>,
    _dispatcher: Option<std::rc::Rc<EventDispatcher>>,
}

impl ConfigurableRepositoryInterface for VcsRepository {
    fn get_repo_config(&self) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        Ok(self.repo_config.clone())
    }
}

impl VcsRepository {
    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    pub fn new(
        mut repo_config: IndexMap<BString, PhpMixed>,
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        http_downloader: std::rc::Rc<HttpDownloader>,
        dispatcher: Option<std::rc::Rc<EventDispatcher>>,
        process: Option<std::rc::Rc<ProcessExecutor>>,
        drivers: Option<IndexMap<BString, VcsDriverKind>>,
        version_cache: Option<Box<dyn VersionCacheInterface>>,
    ) -> anyhow::Result<Self> {
        let inner = ArrayRepository::new(vec![])?;
        let drivers = drivers.unwrap_or_else(|| {
            let mut m: IndexMap<BString, VcsDriverKind> = IndexMap::new();
            m.insert(BString::from("github"), VcsDriverKind::GitHub);
            m.insert(BString::from("gitlab"), VcsDriverKind::GitLab);
            m.insert(BString::from("bitbucket"), VcsDriverKind::GitBitbucket);
            m.insert(BString::from("git-bitbucket"), VcsDriverKind::GitBitbucket);
            m.insert(BString::from("forgejo"), VcsDriverKind::Forgejo);
            m.insert(BString::from("git"), VcsDriverKind::Git);
            m.insert(BString::from("hg"), VcsDriverKind::Hg);
            m.insert(BString::from("perforce"), VcsDriverKind::Perforce);
            m.insert(BString::from("fossil"), VcsDriverKind::Fossil);
            // svn must be last because identifying a subversion server for sure is practically impossible
            m.insert(BString::from("svn"), VcsDriverKind::Svn);
            m
        });

        let url = Platform::expand_path(
            repo_config
                .get(B("url"))
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
        );
        repo_config.insert("url".into(), PhpMixed::string(url.clone()));
        let r#type = BString::from(
            repo_config
                .get(B("type"))
                .and_then(|v| v.as_string())
                .unwrap_or("vcs".into()),
        );
        let is_verbose = io.is_verbose();
        let is_very_verbose = io.is_very_verbose();
        let process_executor =
            process.unwrap_or_else(|| std::rc::Rc::new(ProcessExecutor::new(Some(io.clone()))));

        let only_branches_regex =
            Self::create_branch_filter_regex(&repo_config, url.as_bstr(), "only-branches".into())?;
        let exclude_branches_regex = Self::create_branch_filter_regex(
            &repo_config,
            url.as_bstr(),
            "exclude-branches".into(),
        )?;

        Ok(Self {
            inner,
            url,
            package_name: PhpProp::new(None),
            is_verbose,
            is_very_verbose,
            io,
            config,
            version_parser: PhpProp::new(None),
            r#type,
            loader: PhpProp::new(None),
            repo_config,
            http_downloader,
            process_executor,
            branch_error_occurred: PhpProp::new(false),
            drivers,
            driver: PhpProp::new(None),
            driver_kind: PhpProp::new(None),
            version_cache,
            empty_references: PhpProp::new(std::rc::Rc::new(vec![])),
            version_transport_exceptions: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            only_branches_regex,
            exclude_branches_regex,
            root_required_branches: PhpProp::default(),
            _dispatcher: dispatcher,
        })
    }

    pub fn get_repo_name(&self) -> BString {
        // Ensure the driver is resolved so `driver_kind` is populated.
        self.ensure_driver();
        assert!(self.driver.cloned().is_some(), "driver should be available");
        // PHP: array_search(get_class($driver), $this->drivers), falling back to the class name.
        let driver_type = match self.driver_kind.cloned() {
            Some(kind) => self
                .drivers
                .iter()
                .find(|(_, v)| **v == kind)
                .map(|(name, _)| name.clone())
                .unwrap_or_else(|| BString::from(kind.php_class_name())),
            None => BString::default(),
        };

        bformat!("vcs repo ({driver_type} {})", Url::sanitize(&self.url))
    }

    pub fn get_repo_config(&self) -> &IndexMap<BString, PhpMixed> {
        &self.repo_config
    }

    pub fn set_loader(&self, loader: Box<dyn LoaderInterface>) {
        self.loader.set(Some(std::rc::Rc::from(loader)));
    }

    /// Normalized branch versions, indexed by lowercased package name.
    pub fn set_root_required_branches(&self, branches: IndexMap<BString, Vec<BString>>) {
        self.root_required_branches.set(std::rc::Rc::new(branches));
    }

    /// PHP `getDriver()` lazily instantiates and memoizes the matching VCS driver. This populates
    /// `self.driver`/`self.driver_kind` once.
    pub fn ensure_driver(&self) {
        if self.driver.cloned().is_some() {
            return;
        }

        if let Some(kind) = self.drivers.get(&self.r#type).copied() {
            let mut driver = kind.instantiate(
                self.repo_config.clone(),
                self.io.clone(),
                self.config.clone(),
                self.http_downloader.clone(),
                self.process_executor.clone(),
            );
            let _ = driver.initialize();
            self.driver
                .set(Some(std::rc::Rc::new(std::cell::RefCell::new(driver))));
            self.driver_kind.set(Some(kind));
            return;
        }

        let kinds: Vec<VcsDriverKind> = self.drivers.values().copied().collect();

        for kind in &kinds {
            if kind
                .supports(
                    self.io.clone(),
                    self.config.clone(),
                    self.url.as_bstr(),
                    false,
                )
                .unwrap_or(false)
            {
                let mut driver = kind.instantiate(
                    self.repo_config.clone(),
                    self.io.clone(),
                    self.config.clone(),
                    self.http_downloader.clone(),
                    self.process_executor.clone(),
                );
                let _ = driver.initialize();
                self.driver
                    .set(Some(std::rc::Rc::new(std::cell::RefCell::new(driver))));
                self.driver_kind.set(Some(*kind));
                return;
            }
        }

        for kind in &kinds {
            if kind
                .supports(
                    self.io.clone(),
                    self.config.clone(),
                    self.url.as_bstr(),
                    true,
                )
                .unwrap_or(false)
            {
                let mut driver = kind.instantiate(
                    self.repo_config.clone(),
                    self.io.clone(),
                    self.config.clone(),
                    self.http_downloader.clone(),
                    self.process_executor.clone(),
                );
                let _ = driver.initialize();
                self.driver
                    .set(Some(std::rc::Rc::new(std::cell::RefCell::new(driver))));
                self.driver_kind.set(Some(*kind));
                return;
            }
        }
    }

    fn driver(&self) -> std::rc::Rc<std::cell::RefCell<Box<dyn VcsDriverInterface>>> {
        self.driver.cloned().expect("driver should be available")
    }

    pub fn had_invalid_branches(&self) -> bool {
        self.branch_error_occurred.cloned()
    }

    pub fn get_empty_references(&self) -> Vec<BString> {
        self.empty_references.cloned().to_vec()
    }

    pub fn get_version_transport_exceptions(
        &self,
    ) -> IndexMap<BString, IndexMap<BString, TransportException>> {
        (*self.version_transport_exceptions.cloned()).clone()
    }

    /// For testing only: uses `driver`, which is already initialized, as the driver of the
    /// repository, in place of the class name PHP passes in `$drivers`.
    pub fn __set_driver(&self, kind: VcsDriverKind, driver: Box<dyn VcsDriverInterface>) {
        self.driver
            .set(Some(std::rc::Rc::new(std::cell::RefCell::new(driver))));
        self.driver_kind.set(Some(kind));
    }

    /// For testing only: the branches given to `set_root_required_branches`.
    pub fn __root_required_branches(&self) -> IndexMap<BString, Vec<BString>> {
        (*self.root_required_branches.cloned()).clone()
    }

    /// For testing only: drives `initialize` (which shells out to the VCS driver to discover
    /// tags/branches and load each package) and returns the packages collected by the inner
    /// `ArrayRepository`, mirroring the polymorphic `RepositoryInterface::getPackages` dispatch
    /// in PHP where `VcsRepository` inherits `getPackages` from `ArrayRepository`.
    pub fn __get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.initialize()?;
        self.inner.get_packages()
    }

    // In PHP the inherited ArrayRepository methods lazily call the overridden initialize() to drive
    // the VCS driver and load each tag/branch package. Without virtual dispatch we trigger that load
    // here before delegating to the inner repository; ArrayRepository's own lazy check then sees the
    // populated array and skips re-initializing it.
    fn ensure_initialized(&self) -> anyhow::Result<()> {
        if !self.inner.is_initialized() {
            self.initialize()?;
        }
        Ok(())
    }

    pub fn initialize(&self) -> anyhow::Result<()> {
        self.inner.initialize();

        let is_verbose = self.is_verbose;
        let is_very_verbose = self.is_very_verbose;

        let driver_url = self.url.clone();
        self.ensure_driver();
        if self.driver.cloned().is_none() {
            return Err(InvalidArgumentException::new(bformat!(
                "No driver found to handle VCS repository {}",
                Url::sanitize(driver_url)
            ))
            .into());
        }
        self.version_parser.set(Some(VersionParser::new()));
        if self.loader.cloned().is_none() {
            let version_parser = self.version_parser.cloned();
            self.loader.set(Some(std::rc::Rc::new(ArrayLoader::new(
                version_parser,
                false,
            ))));
        }

        let mut has_root_identifier_composer_json = false;
        let root_identifier_result = self.driver().borrow_mut().get_root_identifier();
        if let Ok(root_identifier) = root_identifier_result {
            let has_composer_file = self
                .driver()
                .borrow_mut()
                .has_composer_file(root_identifier.as_bstr());
            match has_composer_file {
                Ok(b) => {
                    has_root_identifier_composer_json = b;
                    if has_root_identifier_composer_json {
                        let composer_information = self
                            .driver()
                            .borrow_mut()
                            .get_composer_information(root_identifier.as_bstr());
                        match composer_information {
                            Ok(Some(data)) => {
                                self.package_name.set(
                                    data.get(B("name"))
                                        .and_then(|v| v.as_string())
                                        .filter(|s| !s.is_empty())
                                        .map(bstr::BString::from),
                                );
                            }
                            Ok(None) => {}
                            Err(e) => {
                                if e.is_instanceof::<SecurityException>()
                                    || e.catch::<TransportException>().is_some_and(|te| {
                                        self.should_rethrow_transport_exception(te)
                                    })
                                {
                                    return Err(e);
                                }
                                if is_very_verbose {
                                    self.io.write_error(bformat!(
                                        "<error>Skipped parsing {root_identifier}, {}</error>",
                                        error_message(&e)
                                    ));
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    if e.is_instanceof::<SecurityException>()
                        || e.catch::<TransportException>()
                            .is_some_and(|te| self.should_rethrow_transport_exception(te))
                    {
                        return Err(e);
                    }
                    if is_very_verbose {
                        self.io.write_error(bformat!(
                            "<error>Skipped parsing {root_identifier}, {}</error>",
                            error_message(&e)
                        ));
                    }
                }
            }
        }

        let tags = self.driver().borrow_mut().get_tags()?;
        for (tag, identifier) in tags {
            let msg = bformat!(
                "Reading composer.json of <info>{}</info> (<comment>{}</comment>)",
                self.package_name
                    .cloned()
                    .unwrap_or_else(|| Url::sanitize(&self.url)),
                OutputFormatter::escape(&tag)?
            );

            // strip the release- prefix from tags if present
            let tag = str_replace("release-", "", &tag);

            let cached_package = self.get_cached_package_version(
                tag.as_bstr(),
                identifier.as_bstr(),
                is_verbose,
                is_very_verbose,
                false,
            )?;
            match cached_package {
                CachedPackageResult::Package(pkg) => {
                    self.inner.add_package(pkg)?;
                    continue;
                }
                CachedPackageResult::Missing => {
                    self.empty_references.update(|empty_references| {
                        std::rc::Rc::make_mut(empty_references).push(identifier.clone())
                    });
                    continue;
                }
                CachedPackageResult::None => {}
            }

            let parsed_tag = self.validate_tag(tag.as_bstr());
            if parsed_tag.is_none() {
                if is_very_verbose {
                    self.io.write_error(bformat!(
                        "<warning>Skipped tag {tag}, invalid tag name</warning>",
                        tag = OutputFormatter::escape(&tag)?
                    ));
                }
                continue;
            }
            let parsed_tag = parsed_tag.unwrap();

            if is_very_verbose {
                self.io.write_error(&msg);
            } else if is_verbose {
                self.io.overwrite_error_no_newline(&msg);
            }

            let result: anyhow::Result<()> = (|| -> anyhow::Result<()> {
                let data_opt = self
                    .driver()
                    .borrow_mut()
                    .get_composer_information(identifier.as_bstr())?;
                if data_opt.is_none() {
                    if is_very_verbose {
                        self.io.write_error(bformat!(
                            "<warning>Skipped tag {tag}, no composer file</warning>",
                            tag = OutputFormatter::escape(&tag)?
                        ));
                    }
                    self.empty_references.update(|empty_references| {
                        std::rc::Rc::make_mut(empty_references).push(identifier.clone())
                    });
                    return Ok(());
                }
                let mut data = data_opt.unwrap();

                // manually versioned package
                if data.contains_key(B("version")) {
                    let normalized = self
                        .version_parser
                        .cloned()
                        .expect("initialize sets the version parser")
                        .normalize(
                            data.get(B("version"))
                                .and_then(|v| v.as_string())
                                .unwrap_or_default(),
                            None,
                        )?;
                    data.insert("version_normalized".into(), PhpMixed::string(normalized));
                } else {
                    // auto-versioned package, read value from tag
                    data.insert("version".into(), PhpMixed::string(tag.clone()));
                    data.insert(
                        "version_normalized".into(),
                        PhpMixed::string(parsed_tag.clone()),
                    );
                }

                // make sure tag packages have no -dev flag
                data.insert(
                    "version".into(),
                    PhpMixed::string(preg_replace(
                        php_regex!(r"{[.-]?dev$}i"),
                        "",
                        data.get(B("version"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                    )),
                );
                data.insert(
                    "version_normalized".into(),
                    PhpMixed::string(preg_replace(
                        php_regex!(r"{(^dev-|[.-]?dev$)}i"),
                        "",
                        data.get(B("version_normalized"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                    )),
                );

                // make sure tag do not contain the default-branch marker
                data.shift_remove(B("default-branch"));

                let version_normalized = BString::from(
                    data.get(B("version_normalized"))
                        .and_then(|v| v.as_string())
                        .unwrap_or_default(),
                );

                // broken package, version doesn't match tag
                if version_normalized != parsed_tag {
                    if is_very_verbose {
                        if preg_is_match(php_regex!(r"{(^dev-|[.-]?dev$)}i"), &parsed_tag) {
                            self.io.write_error(bformat!("<warning>Skipped tag {tag}, invalid tag name, tags can not use dev prefixes or suffixes</warning>", tag = OutputFormatter::escape(&tag)?));
                        } else {
                            self.io.write_error(bformat!("<warning>Skipped tag {tag}, tag ({parsed_tag}) does not match version ({version_normalized}) in composer.json</warning>", tag = OutputFormatter::escape(&tag)?));
                        }
                    }
                    return Ok(());
                }

                let tag_package_name = self
                    .package_name
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        BString::from(
                            data.get(B("name"))
                                .and_then(|v| v.as_string())
                                .unwrap_or_default(),
                        )
                    });
                if let Some(existing_package) = self.inner.find_package_internal(
                    tag_package_name.as_bstr(),
                    FindPackageConstraint::Constraint(
                        SimpleConstraint::new("=", BString::from(&version_normalized[..]), None)
                            .into(),
                    ),
                )? {
                    if is_very_verbose {
                        self.io.write_error(bformat!("<warning>Skipped tag {tag}, it conflicts with an another tag ({}) as both resolve to {version_normalized} internally</warning>", existing_package.get_pretty_version(), tag = OutputFormatter::escape(&tag)?));
                    }
                    return Ok(());
                }

                if is_very_verbose {
                    self.io
                        .write_error(bformat!("Importing tag {tag} ({version_normalized})"));
                }

                let processed = {
                    let driver = self.driver();
                    self.pre_process(&**driver.borrow(), data, identifier.as_bstr())?
                };
                let loaded = self
                    .loader
                    .cloned()
                    .expect("initialize sets the loader")
                    .load(processed, None)?;
                self.inner.add_package(loaded)?;
                Ok(())
            })();
            if let Err(e) = result {
                if e.is_instanceof::<SecurityException>() {
                    return Err(e);
                }
                if let Some(te) = e.catch::<TransportException>() {
                    self.version_transport_exceptions
                        .update(|version_transport_exceptions| {
                            std::rc::Rc::make_mut(version_transport_exceptions)
                                .entry(BString::from("tags"))
                                .or_default()
                                .insert(tag.clone(), te.clone())
                        });
                    if te.get_code() == 404 {
                        self.empty_references.update(|empty_references| {
                            std::rc::Rc::make_mut(empty_references).push(identifier.clone())
                        });
                    }
                    if self.should_rethrow_transport_exception(te) {
                        return Err(e);
                    }
                }
                if is_very_verbose {
                    let detail = if let Some(te) = e.catch::<TransportException>() {
                        bformat!(
                            "no composer file was found ({} HTTP status code)",
                            te.get_code()
                        )
                    } else {
                        error_message(&e).to_php_string()
                    };
                    self.io.write_error(bformat!(
                        "<warning>Skipped tag {tag}, {detail}</warning>",
                        tag = OutputFormatter::escape(&tag)?
                    ));
                }
                continue;
            }
        }

        if !is_very_verbose {
            self.io.overwrite_error_no_newline("");
        }

        let mut branches = self.driver().borrow_mut().get_branches()?;
        // make sure the root identifier branch gets loaded first
        let root_identifier = self.driver().borrow_mut().get_root_identifier()?;
        if has_root_identifier_composer_json && branches.contains_key(&root_identifier) {
            let mut new_branches: IndexMap<BString, BString> = IndexMap::new();
            new_branches.insert(
                root_identifier.clone(),
                branches.get(&root_identifier).cloned().unwrap_or_default(),
            );
            for (k, v) in branches {
                if !new_branches.contains_key(&k) {
                    new_branches.insert(k, v);
                }
            }
            branches = new_branches;
        }
        let branches = self.filter_branches(branches, root_identifier.as_bstr());

        for (branch, identifier) in branches {
            let msg = bformat!(
                "Reading composer.json of <info>{}</info> (<comment>{}</comment>)",
                self.package_name
                    .cloned()
                    .unwrap_or_else(|| Url::sanitize(&self.url)),
                OutputFormatter::escape(&branch)?
            );
            if is_very_verbose {
                self.io.write_error(&msg);
            } else if is_verbose {
                self.io.overwrite_error_no_newline(&msg);
            }

            let parsed_branch_opt = self.validate_branch(branch.as_bstr());
            if parsed_branch_opt.is_none() {
                if is_very_verbose {
                    self.io.write_error(bformat!(
                        "<warning>Skipped branch {branch}, invalid name</warning>",
                        branch = OutputFormatter::escape(&branch)?
                    ));
                }
                continue;
            }
            let mut parsed_branch = parsed_branch_opt.unwrap();

            // make sure branch packages have a dev flag
            let version: BString;
            if strpos(&parsed_branch, "dev-") == Some(0)
                || VersionParser::DEFAULT_BRANCH_ALIAS == parsed_branch
            {
                version = bformat!("dev-{}", str_replace("#", "+", &branch));
                parsed_branch = BString::from(&str_replace("#", "+", &parsed_branch)[..]);
            } else {
                let prefix = if strpos(&branch, "v") == Some(0) {
                    "v"
                } else {
                    ""
                };
                version = bformat!(
                    "{prefix}{}",
                    preg_replace(r"{(\.9{7})+}", ".x", &parsed_branch)
                );
            }

            let is_default_branch = self.driver().borrow_mut().get_root_identifier()? == branch;
            let cached_package = self.get_cached_package_version(
                version.as_bstr(),
                identifier.as_bstr(),
                is_verbose,
                is_very_verbose,
                is_default_branch,
            )?;
            match cached_package {
                CachedPackageResult::Package(pkg) => {
                    self.inner.add_package(pkg)?;
                    continue;
                }
                CachedPackageResult::Missing => {
                    self.empty_references.update(|empty_references| {
                        std::rc::Rc::make_mut(empty_references).push(identifier.clone())
                    });
                    continue;
                }
                CachedPackageResult::None => {}
            }

            let result: anyhow::Result<()> = (|| -> anyhow::Result<()> {
                let data_opt = self
                    .driver()
                    .borrow_mut()
                    .get_composer_information(identifier.as_bstr())?;
                if data_opt.is_none() {
                    if is_very_verbose {
                        self.io.write_error(bformat!(
                            "<warning>Skipped branch {branch}, no composer file</warning>",
                            branch = OutputFormatter::escape(&branch)?
                        ));
                    }
                    self.empty_references.update(|empty_references| {
                        std::rc::Rc::make_mut(empty_references).push(identifier.clone())
                    });
                    return Ok(());
                }
                let mut data = data_opt.unwrap();

                // branches are always auto-versioned, read value from branch name
                data.insert("version".into(), PhpMixed::string(version.clone()));
                data.insert(
                    "version_normalized".into(),
                    PhpMixed::string(parsed_branch.clone()),
                );

                data.shift_remove(B("default-branch"));
                if self.driver().borrow_mut().get_root_identifier()? == branch {
                    data.insert("default-branch".into(), PhpMixed::Bool(true));
                }

                if is_very_verbose {
                    self.io.write_error(bformat!(
                        "Importing branch {branch} ({})",
                        data.get(B("version"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default()
                    ));
                }

                let package_data = {
                    let driver = self.driver();
                    self.pre_process(&**driver.borrow(), data, identifier.as_bstr())?
                };
                let package = self
                    .loader
                    .cloned()
                    .expect("initialize sets the loader")
                    .load(package_data.clone(), None)?;
                // PHP: `$this->loader instanceof ValidatingArrayLoader`.
                let loader = self.loader.cloned();
                let loader_as_validating = loader
                    .as_ref()
                    .and_then(|l| l.as_any().downcast_ref::<ValidatingArrayLoader>());
                if let Some(validating) = loader_as_validating
                    && !validating.get_warnings().is_empty()
                {
                    return Err(InvalidPackageException::new(
                        validating.get_errors(),
                        validating.get_warnings(),
                        package_data,
                    )
                    .into());
                }
                self.inner.add_package(package)?;
                Ok(())
            })();
            if let Err(e) = result {
                if e.is_instanceof::<SecurityException>() {
                    return Err(e);
                }
                if let Some(te) = e.catch::<TransportException>() {
                    self.version_transport_exceptions
                        .update(|version_transport_exceptions| {
                            std::rc::Rc::make_mut(version_transport_exceptions)
                                .entry(BString::from("branches"))
                                .or_default()
                                .insert(branch.clone(), te.clone())
                        });
                    if te.get_code() == 404 {
                        self.empty_references.update(|empty_references| {
                            std::rc::Rc::make_mut(empty_references).push(identifier.clone())
                        });
                    }
                    if self.should_rethrow_transport_exception(te) {
                        return Err(e);
                    }
                    if is_very_verbose {
                        self.io.write_error(bformat!("<warning>Skipped branch {branch}, no composer file was found ({} HTTP status code)</warning>", te.get_code(), branch = OutputFormatter::escape(&branch)?));
                    }
                    continue;
                }
                if !is_very_verbose {
                    self.io.write_error("");
                }
                self.branch_error_occurred.set(true);
                self.io.write_error(bformat!(
                    "<error>Skipped branch {branch}, {}</error>",
                    error_message(&e),
                    branch = OutputFormatter::escape(&branch)?
                ));
                self.io.write_error("");
                continue;
            }
        }
        self.driver().borrow_mut().cleanup()?;

        if !is_very_verbose {
            self.io.overwrite_error_no_newline("");
        }

        if self.inner.get_packages_internal().is_empty() {
            return Err(InvalidRepositoryException::new(bformat!("No valid composer.json was found in any branch or tag of {}, could not load a package from it.", Url::sanitize(&self.url)))
            .into());
        }

        Ok(())
    }

    fn pre_process(
        &self,
        driver: &dyn VcsDriverInterface,
        mut data: IndexMap<BString, PhpMixed>,
        identifier: &BStr,
    ) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        // keep the name of the main identifier for all packages
        // this ensures that a package can be renamed in one place and that all old tags
        // will still be installable using that new name without requiring re-tagging
        let data_package_name = data.get(B("name")).and_then(|v| v.as_string());
        let name_value = self
            .package_name
            .cloned()
            .filter(|s| !s.is_empty())
            .or(data_package_name.map(bstr::BString::from));
        data.insert(
            "name".into(),
            match name_value {
                Some(n) => PhpMixed::string(n),
                None => PhpMixed::Null,
            },
        );

        // only a Composer repository can vouch for a publication date, the package's own composer.json cannot
        data.shift_remove(B("published-time"));

        if !data.contains_key(B("dist")) {
            let dist = driver.get_dist(identifier)?;
            data.insert(
                "dist".into(),
                match dist {
                    Some(m) => PhpMixed::Array(
                        m.into_iter()
                            .map(|(k, v)| (k, PhpMixed::string(v)))
                            .collect(),
                    ),
                    None => PhpMixed::Null,
                },
            );
        }
        if !data.contains_key(B("source")) {
            let source = driver.get_source(identifier)?;
            data.insert(
                "source".into(),
                PhpMixed::Array(
                    source
                        .into_iter()
                        .map(|(k, v)| (k, PhpMixed::string(v)))
                        .collect(),
                ),
            );
        }

        // if custom dist info is provided but does not provide a reference, copy the source reference to it
        let dist_is_array = matches!(data.get(B("dist")), Some(PhpMixed::Array(_)));
        let dist_lacks_reference = data
            .get(B("dist"))
            .and_then(|v| match v {
                PhpMixed::Array(m) => Some(!m.contains_key(B("reference"))),
                _ => None,
            })
            .unwrap_or(false);
        let source_reference = data.get(B("source")).and_then(|v| match v {
            PhpMixed::Array(m) => m.get(B("reference")).cloned(),
            _ => None,
        });
        if dist_is_array
            && dist_lacks_reference
            && source_reference.is_some()
            && let Some(PhpMixed::Array(dist_map)) = data.get_mut(B("dist"))
        {
            dist_map.insert("reference".into(), source_reference.unwrap());
        }

        Ok(data)
    }

    /// Restricts the branches to the ones matching "only-branches" and not matching
    /// "exclude-branches", the default branch is always kept and branches required by the root
    /// package bypass "only-branches"
    fn filter_branches(
        &self,
        mut branches: IndexMap<BString, BString>,
        root_identifier: &BStr,
    ) -> IndexMap<BString, BString> {
        if self.only_branches_regex.is_none() && self.exclude_branches_regex.is_none() {
            return branches;
        }

        branches.retain(|branch, identifier| {
            // svn's root identifier is the trunk identifier (e.g. /trunk/@123) and not a branch name
            if branch == root_identifier || identifier == root_identifier {
                return true;
            }
            let reason = if let Some(only_branches_regex) = &self.only_branches_regex
                && !preg_is_match(only_branches_regex, branch)
                && !self.is_required_by_root(branch.as_bstr())
            {
                "not matching the only-branches filter"
            } else if let Some(exclude_branches_regex) = &self.exclude_branches_regex
                && preg_is_match(exclude_branches_regex, branch)
            {
                "matching the exclude-branches filter"
            } else {
                return true;
            };
            if self.is_very_verbose {
                self.io.write_error(bformat!(
                    "<warning>Skipped branch {branch}, {reason}</warning>",
                    branch = OutputFormatter::escape(branch)
                        .expect("OutputFormatter::escape never fails")
                ));
            }
            false
        });

        branches
    }

    fn is_required_by_root(&self, branch: &BStr) -> bool {
        // without a known package name we can't tell which requirements apply to this repo
        let Some(package_name) = self.package_name.cloned() else {
            return false;
        };

        let root_required_branches = self.root_required_branches.cloned();
        let Some(required) = root_required_branches.get(&strtolower(&package_name)) else {
            return false;
        };

        // match the version initialize() loads, which turns # into +
        self.version_parser
            .cloned()
            .expect("initialize sets the version parser")
            .normalize_branch(branch)
            .is_ok_and(|normalized| required.contains(&str_replace("#", "+", &normalized)))
    }

    fn create_branch_filter_regex(
        repo_config: &IndexMap<BString, PhpMixed>,
        url: &BStr,
        key: &BStr,
    ) -> anyhow::Result<Option<BString>> {
        let Some(filter) = repo_config.get(key).filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let patterns: Option<Vec<BString>> = match filter {
            PhpMixed::List(_) | PhpMixed::Array(_) => filter
                .values()
                .into_iter()
                .map(|item| item.as_string().map(BString::from))
                .collect(),
            _ => None,
        };
        let Some(patterns) = patterns else {
            return Err(InvalidArgumentException::new(bformat!(
                "\"{key}\" key for repository {} should be an array of strings",
                Url::sanitize(url)
            ))
            .into());
        };
        // excluding nothing needs no filtering, whereas an empty only-branches list keeps only the default branch
        if key == "exclude-branches" && patterns.is_empty() {
            return Ok(None);
        }

        // branch names are case-sensitive, unlike package names
        Ok(Some(package_names_to_regexp(&patterns, "{^(?:%s)$}D")))
    }

    fn validate_branch(&self, branch: &BStr) -> Option<BString> {
        let result = self
            .version_parser
            .cloned()
            .expect("initialize sets the version parser")
            .normalize_branch(branch);
        if let Ok(normalized_branch) = result {
            // validate that the branch name has no weird characters conflicting with constraints
            if self
                .version_parser
                .cloned()
                .expect("initialize sets the version parser")
                .parse_constraints(&normalized_branch)
                .is_ok()
            {
                return Some(normalized_branch);
            }
        }

        None
    }

    fn validate_tag(&self, version: &BStr) -> Option<BString> {
        self.version_parser
            .cloned()
            .expect("initialize sets the version parser")
            .normalize(version, None)
            .ok()
    }

    fn get_cached_package_version(
        &self,
        version: &BStr,
        identifier: &BStr,
        is_verbose: bool,
        is_very_verbose: bool,
        is_default_branch: bool,
    ) -> anyhow::Result<CachedPackageResult> {
        if self.version_cache.is_none() {
            return Ok(CachedPackageResult::None);
        }

        let mut cached_package = self
            .version_cache
            .as_ref()
            .unwrap()
            .get_version_package(version, identifier)?;
        if matches!(cached_package, VersionCacheResult::Missing) {
            if is_very_verbose {
                self.io.write_error(bformat!("<warning>Skipped {}, no composer file (cached from ref {identifier})</warning>", OutputFormatter::escape(version)?));
            }

            return Ok(CachedPackageResult::Missing);
        }

        if let VersionCacheResult::Package(ref mut data) = cached_package {
            let msg = bformat!(
                "Found cached composer.json of <info>{}</info> (<comment>{}</comment>)",
                self.package_name
                    .cloned()
                    .unwrap_or_else(|| Url::sanitize(&self.url)),
                OutputFormatter::escape(version)?
            );
            if is_very_verbose {
                self.io.write_error(&msg);
            } else if is_verbose {
                self.io.overwrite_error_no_newline(&msg);
            }

            data.shift_remove(B("default-branch"));
            if is_default_branch {
                data.insert("default-branch".into(), PhpMixed::Bool(true));
            }

            let name = BString::from(
                data.get(B("name"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
            );
            let version_normalized = BString::from(
                data.get(B("version_normalized"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
            );
            if let Some(existing_package) = self.inner.find_package_internal(
                name.as_bstr(),
                FindPackageConstraint::Constraint(
                    SimpleConstraint::new("=", BString::from(&version_normalized[..]), None).into(),
                ),
            )? {
                if is_very_verbose {
                    self.io.write_error(bformat!("<warning>Skipped cached version {}, it conflicts with an another tag ({}) as both resolve to {version_normalized} internally</warning>", OutputFormatter::escape(version)?, existing_package.get_pretty_version()));
                }
                cached_package = VersionCacheResult::None;
            }
        }

        if let VersionCacheResult::Package(data) = cached_package {
            let loaded = self
                .loader
                .cloned()
                .expect("initialize sets the loader")
                .load(data, None)?;
            return Ok(CachedPackageResult::Package(loaded));
        }

        Ok(CachedPackageResult::None)
    }

    fn should_rethrow_transport_exception(&self, e: &TransportException) -> bool {
        matches!(e.get_code(), 401 | 403 | 429) || e.get_code() >= 500
    }
}

impl_php_class!(VcsRepository, r"Composer\Repository\VcsRepository");

impl RepositoryInterface for VcsRepository {
    // The structural methods are inherited from ArrayRepository in PHP, where the lazy package load
    // is driven by the overridden initialize(). Here each one first ensures that load has happened
    // (see ensure_initialized), then delegates to the inner ArrayRepository.
    fn count(&self) -> anyhow::Result<usize> {
        self.ensure_initialized()?;
        self.inner.count()
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        self.ensure_initialized()?;
        self.inner.has_package(package)
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        self.ensure_initialized()?;
        self.inner.find_package(name, constraint)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.ensure_initialized()?;
        self.inner.find_packages(name, constraint)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.ensure_initialized()?;
        self.inner.get_packages()
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<shirabe_semver::constraint::AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        self.ensure_initialized()?;
        self.inner.load_packages(
            package_name_map,
            acceptable_stabilities,
            stability_flags,
            already_loaded,
        )
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        self.ensure_initialized()?;
        self.inner.search(query, mode, r#type)
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        self.ensure_initialized()?;
        self.inner.get_providers(package_name)
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        Ok(VcsRepository::get_repo_name(self))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        self.inner.set_self_handle(weak);
    }
}

#[derive(Debug)]
enum CachedPackageResult {
    None,
    Missing,
    Package(PackageInterfaceHandle),
}
