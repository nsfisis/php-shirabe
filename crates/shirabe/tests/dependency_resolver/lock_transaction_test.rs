//! ref: composer/tests/Composer/Test/DependencyResolver/LockTransactionTest.php sha1:5e11f4f311a9df7b006bddb2584a77a573e75e19

use crate::http_downloader_mock::get_http_downloader_mock;
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::dependency_resolver::LockTransaction;
use shirabe::exception::SecurityException;
use shirabe::io::NullIO;
use shirabe::package::{Mirror, PackageHandle, PackageInterfaceHandle};
use shirabe::repository::{ComposerRepository, RepositoryInterfaceHandle};
use shirabe::util::HttpDownloaderMockHandler;
use shirabe_php_shim::{Catch as _, PhpMixed, path_to_bytes};

#[test]
fn test_validate_local_paths() {
    let home = get_unique_tmp_directory();
    let config = Config::new(true, None);
    config.merge(
        &IndexMap::from([(
            BString::from("config"),
            PhpMixed::Array(IndexMap::from([(
                BString::from("home"),
                PhpMixed::string(path_to_bytes(home.path())),
            )])),
        )]),
        Config::SOURCE_UNKNOWN,
    );
    for (name, repository_url, configure, expect_error) in provide_local_path_packages() {
        let (http_downloader, _guard) =
            get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());
        let repository = RepositoryInterfaceHandle::new(
            ComposerRepository::new(
                IndexMap::from([(
                    BString::from("url"),
                    PhpMixed::string(repository_url.to_owned()),
                )]),
                std::rc::Rc::new(NullIO::new()),
                &config,
                http_downloader,
                None,
            )
            .unwrap(),
        );

        let package: PackageInterfaceHandle =
            PackageHandle::new("foo/bar".into(), "1.0.0.0".into(), "1.0.0".into()).into();
        configure(&package);
        package.set_repository(repository.clone()).unwrap();

        let result = LockTransaction::validate_local_paths(&package);
        if expect_error {
            let error = result.expect_err("a local path is refused");
            assert!(
                error.is_instanceof::<SecurityException>(),
                "{name:?}: {error:?}"
            );
        } else {
            result.unwrap_or_else(|error| panic!("{name:?}: {error:?}"));
        }
    }
}

type Configure = Box<dyn Fn(&PackageInterfaceHandle)>;

fn provide_local_path_packages() -> Vec<(&'static BStr, &'static BStr, Configure, bool)> {
    fn dist(r#type: &'static BStr, url: &'static BStr) -> Configure {
        Box::new(move |package| {
            package.set_dist_type(Some(r#type.into()));
            package.set_dist_url(Some(url.into()));
        })
    }
    fn source(url: &'static BStr) -> Configure {
        Box::new(move |package| {
            package.__set_source_type(Some("git".into()));
            package.set_source_url(Some(url.into()));
            package.set_source_reference(Some("abc".into()));
        })
    }
    let mirror: Configure = Box::new(|package| {
        package.set_dist_type(Some("zip".into()));
        package.set_dist_url(Some("https://example.org/foo.zip".into()));
        package.set_dist_mirrors(Some(vec![Mirror {
            url: "file:///srv/%package%.zip".into(),
            preferred: true,
        }]));
    });

    vec![
        (
            BStr::new("path dist from http repo"),
            BStr::new("https://example.org/packages.json"),
            dist(BStr::new("path"), BStr::new("/srv/foo")),
            true,
        ),
        (
            BStr::new("uppercase path dist from http repo"),
            BStr::new("https://example.org/packages.json"),
            dist(BStr::new("PATH"), BStr::new("/srv/foo")),
            true,
        ),
        (
            BStr::new("file dist from http repo"),
            BStr::new("http://example.org/packages.json"),
            dist(BStr::new("zip"), BStr::new("FILE:///srv/foo.zip")),
            true,
        ),
        (
            BStr::new("bare path dist from http repo"),
            BStr::new("https://example.org/packages.json"),
            dist(BStr::new("zip"), BStr::new("/srv/foo.zip")),
            true,
        ),
        (
            BStr::new("file source from http repo"),
            BStr::new("https://example.org/packages.json"),
            source(BStr::new("file:///srv/foo.git")),
            true,
        ),
        (
            BStr::new("relative source from http repo"),
            BStr::new("https://example.org/packages.json"),
            source(BStr::new("../foo")),
            true,
        ),
        (
            BStr::new("local mirror from http repo"),
            BStr::new("https://example.org/packages.json"),
            mirror,
            true,
        ),
        (
            BStr::new("remote urls from http repo"),
            BStr::new("https://example.org/packages.json"),
            source(BStr::new("git@example.org:foo/bar.git")),
            false,
        ),
        (
            BStr::new("path dist from local repo"),
            BStr::new("file:///srv/repo/packages.json"),
            dist(BStr::new("path"), BStr::new("/srv/foo")),
            false,
        ),
        (
            BStr::new("file dist from local repo"),
            BStr::new("file:///srv/repo/packages.json"),
            dist(BStr::new("zip"), BStr::new("file:///srv/foo.zip")),
            false,
        ),
    ]
}
