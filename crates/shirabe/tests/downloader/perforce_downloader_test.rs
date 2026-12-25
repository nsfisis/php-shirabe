//! ref: composer/tests/Composer/Test/Downloader/PerforceDownloaderTest.php sha1:7fd2705672773763781d9f9e311fcb34d96a2583

use crate::async_runtime::run;
use crate::io_mock::{Expectation, get_io_mock};
use crate::io_stub::IOStub;
use crate::process_executor_mock::{ProcessExecutorMockGuard, get_process_executor_mock};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::downloader::{PerforceDownloader, VcsDownloader};
use shirabe::io::{IOInterface, NORMAL};
use shirabe::package::{CompletePackageHandle, PackageInterfaceHandle};
use shirabe::util::{Filesystem, MockHandler};
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, ToPhpString, bformat, error_message, path_to_bytes,
};
use shirabe_semver::VersionParser;

// A getMockBuilder('Composer\Util\Perforce') stand-in: the seam trait extracted from the
// concrete `Perforce` struct, mocked so the downloader's workflow can be verified.
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_perforce {
    use super::*;

    mockall::mock! {
        #[derive(Debug)]
        pub Perforce {}
        impl shirabe::util::PerforceInterface for Perforce {
            fn initialize_path(&mut self, path: &std::path::Path);
            fn set_stream(&mut self, stream: &bstr::BStr);
            fn p4_login(&mut self) -> anyhow::Result<()>;
            fn check_stream(&mut self) -> bool;
            fn write_p4_client_spec(&mut self) -> anyhow::Result<()>;
            fn connect_client(&mut self) -> anyhow::Result<()>;
            fn sync_code_base(&mut self, source_reference: Option<BString>) -> anyhow::Result<()>;
            fn cleanup_client_spec(&mut self);
            fn get_commit_logs(&mut self, from_reference: &bstr::BStr, to_reference: &bstr::BStr) -> Option<BString>;
            fn get_file_content(&mut self, file: &bstr::BStr, identifier: &bstr::BStr) -> Option<BString>;
            fn get_branches(&mut self) -> IndexMap<BString, BString>;
            fn get_tags(&mut self) -> IndexMap<BString, BString>;
            fn get_user(&self) -> Option<BString>;
            fn get_composer_information(
                &mut self,
                identifier: &bstr::BStr,
            ) -> anyhow::Result<Option<IndexMap<BString, PhpMixed>>>;
        }
    }
}
use mock_perforce::MockPerforce;

/// ref: PerforceDownloaderTest::getConfig (seeds `home` with the temp dir)
fn get_config(test_path: &std::path::Path) -> Config {
    let config = Config::new(true, None);
    let mut top: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut section: IndexMap<BString, PhpMixed> = IndexMap::new();
    section.insert("home".into(), PhpMixed::string(path_to_bytes(&test_path)));
    top.insert("config".into(), PhpMixed::Array(section));
    config.merge(&top, Config::SOURCE_UNKNOWN);
    config
}

/// ref: PerforceDownloaderTest::getMockPackageInterface. A real CompletePackage stands in for
/// the PHPUnit PackageInterface mock; the source reference is returned by getSourceReference.
fn make_package(source_reference: Option<&BStr>) -> PackageInterfaceHandle {
    let norm_version = VersionParser.normalize("1.0.0", None).unwrap();
    let package = CompletePackageHandle::new(
        BString::from("test/pkg"),
        norm_version,
        BString::from("1.0.0"),
    );
    package.set_source_reference(source_reference.map(|s| s.to_php_string()));
    package.into()
}

#[test]
fn test_init_perforce_instantiates_a_new_perforce_object() {
    // @doesNotPerformAssertions: only verifies init_perforce instantiates a Perforce without
    // error. PHP attaches a VcsRepository whose getRepoConfig seeds the config, but in the
    // current port VcsRepository implements ConfigurableRepositoryInterface only (not
    // RepositoryInterface), so it cannot be held in a RepositoryInterfaceHandle. The package
    // is therefore built without a repository, yielding an empty repo config.
    let test_path = get_unique_tmp_directory();
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
    let config = std::rc::Rc::new(get_config(test_path.path()));
    let package = make_package(None);

    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());
    let fs = std::rc::Rc::new(Filesystem::new(None));
    let downloader = PerforceDownloader::new(io, config, process, fs);

    downloader
        .init_perforce(package, test_path.path(), "SOURCE_REF".into())
        .unwrap();
}

#[test]
fn test_init_perforce_does_nothing_if_perforce_already_set() {
    let test_path = get_unique_tmp_directory();
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
    let config = std::rc::Rc::new(get_config(test_path.path()));
    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());
    let fs = std::rc::Rc::new(Filesystem::new(None));
    let downloader = PerforceDownloader::new(io, config, process, fs);

    // The already-set perforce only sees initializePath; the repository's getRepoConfig is
    // never consulted (the early return happens before reaching it).
    let mut perforce = MockPerforce::new();
    perforce.expect_initialize_path().times(1).returning(|_| ());
    downloader.set_perforce(Box::new(perforce));

    let package = make_package(None);
    downloader
        .init_perforce(package, test_path.path(), "SOURCE_REF".into())
        .unwrap();
}

#[test]
fn test_do_install_with_tag() {
    do_install_workflow(BStr::new("SOURCE_REF@123"), Some("123".into()));
}

#[test]
fn test_do_install_with_no_tag() {
    do_install_workflow(BStr::new("SOURCE_REF"), None);
}

// Shared body for testDoInstallWithTag / testDoInstallWithNoTag: enforce the install workflow
// against a mocked Perforce, asserting each step is invoked exactly once.
fn do_install_workflow(source_ref: &'static BStr, expected_label: Option<BString>) {
    let test_path = get_unique_tmp_directory();
    let test_path_str = test_path.path().to_path_buf();

    let (io_mock, _io_guard) = get_io_mock(NORMAL).unwrap();
    io_mock
        .expects(
            vec![Expectation::text_regex(bformat!("Cloning {source_ref}"))],
            false,
        )
        .unwrap();
    let io: std::rc::Rc<dyn IOInterface> = io_mock;
    let config = std::rc::Rc::new(get_config(test_path.path()));
    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());
    let fs = std::rc::Rc::new(Filesystem::new(None));
    let downloader = PerforceDownloader::new(io, config, process, fs);

    let mut perforce = MockPerforce::new();
    let expected_path = test_path_str.clone();
    perforce
        .expect_initialize_path()
        .times(1)
        .withf(move |path: &std::path::Path| path_to_bytes(path) == path_to_bytes(&expected_path))
        .returning(|_| ());
    perforce
        .expect_set_stream()
        .times(1)
        .withf(move |stream: &bstr::BStr| stream == source_ref)
        .returning(|_| ());
    perforce.expect_p4_login().times(1).returning(|| Ok(()));
    perforce
        .expect_write_p4_client_spec()
        .times(1)
        .returning(|| Ok(()));
    perforce
        .expect_connect_client()
        .times(1)
        .returning(|| Ok(()));
    perforce
        .expect_sync_code_base()
        .times(1)
        .withf(move |reference: &Option<BString>| *reference == expected_label)
        .returning(|_| Ok(()));
    perforce
        .expect_cleanup_client_spec()
        .times(1)
        .returning(|| ());
    downloader.set_perforce(Box::new(perforce));

    let package = make_package(Some(source_ref));
    run(downloader.do_install(package, std::path::Path::new(&test_path_str), "url".into()))
        .unwrap();
}

fn make_downloader(
    test_path: &std::path::Path,
    perforce: MockPerforce,
) -> (PerforceDownloader, ProcessExecutorMockGuard) {
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
    let config = std::rc::Rc::new(get_config(test_path));
    let (process, guard) = get_process_executor_mock(vec![], false, MockHandler::default());
    let fs = std::rc::Rc::new(Filesystem::new(None));
    let downloader = PerforceDownloader::new(io, config, process, fs);
    downloader.set_perforce(Box::new(perforce));
    (downloader, guard)
}

// A PHPUnit mock answers the calls without an expectation too.
fn stub_other_calls(perforce: &mut MockPerforce) {
    perforce.expect_initialize_path().returning(|_| ());
    perforce.expect_p4_login().returning(|| Ok(()));
    perforce.expect_write_p4_client_spec().returning(|| Ok(()));
    perforce.expect_connect_client().returning(|| Ok(()));
}

#[test]
fn test_do_install_cleans_up_client_if_sync_fails() {
    let test_path = get_unique_tmp_directory();
    let package = make_package(Some(BStr::new("SOURCE_REF@123")));
    let mut perforce = MockPerforce::new();
    stub_other_calls(&mut perforce);
    perforce.expect_set_stream().returning(|_| ());
    perforce
        .expect_sync_code_base()
        .times(1)
        .returning(|_| Err(RuntimeException::new("sync failed").into()));
    perforce
        .expect_cleanup_client_spec()
        .times(1)
        .returning(|| ());
    let (downloader, _guard) = make_downloader(test_path.path(), perforce);

    let e = run(downloader.do_install(package, test_path.path(), "url".into())).unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str("sync failed"));
}

#[test]
fn test_do_install_rejects_reference_starting_with_dash() {
    let test_path = get_unique_tmp_directory();
    let package = make_package(Some(BStr::new("-m1@123")));
    let mut perforce = MockPerforce::new();
    stub_other_calls(&mut perforce);
    perforce.expect_set_stream().never();
    perforce.expect_sync_code_base().never();
    let (downloader, _guard) = make_downloader(test_path.path(), perforce);

    let e = run(downloader.do_install(package, test_path.path(), "url".into())).unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str(
        "Invalid source reference detected. Reference must not start with a -, given: -m1@123"
    ));
}

#[test]
fn test_get_commit_logs_rejects_reference_starting_with_dash() {
    let test_path = get_unique_tmp_directory();
    let mut perforce = MockPerforce::new();
    perforce.expect_get_commit_logs().never();
    let (downloader, _guard) = make_downloader(test_path.path(), perforce);

    let e = downloader
        .get_commit_logs(
            BStr::new("-m1@123"),
            BStr::new("//depot/branch@456"),
            test_path.path(),
        )
        .unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str("Reference must not start with a -"));
}

// Not in Composer's test suite.
#[test]
fn test_do_install_fails_if_login_fails() {
    let test_path = get_unique_tmp_directory();
    let package = make_package(Some(BStr::new("SOURCE_REF@123")));
    let mut perforce = MockPerforce::new();
    perforce.expect_initialize_path().returning(|_| ());
    perforce.expect_set_stream().returning(|_| ());
    perforce
        .expect_p4_login()
        .times(1)
        .returning(|| Err(RuntimeException::new("login failed").into()));
    let (downloader, _guard) = make_downloader(test_path.path(), perforce);

    let e = run(downloader.do_install(package, test_path.path(), "url".into())).unwrap_err();
    assert!(error_message(&e).contains_str("login failed"));
}
