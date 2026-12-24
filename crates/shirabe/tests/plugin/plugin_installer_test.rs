//! ref: composer/tests/Composer/Test/Plugin/PluginInstallerTest.php sha1:3c8be3e400e53e5f6dd10fe76369e83e361dfc7d

use crate::async_runtime::run;
use crate::php_worker::{load_composer_php_runtime, lock_php_worker};
use crate::test_case::{get_package, get_unique_tmp_directory};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::autoload::AutoloadGenerator;
use shirabe::composer::{Composer, ComposerHandle, PartialOrFullComposer};
use shirabe::config::Config;
use shirabe::dependency_resolver::operation::AnyOperation;
use shirabe::downloader::{DownloadManagerInterface, DownloaderInterface};
use shirabe::event_dispatcher::EventDispatcher;
use shirabe::factory::DisablePlugins;
use shirabe::installer::{
    InstallationManager, InstallationManagerInterface, InstallerInterface, PluginInstaller,
};
use shirabe::io::{BufferIO, IOInterface};
use shirabe::json::JsonFile;
use shirabe::package::loader::{ArrayLoader, JsonLoader, JsonLoaderInput};
use shirabe::package::{
    CompletePackageHandle, Link, Locker, LockerInterface, PackageInterfaceHandle, RootPackageHandle,
};
use shirabe::php_worker::call::PhpCall;
use shirabe::php_worker::proxy::{__as_php_capability_proxy, __as_php_plugin_proxy};
use shirabe::php_worker::rpc::entity::entity_value;
use shirabe::plugin::{CapabilityArgument, Capable, PluginInterface, PluginManager};
use shirabe::repository::{
    InstalledArrayRepository, InstalledRepositoryInterfaceHandle, RepositoryInterfaceHandle,
    RepositoryManagerInterface,
};
use shirabe::util::r#loop::Loop;
use shirabe::util::{HttpDownloader, Platform, ProcessExecutor};
use shirabe_php_rpc::RpcValue;
use shirabe_php_shim::{
    Catch as _, Error, PhpMixed, PhpProp, RuntimeException, ToPhpString, TypeError,
    UnexpectedValueException, bformat, error_message, path_from_bytes, path_to_bytes,
};
use shirabe_semver::VersionParser;
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

/// `__DIR__ . '/Fixtures'` of the upstream test class.
fn fixtures_dir() -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test/Plugin/Fixtures");
    dir.canonicalize()
        .expect("the Composer checkout must provide the plugin fixtures")
}

/// Shirabe-owned fixtures with no upstream counterpart (see `subscriber_test.rs`).
fn shirabe_fixtures_dir() -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plugin/fixtures");
    dir.canonicalize()
        .expect("the Shirabe plugin fixtures directory must exist")
}

// PHP mocks `Composer\Downloader\DownloadManager`; install/update/remove resolve to null and the
// other methods are never reached by these tests.
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_download_manager {
    use super::*;

    mockall::mock! {
        #[derive(Debug)]
        pub DownloadManager {}
        #[async_trait::async_trait(?Send)]
        impl DownloadManagerInterface for DownloadManager {
            fn set_prefer_source(&self, prefer_source: bool);
            fn set_prefer_dist(&self, prefer_dist: bool);
            fn get_downloader_for_package(
                &self,
                package: PackageInterfaceHandle,
            ) -> anyhow::Result<Option<std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>>>;
            async fn download(
                &self,
                package: PackageInterfaceHandle,
                target_dir: &std::path::Path,
                prev_package: Option<PackageInterfaceHandle>,
            ) -> anyhow::Result<Option<PhpMixed>>;
            async fn prepare(
                &self,
                r#type: &bstr::BStr,
                package: PackageInterfaceHandle,
                target_dir: &std::path::Path,
                prev_package: Option<PackageInterfaceHandle>,
            ) -> anyhow::Result<Option<PhpMixed>>;
            async fn install(
                &self,
                package: PackageInterfaceHandle,
                target_dir: &std::path::Path,
            ) -> anyhow::Result<Option<PhpMixed>>;
            async fn update(
                &self,
                initial: PackageInterfaceHandle,
                target: PackageInterfaceHandle,
                target_dir: &std::path::Path,
            ) -> anyhow::Result<Option<PhpMixed>>;
            async fn remove(
                &self,
                package: PackageInterfaceHandle,
                target_dir: &std::path::Path,
            ) -> anyhow::Result<Option<PhpMixed>>;
            async fn cleanup(
                &self,
                r#type: &bstr::BStr,
                package: PackageInterfaceHandle,
                target_dir: &std::path::Path,
                prev_package: Option<PackageInterfaceHandle>,
            ) -> anyhow::Result<Option<PhpMixed>>;
        }
    }
}
use mock_download_manager::MockDownloadManager;

/// PHP mocks `Composer\Repository\RepositoryManager` so that getLocalRepository returns the
/// test repository; the other methods are never reached.
#[derive(Debug)]
struct MockRepositoryManager {
    local: PhpProp<RepositoryInterfaceHandle>,
    repositories: Vec<RepositoryInterfaceHandle>,
}

impl RepositoryManagerInterface for MockRepositoryManager {
    fn get_local_repository(&self) -> RepositoryInterfaceHandle {
        self.local.cloned()
    }

    fn get_repositories(&self) -> Vec<RepositoryInterfaceHandle> {
        self.repositories.clone()
    }

    fn create_repository(
        &self,
        _type: &BStr,
        _config: IndexMap<BString, PhpMixed>,
        _name: Option<&bstr::BStr>,
    ) -> anyhow::Result<RepositoryInterfaceHandle> {
        unimplemented!("not exercised by PluginInstallerTest")
    }

    fn add_repository(&self, _repository: RepositoryInterfaceHandle) {
        unimplemented!("not exercised by PluginInstallerTest")
    }

    fn set_local_repository(&self, repository: RepositoryInterfaceHandle) {
        self.local.set(repository);
    }

    fn restore_http_headers(&self, _package: PackageInterfaceHandle) -> anyhow::Result<()> {
        unimplemented!("not exercised by PluginInstallerTest")
    }

    fn remove_restorable_http_headers(
        &self,
        _package: PackageInterfaceHandle,
        _data: IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        unimplemented!("not exercised by PluginInstallerTest")
    }

    fn get_http_downloader(&self) -> std::rc::Rc<HttpDownloader> {
        unimplemented!("not exercised by PluginInstallerTest")
    }
}

/// PHP mocks `Composer\Installer\InstallationManager` so that getInstallPath maps a package to
/// `__DIR__.'/Fixtures/'.$package->getPrettyName()`; every other method keeps the PHPUnit mock
/// default (no-op / falsy).
#[derive(Debug, Default)]
struct MockInstallationManager {
    /// The package which is only seen as installed from the second check on, with its real path.
    installed_elsewhere: Option<(BString, std::path::PathBuf)>,
    installed_elsewhere_calls: std::rc::Rc<std::cell::Cell<usize>>,
    installed_elsewhere_initialized: std::cell::Cell<bool>,
}

/// `__DIR__.'/Fixtures/'.$package->getPrettyName()`.
fn fixture_path(package: &PackageInterfaceHandle) -> std::path::PathBuf {
    let upstream = fixtures_dir().join(path_from_bytes(&package.get_pretty_name()));
    if upstream.exists() {
        return upstream;
    }
    // Shirabe-specific fixtures (subscriber_test) live next to this test binary.
    shirabe_fixtures_dir().join(path_from_bytes(&package.get_pretty_name()))
}

#[async_trait::async_trait(?Send)]
impl InstallationManagerInterface for MockInstallationManager {
    fn add_installer(&self, _installer: std::rc::Rc<dyn InstallerInterface>) {}

    fn remove_installer(&self, _installer: &dyn InstallerInterface) {}

    fn disable_plugins(&self) {}

    fn is_package_installed(
        &self,
        _repo: &InstalledRepositoryInterfaceHandle,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<bool> {
        if let Some((name, _)) = &self.installed_elsewhere
            && package.get_name() == *name
        {
            let calls = self.installed_elsewhere_calls.get();
            self.installed_elsewhere_calls.set(calls + 1);
            if calls == 0 {
                return Ok(false);
            }
            self.installed_elsewhere_initialized.set(true);
            return Ok(true);
        }

        Ok(fixture_path(&package).is_dir())
    }

    fn ensure_binaries_presence(&self, _package: PackageInterfaceHandle) -> anyhow::Result<()> {
        Ok(())
    }

    async fn execute(
        &self,
        _repo: &InstalledRepositoryInterfaceHandle,
        _operations: Vec<std::rc::Rc<AnyOperation>>,
        _dev_mode: bool,
        _run_scripts: bool,
        _download_only: bool,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn get_install_path(
        &self,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<std::path::PathBuf>> {
        if let Some((name, real_path)) = &self.installed_elsewhere
            && package.get_name() == *name
        {
            if !self.installed_elsewhere_initialized.get() {
                return Err(
                    TypeError::new("Install path requested before isInstalled was called").into(),
                );
            }
            return Ok(Some(real_path.clone()));
        }
        Ok(Some(fixture_path(&package)))
    }

    fn set_output_progress(&self, _output_progress: bool) {}

    async fn notify_installs(&self, _io: std::rc::Rc<dyn IOInterface>) {}
}

/// Equivalent to PHP setUp()'s `new InstallationManager(...)`, used only to satisfy
/// `Locker::new`'s concrete constructor argument (PHP hands the same InstallationManager mock to
/// the Locker, which never touches it in these tests).
fn locker_installation_manager(
    io: &std::rc::Rc<dyn IOInterface>,
) -> std::rc::Rc<InstallationManager> {
    let config = std::rc::Rc::new(Config::new(false, None));
    let http_downloader = std::rc::Rc::new(
        HttpDownloader::new(
            io.clone(),
            config,
            shirabe::util::StreamContextOptions::new(),
            true,
        )
        .unwrap(),
    );
    let r#loop = std::rc::Rc::new(Loop::new(http_downloader, None));
    std::rc::Rc::new(InstallationManager::new(r#loop, io.clone(), None))
}

#[derive(Debug)]
pub(crate) struct SetUp {
    pub(crate) io: std::rc::Rc<BufferIO>,
    io_dyn: std::rc::Rc<dyn IOInterface>,
    pub(crate) pm: std::rc::Rc<std::cell::RefCell<PluginManager>>,
    autoload_generator: std::rc::Rc<AutoloadGenerator>,
    packages: Vec<PackageInterfaceHandle>,
    pub(crate) repository: InstalledRepositoryInterfaceHandle,
    // Keeps the Composer alive; PluginManager only holds a weak back-reference to it.
    pub(crate) composer: ComposerHandle,
    // PHP's tearDown() removes this directory; TempDir does the same on drop.
    directory: tempfile::TempDir,
}

pub(crate) fn set_up() -> SetUp {
    let loader = JsonLoader::new(Box::new(ArrayLoader::new(None, false)));
    let mut packages = vec![];
    let directory = get_unique_tmp_directory();
    let directory_path = directory.path();
    for i in 1..=10 {
        std::fs::create_dir_all(
            directory_path.join(path_from_bytes(&bformat!("Fixtures/plugin-v{i}"))),
        )
        .unwrap();
        packages.push(
            loader
                .load(JsonLoaderInput::String(
                    path_to_bytes(
                        &fixtures_dir()
                            .join(path_from_bytes(&bformat!("plugin-v{i}/composer.json"))),
                    )
                    .into(),
                ))
                .unwrap(),
        );
    }

    let mut dm = MockDownloadManager::new();
    dm.expect_install().returning(|_, _| Ok(None));
    dm.expect_update().returning(|_, _, _| Ok(None));
    dm.expect_remove().returning(|_, _| Ok(None));

    let repository =
        InstalledRepositoryInterfaceHandle::new(InstalledArrayRepository::new().unwrap());

    let repository_manager = MockRepositoryManager {
        local: PhpProp::new(repository.as_repository_handle()),
        repositories: vec![],
    };

    let installation_manager = MockInstallationManager::default();

    let io = std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap());
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let composer_rc = std::rc::Rc::new(PartialOrFullComposer::Full(Composer::new()));
    let composer = ComposerHandle::from_rc_unchecked(composer_rc.clone());

    // PHP hands the AutoloadGenerator a mocked EventDispatcher (disabled constructor); the Rust
    // AutoloadGenerator requires a concrete EventDispatcher, and none of these tests reach it.
    let dispatcher = std::rc::Rc::new(EventDispatcher::new(
        composer.upcast().downgrade(),
        io_dyn.clone(),
        None,
    ));
    let autoload_generator =
        std::rc::Rc::new(AutoloadGenerator::new(dispatcher, Some(io_dyn.clone())));

    let config = Config::new(false, None);
    let mut config_section: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_section.insert(
        "vendor-dir".into(),
        PhpMixed::string(bstr::BString::from(path_to_bytes(
            &directory_path.join("Fixtures/"),
        ))),
    );
    config_section.insert(
        "home".into(),
        PhpMixed::string(bstr::BString::from(path_to_bytes(
            &directory_path.join("Fixtures"),
        ))),
    );
    config_section.insert(
        "bin-dir".into(),
        PhpMixed::string(bstr::BString::from(path_to_bytes(
            &directory_path.join("Fixtures/bin"),
        ))),
    );
    config_section.insert("allow-plugins".into(), PhpMixed::Bool(true));
    let mut merged: IndexMap<BString, PhpMixed> = IndexMap::new();
    merged.insert("config".into(), PhpMixed::Array(config_section));
    config.merge(&merged, Config::SOURCE_UNKNOWN);

    {
        let c = &composer;
        c.set_config(std::rc::Rc::new(config));
        c.set_download_manager(std::rc::Rc::new(dm));
        c.set_repository_manager(std::rc::Rc::new(repository_manager));
        c.set_installation_manager(std::rc::Rc::new(installation_manager));
        c.set_autoload_generator(autoload_generator.clone());
    }
    let real_dispatcher = std::rc::Rc::new(EventDispatcher::new(
        composer.upcast().downgrade(),
        io_dyn.clone(),
        None,
    ));
    composer.set_event_dispatcher(real_dispatcher);
    composer.set_package(
        RootPackageHandle::new(
            BString::from("dummy/root"),
            BString::from("1.0.0.0"),
            BString::from("1.0.0"),
        )
        .into(),
    );
    {
        let json_file = JsonFile::new(
            path_from_bytes(Platform::get_dev_null()),
            None,
            Some(io_dyn.clone()),
        )
        .unwrap();
        let process = std::rc::Rc::new(ProcessExecutor::new(Some(io_dyn.clone())));
        let locker: std::rc::Rc<dyn LockerInterface> = std::rc::Rc::new(Locker::new(
            io_dyn.clone(),
            json_file,
            locker_installation_manager(&io_dyn),
            "{}",
            process,
        ));
        composer.set_locker(locker);
    }

    let pm = std::rc::Rc::new(std::cell::RefCell::new(
        PluginManager::new(
            io_dyn.clone(),
            composer.downgrade(),
            None,
            DisablePlugins::None,
        )
        .unwrap(),
    ));
    composer.set_plugin_manager(pm.clone());

    SetUp {
        io,
        io_dyn,
        pm,
        autoload_generator,
        packages,
        repository,
        composer,
        directory,
    }
}

/// PHPUnit asserts `$plugins[$i]->version` etc.; the plugin entity lives in the PHP child, so
/// the property is read over RPC through the proxy's test helper.
fn plugin_property(plugin: &std::rc::Rc<dyn PluginInterface>, name: &BStr) -> bstr::BString {
    let proxy =
        __as_php_plugin_proxy(&**plugin).expect("registered plugins are PHP-backed proxies");
    match proxy.__get_property(BStr::new(name)).unwrap() {
        PhpMixed::String(s) => s,
        other => panic!(
            "property `{name}` is not a string: {other:?}",
            name = name.display_lossy()
        ),
    }
}

pub(crate) fn new_installer(set_up: &SetUp) -> PluginInstaller {
    PluginInstaller::new(
        set_up.io_dyn.clone(),
        set_up.composer.upcast().downgrade(),
        None,
        None,
    )
    .unwrap()
}

#[test]
fn test_install_new_plugin() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // PHP: $this->repository->getPackages() returns [].
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.install(&set_up.repository, set_up.packages[0].clone())).unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    assert_eq!(
        "installer-v1",
        plugin_property(&plugins[0], BStr::new("version"))
    );
    assert_eq!("activate v1\n", set_up.io.get_output());
}

#[test]
fn test_plugin_failing_to_load_names_the_plugin() {
    let _worker = lock_php_worker();
    let set_up = set_up();

    let e = set_up
        .pm
        .borrow_mut()
        .register_package(set_up.packages[9].clone(), false, false)
        .expect_err("Expected the plugin load failure to abort");

    let e = e.catch::<RuntimeException>().unwrap();
    assert!(
        e.get_message()
            .contains_str("The \"plugin-v10\" plugin failed to load: "),
        "{e:?}"
    );
    assert!(e.get_message().contains_str("\"--no-plugins\""), "{e:?}");
    assert!(e.get_previous().unwrap().is_instanceof::<Error>());
}

#[test]
fn test_install_plugin_with_root_package_having_files_autoload() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // PHP: $this->repository->getPackages() returns [].
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    set_up.autoload_generator.set_dev_mode(true);
    let files_autoload = fixtures_dir()
        .join("files_autoload_which_should_not_run.php")
        .to_path_buf();
    let mut autoload: IndexMap<BString, PhpMixed> = IndexMap::new();
    autoload.insert(
        "files".into(),
        PhpMixed::List(vec![PhpMixed::string(path_to_bytes(&files_autoload))]),
    );
    let root = set_up.composer.get_package().clone();
    root.set_autoload(autoload.clone());
    root.set_dev_autoload(autoload);

    run(installer.install(&set_up.repository, set_up.packages[0].clone())).unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    assert_eq!("activate v1\n", set_up.io.get_output());
    assert_eq!(
        "installer-v1",
        plugin_property(&plugins[0], BStr::new("version"))
    );
}

/// Makes the first plugin package require `dependency` besides the plugin API.
fn require_dependency(set_up: &SetUp, dependency: &BStr) {
    let link = |target: &BStr, constraint: &BStr| {
        (
            target.to_owned(),
            Link::new(
                set_up.packages[0].get_name(),
                target.to_owned(),
                VersionParser.parse_constraints(constraint).unwrap(),
                Some(Link::TYPE_REQUIRE.to_owned()),
                Some(constraint.to_owned()),
            ),
        )
    };
    set_up.packages[0].__set_requires(IndexMap::from([
        link(BStr::new("composer-plugin-api"), BStr::new("^2.0")),
        link(dependency, BStr::new("*")),
    ]));
}

#[test]
fn test_install_plugin_skips_autoload_of_dependencies_missing_from_their_install_path() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // e.g. a package installed outside of vendor/ by an installer which is not registered yet
    let dependency = get_package("dummy/not-at-install-path", "1.0.0");
    dependency.__set_autoload(IndexMap::from([
        (
            "classmap".into(),
            PhpMixed::List(vec![PhpMixed::string(BString::from("src/"))]),
        ),
        (
            "files".into(),
            PhpMixed::List(vec![PhpMixed::string(BString::from("bootstrap.php"))]),
        ),
    ]));
    require_dependency(&set_up, BStr::new("dummy/not-at-install-path"));

    set_up.repository.add_package(dependency).unwrap();
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.install(&set_up.repository, set_up.packages[0].clone())).unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    assert_eq!(
        "installer-v1",
        plugin_property(&plugins[0], BStr::new("version"))
    );
    assert_eq!("activate v1\n", set_up.io.get_output());
}

#[test]
fn test_install_plugin_autoloads_missing_dependencies_once_install_path_is_known() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    let dependency = get_package("dummy/installed-elsewhere", "1.0.0");
    dependency.__set_autoload(IndexMap::from([(
        "classmap".into(),
        PhpMixed::List(vec![PhpMixed::string(BString::from("src/"))]),
    )]));
    require_dependency(&set_up, BStr::new("dummy/installed-elsewhere"));

    let real_path = set_up.directory.path().join("custom/installed-elsewhere");
    std::fs::create_dir_all(real_path.join("src")).unwrap();
    std::fs::write(
        real_path.join("src/Foo.php"),
        "<?php class PluginDependencyInstalledElsewhere {}",
    )
    .unwrap();

    // the first check is answered by the default installer, later ones as if the plugin registered an
    // installer for it which, like some real ones, only knows the install path once isInstalled was called
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    set_up
        .composer
        .set_installation_manager(std::rc::Rc::new(MockInstallationManager {
            installed_elsewhere: Some(("dummy/installed-elsewhere".into(), real_path)),
            installed_elsewhere_calls: calls.clone(),
            installed_elsewhere_initialized: std::cell::Cell::new(false),
        }));

    set_up.repository.add_package(dependency).unwrap();
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.install(&set_up.repository, set_up.packages[0].clone())).unwrap();

    assert_eq!("activate v1\n", set_up.io.get_output());
    assert_eq!(2, calls.get());
    assert_eq!(
        RpcValue::Bool(true),
        PhpCall::Function(BStr::new("class_exists"))
            .run::<RpcValue>(vec![RpcValue::string("PluginDependencyInstalledElsewhere")])
            .unwrap()
    );
}

#[test]
fn test_install_multiple_plugins() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // PHP: $this->repository->getPackages() returns [$this->packages[3]].
    set_up
        .repository
        .add_package(set_up.packages[3].clone())
        .unwrap();
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.install(&set_up.repository, set_up.packages[3].clone())).unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    assert_eq!("plugin1", plugin_property(&plugins[0], BStr::new("name")));
    assert_eq!(
        "installer-v4",
        plugin_property(&plugins[0], BStr::new("version"))
    );
    assert_eq!("plugin2", plugin_property(&plugins[1], BStr::new("name")));
    assert_eq!(
        "installer-v4",
        plugin_property(&plugins[1], BStr::new("version"))
    );
    assert_eq!(
        "activate v4-plugin1\nactivate v4-plugin2\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_upgrade_with_new_class_name() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // PHP: getPackages returns [$this->packages[0]]; hasPackage answers (true, false), which a
    // real repository seeded with the initial package reproduces naturally.
    set_up
        .repository
        .add_package(set_up.packages[0].clone())
        .unwrap();
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.update(
        &set_up.repository,
        set_up.packages[0].clone(),
        set_up.packages[1].clone(),
    ))
    .unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    // PHP: assertCount(1, $plugins); $plugins[1]->version — unset() keeps array keys, so the
    // remaining plugin sits at key 1. The Vec port reindexes; the remaining plugin is [0].
    assert_eq!(1, plugins.len());
    assert_eq!(
        "installer-v2",
        plugin_property(&plugins[0], BStr::new("version"))
    );
    assert_eq!(
        "activate v1\ndeactivate v1\nactivate v2\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_uninstall() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    set_up
        .repository
        .add_package(set_up.packages[0].clone())
        .unwrap();
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.uninstall(&set_up.repository, set_up.packages[0].clone())).unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    assert_eq!(0, plugins.len());
    assert_eq!(
        "activate v1\ndeactivate v1\nuninstall v1\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_upgrade_with_same_class_name() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // PHP: getPackages returns [$this->packages[1]]; hasPackage answers (true, false).
    set_up
        .repository
        .add_package(set_up.packages[1].clone())
        .unwrap();
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.update(
        &set_up.repository,
        set_up.packages[1].clone(),
        set_up.packages[2].clone(),
    ))
    .unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    assert_eq!(
        "installer-v3",
        plugin_property(&plugins[0], BStr::new("version"))
    );
    assert_eq!(
        "activate v2\ndeactivate v2\nactivate v3\n",
        set_up.io.get_output()
    );
}

#[test]
fn test_register_plugin_only_one_time() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // PHP: $this->repository->getPackages() returns [].
    let installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    run(installer.install(&set_up.repository, set_up.packages[0].clone())).unwrap();
    run(installer.install(
        &set_up.repository,
        PackageInterfaceHandle::dup(&set_up.packages[0]),
    ))
    .unwrap();

    let pm = set_up.pm.borrow();
    let plugins = pm.get_plugins();
    assert_eq!(1, plugins.len());
    assert_eq!(
        "installer-v1",
        plugin_property(&plugins[0], BStr::new("version"))
    );
    assert_eq!("activate v1\n", set_up.io.get_output());
}

/// PHP `setPluginApiVersionWithPlugins`: swaps in a plugin manager reporting
/// `new_plugin_api_version` (PHP mocks `getPluginApiVersion`; the Rust seam is
/// `__set_plugin_api_version`) and a local repository holding the internal composer-plugin-api
/// package plus `plugins` (PHP mocks `getPackages`), then loads the installed plugins.
fn set_plugin_api_version_with_plugins(
    set_up: &SetUp,
    new_plugin_api_version: &BStr,
    plugins: Vec<PackageInterfaceHandle>,
) -> std::rc::Rc<std::cell::RefCell<PluginManager>> {
    let pm = std::rc::Rc::new(std::cell::RefCell::new(
        PluginManager::new(
            set_up.io_dyn.clone(),
            set_up.composer.downgrade(),
            None,
            DisablePlugins::None,
        )
        .unwrap(),
    ));
    pm.borrow_mut()
        .__set_plugin_api_version(BStr::new(new_plugin_api_version));
    set_up.composer.set_plugin_manager(pm.clone());

    let plug_api_internal_package: PackageInterfaceHandle = CompletePackageHandle::new(
        BString::from("composer-plugin-api"),
        VersionParser
            .normalize(new_plugin_api_version, None)
            .unwrap(),
        new_plugin_api_version.to_php_string(),
    )
    .into();
    let repository =
        InstalledRepositoryInterfaceHandle::new(InstalledArrayRepository::new().unwrap());
    repository.add_package(plug_api_internal_package).unwrap();
    for plugin in plugins {
        repository.add_package(plugin).unwrap();
    }
    set_up
        .composer
        .get_repository_manager()
        .set_local_repository(repository.as_repository_handle());

    pm.borrow_mut().load_installed_plugins().unwrap();
    pm
}

#[test]
fn test_star_plugin_version_works_with_any_api_version() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    let star_version_plugin = || vec![PackageInterfaceHandle::dup(&set_up.packages[4])];

    let pm =
        set_plugin_api_version_with_plugins(&set_up, BStr::new("1.0.0"), star_version_plugin());
    assert_eq!(1, pm.borrow().get_plugins().len());

    let pm =
        set_plugin_api_version_with_plugins(&set_up, BStr::new("1.9.9"), star_version_plugin());
    assert_eq!(1, pm.borrow().get_plugins().len());

    let pm =
        set_plugin_api_version_with_plugins(&set_up, BStr::new("2.0.0-dev"), star_version_plugin());
    assert_eq!(1, pm.borrow().get_plugins().len());

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("100.0.0-stable"),
        star_version_plugin(),
    );
    assert_eq!(1, pm.borrow().get_plugins().len());
}

#[test]
fn test_plugin_constraint_works_only_with_certain_api_version() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    let plugin_with_api_constraint = || vec![PackageInterfaceHandle::dup(&set_up.packages[5])];

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("1.0.0"),
        plugin_with_api_constraint(),
    );
    assert_eq!(0, pm.borrow().get_plugins().len());

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("1.1.9"),
        plugin_with_api_constraint(),
    );
    assert_eq!(0, pm.borrow().get_plugins().len());

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("1.2.0"),
        plugin_with_api_constraint(),
    );
    assert_eq!(1, pm.borrow().get_plugins().len());

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("1.9.9"),
        plugin_with_api_constraint(),
    );
    assert_eq!(1, pm.borrow().get_plugins().len());
}

#[test]
fn test_plugin_range_constraints_work_only_with_certain_api_version() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    let plugin_with_api_constraint = || vec![PackageInterfaceHandle::dup(&set_up.packages[6])];

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("1.0.0"),
        plugin_with_api_constraint(),
    );
    assert_eq!(0, pm.borrow().get_plugins().len());

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("3.0.0"),
        plugin_with_api_constraint(),
    );
    assert_eq!(1, pm.borrow().get_plugins().len());

    let pm = set_plugin_api_version_with_plugins(
        &set_up,
        BStr::new("5.5.0"),
        plugin_with_api_constraint(),
    );
    assert_eq!(0, pm.borrow().get_plugins().len());
}

#[test]
fn test_command_provider_capability() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    // PHP mocks the repository so getPackages() returns [$this->packages[7]] (plugin-v8);
    // the real InstalledArrayRepository reaches the same state by adding the package.
    set_up
        .repository
        .add_package(set_up.packages[7].clone())
        .unwrap();
    let _installer = new_installer(&set_up);
    set_up.pm.borrow_mut().load_installed_plugins().unwrap();

    let mut ctor_args = IndexMap::new();
    ctor_args.insert(
        BString::from("composer"),
        CapabilityArgument::Composer(set_up.composer.clone()),
    );
    ctor_args.insert(
        BString::from("io"),
        CapabilityArgument::IO(set_up.io_dyn.clone()),
    );
    let caps = set_up
        .pm
        .borrow()
        .get_plugin_capabilities(
            BStr::new("Composer\\Plugin\\Capability\\CommandProvider"),
            ctor_args,
        )
        .unwrap();
    assert_eq!(1, caps.len());
    // PHP: assertInstanceOf('Composer\Plugin\Capability\CommandProvider', $caps[0]).
    let provider = caps[0]
        .as_command_provider()
        .expect("the capability implements CommandProvider");

    let commands = provider.get_commands().unwrap();
    assert_eq!(1, commands.len());
    // PHP: assertInstanceOf('Composer\Command\BaseCommand', $commands[0]) is witnessed by the
    // element type of Vec<Rc<RefCell<dyn BaseCommand>>>.
}

// A hand-written stub is used in place of PHPUnit's
// `getMockBuilder('Composer\Plugin\PluginInterface')->getMock()`: PluginInterface's
// `as_capable()` default already returns None, exactly matching a bare (non-Capable) plugin
// mock.
#[derive(Debug)]
struct NoopPlugin;

impl PluginInterface for NoopPlugin {
    fn activate(
        &self,
        _composer: ComposerHandle,
        _io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn deactivate(
        &self,
        _composer: ComposerHandle,
        _io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn uninstall(
        &self,
        _composer: ComposerHandle,
        _io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn get_class_name(&self) -> BString {
        BString::from("NoopPlugin")
    }
}

#[test]
fn test_incapable_plugin_is_correctly_detected() {
    let set_up = set_up();

    let plugin: std::rc::Rc<dyn PluginInterface> = std::rc::Rc::new(NoopPlugin);
    let result = set_up
        .pm
        .borrow()
        .get_plugin_capability(&plugin, BStr::new("Fake\\Ability"), IndexMap::new())
        .unwrap();
    assert!(result.is_none());
}

/// PHPUnit autoloads the classes of `Composer\Test\Plugin\Mock` from the Composer checkout; the
/// worker resolves `Composer\` to `src/Composer` only, so the class file is loaded by path.
fn load_mock_class(name: &BStr) {
    load_composer_php_runtime();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test/Plugin/Mock")
        .join(path_from_bytes(&bformat!("{name}.php")))
        .canonicalize()
        .expect("the Composer checkout must provide the plugin test mocks");
    PhpCall::Function(BStr::new("__shirabe_require"))
        .try_run::<RpcValue>(vec![RpcValue::string(path_to_bytes(&path))])
        .unwrap()
        .unwrap();
}

#[test]
fn test_capability_implements_composer_plugin_api_class_and_is_constructed_with_args() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    load_mock_class(BStr::new("Capability"));

    let capability_api = "Composer\\Plugin\\Capability\\Capability";
    let capability_implementation = "Composer\\Test\\Plugin\\Mock\\Capability";

    let get_capabilities_calls = std::rc::Rc::new(std::cell::RefCell::new(0));
    let plugin: std::rc::Rc<dyn PluginInterface> = std::rc::Rc::new(CapablePlugin {
        capabilities: IndexMap::from([(
            capability_api.into(),
            PhpMixed::string(capability_implementation.to_php_string()),
        )]),
        get_capabilities_calls: get_capabilities_calls.clone(),
    });

    let capability = set_up
        .pm
        .borrow()
        .get_plugin_capability(
            &plugin,
            BStr::new(capability_api),
            IndexMap::from([
                (
                    BString::from("a"),
                    CapabilityArgument::Value(PhpMixed::Int(1)),
                ),
                (
                    BString::from("b"),
                    CapabilityArgument::Value(PhpMixed::Int(2)),
                ),
            ]),
        )
        .unwrap()
        .expect("the plugin provides an implementation of the queried capability");
    let capability = __as_php_capability_proxy(&*capability)
        .expect("a capability built in the child is a PHP-backed proxy");

    // PHP: assertInstanceOf($capabilityApi, $capability)
    assert!(
        capability
            .__handle()
            .implements()
            .iter()
            .any(|interface| interface == capability_api)
    );
    // PHP: assertInstanceOf($capabilityImplementation, $capability)
    assert_eq!(capability_implementation, capability.__handle().class());
    // PHP: assertSame(['a' => 1, 'b' => 2, 'plugin' => $plugin], $capability->args)
    assert_eq!(
        RpcValue::Array(IndexMap::from([
            ("a".into(), RpcValue::Int(1)),
            ("b".into(), RpcValue::Int(2)),
            ("plugin".into(), entity_value(&plugin).unwrap()),
        ])),
        capability.__get_property(BStr::new("args")).unwrap()
    );
    // PHP: ->expects($this->once())->method('getCapabilities').
    assert_eq!(1, *get_capabilities_calls.borrow());
}

/// PHP data provider `invalidImplementationClassNames`, one PhpMixed per entry.
fn invalid_implementation_class_names() -> Vec<PhpMixed> {
    vec![
        PhpMixed::Null,
        PhpMixed::string(BString::default()),
        PhpMixed::Int(0),
        PhpMixed::Int(1000),
        PhpMixed::string(BString::from("   ")),
        PhpMixed::List(vec![PhpMixed::Int(1)]),
        PhpMixed::List(vec![]),
        // PHP: new \stdClass()
        PhpMixed::Object(IndexMap::new()),
    ]
}

/// PHP: testQueryingWithInvalidCapabilityClassNameThrows, whose `$expect` parameter the second
/// data-driven test overrides by calling this one directly.
fn assert_querying_with_invalid_capability_class_name_throws(
    invalid_implementation_class_names: &PhpMixed,
    expect: fn(&anyhow::Error) -> bool,
    expect_name: &BStr,
) {
    let capability_api = "Composer\\Plugin\\Capability\\Capability";
    let set_up = set_up();
    let get_capabilities_calls = std::rc::Rc::new(std::cell::RefCell::new(0));
    let plugin: std::rc::Rc<dyn PluginInterface> = std::rc::Rc::new(CapablePlugin {
        capabilities: IndexMap::from([(
            capability_api.into(),
            invalid_implementation_class_names.clone(),
        )]),
        get_capabilities_calls: get_capabilities_calls.clone(),
    });

    let err = match set_up.pm.borrow().get_plugin_capability(
        &plugin,
        BStr::new(capability_api),
        IndexMap::new(),
    ) {
        Err(err) => err,
        Ok(_) => panic!(
            "expected {expect_name} for {invalid_implementation_class_names:?}",
            expect_name = expect_name.display_lossy()
        ),
    };
    assert!(
        expect(&err),
        "expected {expect_name} for {invalid_implementation_class_names:?}, got: {err}",
        expect_name = expect_name.display_lossy()
    );
    // PHP: ->expects($this->once())->method('getCapabilities').
    assert_eq!(1, *get_capabilities_calls.borrow());
}

#[test]
fn test_querying_with_invalid_capability_class_name_throws() {
    for invalid_implementation_class_name in invalid_implementation_class_names() {
        assert_querying_with_invalid_capability_class_name_throws(
            &invalid_implementation_class_name,
            |err| err.is_instanceof::<UnexpectedValueException>(),
            BStr::new("UnexpectedValueException"),
        );
    }
}

// A hand-written stub plays the role of PHPUnit's
// `getMockBuilder('Composer\Test\Plugin\Mock\CapablePluginInterface')->getMock()`, i.e. a
// PluginInterface that is also Capable. `->expects($this->once())->method('getCapabilities')`
// is reproduced with a call counter asserted after the call.
#[derive(Debug)]
struct CapablePlugin {
    capabilities: IndexMap<BString, PhpMixed>,
    // Shared with the test body, which only ever holds the plugin as a `dyn PluginInterface`.
    get_capabilities_calls: std::rc::Rc<std::cell::RefCell<i64>>,
}

impl PluginInterface for CapablePlugin {
    fn activate(
        &self,
        _composer: ComposerHandle,
        _io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn deactivate(
        &self,
        _composer: ComposerHandle,
        _io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn uninstall(
        &self,
        _composer: ComposerHandle,
        _io: std::rc::Rc<dyn IOInterface>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn get_class_name(&self) -> BString {
        BString::from("CapablePlugin")
    }

    fn as_capable(&self) -> Option<&dyn Capable> {
        Some(self)
    }
}

impl Capable for CapablePlugin {
    fn get_capabilities(&self) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        *self.get_capabilities_calls.borrow_mut() += 1;
        Ok(self.capabilities.clone())
    }
}

#[test]
fn test_querying_non_provided_capability_returns_null_safely() {
    let set_up = set_up();

    let get_capabilities_calls = std::rc::Rc::new(std::cell::RefCell::new(0));
    let plugin: std::rc::Rc<dyn PluginInterface> = std::rc::Rc::new(CapablePlugin {
        capabilities: IndexMap::new(),
        get_capabilities_calls: get_capabilities_calls.clone(),
    });

    let result = set_up
        .pm
        .borrow()
        .get_plugin_capability(
            &plugin,
            BStr::new("Composer\\Plugin\\Capability\\MadeUpCapability"),
            IndexMap::new(),
        )
        .unwrap();
    assert!(result.is_none());
    assert_eq!(1, *get_capabilities_calls.borrow());
}

/// PHP data provider `nonExistingOrInvalidImplementationClassTypes`.
fn non_existing_or_invalid_implementation_class_types() -> Vec<&'static BStr> {
    vec![
        BStr::new("\\stdClass"),
        BStr::new("\\DateTime"),
        BStr::new("NonExistentClassLikeMiddleClass"),
    ]
}

#[test]
fn test_querying_with_non_existing_or_wrong_capability_class_types_throws() {
    let _worker = lock_php_worker();
    load_composer_php_runtime();
    for wrong_implementation_class_type in non_existing_or_invalid_implementation_class_types() {
        assert_querying_with_invalid_capability_class_name_throws(
            &PhpMixed::string(wrong_implementation_class_type.to_php_string()),
            |err| err.is_instanceof::<RuntimeException>(),
            BStr::new("RuntimeException"),
        );
    }
}

#[test]
fn test_wrong_capability_is_rejected_before_construction() {
    let _worker = lock_php_worker();
    let set_up = set_up();
    load_mock_class(BStr::new("WrongCapability"));

    let capability_api = "Composer\\Plugin\\Capability\\CommandProvider";
    let capability_implementation = "Composer\\Test\\Plugin\\Mock\\WrongCapability";

    let get_capabilities_calls = std::rc::Rc::new(std::cell::RefCell::new(0));
    let plugin: std::rc::Rc<dyn PluginInterface> = std::rc::Rc::new(CapablePlugin {
        capabilities: IndexMap::from([(
            capability_api.into(),
            PhpMixed::string(capability_implementation.to_php_string()),
        )]),
        get_capabilities_calls: get_capabilities_calls.clone(),
    });

    let err = set_up
        .pm
        .borrow()
        .get_plugin_capability(&plugin, BStr::new(capability_api), IndexMap::new())
        .err()
        .unwrap();
    assert!(err.is_instanceof::<RuntimeException>());
    assert!(error_message(&err).contains_str(bformat!(
        "Class {capability_implementation} must implement both Composer\\Plugin\\Capability\\Capability and {capability_api}."
    )));
    // PHP: ->expects($this->once())->method('getCapabilities').
    assert_eq!(1, *get_capabilities_calls.borrow());
}
