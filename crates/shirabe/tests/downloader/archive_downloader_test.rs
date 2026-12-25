//! ref: composer/tests/Composer/Test/Downloader/ArchiveDownloaderTest.php sha1:e17e877a5e746787e51c2ffc8bbe7cc11ce3447d

// The PHP test builds an anonymous ArchiveDownloader subclass; getFileName/processUrl are
// inherited unchanged from FileDownloader, so the concrete FileDownloader is exercised here
// directly. The PHP mocks of IOInterface/Config/PackageInterface are replaced by a NullIO, a
// real Config merged with `vendor-dir`, and real CompletePackage instances with dist
// url/reference set.

use crate::async_runtime::run;
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::downloader::{ArchiveDownloader, FileDownloader};
use shirabe::io::{IOInterface, NullIO};
use shirabe::package::{CompletePackageHandle, PackageInterfaceHandle};
use shirabe::util::HttpDownloader;
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, ToPhpString, bformat, path_to_bytes,
};
use shirabe_semver::VersionParser;

/// ref: TestCase::getPackage (default class CompletePackage)
fn get_package(name: &BStr, version: &BStr) -> PackageInterfaceHandle {
    let norm_version = VersionParser.normalize(version, None).unwrap();
    CompletePackageHandle::new(name.to_php_string(), norm_version, version.to_php_string()).into()
}

/// ref: ArchiveDownloaderTest::getArchiveDownloaderMock (the inherited getFileName/processUrl
/// live on FileDownloader, so the concrete downloader is built directly).
fn get_archive_downloader(vendor_dir: Option<&BStr>) -> FileDownloader {
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());

    let config = Config::new(false, None);
    if let Some(vendor_dir) = vendor_dir {
        let mut config_options: IndexMap<BString, PhpMixed> = IndexMap::new();
        config_options.insert(
            "vendor-dir".into(),
            PhpMixed::string(vendor_dir.to_php_string()),
        );
        let mut merged: IndexMap<BString, PhpMixed> = IndexMap::new();
        merged.insert("config".into(), PhpMixed::Array(config_options));
        config.merge(&merged, "test");
    }
    let config = std::rc::Rc::new(config);

    let http_downloader = std::rc::Rc::new(
        HttpDownloader::new(
            io.clone(),
            config.clone(),
            shirabe::util::StreamContextOptions::new(),
            false,
        )
        .unwrap(),
    );

    FileDownloader::new(io, config, http_downloader, None, None, None, None).unwrap()
}

#[test]
fn test_get_file_name() {
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    package.set_dist_url(Some(BString::from("http://example.com/script.js")));

    let downloader = get_archive_downloader(Some(BStr::new("/vendor")));

    let first = downloader
        .__get_file_name(package.clone(), std::path::Path::new("/path"))
        .unwrap();
    let re = regex::bytes::Regex::new(r"/vendor/composer/tmp-[a-z0-9]+\.js").unwrap();
    assert!(re.is_match(path_to_bytes(&first)));
    assert_eq!(
        first,
        downloader
            .__get_file_name(package, std::path::Path::new("/path"))
            .unwrap()
    );
}

#[test]
fn test_process_url() {
    let downloader = get_archive_downloader(None);

    let expected = "https://github.com/composer/composer/zipball/master";
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    let url = downloader.__process_url(package, expected).unwrap();

    assert_eq!(expected, url);
}

#[test]
fn test_process_url2() {
    let downloader = get_archive_downloader(None);

    let expected = "https://github.com/composer/composer/archive/master.tar.gz";
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    let url = downloader.__process_url(package, expected).unwrap();

    assert_eq!(expected, url);
}

#[test]
fn test_process_url3() {
    let downloader = get_archive_downloader(None);

    let expected = "https://api.github.com/repos/composer/composer/zipball/master";
    let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
    let url = downloader.__process_url(package, expected).unwrap();

    assert_eq!(expected, url);
}

/// ref: ArchiveDownloaderTest::provideUrls
fn provide_urls() -> Vec<&'static BStr> {
    vec![
        BStr::new("https://api.github.com/repos/composer/composer/zipball/master"),
        BStr::new("https://api.github.com/repos/composer/composer/tarball/master"),
        BStr::new("https://github.com/composer/composer/zipball/master"),
        BStr::new("https://www.github.com/composer/composer/tarball/master"),
        BStr::new("https://github.com/composer/composer/archive/master.zip"),
        BStr::new("https://github.com/composer/composer/archive/master.tar.gz"),
    ]
}

#[test]
fn test_process_url_rewrite_dist() {
    let downloader = get_archive_downloader(None);

    for url in provide_urls() {
        let r#type = if url.contains_str("tar") {
            "tar"
        } else {
            "zip"
        };
        let expected = bformat!(
            "https://api.github.com/repos/composer/composer/{}ball/ref",
            r#type
        );

        let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
        package.set_dist_reference(Some(BString::from("ref")));
        let url = downloader.__process_url(package, url).unwrap();

        assert_eq!(expected, url);
    }
}

/// ref: ArchiveDownloaderTest::provideBitbucketUrls
fn provide_bitbucket_urls() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new(
                "https://bitbucket.org/davereid/drush-virtualhost/get/77ca490c26ac818e024d1138aa8bd3677d1ef21f",
            ),
            BStr::new("zip"),
        ),
        (
            BStr::new("https://bitbucket.org/davereid/drush-virtualhost/get/master"),
            BStr::new("tar.gz"),
        ),
        (
            BStr::new("https://bitbucket.org/davereid/drush-virtualhost/get/v1.0"),
            BStr::new("tar.bz2"),
        ),
    ]
}

#[test]
fn test_process_url_rewrite_bitbucket_dist() {
    let downloader = get_archive_downloader(None);

    for (url, extension) in provide_bitbucket_urls() {
        let url = bformat!("{url}.{extension}");
        let expected =
            bformat!("https://bitbucket.org/davereid/drush-virtualhost/get/ref.{extension}");

        let package = get_package(BStr::new("dummy/pkg"), BStr::new("1.0.0"));
        package.set_dist_reference(Some(BString::from("ref")));
        let url = downloader.__process_url(package, &url).unwrap();

        assert_eq!(expected, url);
    }
}

/// The anonymous subclass of `testInstallUnwrapsSingleDirNextToMetadataAndKeepsNestedFiles`.
struct FakeArchiveDownloader {
    inner: FileDownloader,
    cleanup_executed: std::cell::RefCell<IndexMap<BString, bool>>,
}

impl ArchiveDownloader for FakeArchiveDownloader {
    fn inner(&self) -> &FileDownloader {
        &self.inner
    }

    fn cleanup_executed(&self) -> &std::cell::RefCell<IndexMap<BString, bool>> {
        &self.cleanup_executed
    }

    async fn extract(
        &self,
        _package: PackageInterfaceHandle,
        _file: &std::path::Path,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        for entry in [
            "pkg/composer.json",
            "pkg/.DS_Store",
            "pkg/sub/Thumbs.db",
            "pkg/sub/._foo",
            "Thumbs.db",
            "._pkg",
            "__MACOSX/pkg/._composer.json",
        ] {
            let entry = path.join(entry);
            std::fs::create_dir_all(entry.parent().unwrap())?;
            std::fs::write(entry, "")?;
        }

        Ok(None)
    }
}

/// ref: ArchiveDownloaderTest::provideInstallTargets
fn provide_install_targets() -> Vec<(&'static BStr, bool)> {
    vec![
        (BStr::new("rename as one"), false),
        (BStr::new("merge into non-empty target"), true),
    ]
}

#[test]
fn test_install_unwraps_single_dir_next_to_metadata_and_keeps_nested_files() {
    for (data_set, merge) in provide_install_targets() {
        let test_dir = get_unique_tmp_directory();
        let path = test_dir.path().join("target");
        // a vendor dir inside the target prevents emptying it, which forces the merge code path
        let vendor_dir = if merge {
            path.join("vendor")
        } else {
            test_dir.path().join("vendor")
        };
        std::fs::create_dir_all(&vendor_dir).unwrap();

        let downloader = FakeArchiveDownloader {
            inner: get_archive_downloader(Some(path_to_bytes(&vendor_dir).as_bstr())),
            cleanup_executed: std::cell::RefCell::new(IndexMap::new()),
        };

        let package = get_package(BStr::new("foo/bar"), BStr::new("1.0.0"));
        package.set_dist_url(Some(BString::from("https://example.org/foo.zip")));

        run(ArchiveDownloader::install(
            &downloader,
            package,
            &path,
            false,
        ))
        .unwrap();

        for file in ["composer.json", ".DS_Store", "sub/Thumbs.db", "sub/._foo"] {
            assert!(path.join(file).exists(), "{data_set:?}: {file}");
        }
        for file in ["pkg", "Thumbs.db", "._pkg", "__MACOSX"] {
            assert!(!path.join(file).exists(), "{data_set:?}: {file}");
        }
    }
}

/// The anonymous subclass of `testInstallRefusesSymlinkedDirectories`.
struct SymlinkArchiveDownloader {
    inner: FileDownloader,
    cleanup_executed: std::cell::RefCell<IndexMap<BString, bool>>,
    outside_dir: std::path::PathBuf,
    merge: bool,
}

impl ArchiveDownloader for SymlinkArchiveDownloader {
    fn inner(&self) -> &FileDownloader {
        &self.inner
    }

    fn cleanup_executed(&self) -> &std::cell::RefCell<IndexMap<BString, bool>> {
        &self.cleanup_executed
    }

    async fn extract(
        &self,
        _package: PackageInterfaceHandle,
        _file: &std::path::Path,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        if self.merge {
            std::fs::create_dir_all(path.join("pkg"))?;
            std::os::unix::fs::symlink(self.outside_dir.join("sub"), path.join("pkg/sub"))?;
        } else {
            std::os::unix::fs::symlink(&self.outside_dir, path.join("pkg"))?;
        }

        Ok(None)
    }
}

#[test]
fn test_install_refuses_symlinked_directories() {
    for (data_set, merge) in provide_symlinked_dir_archives() {
        let test_dir = get_unique_tmp_directory();
        let path = test_dir.path().join("target");
        let outside_dir = test_dir.path().join("outside");
        std::fs::create_dir_all(outside_dir.join("sub")).unwrap();
        std::fs::write(outside_dir.join("sub/file"), "foo").unwrap();
        let vendor_dir = if merge {
            path.join("vendor")
        } else {
            test_dir.path().join("vendor")
        };
        std::fs::create_dir_all(&vendor_dir).unwrap();
        if merge {
            std::fs::create_dir_all(path.join("sub")).unwrap();
        }

        let downloader = SymlinkArchiveDownloader {
            inner: get_archive_downloader(Some(path_to_bytes(&vendor_dir).as_bstr())),
            cleanup_executed: std::cell::RefCell::new(IndexMap::new()),
            outside_dir: outside_dir.clone(),
            merge,
        };

        let package = get_package(BStr::new("foo/bar"), BStr::new("1.0.0"));
        package.set_dist_url(Some(BString::from("https://example.org/foo.zip")));

        let error = run(ArchiveDownloader::install(
            &downloader,
            package,
            &path,
            false,
        ))
        .unwrap_err();

        assert!(error.is_instanceof::<RuntimeException>(), "{data_set:?}");
        assert!(!path.is_symlink(), "{data_set:?}");
        assert!(outside_dir.join("sub/file").exists(), "{data_set:?}");
    }
}

/// ref: ArchiveDownloaderTest::provideSymlinkedDirArchives
fn provide_symlinked_dir_archives() -> Vec<(&'static BStr, bool)> {
    vec![
        (BStr::new("single top-level symlink"), false),
        (BStr::new("nested symlink merged into existing dir"), true),
    ]
}
