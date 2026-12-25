//! ref: composer/tests/Composer/Test/Repository/VcsRepositoryTest.php sha1:46eb0681b9cc5e00996bb220b34f8da60db70ce1

use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, IndexSet};
use shirabe::config::Config;
use shirabe::io::{IOInterface, NullIO};
use shirabe::package::BasePackageHandle;
use shirabe::repository::vcs::{SvnDriver, VcsDriverInterface, VcsDriverKind};
use shirabe::repository::{RepositoryInterface as _, VcsRepository};
use shirabe::util::r#loop::Loop;
use shirabe::util::{Filesystem, HttpDownloader, ProcessExecutor};
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PhpMixed, ToPhpString, bformat, error_message,
    os_str_from_bytes, path_from_bytes, path_to_bytes,
};

struct SetUp {
    composer_home: tempfile::TempDir,
    git_repo: tempfile::TempDir,
}

// ref: VcsRepositoryTest::initialize. Builds a fixture git repository on disk by shelling out to
// git. Returns None when git is unavailable (mirroring markTestSkipped).
fn set_up() -> Option<SetUp> {
    which_git()?;

    let composer_home = get_unique_tmp_directory();
    let git_repo = get_unique_tmp_directory();
    let path = git_repo.path();

    let exec = |args: &[&BStr]| {
        let status = std::process::Command::new("git")
            .args(args.iter().map(os_str_from_bytes))
            .current_dir(path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .unwrap_or_else(|e| panic!("Failed to execute git {:?}: {}", args, e));
        if !status.success() {
            panic!("Failed to execute git {:?}", args);
        }
    };
    let write_file = |name: &BStr, contents: &BStr| {
        std::fs::write(path.join(path_from_bytes(&name)), contents).unwrap();
    };

    // init
    exec(&[BStr::new("init"), BStr::new("-q")]);
    exec(&[BStr::new("checkout"), BStr::new("-b"), BStr::new("master")]);
    exec(&[
        BStr::new("config"),
        BStr::new("user.email"),
        BStr::new("composertest@example.org"),
    ]);
    exec(&[
        BStr::new("config"),
        BStr::new("user.name"),
        BStr::new("ComposerTest"),
    ]);
    exec(&[
        BStr::new("config"),
        BStr::new("commit.gpgsign"),
        BStr::new("false"),
    ]);
    write_file(BStr::new("foo"), BStr::new(""));
    exec(&[BStr::new("add"), BStr::new("foo")]);
    exec(&[BStr::new("commit"), BStr::new("-m"), BStr::new("init")]);

    // non-composed tag & branch
    exec(&[BStr::new("tag"), BStr::new("0.5.0")]);
    exec(&[BStr::new("branch"), BStr::new("oldbranch")]);

    // add composed tag & master branch
    write_file(
        BStr::new("composer.json"),
        shirabe::json::JsonFile::encode(&composer(None))
            .unwrap()
            .as_bstr(),
    );
    exec(&[BStr::new("add"), BStr::new("composer.json")]);
    exec(&[
        BStr::new("commit"),
        BStr::new("-m"),
        BStr::new("addcomposer"),
    ]);
    exec(&[BStr::new("tag"), BStr::new("0.6.0")]);

    // add feature-a branch
    exec(&[
        BStr::new("checkout"),
        BStr::new("-b"),
        BStr::new("feature/a-1.0-B"),
    ]);
    write_file(BStr::new("foo"), BStr::new("bar feature"));
    exec(&[BStr::new("add"), BStr::new("foo")]);
    exec(&[BStr::new("commit"), BStr::new("-m"), BStr::new("change-a")]);

    // add foo#bar branch which should result in dev-foo+bar
    exec(&[BStr::new("branch"), BStr::new("foo#bar")]);

    // add version to composer.json
    exec(&[BStr::new("checkout"), BStr::new("master")]);
    write_file(
        BStr::new("composer.json"),
        shirabe::json::JsonFile::encode(&composer(Some(BStr::new("1.0.0"))))
            .unwrap()
            .as_bstr(),
    );
    exec(&[BStr::new("add"), BStr::new("composer.json")]);
    exec(&[
        BStr::new("commit"),
        BStr::new("-m"),
        BStr::new("addversion"),
    ]);

    // create tag with wrong version in it
    exec(&[BStr::new("tag"), BStr::new("0.9.0")]);
    // create tag with correct version in it
    exec(&[BStr::new("tag"), BStr::new("1.0.0")]);

    // add feature-b branch
    exec(&[
        BStr::new("checkout"),
        BStr::new("-b"),
        BStr::new("feature-b"),
    ]);
    write_file(BStr::new("foo"), BStr::new("baz feature"));
    exec(&[BStr::new("add"), BStr::new("foo")]);
    exec(&[BStr::new("commit"), BStr::new("-m"), BStr::new("change-b")]);

    // add 1.0 branch
    exec(&[BStr::new("checkout"), BStr::new("master")]);
    exec(&[BStr::new("branch"), BStr::new("1.0")]);

    // add 1.0.x branch
    exec(&[BStr::new("branch"), BStr::new("1.1.x")]);

    // update master to 2.0
    write_file(
        BStr::new("composer.json"),
        shirabe::json::JsonFile::encode(&composer(Some(BStr::new("2.0.0"))))
            .unwrap()
            .as_bstr(),
    );
    exec(&[BStr::new("add"), BStr::new("composer.json")]);
    exec(&[
        BStr::new("commit"),
        BStr::new("-m"),
        BStr::new("bump-version"),
    ]);

    Some(SetUp {
        composer_home,
        git_repo,
    })
}

fn composer(version: Option<&BStr>) -> PhpMixed {
    let mut m: IndexMap<BString, PhpMixed> = IndexMap::new();
    m.insert("name".into(), PhpMixed::string(BString::from("a/b")));
    if let Some(version) = version {
        m.insert("version".into(), PhpMixed::string(version.to_php_string()));
        // must be ignored, only Composer repositories can provide it
        m.insert(
            "published-time".into(),
            PhpMixed::string(BString::from("2020-01-01T00:00:00+00:00")),
        );
    }
    PhpMixed::Array(m)
}

fn which_git() -> Option<()> {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| ())
}

fn tear_down(composer_home: &std::path::Path, git_repo: &std::path::Path) {
    let fs = Filesystem::new(None);
    fs.remove_directory(composer_home).unwrap();
    fs.remove_directory(git_repo).unwrap();
}

struct TearDown {
    composer_home: std::path::PathBuf,
    git_repo: std::path::PathBuf,
}

impl TearDown {
    fn new(set_up: &SetUp) -> Self {
        TearDown {
            composer_home: set_up.composer_home.path().to_path_buf(),
            git_repo: set_up.git_repo.path().to_path_buf(),
        }
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down(&self.composer_home, &self.git_repo);
    }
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
            false,
        )
        .unwrap(),
    )
}

fn repository(
    composer_home: &std::path::Path,
    git_repo: &std::path::Path,
    filters: IndexMap<BString, PhpMixed>,
) -> anyhow::Result<VcsRepository> {
    let config = Config::new(true, None);
    let mut top: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut config_section: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_section.insert(
        "home".into(),
        PhpMixed::string(path_to_bytes(composer_home)),
    );
    top.insert("config".into(), PhpMixed::Array(config_section));
    config.merge(&top, Config::SOURCE_UNKNOWN);
    let config = std::rc::Rc::new(config);

    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let http_downloader = http_downloader(&io, &config);
    let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));
    // VcsRepository's git driver / VersionGuesser run async git processes; constructing a Loop
    // enables async on the shared ProcessExecutor.
    let _loop = Loop::new(http_downloader.clone(), Some(process.clone()));

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert("url".into(), PhpMixed::string(path_to_bytes(git_repo)));
    repo_config.insert("type".into(), PhpMixed::string(BString::from("vcs")));
    repo_config.extend(filters);

    VcsRepository::new(
        repo_config,
        io,
        config,
        http_downloader,
        None,
        Some(process),
        None,
        None,
    )
}

fn string_list(items: &[&BStr]) -> PhpMixed {
    PhpMixed::List(
        items
            .iter()
            .map(|item| PhpMixed::string(item.to_php_string()))
            .collect(),
    )
}

/// Loads the versions of the fixture repository, asserts that they are the expected ones, and
/// returns the packages.
fn assert_loaded_versions(
    data_set: &BStr,
    set_up: &SetUp,
    filters: IndexMap<BString, PhpMixed>,
    expected: Vec<&BStr>,
    root_required_branches: IndexMap<BString, Vec<BString>>,
) -> Vec<BasePackageHandle> {
    let mut expected: IndexSet<&BStr> = expected.into_iter().collect();
    let repo = repository(set_up.composer_home.path(), set_up.git_repo.path(), filters).unwrap();
    repo.set_root_required_branches(root_required_branches);
    let packages = repo.__get_packages().unwrap();

    for package in &packages {
        let pretty = package.get_pretty_version();
        assert!(
            expected.shift_remove(pretty.as_bstr()),
            "{}: Unexpected version {}",
            data_set.display_lossy(),
            pretty.display_lossy()
        );
    }

    assert!(
        expected.is_empty(),
        "{}: Missing versions: {:?}",
        data_set.display_lossy(),
        expected
    );

    packages
}

#[test]
#[serial_test::serial]
fn test_load_versions() {
    let Some(set_up) = set_up() else {
        // git binary unavailable; skip like markTestSkipped.
        return;
    };
    let _tear_down = TearDown::new(&set_up);

    let expected = vec![
        BStr::new("0.6.0"),
        BStr::new("1.0.0"),
        BStr::new("1.0.x-dev"),
        BStr::new("1.1.x-dev"),
        BStr::new("dev-feature-b"),
        BStr::new("dev-feature/a-1.0-B"),
        BStr::new("dev-foo+bar"),
        BStr::new("dev-master"),
        BStr::new("9999999-dev"),
    ];
    for package in assert_loaded_versions(
        BStr::new("no filter"),
        &set_up,
        IndexMap::new(),
        expected,
        IndexMap::new(),
    ) {
        assert!(
            package.get_published_date().is_none(),
            "published-time from composer.json must not be trusted for {}",
            package.get_pretty_version().display_lossy()
        );
    }
}

fn provide_only_branches_filters() -> Vec<(&'static BStr, PhpMixed, Vec<&'static BStr>)> {
    vec![
        (
            BStr::new("patterns"),
            string_list(&[BStr::new("1.1.x"), BStr::new("feature/*")]),
            vec![
                BStr::new("0.6.0"),
                BStr::new("1.0.0"),
                BStr::new("1.1.x-dev"),
                BStr::new("dev-feature/a-1.0-B"),
                BStr::new("dev-master"),
                BStr::new("9999999-dev"), // alias of dev-master
            ],
        ),
        (
            BStr::new("empty list keeps only the default branch"),
            string_list(&[]),
            vec![
                BStr::new("0.6.0"),
                BStr::new("1.0.0"),
                BStr::new("dev-master"),
                BStr::new("9999999-dev"), // alias of dev-master
            ],
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_load_versions_with_only_branches_filter() {
    let Some(set_up) = set_up() else {
        // git binary unavailable; skip like markTestSkipped.
        return;
    };
    let _tear_down = TearDown::new(&set_up);

    for (data_set, only_branches, expected) in provide_only_branches_filters() {
        let filters = IndexMap::from([(BString::from("only-branches"), only_branches)]);
        assert_loaded_versions(data_set, &set_up, filters, expected, IndexMap::new());
    }
}

fn provide_root_required_branches() -> Vec<(
    &'static BStr,
    IndexMap<BString, PhpMixed>,
    IndexMap<BString, Vec<BString>>,
    Vec<&'static BStr>,
)> {
    let default_versions = [
        BStr::new("0.6.0"),
        BStr::new("1.0.0"),
        BStr::new("dev-master"),
        BStr::new("9999999-dev"), // alias of dev-master
    ];
    let with_defaults =
        |versions: &[&'static BStr]| [default_versions.as_slice(), versions].concat();
    let only_branches = || (BString::from("only-branches"), string_list(&[]));

    vec![
        (
            BStr::new("required branches are kept"),
            IndexMap::from([only_branches()]),
            IndexMap::from([(
                "a/b".into(),
                vec!["dev-feature-b".into(), "1.0.9999999.9999999-dev".into()],
            )]),
            with_defaults(&[BStr::new("dev-feature-b"), BStr::new("1.0.x-dev")]),
        ),
        (
            BStr::new("branches required for another package are not kept"),
            IndexMap::from([only_branches()]),
            IndexMap::from([("other/package".into(), vec!["dev-feature-b".into()])]),
            with_defaults(&[]),
        ),
        (
            BStr::new("branches with # in their name match their + version"),
            IndexMap::from([only_branches()]),
            IndexMap::from([("a/b".into(), vec!["dev-foo+bar".into()])]),
            with_defaults(&[BStr::new("dev-foo+bar")]),
        ),
        (
            BStr::new("exclude-branches still applies"),
            IndexMap::from([
                only_branches(),
                (
                    BString::from("exclude-branches"),
                    string_list(&[BStr::new("feature-*")]),
                ),
            ]),
            IndexMap::from([(
                "a/b".into(),
                vec!["dev-feature-b".into(), "1.0.9999999.9999999-dev".into()],
            )]),
            with_defaults(&[BStr::new("1.0.x-dev")]),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_root_required_branches_bypass_only_branches_filter() {
    let Some(set_up) = set_up() else {
        // git binary unavailable; skip like markTestSkipped.
        return;
    };
    let _tear_down = TearDown::new(&set_up);

    for (data_set, filters, root_required_branches, expected) in provide_root_required_branches() {
        assert_loaded_versions(data_set, &set_up, filters, expected, root_required_branches);
    }
}

fn provide_exclude_branches_filters() -> Vec<(
    &'static BStr,
    IndexMap<BString, PhpMixed>,
    Vec<&'static BStr>,
)> {
    vec![
        (
            BStr::new("patterns"),
            IndexMap::from([(
                BString::from("exclude-branches"),
                string_list(&[BStr::new("1.*"), BStr::new("feature/*")]),
            )]),
            vec![
                BStr::new("0.6.0"),
                BStr::new("1.0.0"),
                BStr::new("dev-feature-b"),
                BStr::new("dev-foo+bar"),
                BStr::new("dev-master"),
                BStr::new("9999999-dev"),
            ],
        ),
        (
            BStr::new("empty list loads all branches"),
            IndexMap::from([(BString::from("exclude-branches"), string_list(&[]))]),
            vec![
                BStr::new("0.6.0"),
                BStr::new("1.0.0"),
                BStr::new("1.0.x-dev"),
                BStr::new("1.1.x-dev"),
                BStr::new("dev-feature-b"),
                BStr::new("dev-feature/a-1.0-B"),
                BStr::new("dev-foo+bar"),
                BStr::new("dev-master"),
                BStr::new("9999999-dev"),
            ],
        ),
        (
            BStr::new("default branch is always kept"),
            IndexMap::from([(
                BString::from("exclude-branches"),
                string_list(&[BStr::new("*")]),
            )]),
            vec![
                BStr::new("0.6.0"),
                BStr::new("1.0.0"),
                BStr::new("dev-master"),
                BStr::new("9999999-dev"),
            ],
        ),
        (
            BStr::new("combined with only-branches"),
            IndexMap::from([
                (
                    BString::from("only-branches"),
                    string_list(&[BStr::new("1.*"), BStr::new("feature*")]),
                ),
                (
                    BString::from("exclude-branches"),
                    string_list(&[BStr::new("1.1.x"), BStr::new("feature-*")]),
                ),
            ]),
            vec![
                BStr::new("0.6.0"),
                BStr::new("1.0.0"),
                BStr::new("1.0.x-dev"),
                BStr::new("dev-feature/a-1.0-B"),
                BStr::new("dev-master"),
                BStr::new("9999999-dev"),
            ],
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_load_versions_with_exclude_branches_filter() {
    let Some(set_up) = set_up() else {
        // git binary unavailable; skip like markTestSkipped.
        return;
    };
    let _tear_down = TearDown::new(&set_up);

    for (data_set, filters, expected) in provide_exclude_branches_filters() {
        assert_loaded_versions(data_set, &set_up, filters, expected, IndexMap::new());
    }
}

/// Mimics the branch layout of SvnDriver without running svn
#[derive(Debug)]
struct FakeSvnDriver {
    inner: SvnDriver,
}

impl VcsDriverInterface for FakeSvnDriver {
    fn initialize(&mut self) -> anyhow::Result<()> {
        self.inner.__set_layout(
            BString::from("/trunk/@3"),
            IndexMap::from([
                (BString::from("trunk"), BString::from("/trunk/@3")),
                (BString::from("1.0"), BString::from("/branches/1.0/@2")),
                (BString::from("2.0"), BString::from("/branches/2.0/@1")),
            ]),
            IndexMap::new(),
        );
        Ok(())
    }

    fn get_composer_information(
        &mut self,
        _identifier: &BStr,
    ) -> anyhow::Result<Option<IndexMap<BString, PhpMixed>>> {
        Ok(Some(IndexMap::from([(
            BString::from("name"),
            PhpMixed::string(BString::from("foo/bar")),
        )])))
    }

    fn get_file_content(
        &mut self,
        file: &BStr,
        identifier: &BStr,
    ) -> anyhow::Result<Option<BString>> {
        VcsDriverInterface::get_file_content(&mut self.inner, file, identifier)
    }

    fn get_change_date(
        &mut self,
        identifier: &BStr,
    ) -> anyhow::Result<Option<chrono::DateTime<chrono::FixedOffset>>> {
        VcsDriverInterface::get_change_date(&mut self.inner, identifier)
    }

    fn get_root_identifier(&mut self) -> anyhow::Result<BString> {
        VcsDriverInterface::get_root_identifier(&mut self.inner)
    }

    fn get_branches(&mut self) -> anyhow::Result<IndexMap<BString, BString>> {
        VcsDriverInterface::get_branches(&mut self.inner)
    }

    fn get_tags(&mut self) -> anyhow::Result<IndexMap<BString, BString>> {
        VcsDriverInterface::get_tags(&mut self.inner)
    }

    fn get_dist(&self, identifier: &BStr) -> anyhow::Result<Option<IndexMap<BString, BString>>> {
        VcsDriverInterface::get_dist(&self.inner, identifier)
    }

    fn get_source(&self, identifier: &BStr) -> anyhow::Result<IndexMap<BString, BString>> {
        VcsDriverInterface::get_source(&self.inner, identifier)
    }

    fn get_url(&self) -> anyhow::Result<BString> {
        VcsDriverInterface::get_url(&self.inner)
    }

    fn has_composer_file(&mut self, identifier: &BStr) -> anyhow::Result<bool> {
        Ok(self.get_composer_information(identifier)?.is_some())
    }

    fn cleanup(&mut self) -> anyhow::Result<()> {
        self.inner.cleanup()
    }

    fn supports(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        url: &BStr,
        deep: bool,
    ) -> anyhow::Result<bool> {
        SvnDriver::supports(io, config, url, deep)
    }
}

fn assert_branch_filter_keeps_svn_trunk(filters: IndexMap<BString, PhpMixed>) {
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let config = std::rc::Rc::new(Config::new(true, None));
    let http_downloader = http_downloader(&io, &config);
    let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));
    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::from([
        (
            BString::from("url"),
            PhpMixed::string(BString::from("svn://example.org/repo")),
        ),
        (
            BString::from("type"),
            PhpMixed::string(BString::from("svn")),
        ),
    ]);
    repo_config.extend(filters);
    let mut driver = FakeSvnDriver {
        inner: SvnDriver::new(
            repo_config.clone(),
            io.clone(),
            config.clone(),
            http_downloader.clone(),
            process.clone(),
        ),
    };
    driver.initialize().unwrap();
    let repo = VcsRepository::new(
        repo_config,
        io,
        config,
        http_downloader,
        None,
        Some(process),
        None,
        None,
    )
    .unwrap();
    // PHP: the `$drivers` argument ['svn' => FakeSvnDriver::class].
    repo.__set_driver(VcsDriverKind::Svn, Box::new(driver));

    let mut versions: Vec<BString> = repo
        .get_packages()
        .unwrap()
        .iter()
        .map(|package| package.get_pretty_version())
        .collect();
    versions.sort();

    assert_eq!(
        vec![BString::from("1.0.x-dev"), BString::from("dev-trunk")],
        versions
    );
}

#[test]
fn test_branch_filters_keep_svn_trunk() {
    for filters in [
        IndexMap::from([(
            BString::from("only-branches"),
            string_list(&[BStr::new("1.*")]),
        )]),
        IndexMap::from([(
            BString::from("exclude-branches"),
            string_list(&[BStr::new("trunk"), BStr::new("2.*")]),
        )]),
    ] {
        assert_branch_filter_keeps_svn_trunk(filters);
    }
}

#[test]
#[serial_test::serial]
fn test_invalid_branch_filter_throws() {
    let Some(set_up) = set_up() else {
        // git binary unavailable; skip like markTestSkipped.
        return;
    };
    let _tear_down = TearDown::new(&set_up);

    for key in ["only-branches", "exclude-branches"] {
        for (data_set, filter) in [
            ("string", PhpMixed::string("7.4")),
            (
                "non-string item",
                PhpMixed::List(vec![
                    PhpMixed::string("7.4"),
                    string_list(&[BStr::new("8.*")]),
                ]),
            ),
        ] {
            let err = repository(
                set_up.composer_home.path(),
                set_up.git_repo.path(),
                IndexMap::from([(BString::from(key), filter)]),
            )
            .unwrap_err();
            assert!(
                err.is_instanceof::<InvalidArgumentException>(),
                "{key} {data_set}"
            );
            assert!(
                error_message(&err).contains_str(bformat!(
                    "\"{key}\" key for repository {} should be an array of strings",
                    path_to_bytes(set_up.git_repo.path())
                )),
                "{key} {data_set}"
            );
        }
    }
}

// Not in Composer's test suite.
#[test]
fn test_errors_of_the_driver_are_reported() {
    let home = get_unique_tmp_directory();
    let missing = home.path().join("missing");

    for (r#type, expected) in [
        ("git", "Failed to read package information from"),
        ("vcs", "No driver found to handle VCS repository"),
    ] {
        let repo = repository(
            home.path(),
            &missing,
            IndexMap::from([(BString::from("type"), PhpMixed::string(r#type))]),
        )
        .unwrap();
        let err = repo.__get_packages().unwrap_err();
        assert!(
            error_message(&err).contains_str(expected),
            "{type}: {err:?}"
        );
    }
}
