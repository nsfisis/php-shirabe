//! ref: composer/tests/Composer/Test/Package/Version/VersionGuesserTest.php sha1:310b8eeaa4016705e93c6d9839dce2595a586595

use crate::process_executor_mock::{cmd, cmd_full, get_process_executor_mock};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::package::version::{VersionGuesser, VersionParser};
use shirabe::util::{Git as GitUtil, MockExpectation, MockHandler, Platform, ProcessExecutor};
use shirabe_php_shim::{CmpOp, PhpMixed, ToPhpString, bformat, version_compare};

// Mirrors VersionGuesserTest::setUp/tearDown: reset GitUtil's cached `version`
// static so each test re-runs `git --version` against its own mock.
fn set_up() {
    GitUtil::__reset_version();
}

struct TearDown;

impl Drop for TearDown {
    fn drop(&mut self) {
        GitUtil::__reset_version();
    }
}

// `$config = new Config; $config->merge(['repositories' => ['packagist' => false]]);`
fn make_config() -> std::rc::Rc<Config> {
    let config = Config::new(true, None);
    let mut repositories: IndexMap<BString, PhpMixed> = IndexMap::new();
    repositories.insert("packagist".into(), PhpMixed::Bool(false));
    let mut merge: IndexMap<BString, PhpMixed> = IndexMap::new();
    merge.insert("repositories".into(), PhpMixed::Array(repositories));
    config.merge(&merge, Config::SOURCE_UNKNOWN);
    std::rc::Rc::new(config)
}

fn make_guesser(
    config: std::rc::Rc<Config>,
    process: std::rc::Rc<ProcessExecutor>,
) -> VersionGuesser {
    VersionGuesser::new(config, process, VersionParser::new(), None)
}

// Helper to build a `['key' => 'value']` package config used in the tests.
fn package_config(entries: &[(&BStr, PhpMixed)]) -> IndexMap<BString, PhpMixed> {
    let mut map: IndexMap<BString, PhpMixed> = IndexMap::new();
    for (k, v) in entries {
        map.insert(k.to_php_string(), v.clone());
    }
    map
}

fn string_list(items: &[&BStr]) -> PhpMixed {
    PhpMixed::List(
        items
            .iter()
            .map(|s| PhpMixed::string(s.to_php_string()))
            .collect(),
    )
}

#[test]
#[serial_test::serial]
fn test_hg_guess_version_returns_data() {
    set_up();
    let _td = TearDown;
    let branch = "default";
    let dir = get_unique_tmp_directory();
    std::fs::create_dir(dir.path().join(".hg")).unwrap();

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.33.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            128,
            "",
            "",
        ),
        cmd_full(["git", "describe", "--exact-match", "--tags"], 128, "", ""),
        cmd_full(
            [
                "git",
                "rev-list",
                "--no-commit-header",
                "--format=%H",
                "-n1",
                "HEAD",
                "--no-show-signature",
            ],
            128,
            "",
            "",
        ),
        MockExpectation {
            callback: Some(Box::new(|| {
                assert_eq!(Some(BString::from("1")), Platform::get_env("HGRCSKIPREPO"));
            })),
            ..cmd_full(["hg", "branches"], 0, "", "")
        },
        cmd_full(["hg", "bookmarks"], 0, "", ""),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), dir.path())
        .unwrap()
        .expect("expected version data");

    assert_eq!(None, Platform::get_env("HGRCSKIPREPO"));
    assert_eq!(bformat!("dev-{branch}"), version_data.version.unwrap());
    assert_eq!(
        bformat!("dev-{branch}"),
        version_data.pretty_version.unwrap()
    );
    assert!(
        version_data
            .commit
            .as_ref()
            .is_none_or(|commit| commit.is_empty())
    );
}

#[test]
#[serial_test::serial]
fn test_hg_guess_version_reads_named_branch_from_parent_directory() {
    set_up();
    let _td = TearDown;
    let dir = get_unique_tmp_directory();
    std::fs::create_dir(dir.path().join(".hg")).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join(".hg/branch"), "1.5\n").unwrap();

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.33.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            128,
            "",
            "",
        ),
        cmd_full(["git", "describe", "--exact-match", "--tags"], 128, "", ""),
        cmd_full(
            [
                "git",
                "rev-list",
                "--no-commit-header",
                "--format=%H",
                "-n1",
                "HEAD",
                "--no-show-signature",
            ],
            128,
            "",
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let guesser = make_guesser(make_config(), process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), &dir.path().join("sub"))
        .unwrap()
        .expect("expected version data");

    assert_eq!("1.5.9999999.9999999-dev", version_data.version.unwrap());
    assert_eq!("1.5.x-dev", version_data.pretty_version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_guess_version_returns_data() {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";
    let another_commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!(
                "* master {commit_hash} Commit message\n(no branch) {another_commit_hash} Commit message\n"
            ),
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!("dev-master", version_data.version.unwrap());
    assert_eq!("dev-master", version_data.pretty_version.unwrap());
    assert!(version_data.feature_version.is_none());
    assert!(version_data.feature_pretty_version.is_none());
    assert_eq!(commit_hash, version_data.commit.unwrap());
}

#[test]
#[serial_test::serial]
fn test_guess_version_does_not_see_custom_default_branch_as_non_feature_branch() {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";
    let another_commit_hash = "13a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            // Assumption here is that arbitrary would be the default branch
            bformat!(
                "  arbitrary {commit_hash} Commit message\n* current {another_commit_hash} Another message\n"
            ),
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(
            &package_config(&[(
                BStr::new("version"),
                PhpMixed::string(BString::from("self.version")),
            )]),
            std::path::Path::new("dummy/path"),
        )
        .unwrap()
        .expect("expected version data");

    assert_eq!("dev-current", version_data.version.unwrap());
    assert_eq!(another_commit_hash, version_data.commit.unwrap());
}

#[test]
#[serial_test::serial]
fn test_guess_version_reads_and_respects_non_feature_branches_configuration_for_arbitrary_naming() {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";
    let another_commit_hash = "13a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!(
                "  arbitrary {commit_hash} Commit message\n* feature {another_commit_hash} Another message\n"
            ),
            "",
        ),
        cmd_full(
            ["git", "rev-list", "arbitrary..feature"],
            0,
            bformat!("{another_commit_hash}\n"),
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(
            &package_config(&[
                (
                    BStr::new("version"),
                    PhpMixed::string(BString::from("self.version")),
                ),
                (
                    BStr::new("non-feature-branches"),
                    string_list(&[BStr::new("arbitrary")]),
                ),
            ]),
            std::path::Path::new("dummy/path"),
        )
        .unwrap()
        .expect("expected version data");

    assert_eq!("dev-arbitrary", version_data.version.unwrap());
    assert_eq!(another_commit_hash, version_data.commit.unwrap());
    assert_eq!(
        "dev-feature",
        version_data.feature_version.as_ref().unwrap().as_bstr()
    );
    assert_eq!(
        "dev-feature",
        version_data
            .feature_pretty_version
            .as_ref()
            .unwrap()
            .as_bstr()
    );
}

#[test]
#[serial_test::serial]
fn test_guess_version_ignores_branches_starting_with_dash() {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";
    let another_commit_hash = "13a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!(
                "  --foo {commit_hash} Commit message\n  arbitrary {commit_hash} Commit message\n* feature {another_commit_hash} Another message\n"
            ),
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, false, MockHandler::default());

    let guesser = make_guesser(make_config(), process);
    let version_data = guesser
        .guess_version(
            &package_config(&[
                (
                    BStr::new("version"),
                    PhpMixed::string(BString::from("self.version")),
                ),
                (
                    BStr::new("non-feature-branches"),
                    string_list(&[BStr::new("arbitrary"), BStr::new("--foo")]),
                ),
            ]),
            std::path::Path::new("dummy/path"),
        )
        .unwrap()
        .expect("expected version data");

    // all candidates are equally distant here, so --foo would win as the last one if it was compared
    assert_eq!("dev-arbitrary", version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_guess_version_reads_and_respects_non_feature_branches_configuration_for_arbitrary_naming_regex()
 {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";
    let another_commit_hash = "13a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!(
                "  latest-testing {commit_hash} Commit message\n* feature {another_commit_hash} Another message\n"
            ),
            "",
        ),
        cmd_full(
            ["git", "rev-list", "latest-testing..feature"],
            0,
            bformat!("{another_commit_hash}\n"),
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(
            &package_config(&[
                (
                    BStr::new("version"),
                    PhpMixed::string(BString::from("self.version")),
                ),
                (
                    BStr::new("non-feature-branches"),
                    string_list(&[BStr::new("latest-.*")]),
                ),
            ]),
            std::path::Path::new("dummy/path"),
        )
        .unwrap()
        .expect("expected version data");

    assert_eq!("dev-latest-testing", version_data.version.unwrap());
    assert_eq!(another_commit_hash, version_data.commit.unwrap());
    assert_eq!(
        "dev-feature",
        version_data.feature_version.as_ref().unwrap().as_bstr()
    );
    assert_eq!(
        "dev-feature",
        version_data
            .feature_pretty_version
            .as_ref()
            .unwrap()
            .as_bstr()
    );
}

#[test]
#[serial_test::serial]
fn test_guess_version_reads_and_respects_non_feature_branches_configuration_for_arbitrary_naming_when_on_non_feature_branch()
 {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";
    let another_commit_hash = "13a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!(
                "* latest-testing {commit_hash} Commit message\n  current {another_commit_hash} Another message\n  master {another_commit_hash} Another message\n"
            ),
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(
            &package_config(&[
                (
                    BStr::new("version"),
                    PhpMixed::string(BString::from("self.version")),
                ),
                (
                    BStr::new("non-feature-branches"),
                    string_list(&[BStr::new("latest-.*")]),
                ),
            ]),
            std::path::Path::new("dummy/path"),
        )
        .unwrap()
        .expect("expected version data");

    assert_eq!("dev-latest-testing", version_data.version.unwrap());
    assert_eq!(commit_hash, version_data.commit.unwrap());
    assert!(version_data.feature_version.is_none());
    assert!(version_data.feature_pretty_version.is_none());
}

#[test]
#[serial_test::serial]
fn test_detached_head_becomes_dev_hash() {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!("* (no branch) {commit_hash} Commit message\n"),
            "",
        ),
        cmd(["git", "describe", "--exact-match", "--tags"]),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!(bformat!("dev-{commit_hash}"), version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_detached_fetch_head_becomes_dev_hash_git2() {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!("* (HEAD detached at FETCH_HEAD) {commit_hash} Commit message\n"),
            "",
        ),
        cmd(["git", "describe", "--exact-match", "--tags"]),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!(bformat!("dev-{commit_hash}"), version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_detached_commit_head_becomes_dev_hash_git2() {
    set_up();
    let _td = TearDown;
    let commit_hash = "03a15d220da53c52eddd5f32ffca64a7b3801bea";

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            bformat!("* (HEAD detached at 03a15d220) {commit_hash} Commit message\n"),
            "",
        ),
        cmd(["git", "describe", "--exact-match", "--tags"]),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!(bformat!("dev-{commit_hash}"), version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_tag_becomes_version() {
    set_up();
    let _td = TearDown;

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            "* (HEAD detached at v2.0.5-alpha2) 433b98d4218c181bae01865901aac045585e8a1a Commit message\n",
            "",
        ),
        cmd_full(
            ["git", "describe", "--exact-match", "--tags"],
            0,
            "v2.0.5-alpha2",
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!("2.0.5.0-alpha2", version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_tag_becomes_pretty_version() {
    set_up();
    let _td = TearDown;

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            "* (HEAD detached at 1.0.0) c006f0c12bbbf197b5c071ffb1c0e9812bb14a4d Commit message\n",
            "",
        ),
        cmd_full(
            ["git", "describe", "--exact-match", "--tags"],
            0,
            "1.0.0",
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!("1.0.0.0", version_data.version.unwrap());
    assert_eq!("1.0.0", version_data.pretty_version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_invalid_tag_becomes_version() {
    set_up();
    let _td = TearDown;

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            "* foo 03a15d220da53c52eddd5f32ffca64a7b3801bea Commit message\n",
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!("dev-foo", version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_numeric_branches_show_nicely() {
    set_up();
    let _td = TearDown;

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            "* 1.5 03a15d220da53c52eddd5f32ffca64a7b3801bea Commit message\n",
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(&IndexMap::new(), std::path::Path::new("dummy/path"))
        .unwrap()
        .expect("expected version data");

    assert_eq!("1.5.x-dev", version_data.pretty_version.unwrap());
    assert_eq!("1.5.9999999.9999999-dev", version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_remote_branches_are_selected() {
    set_up();
    let _td = TearDown;

    let expectations: Vec<MockExpectation> = vec![
        cmd_full(["git", "--version"], 0, "git version 2.52.0", ""),
        cmd_full(
            ["git", "branch", "-a", "--no-color", "--no-abbrev", "-v"],
            0,
            "* feature-branch 03a15d220da53c52eddd5f32ffca64a7b3801bea Commit message\n\
             remotes/origin/1.5 03a15d220da53c52eddd5f32ffca64a7b3801bea Commit message\n",
            "",
        ),
        cmd_full(
            ["git", "rev-list", "remotes/origin/1.5..feature-branch"],
            0,
            "\n",
            "",
        ),
    ];
    let (process, _guard) = get_process_executor_mock(expectations, true, MockHandler::default());

    let config = make_config();
    let guesser = make_guesser(config, process);
    let version_data = guesser
        .guess_version(
            &package_config(&[(
                BStr::new("version"),
                PhpMixed::string(BString::from("self.version")),
            )]),
            std::path::Path::new("dummy/path"),
        )
        .unwrap()
        .expect("expected version data");

    assert_eq!("1.5.x-dev", version_data.pretty_version.unwrap());
    assert_eq!("1.5.9999999.9999999-dev", version_data.version.unwrap());
}

#[test]
#[serial_test::serial]
fn test_guess_version_does_not_fetch_from_promisor_remote() {
    set_up();
    let _td = TearDown;
    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    let git_version = GitUtil::get_version(&process).unwrap();
    if git_version.is_none_or(|version| version_compare(&version, "2.45.0", CmpOp::Lt)) {
        eprintln!("skipped: git 2.45+ is required");
        return;
    }

    struct Restore(Option<BString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            GitUtil::restore_lazy_fetch(self.0.take()).unwrap();
        }
    }
    let _restore = Restore(Platform::get_env("GIT_NO_LAZY_FETCH"));
    Platform::clear_env("GIT_NO_LAZY_FETCH").unwrap();

    let dir = get_unique_tmp_directory();
    let marker = dir.path().join("marker");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git/objects")).unwrap();
    std::fs::create_dir_all(repo.join(".git/refs/heads")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    // branch pointing to an object that is missing locally
    std::fs::write(
        repo.join(".git/refs/heads/main"),
        [&[b'1'; 40][..], b"\n"].concat(),
    )
    .unwrap();
    std::fs::write(
        repo.join(".git/config"),
        bformat!(
            "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\turl = {}/missing\n\tpromisor = true\n\tuploadpack = touch {marker}\n",
            dir.path()
        ),
    )
    .unwrap();

    let guesser = make_guesser(make_config(), process);
    guesser.guess_version(&IndexMap::new(), &repo).unwrap();

    assert!(!marker.exists());
    assert_eq!(None, Platform::get_env("GIT_NO_LAZY_FETCH"));
}

#[test]
#[serial_test::serial]
fn test_get_root_version_from_env() {
    let root_env_versions: Vec<(&BStr, &BStr)> = vec![
        (BStr::new("1.0-dev"), BStr::new("1.0.x-dev")),
        (BStr::new("1.0.x-dev"), BStr::new("1.0.x-dev")),
        (BStr::new("1-dev"), BStr::new("1.x-dev")),
        (BStr::new("1.x-dev"), BStr::new("1.x-dev")),
        (BStr::new("1.0.0"), BStr::new("1.0.0")),
    ];

    for (env, expected_version) in root_env_versions {
        Platform::put_env("COMPOSER_ROOT_VERSION", env).unwrap();
        let config = std::rc::Rc::new(Config::new(true, None));
        let process = std::rc::Rc::new(ProcessExecutor::new(None));
        let guesser = VersionGuesser::new(config, process, VersionParser::new(), None);
        assert_eq!(
            expected_version,
            guesser.get_root_version_from_env().unwrap()
        );
        Platform::clear_env("COMPOSER_ROOT_VERSION").unwrap();
    }
}
