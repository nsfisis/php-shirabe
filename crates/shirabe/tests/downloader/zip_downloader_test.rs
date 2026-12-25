//! ref: composer/tests/Composer/Test/Downloader/ZipDownloaderTest.php sha1:d05feeffc10a0a373ef10df92d1f65122ed882bc
//!
//! `testSystemUnzipOnlyFailed` and `testSystemUnzipOnlyGood` are not ported. They set
//! `hasZipArchive` to false, which cannot happen in Shirabe: it implements `ZipArchive` natively,
//! so `ZipDownloader` has no such state.

use crate::async_runtime::run;
use crate::http_downloader_mock::{HttpDownloaderMockGuard, expect_full, get_http_downloader_mock};
use crate::io_mock::{Expectation, get_io_mock};
use crate::io_stub::IOStub;
use crate::test_case::get_unique_tmp_directory;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::cache::{Cache, CacheMock};
use shirabe::config::Config;
use shirabe::downloader::{
    ArchiveDownloader, DownloaderInterface, TransportException, ZipDownloader,
};
use shirabe::io::{IOInterface, NullIO, io_interface};
use shirabe::package::{CompletePackageHandle, PackageInterfaceHandle};
use shirabe::util::r#loop::Loop;
use shirabe::util::{
    Filesystem, HttpDownloader, HttpDownloaderMockHandler, MockHandler, ProcessExecutor,
};
use shirabe_php_shim::{
    Catch as _, PhpMixed, ZipArchive, ZipArchiveMock, bformat, error_message, path_to_bytes,
};
use shirabe_semver::VersionParser;

struct SetUp {
    test_dir: tempfile::TempDir,
    io: std::rc::Rc<dyn IOInterface>,
    config: std::rc::Rc<Config>,
    http_downloader: std::rc::Rc<HttpDownloader>,
    package: PackageInterfaceHandle,
    filename: std::path::PathBuf,
}

/// ref: ZipDownloaderTest::setUp.
///
/// The PHP test mocks IOInterface/Config/HttpDownloader/PackageInterface via PHPUnit. Here the
/// IO/Config use the existing stubs, the HttpDownloader is built as a mock (no network is touched on
/// the `extract` path exercised by the ported tests), and the package is a real CompletePackage whose
/// `getName()` is `test/pkg`, matching the PHP mock's `->method('getName')->willReturn('test/pkg')`.
fn set_up() -> SetUp {
    let test_dir = get_unique_tmp_directory();

    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
    let config = std::rc::Rc::new(Config::new(false, None));
    let dl_config = std::rc::Rc::new(Config::new(false, None));
    let http_downloader = std::rc::Rc::new(HttpDownloader::__new_mock(io.clone(), dl_config));

    let norm_version = VersionParser.normalize("1.0.0", None).unwrap();
    let package: PackageInterfaceHandle = CompletePackageHandle::new(
        BString::from("test/pkg"),
        norm_version,
        BString::from("1.0.0"),
    )
    .into();

    let filename = test_dir.path().join("composer-test.zip");
    std::fs::write(&filename, "zip").unwrap();

    SetUp {
        test_dir,
        io,
        config,
        http_downloader,
        package,
        filename,
    }
}

fn tear_down(test_dir: &std::path::Path) {
    let fs = Filesystem::new(None);
    fs.remove_directory(test_dir).unwrap();
}

struct TearDown {
    test_dir: std::path::PathBuf,
}

impl TearDown {
    fn new(test_dir: std::path::PathBuf) -> Self {
        TearDown { test_dir }
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down(&self.test_dir);
        // the extraction recreates its target directory, which is relative in some tests
        let _ = std::fs::remove_dir("vendor/dir");
        let _ = std::fs::remove_dir("vendor");
    }
}

fn make_downloader(set_up: &SetUp) -> ZipDownloader {
    let process = std::rc::Rc::new(ProcessExecutor::new(Some(set_up.io.clone())));
    make_downloader_with_process(set_up, process)
}

fn make_downloader_with_process(
    set_up: &SetUp,
    process: std::rc::Rc<ProcessExecutor>,
) -> ZipDownloader {
    let filesystem = std::rc::Rc::new(Filesystem::new(None));
    ZipDownloader::new(
        set_up.io.clone(),
        set_up.config.clone(),
        set_up.http_downloader.clone(),
        None,
        None,
        filesystem,
        process,
    )
    .unwrap()
}

#[test]
#[serial_test::serial]
fn test_error_messages() {
    // class_exists('ZipArchive') is always true in Shirabe, which implements ZipArchive natively, so
    // the zip-extension-missing skip never applies here.
    let test_dir = get_unique_tmp_directory();
    let _tear_down = TearDown::new(test_dir.path().to_path_buf());

    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    // $this->config->method('get')->with('vendor-dir')->willReturn($this->testDir)
    let config = Config::new(false, None);
    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "vendor-dir".into(),
        PhpMixed::string(path_to_bytes(&test_dir.path())),
    );
    let mut merged: IndexMap<BString, PhpMixed> = IndexMap::new();
    merged.insert("config".into(), PhpMixed::Array(config_options));
    config.merge(&merged, "test");
    let config = std::rc::Rc::new(config);

    // new HttpDownloader($this->io, $dlConfig): a real downloader (not the extract-path mock).
    let dl_config = std::rc::Rc::new(Config::new(false, None));
    let http_downloader = std::rc::Rc::new(
        HttpDownloader::new(
            io.clone(),
            dl_config,
            shirabe::util::StreamContextOptions::new(),
            false,
        )
        .unwrap(),
    );

    // $distUrl = 'file://'.__FILE__: an existing, non-zip file referenced by a file:// URL.
    let dist_url = bformat!("file://{}/Cargo.toml", env!("CARGO_MANIFEST_DIR"));
    let norm_version = VersionParser.normalize("1.0.0", None).unwrap();
    let package: PackageInterfaceHandle = CompletePackageHandle::new(
        BString::from("test/pkg"),
        norm_version,
        BString::from("1.0.0"),
    )
    .into();
    package.set_dist_url(Some(dist_url));

    let filesystem = std::rc::Rc::new(Filesystem::new(None));
    let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));
    let downloader = ZipDownloader::new(
        io,
        config,
        http_downloader.clone(),
        None,
        None,
        filesystem,
        process,
    )
    .unwrap();

    let path = std::env::temp_dir().join("composer-zip-test").to_path_buf();

    let result: anyhow::Result<()> = (|| {
        let loop_ = Loop::new(http_downloader.clone(), None);
        let promise = Box::pin(async {
            DownloaderInterface::download_with_output(
                &downloader,
                package.clone(),
                std::path::Path::new(&path),
                None,
                true,
            )
            .await
            .map(|_| ())
        });
        run(loop_.wait(vec![promise], None))?;
        run(DownloaderInterface::install_with_output(
            &downloader,
            package.clone(),
            std::path::Path::new(&path),
            true,
        ))
        .map(|_| ())
    })();

    let e = result.expect_err("Download of invalid zip files should throw an exception");
    assert!(
        error_message(&e)
            .contains_str("is truncated or corrupt, zip end of central directory not found"),
        "got: {e}"
    );
}

fn valid_zip() -> BString {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../composer/tests/Composer/Test/Util/Fixtures/Zip/multiple.zip"
    ))
    .unwrap()
    .into()
}

/// ref: ZipDownloaderTest::getZipPackage
fn get_zip_package() -> PackageInterfaceHandle {
    let package: PackageInterfaceHandle = CompletePackageHandle::new(
        BString::from("test/pkg"),
        VersionParser.normalize("1.0.0", None).unwrap(),
        BString::from("1.0.0"),
    )
    .into();
    package.set_dist_type(Some(BString::from("zip")));
    package.set_dist_url(Some(BString::from("https://example.org/test-pkg.zip")));
    package
}

/// ref: ZipDownloaderTest::getDownloaderWithFakeDownloads
///
/// `contents` is what each download attempt gets, and the guard checks that every one of them has
/// been downloaded. An attempt beyond them panics.
fn get_downloader_with_fake_downloads(
    test_dir: &std::path::Path,
    contents: Vec<BString>,
    io: std::rc::Rc<dyn IOInterface>,
    cache: Option<std::rc::Rc<std::cell::RefCell<Cache>>>,
) -> (
    ZipDownloader,
    std::rc::Rc<HttpDownloader>,
    HttpDownloaderMockGuard,
) {
    let (http_downloader, guard) = get_http_downloader_mock(
        contents
            .into_iter()
            .map(|body| expect_full("https://example.org/test-pkg.zip", None, 200, body, vec![]))
            .collect(),
        true,
        HttpDownloaderMockHandler::default(),
    );
    http_downloader.__write_mock_copies();

    let config = Config::new(false, None);
    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "vendor-dir".into(),
        PhpMixed::string(path_to_bytes(&test_dir.join("vendor"))),
    );
    let mut merged: IndexMap<BString, PhpMixed> = IndexMap::new();
    merged.insert("config".into(), PhpMixed::Array(config_options));
    config.merge(&merged, "test");

    let downloader = ZipDownloader::new(
        io.clone(),
        std::rc::Rc::new(config),
        http_downloader.clone(),
        None,
        cache,
        std::rc::Rc::new(Filesystem::new(None)),
        std::rc::Rc::new(ProcessExecutor::new(Some(io))),
    )
    .unwrap();
    (downloader, http_downloader, guard)
}

fn download_and_wait(
    downloader: &ZipDownloader,
    http_downloader: std::rc::Rc<HttpDownloader>,
    path: &std::path::Path,
) -> anyhow::Result<()> {
    let loop_ = Loop::new(http_downloader, None);
    let promise = Box::pin(async {
        DownloaderInterface::download_with_output(downloader, get_zip_package(), path, None, true)
            .await
            .map(|_| ())
    });
    run(loop_.wait(vec![promise], None))
}

/// An archive with a single entry.
fn create_zip(zip_file: &std::path::Path, name: &BStr, contents: &BStr) {
    let entry = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(entry.path(), contents).unwrap();

    let mut zip = ZipArchive::new();
    zip.open(zip_file, ZipArchive::CREATE).unwrap();
    assert!(zip.add_file(entry.path(), name, ZipArchive::OPSYS_UNIX, 0o644 << 16));
    assert!(zip.close());
}

#[test]
#[serial_test::serial]
fn test_extract_with_zip_archive_does_not_write_through_preexisting_symlinks() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.test_dir.path().to_path_buf());

    let fs = Filesystem::new(None);
    let extract_dir = set_up.test_dir.path().join("extract");
    fs.ensure_directory_exists(&extract_dir).unwrap();

    // a file outside the extraction directory that must stay untouched
    let outside = set_up.test_dir.path().join("outside.txt");
    std::fs::write(&outside, "original").unwrap();

    // mimic what the unzip command does with a symlink entry: a real symlink inside the
    // extraction directory pointing at the outside file, left behind before the fallback runs
    std::os::unix::fs::symlink("../outside.txt", extract_dir.join("payload.txt")).unwrap();

    // a real archive whose regular entry has the same name as the planted symlink
    let zip_file = set_up.test_dir.path().join("evil.zip");
    create_zip(
        &zip_file,
        BStr::new("payload.txt"),
        BStr::new("OVERWRITTEN"),
    );

    let downloader = make_downloader(&set_up);
    run(downloader.__extract_with_zip_archive(set_up.package.clone(), &zip_file, &extract_dir))
        .unwrap();

    assert_eq!(
        B("original"),
        std::fs::read(&outside).unwrap(),
        "the file outside the extraction directory must not be written through the symlink"
    );
    assert!(
        !extract_dir.join("payload.txt").is_symlink(),
        "the pre-existing symlink must be removed before extraction"
    );
    assert_eq!(
        B("OVERWRITTEN"),
        std::fs::read(extract_dir.join("payload.txt")).unwrap()
    );
}

#[test]
#[serial_test::serial]
fn test_extract_with_zip_archive_does_not_write_through_preexisting_directory_symlink() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.test_dir.path().to_path_buf());

    let fs = Filesystem::new(None);
    let extract_dir = set_up.test_dir.path().join("extract");
    fs.ensure_directory_exists(&extract_dir).unwrap();

    // a directory outside the extraction directory that must stay empty
    let outside_dir = set_up.test_dir.path().join("outside");
    fs.ensure_directory_exists(&outside_dir).unwrap();

    // mimic a symlink entry pointing at an outside directory, left behind before the fallback runs
    std::os::unix::fs::symlink("../outside", extract_dir.join("sub")).unwrap();

    // a real archive whose entry would be written into the planted directory symlink
    let zip_file = set_up.test_dir.path().join("evil.zip");
    create_zip(&zip_file, BStr::new("sub/evil.txt"), BStr::new("OWNED"));

    let downloader = make_downloader(&set_up);
    run(downloader.__extract_with_zip_archive(set_up.package.clone(), &zip_file, &extract_dir))
        .unwrap();

    assert!(
        !outside_dir.join("evil.txt").exists(),
        "nothing must be written through the directory symlink to outside the extraction directory"
    );
    assert!(
        !extract_dir.join("sub").is_symlink(),
        "the pre-existing directory symlink must be removed before extraction"
    );
    assert_eq!(
        B("OWNED"),
        std::fs::read(extract_dir.join("sub/evil.txt")).unwrap()
    );
}

#[test]
#[serial_test::serial]
fn test_truncated_download_is_retried() {
    let test_dir = get_unique_tmp_directory();
    let _tear_down = TearDown::new(test_dir.path().to_path_buf());

    let valid_zip = valid_zip();
    let (io, _io_guard) = get_io_mock(io_interface::DEBUG).unwrap();
    // The second "Downloading" also shows that the truncated archive did not end up in the cache:
    // the retry would have loaded it from there.
    io.expects(
        vec![
            Expectation::text_regex("{Downloading test/pkg}"),
            Expectation::text_regex(
                "{The downloaded archive for test/pkg is truncated or corrupt, .*, retrying}",
            ),
            Expectation::text_regex("{Downloading test/pkg}"),
        ],
        true,
    )
    .unwrap();

    let cache_dir = test_dir.path().join("cache");
    let mut cache = Cache::new(
        std::rc::Rc::new(NullIO::new()),
        &cache_dir,
        Some(BStr::new("a-z0-9_./")),
        None,
        false,
    );
    cache.__set_mock(CacheMock {
        gc_is_necessary: Some(false),
        ..Default::default()
    });
    let cache = std::rc::Rc::new(std::cell::RefCell::new(cache));

    let (downloader, http_downloader, _http_guard) = get_downloader_with_fake_downloads(
        test_dir.path(),
        vec![valid_zip[..400].into(), valid_zip.clone()],
        io,
        Some(cache),
    );

    download_and_wait(&downloader, http_downloader, &test_dir.path().join("pkg")).unwrap();

    // only the valid archive from the retry must end up in the cache
    let cached: Vec<_> = std::fs::read_dir(cache_dir.join("test/pkg"))
        .unwrap()
        .map(|entry| std::fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(1, cached.len());
    assert!(valid_zip == cached[0]);
}

#[test]
#[serial_test::serial]
fn test_truncated_download_fails_after_retries() {
    let test_dir = get_unique_tmp_directory();
    let _tear_down = TearDown::new(test_dir.path().to_path_buf());

    let truncated: BString = valid_zip()[..400].into();
    let (downloader, http_downloader, _http_guard) = get_downloader_with_fake_downloads(
        test_dir.path(),
        vec![truncated; 4],
        std::rc::Rc::new(IOStub::new()),
        None,
    );

    let e = download_and_wait(&downloader, http_downloader, &test_dir.path().join("pkg"))
        .expect_err("Download of truncated zip files should throw an exception");
    assert!(e.is_instanceof::<TransportException>());
    assert!(
        error_message(&e)
            .contains_str("The downloaded archive for test/pkg is truncated or corrupt"),
        "got: {e}"
    );
}

#[test]
#[serial_test::serial]
fn test_zip_archive_only_failed() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.test_dir.path().to_path_buf());

    let downloader = make_downloader(&set_up);
    let zip_archive = ZipArchive::__mock(ZipArchiveMock {
        open: Ok(()),
        count: 0,
        extract_to: Ok(false),
    });
    downloader.__set_zip_archive_object(Some(zip_archive));

    let filename = set_up.filename.to_path_buf();
    let result = run(downloader.extract(
        set_up.package,
        std::path::Path::new(&filename),
        std::path::Path::new("vendor/dir"),
    ));

    let e = result.expect_err("expected RuntimeException");
    assert!(
        error_message(&e).contains_str("There was an error extracting the ZIP file"),
        "got: {e}"
    );
}

#[test]
#[serial_test::serial]
fn test_zip_archive_extract_only_failed() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.test_dir.path().to_path_buf());

    let downloader = make_downloader(&set_up);
    let zip_archive = ZipArchive::__mock(ZipArchiveMock {
        open: Ok(()),
        count: 0,
        extract_to: Err(BString::from("Not a directory")),
    });
    downloader.__set_zip_archive_object(Some(zip_archive));

    let filename = set_up.filename.to_path_buf();
    let result = run(downloader.extract(
        set_up.package,
        std::path::Path::new(&filename),
        std::path::Path::new("vendor/dir"),
    ));

    let e = result.expect_err("expected RuntimeException");
    assert!(
        error_message(&e).contains_str(
            "The archive for \"test/pkg\" may contain identical file names with different \
             capitalization (which fails on case insensitive filesystems): Not a directory"
        ),
        "got: {e}"
    );
}

#[test]
#[serial_test::serial]
fn test_zip_archive_only_good() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.test_dir.path().to_path_buf());

    let downloader = make_downloader(&set_up);
    let zip_archive = ZipArchive::__mock(ZipArchiveMock {
        open: Ok(()),
        count: 0,
        extract_to: Ok(true),
    });
    downloader.__set_zip_archive_object(Some(zip_archive));

    let filename = set_up.filename.to_path_buf();
    let result = run(downloader.extract(
        set_up.package,
        std::path::Path::new(&filename),
        std::path::Path::new("vendor/dir"),
    ));

    result.expect("extract should succeed");
}

// setPrivateProperty('unzipCommands', [['unzip', 'unzip -qq %s -d %s']]) in PHP: a single
// two-element commandSpec (executable name, then one literal arg string that contains %s
// placeholders rather than %file%/%path%, so it is passed through to executeAsync verbatim). The
// PHPUnit test fully replaces $processExecutor, so the exact command content is never asserted on;
// this only needs to be non-empty so extractWithSystemUnzip proceeds past the "no commands"
// short-circuit into ZipDownloader::extract_with_zip_archive.
fn unzip_command_spec() -> Vec<Vec<bstr::BString>> {
    vec![vec!["unzip".into(), "unzip -qq %s -d %s".into()]]
}

#[test]
#[serial_test::serial]
fn test_non_windows_fallback_good() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.test_dir.path().to_path_buf());

    ZipDownloader::__set_is_windows(Some(false));
    ZipDownloader::__set_unzip_commands(Some(unzip_command_spec()));

    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    process.__expects(
        vec![],
        false,
        MockHandler {
            r#return: 1,
            stdout: BString::default(),
            stderr: BString::from("output"),
        },
    );
    let downloader = make_downloader_with_process(&set_up, process);
    let zip_archive = ZipArchive::__mock(ZipArchiveMock {
        open: Ok(()),
        count: 0,
        extract_to: Ok(true),
    });
    downloader.__set_zip_archive_object(Some(zip_archive));

    let filename = set_up.filename.to_path_buf();
    let result = run(downloader.extract(
        set_up.package,
        std::path::Path::new(&filename),
        std::path::Path::new("vendor/dir"),
    ));

    result.expect("extract should succeed");
}

#[test]
#[serial_test::serial]
fn test_non_windows_fallback_failed() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.test_dir.path().to_path_buf());

    ZipDownloader::__set_is_windows(Some(false));
    ZipDownloader::__set_unzip_commands(Some(unzip_command_spec()));

    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    process.__expects(
        vec![],
        false,
        MockHandler {
            r#return: 1,
            stdout: BString::default(),
            stderr: BString::from("output"),
        },
    );
    let downloader = make_downloader_with_process(&set_up, process);
    let zip_archive = ZipArchive::__mock(ZipArchiveMock {
        open: Ok(()),
        count: 0,
        extract_to: Ok(false),
    });
    downloader.__set_zip_archive_object(Some(zip_archive));

    let filename = set_up.filename.to_path_buf();
    let result = run(downloader.extract(
        set_up.package,
        std::path::Path::new(&filename),
        std::path::Path::new("vendor/dir"),
    ));

    let e = result.expect_err("expected RuntimeException");
    assert!(
        error_message(&e).contains_str("There was an error extracting the ZIP file"),
        "got: {e}"
    );
}
