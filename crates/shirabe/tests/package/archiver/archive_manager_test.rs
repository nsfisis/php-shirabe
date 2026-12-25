//! ref: composer/tests/Composer/Test/Package/Archiver/ArchiveManagerTest.php sha1:b818ead793fc9b85163004862f41c037ce6f802f

use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::downloader::{DownloadManager, DownloaderInterface};
use shirabe::factory::Factory;
use shirabe::io::{IOInterface, NullIO};
use shirabe::package::archiver::{ArchiveManager, ArchiverInterface};
use shirabe::package::{
    CompletePackageHandle, CompletePackageInterfaceHandle, PackageInterfaceHandle,
};
use shirabe::util::r#loop::Loop;
use shirabe::util::{ProcessExecutor, StreamContextOptions};
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, bformat, error_message, file_exists, file_put_contents,
    filemtime, impl_php_class, path_from_bytes, path_to_bytes, realpath, sys_get_temp_dir, time,
    touch_with_mtime, unlink,
};
use shirabe_symfony_process::Process;

// ref: ArchiverTestCase::setUp + ArchiveManagerTest::setUp.
struct TestCase {
    manager: ArchiveManager,
    test_dir: std::path::PathBuf,
    target_dir: std::path::PathBuf,
    _test_dir_guard: tempfile::TempDir,
}

impl TestCase {
    fn set_up() -> Self {
        let guard = get_unique_tmp_directory();
        let test_dir = guard.path().to_path_buf();

        let factory = Factory::default();
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
        let config = std::rc::Rc::new(Factory::__create_config_mock(None).unwrap());
        let http_downloader = std::rc::Rc::new(
            Factory::create_http_downloader(io.clone(), &config, StreamContextOptions::new())
                .unwrap(),
        );
        let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));
        let dm = factory
            .create_download_manager(io, &config, &http_downloader, &process, None)
            .unwrap();
        let r#loop = std::rc::Rc::new(Loop::new(http_downloader, None));
        let manager = factory
            .create_archive_manager(&Factory::create_config(None, None).unwrap(), &dm, &r#loop)
            .unwrap();

        let target_dir = test_dir.join("composer_archiver_tests");

        Self {
            manager,
            test_dir,
            target_dir,
            _test_dir_guard: guard,
        }
    }

    // ref: ArchiverTestCase::setupPackage.
    fn setup_package(&self) -> CompletePackageInterfaceHandle {
        let package = CompletePackageHandle::new(
            BString::from("archivertest/archivertest"),
            BString::from("master"),
            BString::from("master"),
        );
        package.set_source_url(Some(bstr::BString::from(
            realpath(&self.test_dir)
                .as_deref()
                .map(path_to_bytes)
                .unwrap_or_default(),
        )));
        package.set_source_reference(Some(BString::from("master")));
        package.__set_source_type(Some(BString::from("git")));

        package.into()
    }

    // ref: ArchiveManagerTest::getTargetName.
    fn get_target_name(
        &self,
        package: CompletePackageInterfaceHandle,
        format: &BStr,
    ) -> std::path::PathBuf {
        let package_name = self.manager.get_package_filename(package).unwrap();
        self.target_dir
            .join(path_from_bytes(&bformat!("{package_name}.{format}")))
    }

    // ref: ArchiveManagerTest::setupGitRepo.
    //
    // PHP runs the git commands individually through ProcessExecutor; the chained form here is
    // effect-equivalent for setting up the local repository the archive path clones from.
    fn setup_git_repo(&self) {
        file_put_contents(
            self.test_dir.join("composer.json"),
            br#"{"name":"faker/faker", "description": "description", "license": "MIT"}"#,
        );

        let mut process = Process::from_shell_commandline(
            "git init -q && \
             git checkout -b master && \
             git config user.email \"you@example.com\" && \
             git config commit.gpgsign false && \
             git config user.name \"Your Name\" && \
             git add composer.json && \
             git commit -m \"commit composer.json\" -q",
            Some(std::path::Path::new(&self.test_dir)),
            None,
            PhpMixed::Bool(false),
            Some(60.0),
        )
        .unwrap();
        let result = process.run(None, IndexMap::new()).unwrap();
        if result > 0 {
            panic!(
                "Could not set up git repo: {}",
                process
                    .get_error_output()
                    .unwrap_or_default()
                    .display_lossy()
            );
        }
    }
}

// ref: ArchiverTestCase::skipIfNotExecutable('git').
fn git_is_executable() -> bool {
    Process::from_shell_commandline(
        "git --version",
        None,
        None,
        PhpMixed::Bool(false),
        Some(60.0),
    )
    .and_then(|mut p| p.run(None, IndexMap::new()))
    .map(|code| code == 0)
    .unwrap_or(false)
}

#[test]
fn test_unknown_format() {
    let mut test_case = TestCase::set_up();
    let package = test_case.setup_package();

    let result = shirabe::util::sync_executor::block_on(test_case.manager.archive(
        package,
        "__unknown_format__".into(),
        test_case.target_dir.clone(),
        None,
        false,
    ));

    let err = result.expect_err("expected RuntimeException for unknown format");
    assert!(err.is_instanceof::<RuntimeException>());
}

// ref: ArchiveManagerTest::testArchiveTar / testArchiveCustomFileName.
#[test]
#[serial_test::serial]
fn test_archive_tar() {
    if !git_is_executable() {
        return;
    }

    let mut test_case = TestCase::set_up();

    test_case.setup_git_repo();

    let package = test_case.setup_package();

    shirabe::util::sync_executor::block_on(test_case.manager.archive(
        package.clone(),
        "tar".into(),
        test_case.target_dir.clone(),
        None,
        false,
    ))
    .unwrap();

    let target = test_case.get_target_name(package.clone(), BStr::new("tar"));
    assert!(file_exists(&target));

    let tmppath = sys_get_temp_dir()
        .join("composer_archiver")
        .join(path_from_bytes(
            &test_case.manager.get_package_filename(package).unwrap(),
        ));
    assert!(!file_exists(&tmppath));

    unlink(&target);
}

#[test]
#[serial_test::serial]
fn test_archive_custom_file_name() {
    if !git_is_executable() {
        return;
    }

    let mut test_case = TestCase::set_up();

    test_case.setup_git_repo();

    let package = test_case.setup_package();

    let file_name = "testArchiveName";

    shirabe::util::sync_executor::block_on(test_case.manager.archive(
        package.clone(),
        "tar".into(),
        test_case.target_dir.clone(),
        Some(file_name.into()),
        false,
    ))
    .unwrap();

    let target = test_case
        .target_dir
        .join(path_from_bytes(&bformat!("{file_name}.tar")));

    assert!(file_exists(&target));

    let tmppath = sys_get_temp_dir()
        .join("composer_archiver")
        .join(path_from_bytes(
            &test_case.manager.get_package_filename(package).unwrap(),
        ));
    assert!(!file_exists(&tmppath));

    unlink(&target);
}

/// Stands in for the `DownloadManager` mock of `createManagerWithFakeDownloads`: the real manager
/// hands the package to this downloader, which records the paths it is asked to download to.
#[derive(Debug, Default)]
struct FakeDownloader {
    source_paths: std::rc::Rc<std::cell::RefCell<Vec<std::path::PathBuf>>>,
    install_calls: std::rc::Rc<std::cell::Cell<usize>>,
}

impl_php_class!(FakeDownloader, r"Composer\Downloader\DownloaderInterface");

#[async_trait::async_trait(?Send)]
impl DownloaderInterface for FakeDownloader {
    fn get_installation_source(&self) -> anyhow::Result<BString> {
        Ok(BString::from("source"))
    }

    async fn download_with_output(
        &self,
        _package: PackageInterfaceHandle,
        path: &std::path::Path,
        _prev_package: Option<PackageInterfaceHandle>,
        _output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.source_paths.borrow_mut().push(path.to_path_buf());
        file_put_contents(path.join("file.txt"), b"content");

        Ok(None)
    }

    async fn prepare(
        &self,
        _type: &BStr,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn install_with_output(
        &self,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
        _output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.install_calls.set(self.install_calls.get() + 1);

        Ok(None)
    }

    async fn update(
        &self,
        _initial: PackageInterfaceHandle,
        _target: PackageInterfaceHandle,
        _path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn remove_with_output(
        &self,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
        _output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn cleanup(
        &self,
        _type: &BStr,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }
}

/// The `ArchiverInterface` mock of `testArchiveFailureCleansUpDownloadedSourcesAndTempArchive`.
struct FailingArchiver {
    temp_targets: std::rc::Rc<std::cell::RefCell<Vec<std::path::PathBuf>>>,
}

impl ArchiverInterface for FailingArchiver {
    fn archive(
        &self,
        _sources: &std::path::Path,
        target: &std::path::Path,
        _format: &BStr,
        _excludes: Vec<BString>,
        _ignore_filters: bool,
    ) -> anyhow::Result<std::path::PathBuf> {
        self.temp_targets.borrow_mut().push(target.to_path_buf());
        file_put_contents(target, b"partial");

        Err(RuntimeException::new("Archiving failed").into())
    }

    fn supports(&self, _format: &BStr, _source_type: Option<&BStr>) -> anyhow::Result<bool> {
        Ok(true)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

// ref: ArchiveManagerTest::createManagerWithFakeDownloads.
fn create_manager_with_downloader(
    downloader: FakeDownloader,
    archiver: Option<Box<dyn ArchiverInterface>>,
) -> ArchiveManager {
    let factory = Factory::default();
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let dm = std::rc::Rc::new(DownloadManager::new(io.clone(), false, None));
    dm.set_downloader("git", std::rc::Rc::new(std::cell::RefCell::new(downloader)));

    let config = std::rc::Rc::new(Factory::__create_config_mock(None).unwrap());
    let http_downloader = std::rc::Rc::new(
        Factory::create_http_downloader(io, &config, StreamContextOptions::new()).unwrap(),
    );
    let r#loop = std::rc::Rc::new(Loop::new(http_downloader, None));

    if let Some(archiver) = archiver {
        let mut manager = ArchiveManager::new(dm, r#loop);
        manager.add_archiver(archiver);

        return manager;
    }

    factory
        .create_archive_manager(&Factory::create_config(None, None).unwrap(), &dm, &r#loop)
        .unwrap()
}

#[test]
fn test_archive_without_overwrite_cleans_up_downloaded_sources() {
    let test_case = TestCase::set_up();
    let downloader = FakeDownloader::default();
    let source_paths = downloader.source_paths.clone();
    let mut manager = create_manager_with_downloader(downloader, None);
    manager.set_overwrite_files(false);

    let package = test_case.setup_package();
    let target = test_case.get_target_name(package.clone(), BStr::new("tar"));
    std::fs::create_dir_all(&test_case.target_dir).unwrap();
    file_put_contents(&target, b"existing archive");
    let mtime = time() - 3600;
    touch_with_mtime(&target, mtime);

    let result = shirabe::util::sync_executor::block_on(manager.archive(
        package,
        "tar".into(),
        test_case.target_dir.clone(),
        None,
        false,
    ))
    .unwrap();

    assert_eq!(realpath(&target), realpath(&result));
    assert_eq!(
        b"existing archive",
        std::fs::read(&target).unwrap().as_slice()
    );
    assert_eq!(Some(mtime), filemtime(&target));
    assert_eq!(1, source_paths.borrow().len());
    assert!(!source_paths.borrow()[0].is_dir());
}

#[test]
fn test_archive_without_overwrite_skips_download_for_existing_custom_file_name() {
    let test_case = TestCase::set_up();
    let downloader = FakeDownloader::default();
    let source_paths = downloader.source_paths.clone();
    let install_calls = downloader.install_calls.clone();
    let mut manager = create_manager_with_downloader(downloader, None);
    manager.set_overwrite_files(false);

    let target = test_case.target_dir.join("custom-name.tar");
    std::fs::create_dir_all(&test_case.target_dir).unwrap();
    file_put_contents(&target, b"existing archive");

    let result = shirabe::util::sync_executor::block_on(manager.archive(
        test_case.setup_package(),
        "tar".into(),
        test_case.target_dir.clone(),
        Some("custom-name".into()),
        false,
    ))
    .unwrap();

    assert_eq!(realpath(&target), realpath(&result));
    assert_eq!(
        b"existing archive",
        std::fs::read(&target).unwrap().as_slice()
    );
    assert!(source_paths.borrow().is_empty());
    assert_eq!(0, install_calls.get());
}

#[test]
fn test_archive_failure_cleans_up_downloaded_sources_and_temp_archive() {
    let test_case = TestCase::set_up();
    let temp_targets = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let archiver = FailingArchiver {
        temp_targets: temp_targets.clone(),
    };

    let downloader = FakeDownloader::default();
    let source_paths = downloader.source_paths.clone();
    let mut manager = create_manager_with_downloader(downloader, Some(Box::new(archiver)));
    let package = test_case.setup_package();

    let error = shirabe::util::sync_executor::block_on(manager.archive(
        package.clone(),
        "tar".into(),
        test_case.target_dir.clone(),
        None,
        false,
    ))
    .expect_err("Expected the archiver exception to propagate");
    assert!(error.is_instanceof::<RuntimeException>());
    assert_eq!("Archiving failed", error_message(&error));

    assert_eq!(1, source_paths.borrow().len());
    assert!(!source_paths.borrow()[0].is_dir());
    assert_eq!(1, temp_targets.borrow().len());
    assert!(!file_exists(&temp_targets.borrow()[0]));
    assert!(!file_exists(
        test_case.get_target_name(package, BStr::new("tar"))
    ));
}

#[test]
fn test_get_package_filename_parts() {
    let test_case = TestCase::set_up();
    let package = test_case.setup_package();

    let mut expected: IndexMap<bstr::BString, bstr::BString> = IndexMap::new();
    expected.insert("base".into(), "archivertest-archivertest".into());
    expected.insert("version".into(), "master".into());
    expected.insert("source_reference".into(), "4f26ae".into());

    assert_eq!(
        expected,
        test_case
            .manager
            .get_package_filename_parts(package)
            .unwrap()
    );
}

#[test]
fn test_get_package_filename() {
    let test_case = TestCase::set_up();
    let package = test_case.setup_package();

    assert_eq!(
        "archivertest-archivertest-master-4f26ae",
        test_case.manager.get_package_filename(package).unwrap()
    );
}
