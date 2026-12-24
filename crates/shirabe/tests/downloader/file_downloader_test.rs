//! ref: composer/tests/Composer/Test/Downloader/FileDownloaderTest.php sha1:d0f27c7f7f8177b34ad3fc5c6539c77505202589

use crate::async_runtime::run;
use crate::http_downloader_mock::{HttpDownloaderMockGuard, expect_full, get_http_downloader_mock};
use crate::io_mock::{Expectation, get_io_mock};
use crate::test_case::get_unique_tmp_directory;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::cache::{Cache, CacheMock};
use shirabe::config::Config;
use shirabe::downloader::{DownloaderInterface, FileDownloader};
use shirabe::io::{IOInterface, NullIO, io_interface};
use shirabe::package::{CompletePackageHandle, Mirror, PackageInterfaceHandle};
use shirabe::util::r#loop::Loop;
use shirabe::util::{Filesystem, FilesystemMock, HttpDownloader, HttpDownloaderMockHandler};
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PhpMixed, RuntimeException, ToPhpString,
    UnexpectedValueException, chmod, error_message, path_to_bytes,
};
use shirabe_semver::VersionParser;
use std::os::unix::fs::PermissionsExt as _;

/// ref: TestCase::getPackage (default class CompletePackage)
fn get_package(name: &BStr, version: &BStr) -> PackageInterfaceHandle {
    let norm_version = VersionParser.normalize(version, None).unwrap();
    CompletePackageHandle::new(name.to_php_string(), norm_version, version.to_php_string()).into()
}

/// ref: TestCase::getConfig
fn get_config(config_options: IndexMap<BString, PhpMixed>) -> std::rc::Rc<Config> {
    let config = Config::new(false, None);
    if !config_options.is_empty() {
        let mut merged: IndexMap<BString, PhpMixed> = IndexMap::new();
        merged.insert("config".into(), PhpMixed::Array(config_options));
        config.merge(&merged, "test");
    }
    std::rc::Rc::new(config)
}

/// The PHP `getDownloader` builds a HttpDownloader mock whose `addCopy` resolves to a 200 Response
/// with body `'file~'`. Here that is mirrored by a non-strict HttpDownloaderMock with a default
/// handler returning a 200/`file~` response for any URL. The mock never writes the destination file,
/// so the verification step throws "could not be saved to" exactly as in PHP.
fn get_downloader(
    io: Option<std::rc::Rc<dyn IOInterface>>,
    config: Option<std::rc::Rc<Config>>,
) -> (
    FileDownloader,
    std::rc::Rc<HttpDownloader>,
    HttpDownloaderMockGuard,
) {
    let io = io.unwrap_or_else(|| std::rc::Rc::new(NullIO::new()));
    let config = config.unwrap_or_else(|| std::rc::Rc::new(Config::new(false, None)));

    let (http_downloader, guard) = get_http_downloader_mock(
        Vec::new(),
        false,
        HttpDownloaderMockHandler {
            status: 200,
            body: BString::from("file~"),
            headers: Vec::new(),
        },
    );

    let downloader =
        FileDownloader::new(io, config, http_downloader.clone(), None, None, None, None).unwrap();

    (downloader, http_downloader, guard)
}

#[test]
#[serial_test::serial]
fn test_download_for_package_without_dist_reference() {
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));

    let (downloader, _http_downloader, _guard) = get_downloader(None, None);
    let result =
        run(downloader.download_with_output(package, std::path::Path::new("/path"), None, true));

    let e = result.expect_err("expected InvalidArgumentException");
    assert!(
        e.is_instanceof::<InvalidArgumentException>(),
        "expected InvalidArgumentException, got: {e}"
    );
}

#[test]
#[serial_test::serial]
fn test_download_to_existing_file() {
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    package.set_dist_url(Some(BString::from("url")));

    // createTempFile(getUniqueTmpDirectory()): a regular file used as the download target path.
    let tmp_dir = get_unique_tmp_directory();
    let path = tmp_dir.path().join("composer_test_file");
    std::fs::write(&path, b"").unwrap();
    let path = path.to_path_buf();

    let (downloader, _http_downloader, _guard) = get_downloader(None, None);

    let result =
        run(downloader.download_with_output(package, std::path::Path::new(&path), None, true));

    let e = result.expect_err("download to an existing file was expected to throw");
    assert!(
        e.is_instanceof::<RuntimeException>(),
        "expected RuntimeException, got: {e}"
    );
    assert!(
        error_message(&e).contains_str("exists and is not a directory"),
        "unexpected message: {e}"
    );
}

#[test]
#[serial_test::serial]
fn test_install_does_not_chmod_bin_outside_of_package() {
    let tmp_dir = get_unique_tmp_directory();
    let root_dir = tmp_dir.path().to_path_buf();
    let vendor_dir = root_dir.join("vendor");
    let path = vendor_dir.join("attacker/pkg");

    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    package.set_dist_url(Some(BString::from("http://example.com/script.js")));
    // a ".." bin which never went through ValidatingArrayLoader::validate_package(), as is the
    // case for composer reinstall which builds its operations straight from installed.json
    package.__set_binaries(vec![BString::from("../../../victim.sh")]);

    let victim = root_dir.join("victim.sh");
    std::fs::write(&victim, "#!/bin/sh\necho pwned\n").unwrap();
    chmod(&victim, 0o600);
    let mode_before = std::fs::metadata(&victim).unwrap().permissions().mode();

    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "vendor-dir".into(),
        PhpMixed::string(path_to_bytes(&vendor_dir)),
    );
    let (downloader, _http_downloader, _guard) =
        get_downloader(None, Some(get_config(config_options)));

    // seed the downloaded file where install() expects to find it
    let tmp_file = downloader.__get_file_name(package.clone(), &path).unwrap();
    std::fs::create_dir_all(tmp_file.parent().unwrap()).unwrap();
    std::fs::write(&tmp_file, "downloaded").unwrap();

    run(downloader.install_with_output(package, &path, false)).unwrap();

    assert!(path.join("script.js").exists());
    assert_eq!(
        mode_before,
        std::fs::metadata(&victim).unwrap().permissions().mode(),
        "A bin escaping the package dir must not be chmod'd"
    );
}

#[test]
#[serial_test::serial]
fn test_get_file_name() {
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    package.set_dist_url(Some(BString::from("http://example.com/script.js")));

    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "vendor-dir".into(),
        PhpMixed::string(BString::from("/vendor")),
    );
    let config = get_config(config_options);

    let (downloader, _http_downloader, _guard) = get_downloader(None, Some(config));

    let file_name = downloader
        .__get_file_name(package, std::path::Path::new("/path"))
        .unwrap();
    let re = regex::bytes::Regex::new(r"/vendor/composer/tmp-[a-z0-9]+\.js").unwrap();
    assert!(
        re.is_match(path_to_bytes(&file_name)),
        "unexpected file name: {}",
        file_name.display()
    );
}

#[test]
#[serial_test::serial]
fn test_download_but_file_is_unsaved() {
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    package.set_dist_url(Some(BString::from("http://example.com/script.js")));

    let tmp_dir = get_unique_tmp_directory();
    let path = tmp_dir.path().to_path_buf();

    // The PHP IOMock write callback unlinks the half-written script.js; the Rust mock never writes
    // the destination file in the first place, so a NullIO suffices to reproduce the unsaved-file path.
    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "vendor-dir".into(),
        PhpMixed::string(path_to_bytes(&tmp_dir.path().join("vendor"))),
    );
    let config = get_config(config_options);

    let (downloader, http_downloader, _guard) = get_downloader(None, Some(config));

    let loop_ = Loop::new(http_downloader, None);
    let promise = Box::pin(async {
        downloader
            .download_with_output(package.clone(), std::path::Path::new(&path), None, true)
            .await
            .map(|_| ())
    });
    let result = run(loop_.wait(vec![promise], None));

    let e = result.expect_err("download was expected to throw");
    assert!(
        e.is_instanceof::<UnexpectedValueException>(),
        "expected UnexpectedValueException, got: {e}"
    );
    assert!(
        error_message(&e).contains_str("could not be saved to"),
        "unexpected message: {e}"
    );
}

#[test]
#[ignore = "the listener is a closure that mutates the event (setProcessedUrl), but Callable::Closure receives `&dyn EventInterface`, so it cannot; and CacheMock has no copy_to/copy_from hooks to assert the cache key on"]
fn test_download_with_custom_processed_url() {
    // TODO(mock): the PRE_FILE_DOWNLOAD listener is a closure calling
    // PreFileDownloadEvent::setProcessedUrl, but Callable::Closure is
    // `Fn(&dyn EventInterface)`, so a listener cannot mutate the event it receives. The Cache
    // half is likewise inexpressible: CacheMock carries only finder/gc overrides, with no
    // copy_to/copy_from hook to assert the cache key on.
    todo!()
}

#[test]
#[ignore = "the listener is a closure that mutates the event (setCustomCacheKey), but Callable::Closure receives `&dyn EventInterface`, so it cannot; and CacheMock has no copy_to/copy_from hooks to assert the cache key on"]
fn test_download_with_custom_cache_key() {
    // TODO(mock): the PRE_FILE_DOWNLOAD listener is a closure calling
    // PreFileDownloadEvent::setCustomCacheKey, but Callable::Closure is
    // `Fn(&dyn EventInterface)`, so a listener cannot mutate the event it receives. The Cache
    // half is likewise inexpressible: CacheMock carries only finder/gc overrides, with no
    // copy_to/copy_from hook to assert the cache key on.
    todo!()
}

/// Downloads a package whose transport options carry a credential, and returns the `http` options
/// sent to each URL.
fn download_with_repository_header(
    dist_url: &BStr,
    mirror: Option<&BStr>,
    http_downloader: std::rc::Rc<HttpDownloader>,
) -> IndexMap<BString, PhpMixed> {
    let tmp_dir = get_unique_tmp_directory();
    let path = tmp_dir.path().to_path_buf();

    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    package.set_dist_type(Some(BString::from("zip")));
    package.set_dist_url(Some(dist_url.to_owned()));
    if let Some(mirror) = mirror {
        // a preferred mirror is tried before the canonical URL
        package.set_dist_mirrors(Some(vec![Mirror {
            url: mirror.to_owned(),
            preferred: true,
        }]));
    }
    // the repository http header (restored from the repository config) carries a credential
    package.set_transport_options(IndexMap::from([(
        BString::from("http"),
        PhpMixed::Array(IndexMap::from([(
            BString::from("header"),
            PhpMixed::List(vec![PhpMixed::string("Authorization: Bearer SECRET")]),
        )])),
    )]));

    let config = get_config(IndexMap::from([
        (
            BString::from("vendor-dir"),
            PhpMixed::string(path_to_bytes(&path.join("vendor"))),
        ),
        (
            BString::from("bin-dir"),
            PhpMixed::string(path_to_bytes(&path.join("vendor/bin"))),
        ),
    ]));
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let downloader =
        FileDownloader::new(io, config, http_downloader.clone(), None, None, None, None).unwrap();

    let loop_ = Loop::new(http_downloader.clone(), None);
    let promise = Box::pin(async {
        downloader
            .download_with_output(package.clone(), std::path::Path::new(&path), None, true)
            .await
            .map(|_| ())
    });
    let e = run(loop_.wait(vec![promise], None)).expect_err("download was expected to throw");
    assert!(
        e.is_instanceof::<UnexpectedValueException>(),
        "expected UnexpectedValueException, got: {e}"
    );

    http_downloader
        .__mock_requests()
        .into_iter()
        .map(|(url, mut options)| (url, options.shift_remove(B("http")).unwrap_or_default()))
        .collect()
}

#[test]
#[serial_test::serial]
fn test_repository_headers_are_only_sent_to_the_repository_origin() {
    let canonical = "https://repo.example.org/dist/pkg.zip";
    for (name, dist_url, mirror, contacted_url, expect_header) in [
        (
            "no mirror: canonical receives the header",
            canonical,
            None,
            canonical,
            true,
        ),
        (
            "preferred mirror on the same origin keeps the header",
            canonical,
            Some("https://repo.example.org/mirror/pkg.zip"),
            "https://repo.example.org/mirror/pkg.zip",
            true,
        ),
        (
            "preferred mirror on another host is stripped",
            canonical,
            Some("https://mirror.example.net/pkg.zip"),
            "https://mirror.example.net/pkg.zip",
            false,
        ),
        (
            "userinfo pointing at another host is stripped",
            canonical,
            Some("https://repo.example.org@evil.example.net/pkg.zip"),
            "https://repo.example.org@evil.example.net/pkg.zip",
            false,
        ),
        (
            "different port on the same host is stripped",
            canonical,
            Some("https://repo.example.org:8443/pkg.zip"),
            "https://repo.example.org:8443/pkg.zip",
            false,
        ),
        (
            "http scheme on the same host is stripped",
            canonical,
            Some("http://repo.example.org/pkg.zip"),
            "http://repo.example.org/pkg.zip",
            false,
        ),
        (
            "URLs without a parseable origin never match each other",
            "https:///dist/pkg.zip",
            Some("https:///mirror/pkg.zip"),
            "https:///mirror/pkg.zip",
            false,
        ),
    ] {
        let (http_downloader, _guard) = get_http_downloader_mock(
            Vec::new(),
            false,
            HttpDownloaderMockHandler {
                status: 200,
                body: BString::from("file~"),
                headers: Vec::new(),
            },
        );
        let seen_options = download_with_repository_header(
            BStr::new(dist_url),
            mirror.map(BStr::new),
            http_downloader,
        );

        let http = seen_options
            .get(B(contacted_url))
            .unwrap_or_else(|| panic!("{name}: expected the first candidate URL to be contacted"));
        if expect_header {
            assert_eq!(
                Some(&PhpMixed::List(vec![PhpMixed::string(
                    "Authorization: Bearer SECRET"
                )])),
                http.get("header"),
                "{name}: the repository header must be sent to the repository origin"
            );
        } else {
            assert!(
                http.as_array()
                    .is_none_or(|http| !http.contains_key(B("header"))),
                "{name}: the repository header must not be sent to a mirror on another origin"
            );
        }
    }
}

#[test]
#[serial_test::serial]
fn test_repository_headers_are_sent_to_the_canonical_url_after_a_mirror_failed() {
    let canonical = BStr::new("https://repo.example.org/dist/pkg.zip");
    let mirror = BStr::new("https://mirror.example.net/pkg.zip");

    let (http_downloader, _guard) = get_http_downloader_mock(
        // a 404 moves on to the next URL without retrying
        vec![expect_full(mirror, None, 404, "", Vec::new())],
        false,
        HttpDownloaderMockHandler {
            status: 200,
            body: BString::from("file~"),
            headers: Vec::new(),
        },
    );
    let seen_options = download_with_repository_header(canonical, Some(mirror), http_downloader);

    assert_eq!(
        vec![mirror, canonical],
        seen_options.keys().collect::<Vec<_>>()
    );
    assert!(
        seen_options[mirror]
            .as_array()
            .is_none_or(|http| !http.contains_key(B("header")))
    );
    assert_eq!(
        Some(&PhpMixed::List(vec![PhpMixed::string(
            "Authorization: Bearer SECRET"
        )])),
        seen_options[canonical].get("header")
    );
}

#[test]
#[serial_test::serial]
fn test_cache_garbage_collection_is_called() {
    let expected_ttl: i64 = 99999999;

    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "cache-files-ttl".into(),
        PhpMixed::string(BString::from("99999999")),
    );
    config_options.insert(
        "cache-files-maxsize".into(),
        PhpMixed::string(BString::from("500M")),
    );
    let config = get_config(config_options);

    // The PHP Cache mock forces gcIsNecessary() true and records the single gc() call; the CacheMock
    // seam plays both roles here.
    let tmp_dir = get_unique_tmp_directory();
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut cache = Cache::new(io, tmp_dir.path(), None, None, false);
    cache.__set_mock(CacheMock {
        gc_is_necessary: Some(true),
        gc_calls: Some(Vec::new()),
        ..Default::default()
    });
    let cache = std::rc::Rc::new(std::cell::RefCell::new(cache));

    let (http_downloader, _guard) = get_http_downloader_mock(
        Vec::new(),
        false,
        HttpDownloaderMockHandler {
            status: 200,
            body: BString::from("file~"),
            headers: Vec::new(),
        },
    );

    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let _downloader = FileDownloader::new(
        io,
        config,
        http_downloader,
        None,
        Some(cache.clone()),
        None,
        None,
    )
    .unwrap();

    let gc_calls = cache.borrow().__gc_calls();
    assert_eq!(gc_calls.len(), 1, "gc should be called exactly once");
    assert_eq!(
        gc_calls[0].0, expected_ttl,
        "gc should receive the configured ttl"
    );
}

#[test]
#[serial_test::serial]
fn test_download_file_with_invalid_checksum() {
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    package.set_dist_url(Some(BString::from("http://example.com/script.js")));
    package.__set_dist_sha1_checksum(Some(BString::from("invalid")));

    let tmp_dir = get_unique_tmp_directory();
    let path = tmp_dir.path().to_path_buf();
    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "vendor-dir".into(),
        PhpMixed::string(path_to_bytes(&tmp_dir.path().join("vendor"))),
    );
    let config = get_config(config_options);

    // The PHP test injects a Filesystem mock so cleanup is a no-op; a real Filesystem behaves the
    // same here since nothing under the temp dir needs preserving.
    let (downloader, http_downloader, _guard) = get_downloader(None, Some(config));

    // make sure the file expected to be downloaded is on disk already
    let dl_file = downloader
        .__get_file_name(package.clone(), std::path::Path::new(&path))
        .unwrap();
    let dir = std::path::Path::new(&dl_file).parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(&dl_file, b"").unwrap();

    let loop_ = Loop::new(http_downloader, None);
    let promise = Box::pin(async {
        downloader
            .download_with_output(package.clone(), std::path::Path::new(&path), None, true)
            .await
            .map(|_| ())
    });
    let result = run(loop_.wait(vec![promise], None));

    let e = result.expect_err("download was expected to throw");
    assert!(
        e.is_instanceof::<UnexpectedValueException>(),
        "expected UnexpectedValueException, got: {e}"
    );
    assert!(
        error_message(&e).contains_str("checksum verification"),
        "unexpected message: {e}"
    );
}

#[test]
#[serial_test::serial]
fn test_downgrade_shows_appropriate_message() {
    let old_package = get_package(BStr::new("dummy/pkg"), BStr::new("1.2.0"));
    let new_package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    new_package.set_dist_url(Some(BString::from("http://example.com/script.js")));

    let (io_mock, _io_guard) = get_io_mock(io_interface::DEBUG).unwrap();
    io_mock
        .expects(
            vec![
                Expectation::text_regex("{Downloading .*}"),
                Expectation::text_regex("{Downgrading .*}"),
            ],
            false,
        )
        .unwrap();

    let tmp_dir = get_unique_tmp_directory();
    let path = tmp_dir.path().to_path_buf();
    let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_options.insert(
        "vendor-dir".into(),
        PhpMixed::string(path_to_bytes(&tmp_dir.path().join("vendor"))),
    );
    let config = get_config(config_options);

    // PHP mocks Filesystem so removeDirectoryAsync is a no-op (resolve(true)) and normalizePath is an
    // identity; the FilesystemMock seam reproduces both so update()'s remove/install do not disturb
    // the pre-staged download file.
    let filesystem = Filesystem::new(None);
    filesystem.__set_mock(FilesystemMock {
        remove_directory_async_result: Some(true),
        normalize_path_identity: true,
        ..Default::default()
    });
    let filesystem = std::rc::Rc::new(filesystem);

    let (http_downloader, _guard) = get_http_downloader_mock(
        Vec::new(),
        false,
        HttpDownloaderMockHandler {
            status: 200,
            body: BString::from("file~"),
            headers: Vec::new(),
        },
    );

    let io: std::rc::Rc<dyn IOInterface> = io_mock;
    let downloader = FileDownloader::new(
        io,
        config,
        http_downloader.clone(),
        None,
        None,
        Some(filesystem.clone()),
        None,
    )
    .unwrap();

    // make sure the file expected to be downloaded is on disk already
    let dl_file = downloader
        .__get_file_name(new_package.clone(), std::path::Path::new(&path))
        .unwrap();
    let dir = std::path::Path::new(&dl_file).parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(&dl_file, b"").unwrap();

    let loop_ = Loop::new(http_downloader, None);
    let promise = Box::pin(async {
        downloader
            .download_with_output(
                new_package.clone(),
                std::path::Path::new(&path),
                Some(old_package.clone()),
                true,
            )
            .await
            .map(|_| ())
    });
    run(loop_.wait(vec![promise], None)).expect("download should succeed");

    run(downloader.update(
        old_package.clone(),
        new_package.clone(),
        std::path::Path::new(&path),
    ))
    .expect("update should succeed");

    assert_eq!(
        filesystem.__remove_directory_async_calls(),
        1,
        "removeDirectoryAsync should be called exactly once"
    );
}
