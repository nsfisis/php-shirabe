//! ref: composer/tests/Composer/Test/Downloader/SvnDownloaderTest.php sha1:115722423092791ff6352fa58bd1fe6cdc6fd983

use crate::async_runtime::run;
use crate::config_stub::ConfigStubBuilder;
use crate::io_stub::IOStub;
use crate::process_executor_mock::get_process_executor_mock;
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, ByteSlice as _};
use shirabe::downloader::{SvnDownloader, VcsDownloader};
use shirabe::package::{PackageHandle, PackageInterfaceHandle};
use shirabe::util::{Filesystem, ProcessExecutor};
use shirabe_php_shim::{Catch as _, RuntimeException, bformat, error_message};

fn make_downloader(process: std::rc::Rc<ProcessExecutor>) -> SvnDownloader {
    let fs = std::rc::Rc::new(Filesystem::new(Some(process.clone())));
    SvnDownloader::new(
        std::rc::Rc::new(IOStub::new()),
        std::rc::Rc::new(ConfigStubBuilder::new().build()),
        process,
        fs,
    )
}

#[test]
fn test_install_rejects_reference_starting_with_dash() {
    let package = create_svn_package(BStr::new("1.0.0"), BStr::new("--config-dir=/tmp/foo"));

    let (process, _guard) = get_process_executor_mock(vec![], true, Default::default());

    let path = get_unique_tmp_directory();
    let e = run(make_downloader(process).install(package, path.path())).unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str("Invalid source reference detected. Reference must not start with a -, given: --config-dir=/tmp/foo"));
}

#[test]
fn test_update_rejects_reference_starting_with_dash() {
    let initial = create_svn_package(BStr::new("1.0.0"), BStr::new("/tags/1.0.0/@1"));
    let target = create_svn_package(BStr::new("1.0.1"), BStr::new("--config-dir=/tmp/foo"));

    let path = get_unique_tmp_directory();
    let fs = Filesystem::new(None);
    fs.ensure_directory_exists(path.path().join(".svn"))
        .unwrap();

    let (process, _guard) = get_process_executor_mock(vec![], true, Default::default());

    let e = run(make_downloader(process).update(initial, target, path.path())).unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str("Invalid source reference detected. Reference must not start with a -, given: --config-dir=/tmp/foo"));
}

fn create_svn_package(version: &BStr, reference: &BStr) -> PackageInterfaceHandle {
    let package = PackageHandle::new(
        "vendor/package".into(),
        bformat!("{version}.0"),
        version.to_owned(),
    );
    package.__set_source_type(Some("svn".into()));
    package.set_source_url(Some("https://example.com/svn/package".into()));
    package.set_source_reference(Some(reference.to_owned()));

    package.into()
}
