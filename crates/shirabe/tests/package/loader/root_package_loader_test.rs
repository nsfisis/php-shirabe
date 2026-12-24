//! ref: composer/tests/Composer/Test/Package/Loader/RootPackageLoaderTest.php sha1:931e37c295a0030dad2d073d1bcd7d02eea9070a

// These build a RootPackageLoader with a mocked RepositoryManager and either a mocked
// ProcessExecutor / VersionGuesser or require constraints whose parsing goes through a
// look-around regex the regex crate cannot compile.

use crate::process_executor_mock::{cmd, cmd_full, get_process_executor_mock};
use crate::test_case::GitVersionGuard;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::io::{IOInterface, NullIO};
use shirabe::package::loader::RootPackageLoader;
use shirabe::package::version::{
    VersionData, VersionGuesser, VersionGuesserInterface, VersionParser,
};
use shirabe::package::{RootPackage, STABILITY_ALPHA, STABILITY_DEV, STABILITY_RC};
use shirabe::repository::{RepositoryManager, VcsRepository};
use shirabe::util::{
    Git as GitUtil, HttpDownloader, MockExpectation, MockHandler, ProcessExecutor,
};
use shirabe_php_shim::{PhpMixed, ToPhpString};

fn null_io() -> std::rc::Rc<dyn IOInterface> {
    std::rc::Rc::new(NullIO::new())
}

fn http_downloader(
    io: &std::rc::Rc<dyn IOInterface>,
    config: &std::rc::Rc<Config>,
) -> std::rc::Rc<HttpDownloader> {
    std::rc::Rc::new(
        HttpDownloader::new(
            io.clone(),
            config.clone(),
            shirabe::util::StreamContextOptions::new(),
            true,
        )
        .unwrap(),
    )
}

// `$config = new Config; $config->merge(['repositories' => ['packagist' => false]]);`
fn make_config() -> std::rc::Rc<Config> {
    let config = std::rc::Rc::new(Config::new(true, None));
    let mut repositories: IndexMap<BString, PhpMixed> = IndexMap::new();
    repositories.insert("packagist".into(), PhpMixed::Bool(false));
    let mut merge: IndexMap<BString, PhpMixed> = IndexMap::new();
    merge.insert("repositories".into(), PhpMixed::Array(repositories));
    config.merge(&merge, "test");
    config
}

// Stands in for `getMockBuilder('Composer\Repository\RepositoryManager')->disableOriginalConstructor()`.
// The loader only stores it and feeds it default repositories, so a real instance suffices.
fn make_manager(
    io: &std::rc::Rc<dyn IOInterface>,
    config: &std::rc::Rc<Config>,
) -> std::rc::Rc<RepositoryManager> {
    std::rc::Rc::new(RepositoryManager::new(
        io.clone(),
        config.clone(),
        http_downloader(io, config),
        None,
        None,
    ))
}

fn require_map(entries: &[(&BStr, &BStr)]) -> PhpMixed {
    let mut m: IndexMap<BString, PhpMixed> = IndexMap::new();
    for (k, v) in entries {
        m.insert(k.to_php_string(), PhpMixed::string(v.to_php_string()));
    }
    PhpMixed::Array(m)
}

// A test double for the concrete VersionGuesser, supplied through the VersionGuesserInterface seam.
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_version_guesser {
    use super::*;

    mockall::mock! {
        #[derive(Debug)]
        pub VersionGuesser {}
        impl VersionGuesserInterface for VersionGuesser {
            fn guess_version(
                &self,
                package_config: &IndexMap<BString, PhpMixed>,
                path: &std::path::Path,
            ) -> anyhow::Result<Option<VersionData>>;

            fn get_root_version_from_env(&self) -> anyhow::Result<BString>;
        }
    }
}
use mock_version_guesser::MockVersionGuesser;

#[test]
#[serial_test::serial]
fn test_stability_flags_parsing() {
    let io = null_io();
    let config = std::rc::Rc::new(Config::new(true, None));
    {
        let mut cfg = IndexMap::new();
        cfg.insert(
            "repositories".into(),
            PhpMixed::Array({
                let mut m = IndexMap::new();
                m.insert("packagist".into(), PhpMixed::Bool(false));
                m
            }),
        );
        config.merge(&cfg, "test");
    }

    let manager = std::rc::Rc::new(RepositoryManager::new(
        io.clone(),
        config.clone(),
        http_downloader(&io, &config),
        None,
        None,
    ));

    let process_executor = ProcessExecutor::new(Some(io.clone()));
    process_executor.enable_async();
    let guesser = VersionGuesser::new(
        config.clone(),
        std::rc::Rc::new(process_executor),
        VersionParser::new(),
        Some(io.clone()),
    );

    let mut loader = RootPackageLoader::new(manager, config, None, Some(Box::new(guesser)), None);

    let mut data = IndexMap::new();
    data.insert(
        "require".into(),
        PhpMixed::Array({
            let mut m = IndexMap::new();
            m.insert(
                "foo/bar".into(),
                PhpMixed::string(BString::from("~2.1.0-beta2")),
            );
            m.insert(
                "bar/baz".into(),
                PhpMixed::string(BString::from("1.0.x-dev as 1.2.0")),
            );
            m.insert(
                "qux/quux".into(),
                PhpMixed::string(BString::from("1.0.*@rc")),
            );
            m.insert(
                "zux/complex".into(),
                PhpMixed::string(BString::from("~1.0,>=1.0.2@dev")),
            );
            m.insert(
                "or/op".into(),
                PhpMixed::string(BString::from("^2.0@dev || ^2.0@dev")),
            );
            m.insert(
                "multi/lowest-wins".into(),
                PhpMixed::string(BString::from("^2.0@rc || >=3.0@dev , ~3.5@alpha")),
            );
            m.insert(
                "or/op-without-flags".into(),
                PhpMixed::string(BString::from("dev-master || 2.0 , ~3.5-alpha")),
            );
            m.insert(
                "or/op-without-flags2".into(),
                PhpMixed::string(BString::from("3.0-beta || 2.0 , ~3.5-alpha")),
            );
            m
        }),
    );
    data.insert(
        "minimum-stability".into(),
        PhpMixed::string(BString::from("alpha")),
    );

    let package = loader
        .load(data, BStr::new("Composer\\Package\\RootPackage"), None)
        .unwrap();
    let package = package.as_root().unwrap();

    assert_eq!("alpha", package.get_minimum_stability());

    let mut expected = IndexMap::new();
    expected.insert(BString::from("bar/baz"), STABILITY_DEV);
    expected.insert(BString::from("qux/quux"), STABILITY_RC);
    expected.insert(BString::from("zux/complex"), STABILITY_DEV);
    expected.insert(BString::from("or/op"), STABILITY_DEV);
    expected.insert(BString::from("multi/lowest-wins"), STABILITY_DEV);
    expected.insert(BString::from("or/op-without-flags"), STABILITY_DEV);
    expected.insert(BString::from("or/op-without-flags2"), STABILITY_ALPHA);
    assert_eq!(expected, *package.get_stability_flags());
}

#[test]
#[serial_test::serial]
fn test_root_required_branches_are_passed_to_vcs_repositories() {
    let io = null_io();
    let config = std::rc::Rc::new(Config::new(true, None));
    config.merge(
        &IndexMap::from([(
            "repositories".into(),
            PhpMixed::Array(IndexMap::from([
                ("packagist".into(), PhpMixed::Bool(false)),
                (
                    "0".into(),
                    require_map(&[
                        (BStr::new("type"), BStr::new("vcs")),
                        (
                            BStr::new("url"),
                            BStr::new("https://example.org/acme/lib.git"),
                        ),
                    ]),
                ),
            ])),
        )]),
        "test",
    );

    // PHP's mocked manager returns a mocked VcsRepository; here the manager creates a real one,
    // which the loader registers, and which does not access the URL before it is initialized.
    let manager = make_manager(&io, &config);
    manager.set_repository_class(
        BStr::new("vcs"),
        BStr::new("Composer\\Repository\\VcsRepository"),
    );

    let process_executor = ProcessExecutor::new(Some(io.clone()));
    process_executor.enable_async();
    let guesser = VersionGuesser::new(
        config.clone(),
        std::rc::Rc::new(process_executor),
        VersionParser::new(),
        None,
    );

    let mut loader =
        RootPackageLoader::new(manager.clone(), config, None, Some(Box::new(guesser)), None);
    loader
        .load(
            IndexMap::from([
                (
                    "require".into(),
                    require_map(&[
                        (BStr::new("acme/lib"), BStr::new("dev-feature-x")),
                        (
                            BStr::new("acme/aliased"),
                            BStr::new("dev-feature-y as 1.2.0"),
                        ),
                        (BStr::new("acme/numeric"), BStr::new("1.0.x-dev")),
                        (BStr::new("acme/ref"), BStr::new("dev-feature-z#abcdef1")),
                        (BStr::new("acme/or"), BStr::new("^2.0 || dev-next")),
                        (BStr::new("acme/stable"), BStr::new("^1.0@dev")),
                    ]),
                ),
                (
                    "require-dev".into(),
                    require_map(&[(BStr::new("acme/dev-tool"), BStr::new("dev-wip"))]),
                ),
            ]),
            BStr::new("Composer\\Package\\RootPackage"),
            None,
        )
        .unwrap();

    let repositories = manager.get_repositories();
    assert_eq!(1, repositories.len());
    let vcs_repo = repositories[0]
        .as_any()
        .downcast_ref::<VcsRepository>()
        .unwrap();
    let expected: IndexMap<BString, Vec<BString>> = IndexMap::from([
        ("acme/lib".into(), vec!["dev-feature-x".into()]),
        ("acme/aliased".into(), vec!["dev-feature-y".into()]),
        (
            "acme/numeric".into(),
            vec!["1.0.9999999.9999999-dev".into()],
        ),
        ("acme/ref".into(), vec!["dev-feature-z".into()]),
        ("acme/or".into(), vec!["dev-next".into()]),
        ("acme/dev-tool".into(), vec!["dev-wip".into()]),
    ]);
    assert_eq!(expected, vcs_repo.__root_required_branches());
}

#[test]
#[serial_test::serial]
fn test_no_version_is_visible_in_pretty_version() {
    GitUtil::__reset_version();
    let _git_guard = GitVersionGuard;

    let io = null_io();
    let config = make_config();
    let manager = make_manager(&io, &config);

    let (process, _guard) = get_process_executor_mock(
        vec![],
        false,
        MockHandler {
            r#return: 1,
            ..Default::default()
        },
    );
    let guesser = VersionGuesser::new(config.clone(), process, VersionParser::new(), None);

    let mut loader = RootPackageLoader::new(manager, config, None, Some(Box::new(guesser)), None);

    let package = loader
        .load(
            IndexMap::new(),
            BStr::new("Composer\\Package\\RootPackage"),
            None,
        )
        .unwrap();
    let package = package.as_root().unwrap();

    assert_eq!("1.0.0.0", package.get_version());
    assert_eq!(
        RootPackage::DEFAULT_PRETTY_VERSION,
        package.get_pretty_version()
    );
}

#[test]
#[serial_test::serial]
fn test_pretty_version_for_root_package_in_version_branch() {
    // see #6845
    let io = null_io();
    let config = make_config();
    let manager = make_manager(&io, &config);

    let mut version_guesser = MockVersionGuesser::new();
    version_guesser
        .expect_guess_version()
        .times(1..)
        .returning(|_, _| {
            Ok(Some(VersionData {
                version: Some("3.0.9999999.9999999-dev".into()),
                commit: Some("aabbccddee".into()),
                pretty_version: Some("3.0-dev".into()),
                feature_version: None,
                feature_pretty_version: None,
            }))
        });

    let mut loader =
        RootPackageLoader::new(manager, config, None, Some(Box::new(version_guesser)), None);

    let package = loader
        .load(
            IndexMap::new(),
            BStr::new("Composer\\Package\\RootPackage"),
            None,
        )
        .unwrap();

    assert_eq!("3.0-dev", package.as_root().unwrap().get_pretty_version());
}

#[test]
#[serial_test::serial]
fn test_feature_branch_pretty_version() {
    // proc_open() is always available; the PHP markTestSkipped guard does not apply here.
    GitUtil::__set_version(Some("2.52.0".into()));
    let _git_guard = GitVersionGuard;

    let io = null_io();
    let config = make_config();
    let manager = make_manager(&io, &config);

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            "* latest-production 38137d2f6c70e775e137b2d8a7a7d3eaebf7c7e5 Commit message\n  master 4f6ed96b0bc363d2aa4404c3412de1c011f67c66 Commit message\n",
            "",
        ),
        cmd(["git", "rev-list", "master..latest-production"]),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());
    let guesser = VersionGuesser::new(config.clone(), process, VersionParser::new(), None);

    let mut loader = RootPackageLoader::new(manager, config, None, Some(Box::new(guesser)), None);

    let mut data = IndexMap::new();
    data.insert(
        "require".into(),
        require_map(&[(BStr::new("foo/bar"), BStr::new("self.version"))]),
    );

    let package = loader
        .load(data, BStr::new("Composer\\Package\\RootPackage"), None)
        .unwrap();

    assert_eq!(
        "dev-master",
        package.as_root().unwrap().get_pretty_version()
    );
}

#[test]
#[serial_test::serial]
fn test_non_feature_branch_pretty_version() {
    // proc_open() is always available; the PHP markTestSkipped guard does not apply here.
    GitUtil::__set_version(Some("2.52.0".into()));
    let _git_guard = GitVersionGuard;

    let io = null_io();
    let config = make_config();
    let manager = make_manager(&io, &config);

    let expectations: Vec<MockExpectation> = vec![cmd_full(
        ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
        0,
        "* latest-production 38137d2f6c70e775e137b2d8a7a7d3eaebf7c7e5 Commit message\n  master 4f6ed96b0bc363d2aa4404c3412de1c011f67c66 Commit message\n",
        "",
    )];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());
    let guesser = VersionGuesser::new(config.clone(), process, VersionParser::new(), None);

    let mut loader = RootPackageLoader::new(manager, config, None, Some(Box::new(guesser)), None);

    let mut data = IndexMap::new();
    data.insert(
        "require".into(),
        require_map(&[(BStr::new("foo/bar"), BStr::new("self.version"))]),
    );
    data.insert(
        "non-feature-branches".into(),
        PhpMixed::List(vec![PhpMixed::string(BString::from("latest-.*"))]),
    );

    let package = loader
        .load(data, BStr::new("Composer\\Package\\RootPackage"), None)
        .unwrap();

    assert_eq!(
        "dev-latest-production",
        package.as_root().unwrap().get_pretty_version()
    );
}
