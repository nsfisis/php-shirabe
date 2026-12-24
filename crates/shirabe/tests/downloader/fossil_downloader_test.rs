//! ref: composer/tests/Composer/Test/Downloader/FossilDownloaderTest.php sha1:caba98124e69c8f6601f2035602f05b444dab3a1

use crate::async_runtime::run;
use crate::config_stub::ConfigStubBuilder;
use crate::io_stub::IOStub;
use crate::process_executor_mock::{cmd, get_process_executor_mock};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::config::Config;
use shirabe::downloader::{FossilDownloader, VcsDownloader};
use shirabe::io::IOInterface;
use shirabe::package::{CompletePackageHandle, PackageInterfaceHandle};
use shirabe::util::{Filesystem, FilesystemMock, ProcessExecutor};
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, ToPhpString, bformat, error_message, path_from_bytes,
};
use shirabe_semver::VersionParser;

fn set_up() -> tempfile::TempDir {
    get_unique_tmp_directory()
}

fn tear_down(working_dir: &std::path::Path) {
    if working_dir.is_dir() {
        let fs = Filesystem::new(None);
        fs.remove_directory(working_dir).unwrap();
    }
}

struct TearDown {
    working_dir: std::path::PathBuf,
}

impl TearDown {
    fn new(working_dir: std::path::PathBuf) -> Self {
        TearDown { working_dir }
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down(&self.working_dir);
    }
}

/// ref: TestCase::getMockBuilder('Composer\Package\PackageInterface')->getMock()
///
/// A real CompletePackage seeded with the stubbed values is a faithful stand-in
/// for a PackageInterface mock as long as `getSourceUrls()` equals
/// `[getSourceUrl()]`, which holds for every non-ignored case here.
fn get_package(
    source_reference: Option<&BStr>,
    source_url: Option<&BStr>,
) -> PackageInterfaceHandle {
    let norm_version = VersionParser.normalize("1.0.0", None).unwrap();
    let package = CompletePackageHandle::new(
        BString::from("dummy/pkg"),
        norm_version,
        BString::from("1.0.0"),
    );
    package.__set_source_type(Some(BString::from("fossil")));
    package.set_source_reference(source_reference.map(|s| s.to_php_string()));
    package.set_source_url(source_url.map(|s| s.to_php_string()));
    package.into()
}

/// ref: FossilDownloaderTest::getDownloaderMock
fn get_downloader_mock(
    io: Option<std::rc::Rc<dyn IOInterface>>,
    config: Option<Config>,
    process: std::rc::Rc<ProcessExecutor>,
    filesystem: Option<std::rc::Rc<Filesystem>>,
) -> FossilDownloader {
    let io = io.unwrap_or_else(|| std::rc::Rc::new(IOStub::new()) as std::rc::Rc<dyn IOInterface>);
    // ref: getConfig(['secure-http' => false])
    let config = std::rc::Rc::new(config.unwrap_or_else(|| {
        ConfigStubBuilder::new()
            .with("secure-http", PhpMixed::Bool(false))
            .build()
    }));
    let fs = filesystem.unwrap_or_else(|| std::rc::Rc::new(Filesystem::new(None)));
    FossilDownloader::new(io, config, process, fs)
}

#[test]
fn test_install_for_package_without_source_reference() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());

    let package = get_package(None, None);

    let (process, _guard) = get_process_executor_mock(vec![], false, Default::default());
    let downloader = get_downloader_mock(None, None, process, None);

    let path = working_dir.path().join("path");
    let result = run(downloader.install(package, std::path::Path::new(&path)));

    let e = result.expect_err("missing source reference should throw");
    assert!(error_message(&e).contains_str("missing reference information"));
}

#[test]
fn test_install() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());

    let working_dir_str = working_dir.path().to_php_string();
    let package = get_package(
        Some(BStr::new("trunk")),
        Some(BStr::new("http://fossil.kd2.org/kd2fw/")),
    );

    let repo_file = bformat!("{working_dir_str}.fossil");
    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd(vec![
                BStr::new("fossil"),
                BStr::new("clone"),
                BStr::new("--"),
                BStr::new("http://fossil.kd2.org/kd2fw/"),
                repo_file.as_bstr(),
            ]),
            cmd(vec![
                BStr::new("fossil"),
                BStr::new("open"),
                BStr::new("--nested"),
                BStr::new("--"),
                repo_file.as_bstr(),
            ]),
            cmd(vec!["fossil", "update", "--", "trunk"]),
        ],
        true,
        Default::default(),
    );

    let downloader = get_downloader_mock(None, None, process, None);
    run(downloader.install(package, path_from_bytes(&working_dir_str))).unwrap();
}

#[test]
fn test_updatefor_package_without_source_reference() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());

    let initial_package = get_package(Some(BStr::new("ref")), None);
    let source_package = get_package(None, None);

    let (process, _guard) = get_process_executor_mock(vec![], false, Default::default());
    let downloader = get_downloader_mock(None, None, process, None);

    let result = run(async {
        downloader
            .prepare(
                BStr::new("update"),
                source_package.clone(),
                std::path::Path::new("/path"),
                Some(initial_package.clone()),
            )
            .await?;
        downloader
            .update(
                initial_package.clone(),
                source_package.clone(),
                std::path::Path::new("/path"),
            )
            .await?;
        downloader
            .cleanup(
                BStr::new("update"),
                source_package,
                std::path::Path::new("/path"),
                Some(initial_package),
            )
            .await
    });

    let e = result.expect_err("missing source reference should throw");
    assert!(error_message(&e).contains_str("missing reference information"));
}

#[test]
fn test_update() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());

    let working_dir_str = working_dir.path().to_php_string();

    // Ensure the .fslckout metadata file exists.
    let fslckout = working_dir.path().join(".fslckout");
    if !fslckout.exists() {
        std::fs::File::create(&fslckout).unwrap();
    }

    let package = get_package(
        Some(BStr::new("trunk")),
        Some(BStr::new("http://fossil.kd2.org/kd2fw/")),
    );

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd(vec!["fossil", "changes"]),
            cmd(vec!["fossil", "pull"]),
            cmd(vec!["fossil", "up", "--", "trunk"]),
        ],
        true,
        Default::default(),
    );

    let downloader = get_downloader_mock(None, None, process, None);
    run(async {
        downloader
            .prepare(
                BStr::new("update"),
                package.clone(),
                path_from_bytes(&working_dir_str),
                Some(package.clone()),
            )
            .await
            .unwrap();
        downloader
            .update(
                package.clone(),
                package.clone(),
                path_from_bytes(&working_dir_str),
            )
            .await
            .unwrap();
        downloader
            .cleanup(
                BStr::new("update"),
                package.clone(),
                path_from_bytes(&working_dir_str),
                Some(package),
            )
            .await
            .unwrap();
    });
}

#[test]
fn test_install_rejects_reference_starting_with_dash() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());

    let package = get_package(
        Some(BStr::new("--foo=bar")),
        Some(BStr::new("https://example.com/vendor/package")),
    );

    let (process, _guard) = get_process_executor_mock(vec![], true, Default::default());

    let downloader = get_downloader_mock(None, None, process, None);
    let e = run(downloader.install(package, &working_dir.path().join("path"))).unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str(
        "Invalid source reference detected. Reference must not start with a -, given: --foo=bar"
    ));
}

#[test]
fn test_get_commit_logs_rejects_reference_starting_with_dash() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());

    let (process, _guard) = get_process_executor_mock(vec![], true, Default::default());

    let downloader = get_downloader_mock(None, None, process, None);

    let e = downloader
        .get_commit_logs(
            BStr::new("abcdef"),
            BStr::new("--foo=bar"),
            working_dir.path(),
        )
        .unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str("Reference must not start with a -"));
}

#[test]
fn test_remove() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());
    let working_dir_str = working_dir.path().to_php_string();

    // Ensure file exists
    let file = working_dir.path().join(".fslckout");
    std::fs::File::create(&file).unwrap();

    let package = get_package(None, None);

    let (process, _guard) = get_process_executor_mock(
        vec![cmd(vec!["fossil", "changes"])],
        true,
        Default::default(),
    );

    let filesystem = Filesystem::new(None);
    filesystem.__set_mock(FilesystemMock {
        remove_directory_async_result: Some(true),
        ..Default::default()
    });
    let filesystem = std::rc::Rc::new(filesystem);

    let downloader = get_downloader_mock(None, None, process, Some(filesystem.clone()));
    run(async {
        downloader
            .prepare(
                BStr::new("uninstall"),
                package.clone(),
                path_from_bytes(&working_dir_str),
                None,
            )
            .await
            .unwrap();
        downloader
            .remove(package.clone(), path_from_bytes(&working_dir_str))
            .await
            .unwrap();
        downloader
            .cleanup(
                BStr::new("uninstall"),
                package,
                path_from_bytes(&working_dir_str),
                None,
            )
            .await
            .unwrap();
    });

    assert_eq!(filesystem.__remove_directory_async_calls(), 1);
}

#[test]
fn test_get_installation_source() {
    let working_dir = set_up();
    let _tear_down = TearDown::new(working_dir.path().to_path_buf());
    let _ = &working_dir;

    let (process, _guard) = get_process_executor_mock(vec![], false, Default::default());
    let downloader = get_downloader_mock(None, None, process, None);

    assert_eq!("source", downloader.get_installation_source());
}
