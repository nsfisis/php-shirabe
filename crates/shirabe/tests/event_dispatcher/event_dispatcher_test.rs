//! ref: composer/tests/Composer/Test/EventDispatcher/EventDispatcherTest.php sha1:26c6c2fad1bc920cc8aa0553fa75d546650d82ae

use crate::io_mock::{Expectation, get_io_mock};
use crate::io_stub::IOStub;
use crate::php_worker::{load_composer_php_runtime, php_eval};
use crate::process_executor_mock::{ProcessExecutorMockGuard, cmd, get_process_executor_mock};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::autoload::{AutoloadGenerator, AutoloadGeneratorInterface, ClassLoader};
use shirabe::composer::{ComposerHandle, PartialOrFullComposer};
use shirabe::config::Config;
use shirabe::dependency_resolver::operation::AnyOperation;
use shirabe::dependency_resolver::{AnyTransaction, Transaction};
use shirabe::event_dispatcher::{
    Callable, CallableObject, EventDispatcher, EventFlags, EventInterface,
};
use shirabe::filter::platform_requirement_filter::PlatformRequirementFilterInterface;
use shirabe::installer::{InstallationManagerInterface, InstallerEvents, InstallerInterface};
use shirabe::io::{BufferIO, IOInterface, io_interface};
use shirabe::package::{
    LockerInterface, PackageInterfaceHandle, RootPackageHandle, RootPackageInterfaceHandle,
};
use shirabe::php_worker::callable::PhpCallableObject;
use shirabe::repository::{
    InstalledArrayRepository, RepositoryInterfaceHandle, RepositoryManagerInterface,
};
use shirabe::script::{Event as ScriptEvent, ScriptEvents};
use shirabe::util::{HttpDownloader, MockHandler, Platform, ProcessExecutor};
use shirabe_class_map_generator::class_map::ClassMap;
use shirabe_php_shim::{
    Catch as _, PHP_EOL, PhpMixed, RuntimeException, bformat, error_message, getenv, path_to_bytes,
    var_export_str,
};
use shirabe_symfony_console::output::output_interface;

fn tear_down() {
    Platform::clear_env("COMPOSER_SKIP_SCRIPTS").unwrap();
    Platform::clear_env("PHP_BINARY").unwrap();
    Platform::clear_env("COMPOSER_BINARY").unwrap();
}

struct TearDown;

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down();
    }
}

/// ref: EventDispatcherTest::createComposerInstance.
///
/// The RepositoryManager / AutoloadGenerator / InstallationManager are what the autoloader-rebuild
/// path reaches for, which happens for PHP-script and array callables.
fn create_composer_instance() -> ComposerHandle {
    // What `main` registers before anything can spawn the PHP worker.
    shirabe::php_worker::install();
    let composer =
        ComposerHandle::from_rc_unchecked(std::rc::Rc::new(PartialOrFullComposer::new_full()));
    let config = std::rc::Rc::new(Config::new(true, None));
    composer.set_config(config);
    let package: RootPackageInterfaceHandle = RootPackageHandle::new(
        BString::from("foo"),
        BString::from("1.0.0.0"),
        BString::from("1.0.0"),
    )
    .into();
    composer.set_package(package);

    let mut repository_manager = MockRepositoryManager::new();
    repository_manager
        .expect_get_local_repository()
        .returning(|| RepositoryInterfaceHandle::new(InstalledArrayRepository::new().unwrap()));
    composer.set_repository_manager(std::rc::Rc::new(repository_manager));
    composer.set_installation_manager(std::rc::Rc::new(MockInstallationManager::new()));
    let generator = AutoloadGenerator::new(
        std::rc::Rc::new(EventDispatcher::new(
            composer.upcast().downgrade(),
            null_io(),
            None,
        )),
        None,
    );
    composer.set_autoload_generator(std::rc::Rc::new(generator));

    composer
}

fn composer_test_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test")
        .canonicalize()
        .unwrap()
}

/// Makes `Composer\Test\EventDispatcher\EventDispatcherTest` — the class whose static and object
/// methods the listeners below name — loadable in the worker, by requiring the upstream file from
/// the Composer checkout. Its base class chain ends at `PHPUnit\Framework\TestCase`, which the
/// Composer PHP runtime bundle does not carry, so the stand-in under `fixtures/` declares that
/// class first. In PHP the listeners resolve because the class is the running test class itself.
fn load_php_listener_class() {
    // Once per worker, and a test thread has a worker of its own.
    thread_local! {
        static LOADED: std::cell::OnceCell<()> = const { std::cell::OnceCell::new() };
    }
    LOADED.with(|loaded| {
        let _ = loaded.get_or_init(|| {
            load_composer_php_runtime();
            let stub = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/event_dispatcher/fixtures/phpunit_test_case.php");
            for file in [
                stub,
                composer_test_dir().join("TestCase.php"),
                composer_test_dir().join("EventDispatcher/EventDispatcherTest.php"),
            ] {
                let path = path_to_bytes(&file);
                php_eval(bformat!("require {};", var_export_str(path, true)));
            }
        });
    });
}

fn null_io() -> std::rc::Rc<dyn IOInterface> {
    std::rc::Rc::new(shirabe::io::null_io::NullIO::new())
}

/// Locates a `php` executable on PATH and points `PHP_BINARY` at it.
///
/// When the dispatcher runs a plain command-line listener it probes for the PHP interpreter (to
/// export `PHP_BINARY` for the child). PHP's own test suite always runs under an interpreter, so
/// `PHP_BINARY` is implicitly set; the Rust `PhpExecutableFinder` fallbacks that read the running
/// SAPI are unportable, so we seed `PHP_BINARY` the way the PHP runtime would. Tests that reach the
/// command-line branch must call this.
fn ensure_php_binary() {
    if Platform::get_env("PHP_BINARY")
        .filter(|v| !v.is_empty())
        .is_some()
    {
        return;
    }
    let path = getenv("PATH").unwrap_or_default();
    let candidate = std::env::split_paths(&path)
        .map(|dir| dir.join("php"))
        .find(|candidate| candidate.is_file())
        .expect("no php binary on PATH");
    Platform::put_env("PHP_BINARY", path_to_bytes(&candidate)).unwrap();
}

fn buffer_io_verbose() -> std::rc::Rc<BufferIO> {
    std::rc::Rc::new(
        BufferIO::new(
            BString::default(),
            output_interface::VERBOSITY_VERBOSE,
            None,
        )
        .unwrap(),
    )
}

/// Builds the EventDispatcher used by the script tests with a mocked `getListeners`, mirroring
/// `getMockBuilder(EventDispatcher)->onlyMethods(['getListeners'])`.
fn dispatcher_with_listeners(
    composer: &ComposerHandle,
    io: std::rc::Rc<dyn IOInterface>,
    process: std::rc::Rc<ProcessExecutor>,
    callback: Box<dyn Fn(&dyn EventInterface) -> Vec<Callable>>,
) -> EventDispatcher {
    let dispatcher = EventDispatcher::new(composer.upcast().downgrade(), io, Some(process));
    dispatcher.__set_get_listeners_override(callback);
    dispatcher
}

/// ref: EventDispatcherTest::getDispatcherStubForListenersTest — same mocked `getListeners`, but
/// constructed without a ProcessExecutor.
fn dispatcher_stub_for_listeners_test(
    composer: &ComposerHandle,
    io: std::rc::Rc<dyn IOInterface>,
    listeners: Vec<&BStr>,
) -> EventDispatcher {
    let dispatcher = EventDispatcher::new(composer.upcast().downgrade(), io, None);
    dispatcher.__set_get_listeners_override(listeners_const(listeners));
    dispatcher
}

fn listeners_const(listeners: Vec<&BStr>) -> Box<dyn Fn(&dyn EventInterface) -> Vec<Callable>> {
    let listeners: Vec<bstr::BString> = listeners.into_iter().map(|s| s.into()).collect();
    Box::new(move |_event| listeners.iter().cloned().map(Callable::String).collect())
}

#[test]
#[serial_test::serial]
fn test_dispatcher_can_execute_single_command_line_script() {
    let _tear_down = TearDown;
    ensure_php_binary();
    for command in ["phpunit", "echo foo", "echo -n foo"] {
        let (process, _process_guard): (_, ProcessExecutorMockGuard) =
            get_process_executor_mock(vec![cmd(command)], true, MockHandler::default());

        let composer = create_composer_instance();
        let dispatcher = dispatcher_with_listeners(
            &composer,
            null_io(),
            process,
            listeners_const(vec![BStr::new(command)]),
        );

        dispatcher
            .dispatch_script(
                ScriptEvents::POST_INSTALL_CMD,
                false,
                vec![],
                EventFlags::default(),
            )
            .unwrap();
    }
}

#[test]
#[serial_test::serial]
fn test_dispatcher_can_execute_composer_script_groups() {
    let _tear_down = TearDown;
    ensure_php_binary();
    let (process, _process_guard) = get_process_executor_mock(
        vec![cmd("echo -n foo"), cmd("echo -n baz"), cmd("echo -n bar")],
        true,
        MockHandler::default(),
    );

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let callback: Box<dyn Fn(&dyn EventInterface) -> Vec<Callable>> =
        Box::new(|event| match &**event.get_name() {
            b"root" => vec![Callable::String("@group".into())],
            b"group" => vec![
                Callable::String("echo -n foo".into()),
                Callable::String("@subgroup".into()),
                Callable::String("echo -n bar".into()),
            ],
            b"subgroup" => vec![Callable::String("echo -n baz".into())],
            _ => vec![],
        });
    let dispatcher = dispatcher_with_listeners(&composer, io_dyn.clone(), process, callback);

    let event = ScriptEvent::new(
        BString::from("root"),
        composer.downgrade(),
        io_dyn,
        false,
        vec![],
        EventFlags::default(),
    );
    dispatcher
        .dispatch(Some("root".into()), Some(std::rc::Rc::new(event)))
        .unwrap();

    let expected = bformat!(
        "> root: @group{PHP_EOL}> group: echo -n foo{PHP_EOL}> group: @subgroup{PHP_EOL}> subgroup: echo -n baz{PHP_EOL}> group: echo -n bar{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());
}

#[test]
#[serial_test::serial]
fn test_recursion_in_scripts_names() {
    let _tear_down = TearDown;
    ensure_php_binary();
    let (process, _process_guard) = get_process_executor_mock(
        vec![cmd(bformat!(
            "echo Hello {}",
            ProcessExecutor::escape("World")
        ))],
        true,
        MockHandler::default(),
    );

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let callback: Box<dyn Fn(&dyn EventInterface) -> Vec<Callable>> =
        Box::new(|event| match &**event.get_name() {
            b"hello" => vec![Callable::String("echo Hello".into())],
            b"helloWorld" => vec![Callable::String("@hello World".into())],
            _ => vec![],
        });
    let dispatcher = dispatcher_with_listeners(&composer, io_dyn.clone(), process, callback);

    let event = ScriptEvent::new(
        BString::from("helloWorld"),
        composer.downgrade(),
        io_dyn,
        false,
        vec![],
        EventFlags::default(),
    );
    dispatcher
        .dispatch(Some("helloWorld".into()), Some(std::rc::Rc::new(event)))
        .unwrap();

    let expected = bformat!(
        "> helloWorld: @hello World{PHP_EOL}> hello: echo Hello {}{PHP_EOL}",
        ProcessExecutor::escape("World")
    );
    assert_eq!(expected, io.get_output());
}

#[test]
#[serial_test::serial]
fn test_dispatcher_detect_infinite_recursion() {
    let _tear_down = TearDown;
    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());

    let composer = create_composer_instance();
    let io = null_io();

    let callback: Box<dyn Fn(&dyn EventInterface) -> Vec<Callable>> =
        Box::new(|event| match &**event.get_name() {
            b"root" => vec![Callable::String("@recurse".into())],
            b"recurse" => vec![Callable::String("@root".into())],
            _ => vec![],
        });
    let dispatcher = dispatcher_with_listeners(&composer, io.clone(), process, callback);

    let event = ScriptEvent::new(
        BString::from("root"),
        composer.downgrade(),
        io,
        false,
        vec![],
        EventFlags::default(),
    );
    let result = dispatcher.dispatch(Some("root".into()), Some(std::rc::Rc::new(event)));
    let err = result.expect_err("infinite recursion must raise a RuntimeException");
    assert!(
        err.is_instanceof::<RuntimeException>(),
        "expected RuntimeException, got: {err:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_dispatcher_installer_events() {
    let _tear_down = TearDown;
    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());

    let composer = create_composer_instance();
    let dispatcher =
        dispatcher_with_listeners(&composer, null_io(), process, listeners_const(vec![]));

    let transaction = std::rc::Rc::new(AnyTransaction::Transaction(
        Transaction::new(vec![], vec![]).unwrap(),
    ));

    dispatcher
        .dispatch_installer_event(
            InstallerEvents::PRE_OPERATIONS_EXEC,
            true,
            true,
            transaction,
        )
        .unwrap();
}

#[test]
#[serial_test::serial]
fn test_dispatcher_doesnt_return_skipped_scripts() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_SKIP_SCRIPTS", "scriptName").unwrap();

    let composer = create_composer_instance();
    let mut scripts: IndexMap<BString, Vec<BString>> = IndexMap::new();
    scripts.insert(
        BString::from("scriptName"),
        vec![BString::from("scriptName")],
    );
    composer.get_package().set_scripts(
        scripts
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect::<Vec<_>>()))
            .collect::<indexmap::IndexMap<_, _>>(),
    );

    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());
    let dispatcher = EventDispatcher::new(composer.upcast().downgrade(), null_io(), Some(process));

    let mut event = ScriptEvent::new(
        BString::from("scriptName"),
        composer.downgrade(),
        null_io(),
        false,
        vec![],
        EventFlags::default(),
    );

    assert!(!dispatcher.has_event_listeners(&event));
    // keep `event` mutable use silenced after the assert (PHP passes by reference)
    let _ = &mut event;
}

#[test]
#[serial_test::serial]
fn test_dispatcher_skips_empty_string_script() {
    let _tear_down = TearDown;
    ensure_php_binary();

    let (process, _process_guard) = get_process_executor_mock(
        vec![cmd("echo BEFORE"), cmd("echo AFTER")],
        true,
        MockHandler::default(),
    );

    let composer = create_composer_instance();
    // PHP: a RootPackageInterface mock whose getBinaries() returns ['hello', 'world'].
    let package = RootPackageHandle::new(
        BString::from("foo"),
        BString::from("1.0.0.0"),
        BString::from("1.0.0"),
    );
    package.__set_binaries(vec!["hello".into(), "world".into()]);
    composer.set_package(package.into());
    let io = buffer_io_verbose();

    let dispatcher = dispatcher_with_listeners(
        &composer,
        io.clone(),
        process,
        listeners_const(vec![
            BStr::new("echo BEFORE"),
            BStr::new(""),
            BStr::new("echo AFTER"),
        ]),
    );

    dispatcher
        .dispatch_script(
            ScriptEvents::POST_INSTALL_CMD,
            false,
            vec![],
            EventFlags::default(),
        )
        .unwrap();

    let expected =
        bformat!("> post-install-cmd: echo BEFORE{PHP_EOL}> post-install-cmd: echo AFTER{PHP_EOL}");
    assert_eq!(expected, io.get_output());
}

#[test]
#[serial_test::serial]
fn test_listener_exceptions_are_caught() {
    let _tear_down = TearDown;
    load_php_listener_class();

    let (io_mock, _io_guard) = get_io_mock(io_interface::NORMAL).unwrap();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io_mock.clone();

    let composer = create_composer_instance();
    let dispatcher = dispatcher_stub_for_listeners_test(
        &composer,
        io_dyn,
        vec![BStr::new(
            "Composer\\Test\\EventDispatcher\\EventDispatcherTest::call",
        )],
    );

    io_mock
        .expects(
            vec![
                Expectation::text("> Composer\\Test\\EventDispatcher\\EventDispatcherTest::call"),
                Expectation::text(
                    "Script Composer\\Test\\EventDispatcher\\EventDispatcherTest::call handling the post-install-cmd event terminated with an exception",
                ),
            ],
            true,
        )
        .unwrap();

    let result = dispatcher.dispatch_script(
        ScriptEvents::POST_INSTALL_CMD,
        false,
        vec![],
        EventFlags::default(),
    );

    let e = result.expect_err("expected RuntimeException");
    assert!(e.is_instanceof::<RuntimeException>(), "got: {e:?}");
}

// PHP mocks `Composer\Autoload\AutoloadGenerator` with onlyMethods(['buildPackageMap',
// 'parseAutoloads', 'createLoader', 'setDevMode']).
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_autoload_generator {
    use super::*;

    mockall::mock! {
        #[derive(Debug)]
        pub AutoloadGenerator {}
        impl AutoloadGeneratorInterface for AutoloadGenerator {
            fn set_dev_mode(&self, dev_mode: bool);
            fn set_class_map_authoritative(&self, class_map_authoritative: bool);
            fn set_apcu(&self, apcu: bool, apcu_prefix: Option<bstr::BString>);
            fn set_run_scripts(&self, run_scripts: bool);
            fn set_dry_run(&self, dry_run: bool);
            fn set_platform_requirement_filter(
                &self,
                platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface>,
            );
            fn dump(
                &self,
                config: &Config,
                local_repo: shirabe::repository::RepositoryInterfaceHandle,
                root_package: RootPackageInterfaceHandle,
                installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
                target_dir: &bstr::BStr,
                scan_psr_packages: bool,
                suffix: Option<bstr::BString>,
                locker: Option<std::rc::Rc<dyn LockerInterface>>,
                strict_ambiguous: bool,
            ) -> anyhow::Result<ClassMap>;
            fn build_package_map(
                &self,
                installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
                root_package: RootPackageInterfaceHandle,
                packages: Vec<PackageInterfaceHandle>,
            ) -> anyhow::Result<Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>>;
            fn parse_autoloads(
                &self,
                package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
                root_package: RootPackageInterfaceHandle,
                filtered_dev_packages: PhpMixed,
            ) -> IndexMap<BString, PhpMixed>;
            fn create_loader<'a>(
                &self,
                autoloads: &IndexMap<BString, PhpMixed>,
                vendor_dir: Option<bstr::BString>,
            ) -> anyhow::Result<std::rc::Rc<ClassLoader>>;
        }
    }
}
use mock_autoload_generator::MockAutoloadGenerator;

// PHP mocks `Composer\Repository\RepositoryManager` with onlyMethods(['getLocalRepository']).
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_repository_manager {
    use super::*;

    mockall::mock! {
        #[derive(Debug)]
        pub RepositoryManager {}
        impl RepositoryManagerInterface for RepositoryManager {
            fn get_local_repository(&self) -> RepositoryInterfaceHandle;
            fn get_repositories(&self) -> Vec<RepositoryInterfaceHandle>;
            fn create_repository<'a>(
                &self,
                r#type: &BStr,
                config: IndexMap<BString, PhpMixed>,
                name: Option<&'a bstr::BStr>,
            ) -> anyhow::Result<RepositoryInterfaceHandle>;
            fn add_repository(&self, repository: RepositoryInterfaceHandle);
            fn set_local_repository(&self, repository: RepositoryInterfaceHandle);
            fn restore_http_headers(&self, package: PackageInterfaceHandle) -> anyhow::Result<()>;
            fn remove_restorable_http_headers(
                &self,
                package: PackageInterfaceHandle,
                data: IndexMap<BString, PhpMixed>,
            ) -> anyhow::Result<IndexMap<BString, PhpMixed>>;
            fn get_http_downloader(&self) -> std::rc::Rc<HttpDownloader>;
        }
    }
}
use mock_repository_manager::MockRepositoryManager;

// PHP mocks `Composer\Installer\InstallationManager` with disableOriginalConstructor().
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_installation_manager {
    use super::*;

    mockall::mock! {
        #[derive(Debug)]
        pub InstallationManager {}
        #[async_trait::async_trait(?Send)]
        impl InstallationManagerInterface for InstallationManager {
            fn add_installer(&self, installer: std::rc::Rc<dyn InstallerInterface>);
            fn remove_installer(&self, installer: &dyn InstallerInterface);
            fn disable_plugins(&self);
            fn is_package_installed(
                &self,
                repo: &shirabe::repository::InstalledRepositoryInterfaceHandle,
                package: PackageInterfaceHandle,
            ) -> anyhow::Result<bool>;
            fn ensure_binaries_presence(&self, package: PackageInterfaceHandle) -> anyhow::Result<()>;
            async fn execute(
                &self,
                repo: &shirabe::repository::InstalledRepositoryInterfaceHandle,
                operations: Vec<std::rc::Rc<AnyOperation>>,
                dev_mode: bool,
                run_scripts: bool,
                download_only: bool,
            ) -> anyhow::Result<()>;
            fn get_install_path(&self, package: PackageInterfaceHandle) -> anyhow::Result<Option<std::path::PathBuf>>;
            fn set_output_progress(&self, output_progress: bool);
            async fn notify_installs(&self, io: std::rc::Rc<dyn IOInterface>);
        }
    }
}
use mock_installation_manager::MockInstallationManager;

/// ref: EventDispatcherTest::testDispatcherPassDevModeToAutoloadGeneratorForScriptEvents
#[test]
#[serial_test::serial]
fn test_dispatcher_pass_dev_mode_to_autoload_generator_for_script_events() {
    let _tear_down = TearDown;
    ensure_php_binary();

    // dataProvider provideDevModes
    for dev_mode in [true, false] {
        let composer = create_composer_instance();

        let mut generator = MockAutoloadGenerator::new();
        generator
            .expect_set_dev_mode()
            .with(mockall::predicate::eq(dev_mode))
            .times(1..)
            .return_const(());
        generator
            .expect_build_package_map()
            .returning(|_, _, _| Ok(Vec::new()));
        generator.expect_parse_autoloads().returning(|_, _, _| {
            [
                ("psr-0".into(), PhpMixed::List(vec![])),
                ("psr-4".into(), PhpMixed::List(vec![])),
                ("classmap".into(), PhpMixed::List(vec![])),
                ("files".into(), PhpMixed::List(vec![])),
                ("exclude-from-classmap".into(), PhpMixed::List(vec![])),
            ]
            .into_iter()
            .collect()
        });
        generator
            .expect_create_loader()
            .returning(|_, _| Ok(std::rc::Rc::new(ClassLoader::new(None))));
        composer.set_autoload_generator(std::rc::Rc::new(generator));

        let package: RootPackageInterfaceHandle = RootPackageHandle::new(
            BString::from("foo"),
            BString::from("1.0.0.0"),
            BString::from("1.0.0"),
        )
        .into();
        let mut scripts: IndexMap<BString, Vec<BString>> = IndexMap::new();
        scripts.insert(
            BString::from("scriptName"),
            vec![BString::from("ClassName::testMethod")],
        );
        package.set_scripts(
            scripts
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect::<Vec<_>>()))
                .collect::<indexmap::IndexMap<_, _>>(),
        );
        composer.set_package(package);

        let mut repository_manager = MockRepositoryManager::new();
        repository_manager
            .expect_get_local_repository()
            .returning(|| RepositoryInterfaceHandle::new(InstalledArrayRepository::new().unwrap()));
        composer.set_repository_manager(std::rc::Rc::new(repository_manager));
        composer.set_installation_manager(std::rc::Rc::new(MockInstallationManager::new()));

        let (process, _process_guard) =
            get_process_executor_mock(vec![], false, MockHandler::default());
        let dispatcher =
            EventDispatcher::new(composer.upcast().downgrade(), null_io(), Some(process));

        let event = ScriptEvent::new(
            BString::from("scriptName"),
            composer.downgrade(),
            null_io(),
            dev_mode,
            Vec::new(),
            EventFlags::default(),
        );

        dispatcher
            .dispatch(Some("scriptName".into()), Some(std::rc::Rc::new(event)))
            .unwrap();
    }
}

#[test]
#[serial_test::serial]
fn test_dispatcher_remove_listener() {
    let _tear_down = TearDown;
    load_php_listener_class();

    let composer = create_composer_instance();

    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();
    let dispatcher = EventDispatcher::new(composer.upcast().downgrade(), io_dyn, Some(process));

    // PHP's `[$this, 'someMethod']` is an array callable whose object half is the test instance.
    let this: std::rc::Rc<dyn CallableObject> =
        match php_eval("return new \\Composer\\Test\\EventDispatcher\\EventDispatcherTest();") {
            shirabe_php_rpc::RpcValue::PhpEntityHandle(handle) => {
                std::rc::Rc::new(PhpCallableObject::new(handle))
            }
            other => panic!("the worker returned no object handle for the listener: {other:?}"),
        };
    let listener = Callable::ObjectMethod(this.clone(), "someMethod".into());
    let listener2 = Callable::ObjectMethod(this.clone(), "someMethod2".into());
    let listener3 = Callable::String(BString::from(
        "Composer\\Test\\EventDispatcher\\EventDispatcherTest::someMethod",
    ));

    dispatcher.add_listener("ev1".into(), listener.clone(), 0);
    dispatcher.add_listener("ev1".into(), listener.clone(), 1);
    dispatcher.add_listener("ev1".into(), listener2, 1);
    dispatcher.add_listener("ev1".into(), listener3.clone(), 0);
    dispatcher.add_listener("ev2".into(), listener3, 0);
    dispatcher.add_listener("ev2".into(), listener, 0);
    dispatcher.dispatch(Some("ev1".into()), None).unwrap();
    dispatcher.dispatch(Some("ev2".into()), None).unwrap();

    let mut expected = bformat!(
        "> ev1: Composer\\Test\\EventDispatcher\\EventDispatcherTest->someMethod{PHP_EOL}> ev1: Composer\\Test\\EventDispatcher\\EventDispatcherTest->someMethod2{PHP_EOL}> ev1: Composer\\Test\\EventDispatcher\\EventDispatcherTest->someMethod{PHP_EOL}> ev1: Composer\\Test\\EventDispatcher\\EventDispatcherTest::someMethod{PHP_EOL}> ev2: Composer\\Test\\EventDispatcher\\EventDispatcherTest::someMethod{PHP_EOL}> ev2: Composer\\Test\\EventDispatcher\\EventDispatcherTest->someMethod{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());

    dispatcher.remove_listener(&*this);
    dispatcher.dispatch(Some("ev1".into()), None).unwrap();
    dispatcher.dispatch(Some("ev2".into()), None).unwrap();

    expected = bformat!(
        "{expected}> ev1: Composer\\Test\\EventDispatcher\\EventDispatcherTest::someMethod{PHP_EOL}> ev2: Composer\\Test\\EventDispatcher\\EventDispatcherTest::someMethod{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());
}

#[test]
#[serial_test::serial]
fn test_dispatcher_can_execute_cli_and_php_in_same_event_script_stack() {
    let _tear_down = TearDown;
    ensure_php_binary();
    load_php_listener_class();

    let (process, _process_guard) = get_process_executor_mock(
        vec![cmd("echo -n foo"), cmd("echo -n bar")],
        true,
        MockHandler::default(),
    );

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let dispatcher = dispatcher_with_listeners(
        &composer,
        io_dyn,
        process,
        listeners_const(vec![
            BStr::new("echo -n foo"),
            BStr::new("Composer\\Test\\EventDispatcher\\EventDispatcherTest::someMethod"),
            BStr::new("echo -n bar"),
        ]),
    );

    dispatcher
        .dispatch_script(
            ScriptEvents::POST_INSTALL_CMD,
            false,
            vec![],
            EventFlags::default(),
        )
        .unwrap();

    let expected = bformat!(
        "> post-install-cmd: echo -n foo{PHP_EOL}> post-install-cmd: Composer\\Test\\EventDispatcher\\EventDispatcherTest::someMethod{PHP_EOL}> post-install-cmd: echo -n bar{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());
}

#[test]
#[serial_test::serial]
fn test_dispatcher_can_put_env() {
    let _tear_down = TearDown;
    load_php_listener_class();

    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let dispatcher = dispatcher_with_listeners(
        &composer,
        io_dyn,
        process,
        listeners_const(vec![
            BStr::new("@putenv ABC=123"),
            BStr::new("Composer\\Test\\EventDispatcher\\EventDispatcherTest::getTestEnv"),
        ]),
    );

    dispatcher
        .dispatch_script(
            ScriptEvents::POST_INSTALL_CMD,
            false,
            vec![],
            EventFlags::default(),
        )
        .unwrap();

    let expected = bformat!(
        "> post-install-cmd: @putenv ABC=123{PHP_EOL}> post-install-cmd: Composer\\Test\\EventDispatcher\\EventDispatcherTest::getTestEnv{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());
}

#[test]
#[serial_test::serial]
fn test_dispatcher_appends_dir_bin_on_path_for_every_listener() {
    let _tear_down = TearDown;
    load_php_listener_class();

    let current_directory_bkp = Platform::get_cwd(false).unwrap();
    let composer_bin_dir_bkp = Platform::get_env("COMPOSER_BIN_DIR");
    // ref: __DIR__ of EventDispatcherTest.php, where the listeners create `vendor/bin`.
    let php_test_dir = composer_test_dir().join("EventDispatcher");
    std::env::set_current_dir(&php_test_dir).unwrap();
    Platform::put_env(
        "COMPOSER_BIN_DIR",
        path_to_bytes(&php_test_dir.join("vendor/bin")),
    )
    .unwrap();

    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let dispatcher = dispatcher_with_listeners(
        &composer,
        io_dyn,
        process,
        listeners_const(vec![
            BStr::new(
                "Composer\\Test\\EventDispatcher\\EventDispatcherTest::createsVendorBinFolderChecksEnvDoesNotContainsBin",
            ),
            BStr::new(
                "Composer\\Test\\EventDispatcher\\EventDispatcherTest::createsVendorBinFolderChecksEnvContainsBin",
            ),
        ]),
    );

    dispatcher
        .dispatch_script(
            ScriptEvents::POST_INSTALL_CMD,
            false,
            vec![],
            EventFlags::default(),
        )
        .unwrap();
    std::fs::remove_dir(php_test_dir.join("vendor/bin")).unwrap();
    std::fs::remove_dir(php_test_dir.join("vendor")).unwrap();

    std::env::set_current_dir(&current_directory_bkp).unwrap();
    match composer_bin_dir_bkp {
        Some(dir) if !dir.is_empty() => Platform::put_env("COMPOSER_BIN_DIR", &dir).unwrap(),
        _ => Platform::clear_env("COMPOSER_BIN_DIR").unwrap(),
    }
}

#[test]
#[serial_test::serial]
fn test_dispatcher_support_for_additional_args() {
    let _tear_down = TearDown;
    ensure_php_binary();

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    // PHP obtains phpCmd via `new \ReflectionMethod($dispatcher, 'getPhpExecCommand')`;
    // __get_php_exec_command is that reflection seam. It only inspects the environment, so a
    // throwaway dispatcher yields the same value as the dispatcher under test.
    let php_cmd = EventDispatcher::new(composer.upcast().downgrade(), io_dyn.clone(), None)
        .__get_php_exec_command()
        .unwrap();

    let args = bformat!(
        "{} {} {}",
        ProcessExecutor::escape("ARG"),
        ProcessExecutor::escape("ARG2"),
        ProcessExecutor::escape("--arg")
    );

    let (process, _process_guard) = get_process_executor_mock(
        vec![
            cmd("echo -n foo"),
            cmd(bformat!("{php_cmd} foo.php {args} then the rest")),
            cmd(bformat!("echo -n bar {args}")),
        ],
        true,
        MockHandler::default(),
    );

    let dispatcher = dispatcher_with_listeners(
        &composer,
        io_dyn,
        process,
        listeners_const(vec![
            BStr::new("echo -n foo @no_additional_args"),
            BStr::new("@php foo.php @additional_args then the rest"),
            BStr::new("echo -n bar"),
        ]),
    );

    dispatcher
        .dispatch_script(
            ScriptEvents::POST_INSTALL_CMD,
            false,
            vec!["ARG".into(), "ARG2".into(), "--arg".into()],
            EventFlags::default(),
        )
        .unwrap();

    let expected = bformat!(
        "> post-install-cmd: echo -n foo{PHP_EOL}> post-install-cmd: @php foo.php {args} then the rest{PHP_EOL}> post-install-cmd: echo -n bar {args}{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());
}

/// Body of `testDispatcherEscapesAdditionalArgsForComposerScripts`, for a given `$composerCmd`.
fn run_dispatcher_escapes_additional_args_for_composer_scripts(composer_cmd: &BStr) {
    let args = bformat!(
        "{} {}",
        ProcessExecutor::escape("; echo foo"),
        ProcessExecutor::escape("$(echo bar)")
    );
    let (process, _process_guard) = get_process_executor_mock(
        vec![
            cmd(bformat!("{composer_cmd} show --format=json {args}")),
            cmd(bformat!("{composer_cmd} show {args} --format=json")),
            cmd(bformat!("{composer_cmd} show {args} && echo {args}")),
        ],
        true,
        MockHandler::default(),
    );

    let composer = create_composer_instance();
    let dispatcher = dispatcher_with_listeners(
        &composer,
        buffer_io_verbose(),
        process,
        listeners_const(vec![
            BStr::new("@composer show --format=json"),
            BStr::new("@composer show @additional_args --format=json"),
            BStr::new("@composer show @additional_args && echo @additional_args"),
        ]),
    );

    dispatcher
        .dispatch_script(
            BStr::new("foo"),
            false,
            vec!["; echo foo".into(), "$(echo bar)".into()],
            EventFlags::default(),
        )
        .unwrap();
}

/// Body of `testDispatcherPassesScriptReferenceArgsToComposerScripts`, for a given `$composerCmd`.
fn run_dispatcher_passes_script_reference_args_to_composer_scripts(composer_cmd: &BStr) {
    let args = ["--working-dir", "my project", "--opt=a b", "it's", "ARG"]
        .map(ProcessExecutor::escape)
        .join(&b' ');
    let (process, _process_guard) = get_process_executor_mock(
        vec![cmd(bformat!(
            "{composer_cmd} validate {}",
            BStr::new(&args)
        ))],
        true,
        MockHandler::default(),
    );

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let dispatcher = dispatcher_with_listeners(
        &composer,
        io.clone(),
        process,
        Box::new(|event| {
            let name = event.get_name();
            if name == "outer" {
                vec![Callable::String(BString::from(
                    r#"@inner --working-dir "my project" --opt="a b" "it's""#,
                ))]
            } else if name == "inner" {
                vec![Callable::String(BString::from("@composer validate"))]
            } else {
                vec![]
            }
        }),
    );

    dispatcher
        .dispatch(
            Some(BStr::new("outer")),
            Some(std::rc::Rc::new(ScriptEvent::new(
                BString::from("outer"),
                composer.downgrade(),
                io,
                false,
                vec!["ARG".into()],
                EventFlags::default(),
            ))),
        )
        .unwrap();
}

/// `$composerCmd` of the upstream tests: the PHP interpreter followed by COMPOSER_BINARY.
fn upstream_composer_cmd() -> BString {
    let composer = create_composer_instance();
    let php_cmd = EventDispatcher::new(composer.upcast().downgrade(), null_io(), None)
        .__get_php_exec_command()
        .unwrap();
    bformat!("{php_cmd} {}", ProcessExecutor::escape("/path/to/composer"))
}

#[test]
#[serial_test::serial]
#[ignore = "expects @composer to run COMPOSER_BINARY through the PHP interpreter, but COMPOSER_BINARY is a native executable here and is run directly"]
fn test_dispatcher_escapes_additional_args_for_composer_scripts() {
    // TODO(distribution): COMPOSER_BINARY is a native executable, not a phar run by PHP.
    let _tear_down = TearDown;
    ensure_php_binary();
    Platform::put_env("COMPOSER_BINARY", "/path/to/composer").unwrap();

    run_dispatcher_escapes_additional_args_for_composer_scripts(upstream_composer_cmd().as_bstr());
}

#[test]
#[serial_test::serial]
fn test_dispatcher_escapes_additional_args_for_the_running_binary() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_BINARY", "/path/to/shirabe").unwrap();

    run_dispatcher_escapes_additional_args_for_composer_scripts(
        ProcessExecutor::escape("/path/to/shirabe").as_bstr(),
    );
}

#[test]
#[serial_test::serial]
#[ignore = "expects @composer to run COMPOSER_BINARY through the PHP interpreter, but COMPOSER_BINARY is a native executable here and is run directly"]
fn test_dispatcher_passes_script_reference_args_to_composer_scripts() {
    // TODO(distribution): COMPOSER_BINARY is a native executable, not a phar run by PHP.
    let _tear_down = TearDown;
    ensure_php_binary();
    Platform::put_env("COMPOSER_BINARY", "/path/to/composer").unwrap();

    run_dispatcher_passes_script_reference_args_to_composer_scripts(
        upstream_composer_cmd().as_bstr(),
    );
}

#[test]
#[serial_test::serial]
fn test_dispatcher_passes_script_reference_args_to_the_running_binary() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_BINARY", "/path/to/shirabe").unwrap();

    run_dispatcher_passes_script_reference_args_to_composer_scripts(
        ProcessExecutor::escape("/path/to/shirabe").as_bstr(),
    );
}

#[test]
#[serial_test::serial]
fn test_dispatcher_supports_additional_args_in_script_references() {
    let _tear_down = TearDown;

    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());
    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let inner_events: std::rc::Rc<std::cell::RefCell<Vec<(Vec<BString>, Option<BString>)>>> =
        std::rc::Rc::default();
    let recorder = inner_events.clone();
    let dispatcher = dispatcher_with_listeners(
        &composer,
        io.clone(),
        process,
        Box::new(move |event| {
            let name = event.get_name();
            if name == "outer" {
                vec![
                    Callable::String(BString::from(
                        "@inner @additional_args --x @additional_args",
                    )),
                    Callable::String(BString::from("@inner --y")),
                ]
            } else if name == "inner" {
                let recorder = recorder.clone();
                vec![Callable::Closure(std::rc::Rc::new(move |event| {
                    recorder.borrow_mut().push((
                        event.get_arguments().clone(),
                        event.get_flags().script_alias_input.clone(),
                    ));
                    PhpMixed::Null
                }))]
            } else {
                vec![]
            }
        }),
    );

    let flags = EventFlags {
        script_alias_input: Some(BString::from("ARG 'ARG 2'")),
        ..EventFlags::default()
    };
    dispatcher
        .dispatch(
            Some(BStr::new("outer")),
            Some(std::rc::Rc::new(ScriptEvent::new(
                BString::from("outer"),
                composer.downgrade(),
                io,
                false,
                vec!["ARG".into(), "ARG 2".into()],
                flags,
            ))),
        )
        .unwrap();

    let inner_events = inner_events.borrow();
    assert_eq!(2, inner_events.len());
    assert_eq!(
        ["ARG", "ARG 2", "--x", "ARG", "ARG 2"],
        inner_events[0].0[..]
    );
    assert_eq!(
        Some(bformat!(
            "ARG 'ARG 2' {} ARG 'ARG 2'",
            ProcessExecutor::escape("--x")
        )),
        inner_events[0].1
    );
    assert_eq!(["--y", "ARG", "ARG 2"], inner_events[1].0[..]);
    assert_eq!(
        Some(bformat!("{} ARG 'ARG 2'", ProcessExecutor::escape("--y"))),
        inner_events[1].1
    );
}

#[test]
#[serial_test::serial]
fn test_dispatcher_outputs_command() {
    let _tear_down = TearDown;

    let composer = create_composer_instance();
    let io = std::rc::Rc::new(IOStub::new());
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();
    let process = std::rc::Rc::new(ProcessExecutor::new(Some(io_dyn.clone())));

    let dispatcher = dispatcher_with_listeners(
        &composer,
        io_dyn,
        process,
        listeners_const(vec![BStr::new("echo foo")]),
    );

    dispatcher
        .dispatch_script(
            ScriptEvents::POST_INSTALL_CMD,
            false,
            vec![],
            EventFlags::default(),
        )
        .unwrap();

    // ref: $io->expects($this->once())->method('writeError')->with('> echo foo')
    let write_error_messages: Vec<bstr::BString> = io
        .write_error_calls()
        .into_iter()
        .map(|(message, _newline)| message)
        .collect();
    assert_eq!(write_error_messages, vec![BString::from("> echo foo")]);

    // ref: $io->expects($this->once())->method('writeRaw')->with('foo'.PHP_EOL, false)
    assert_eq!(
        io.write_raw_calls(),
        vec![(bformat!("foo{PHP_EOL}"), false)]
    );
}

#[test]
#[serial_test::serial]
fn test_dispatcher_outputs_error_on_failed_command() {
    let _tear_down = TearDown;

    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    let composer = create_composer_instance();
    let io = std::rc::Rc::new(
        BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
    );
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let code = BStr::new("exit 1");
    let dispatcher =
        dispatcher_with_listeners(&composer, io_dyn, process, listeners_const(vec![code]));

    let result = dispatcher.dispatch_script(
        ScriptEvents::POST_INSTALL_CMD,
        false,
        vec![],
        EventFlags::default(),
    );

    let e = result.expect_err("expected ScriptExecutionException");
    assert!(error_message(&e).contains_str("Error Output: "), "got: {e}");

    let expected = bformat!(
        "> exit 1{PHP_EOL}Script exit 1 handling the post-install-cmd event returned with error code 1{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());
}

/// Both `@composer <args>` and a bare `composer <args>` script re-enter the binary that is running
/// the script, taken from COMPOSER_BINARY. That binary is a native executable, so it is run
/// directly rather than being passed to a PHP interpreter.
#[test]
#[serial_test::serial]
fn test_dispatcher_runs_composer_scripts_through_the_running_binary() {
    let _tear_down = TearDown;

    Platform::put_env("COMPOSER_BINARY", "/path/to/shirabe").unwrap();
    let binary = ProcessExecutor::escape("/path/to/shirabe");

    let (process, _process_guard) = get_process_executor_mock(
        vec![
            cmd(bformat!("{binary} install --no-dev")),
            cmd(bformat!("{binary} update")),
        ],
        true,
        MockHandler::default(),
    );

    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    let dispatcher = dispatcher_with_listeners(
        &composer,
        io_dyn,
        process,
        listeners_const(vec![
            BStr::new("@composer install --no-dev"),
            BStr::new("composer update"),
        ]),
    );

    dispatcher
        .dispatch_script(
            ScriptEvents::POST_INSTALL_CMD,
            false,
            vec![],
            EventFlags::default(),
        )
        .unwrap();

    let expected = bformat!(
        "> post-install-cmd: @composer install --no-dev{PHP_EOL}> post-install-cmd: composer update{PHP_EOL}"
    );
    assert_eq!(expected, io.get_output());
}

#[test]
#[serial_test::serial]
fn test_listeners_are_keyed_by_the_bytes_of_the_event_name() {
    let _tear_down = TearDown;
    let composer = create_composer_instance();
    let io = buffer_io_verbose();
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();
    let dispatcher = EventDispatcher::new(composer.upcast().downgrade(), io_dyn, None);
    let called = std::rc::Rc::new(std::cell::Cell::new(0));
    let called_by_listener = called.clone();
    dispatcher.add_listener(
        bstr::B(b"event\xE9").into(),
        Callable::Closure(std::rc::Rc::new(move |_event: &dyn EventInterface| {
            called_by_listener.set(called_by_listener.get() + 1);
            PhpMixed::Null
        })),
        0,
    );

    dispatcher
        .dispatch(Some(bstr::B(b"event\xE9").into()), None)
        .unwrap();
    assert_eq!(1, called.get());

    // U+FFFD is what a lossy conversion of the name above would produce.
    dispatcher
        .dispatch(Some("event\u{FFFD}".into()), None)
        .unwrap();
    assert_eq!(1, called.get());
}
