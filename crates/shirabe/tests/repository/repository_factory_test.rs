//! ref: composer/tests/Composer/Test/Repository/RepositoryFactoryTest.php sha1:8547661eddfe742634b3c1f0e5e217adf0b769fa

use crate::io_mock::get_io_mock;
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::io::{IOInterface, NullIO, io_interface};
use shirabe::repository::RepositoryFactory;
use shirabe::util::HttpDownloader;
use shirabe_php_shim::{PhpMixed, ToPhpString, bformat, path_to_bytes, realpath};

#[test]
fn test_manager_with_all_repository_types() {
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let config = std::rc::Rc::new(Config::new(false, None));
    let http_downloader = std::rc::Rc::new(
        HttpDownloader::new(
            io.clone(),
            config.clone(),
            shirabe::util::StreamContextOptions::new(),
            true,
        )
        .unwrap(),
    );

    let manager =
        RepositoryFactory::manager(io, &config, Some(http_downloader), None, None).unwrap();

    let repository_classes: Vec<bstr::BString> =
        manager.__repository_classes().keys().cloned().collect();

    assert_eq!(
        vec![
            "composer",
            "vcs",
            "package",
            "pear",
            "git",
            "bitbucket",
            "git-bitbucket",
            "github",
            "gitlab",
            "svn",
            "fossil",
            "perforce",
            "hg",
            "artifact",
            "path",
        ],
        repository_classes
    );
}

fn generate_repository_name_provider() -> Vec<(
    PhpMixed,
    Vec<(&'static BStr, PhpMixed)>,
    Vec<&'static BStr>,
    &'static BStr,
)> {
    vec![
        (PhpMixed::Int(0), vec![], vec![], BStr::new("0")),
        (
            PhpMixed::Int(0),
            vec![],
            vec![BStr::new("0")],
            BStr::new("02"),
        ),
        (
            PhpMixed::Int(0),
            vec![(
                BStr::new("url"),
                PhpMixed::string(BString::from("https://example.org")),
            )],
            vec![],
            BStr::new("example.org"),
        ),
        (
            PhpMixed::Int(0),
            vec![(
                BStr::new("url"),
                PhpMixed::string(BString::from("https://example.org")),
            )],
            vec![BStr::new("example.org")],
            BStr::new("example.org2"),
        ),
        (
            PhpMixed::string(BString::from("example.org")),
            vec![(
                BStr::new("url"),
                PhpMixed::string(BString::from("https://example.org/repository")),
            )],
            vec![],
            BStr::new("example.org"),
        ),
        (
            PhpMixed::string(BString::from("example.org")),
            vec![(
                BStr::new("url"),
                PhpMixed::string(BString::from("https://example.org/repository")),
            )],
            vec![BStr::new("example.org")],
            BStr::new("example.org2"),
        ),
    ]
}

#[test]
fn test_generate_repository_name() {
    for (index, repo_pairs, existing_keys, expected) in generate_repository_name_provider() {
        let repo: IndexMap<BString, PhpMixed> = repo_pairs
            .into_iter()
            .map(|(k, v)| (k.to_php_string(), v))
            .collect();
        let existing_repos: IndexMap<BString, ()> = existing_keys
            .into_iter()
            .map(|k| (k.to_php_string(), ()))
            .collect();

        assert_eq!(
            expected,
            RepositoryFactory::generate_repository_name(&index, &repo, &existing_repos)
        );
    }
}

#[test]
fn test_config_from_string_with_packages_json_path_or_file_url() {
    let dir = get_unique_tmp_directory();
    let file = dir.path().join("packages.json");
    std::fs::write(
        &file,
        r#"{"packages": {"foo/bar": {"1.0.0": {"name": "foo/bar", "version": "1.0.0"}}}}"#,
    )
    .unwrap();
    let url = bformat!("file://{}", realpath(&file).unwrap());

    let (io_mock, _io_mock_guard) = get_io_mock(io_interface::DEBUG).unwrap();
    let io: std::rc::Rc<dyn IOInterface> = io_mock;
    let config = std::rc::Rc::new(Config::new(false, None));

    let expected: IndexMap<BString, PhpMixed> = IndexMap::from([
        ("type".into(), PhpMixed::string("composer")),
        ("url".into(), PhpMixed::string(url.clone())),
    ]);
    for repository in [BStr::new(path_to_bytes(&file)), url.as_bstr()] {
        assert_eq!(
            expected,
            RepositoryFactory::config_from_string(io.clone(), &config, repository, false).unwrap(),
            "{repository:?}"
        );
    }
}
