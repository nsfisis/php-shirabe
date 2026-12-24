//! ref: composer/tests/Composer/Test/Repository/Vcs/GitDriverTest.php sha1:fbd28ea23f09ce5766a306ebb8e1314bc5ae429c

use crate::http_downloader_mock::{HttpDownloaderMockGuard, get_http_downloader_mock};
use crate::io_mock::get_io_mock;
use crate::io_stub::IOStub;
use crate::process_executor_mock::{
    ProcessExecutorMockGuard, cmd, cmd_full, get_process_executor_mock,
};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::io::{IOInterface, io_interface};
use shirabe::repository::vcs::GitDriver;
use shirabe::util::{Filesystem, Git as GitUtil, HttpDownloaderMockHandler, MockHandler, Platform};
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, bformat, path_from_bytes, path_to_bytes,
};

struct SetUp {
    home: tempfile::TempDir,
    config: Config,
    network_env: Option<bstr::BString>,
}

fn set_up() -> SetUp {
    let home = get_unique_tmp_directory();
    let config = Config::new(true, None);
    let mut top: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut config_section: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_section.insert("home".into(), PhpMixed::string(path_to_bytes(&home.path())));
    top.insert("config".into(), PhpMixed::Array(config_section));
    config.merge(&top, Config::SOURCE_UNKNOWN);
    let network_env = Platform::get_env("COMPOSER_DISABLE_NETWORK");

    SetUp {
        home,
        config,
        network_env,
    }
}

fn tear_down(home: &std::path::Path, network_env: &Option<bstr::BString>) {
    let fs = Filesystem::new(None);
    fs.remove_directory(home).unwrap();
    match network_env {
        None => Platform::clear_env("COMPOSER_DISABLE_NETWORK").unwrap(),
        Some(network_env) => Platform::put_env("COMPOSER_DISABLE_NETWORK", network_env).unwrap(),
    }
}

struct TearDown {
    home: std::path::PathBuf,
    network_env: Option<bstr::BString>,
    git_version: Option<Option<bstr::BString>>,
}

impl TearDown {
    fn new(home: std::path::PathBuf, network_env: Option<bstr::BString>) -> Self {
        TearDown {
            home,
            network_env,
            git_version: GitUtil::__cached_version(),
        }
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down(&self.home, &self.network_env);
        // restore rather than reset, as later tests rely on the version cached by earlier ones
        GitUtil::__restore_version(self.git_version.take());
    }
}

#[test]
#[serial_test::serial]
fn test_get_root_identifier_from_remote_local_repository() {
    let SetUp {
        home,
        config,
        network_env,
    } = set_up();
    let home_path = home.path().to_path_buf();
    let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let stdout = "* main\n  2.2\n  1.10";

    let (process, _process_guard): (_, ProcessExecutorMockGuard) = get_process_executor_mock(
        vec![cmd_full(["git", "branch", "--no-color"], 0, stdout, "")],
        true,
        MockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert("url".into(), PhpMixed::string(path_to_bytes(&home_path)));

    let mut driver = GitDriver::new(repo_config, io, config, http_downloader, process);
    driver.__set_repo_dir(bstr::BString::from(path_to_bytes(&home_path)));

    assert_eq!("main", driver.get_root_identifier().unwrap());
}

#[test]
#[serial_test::serial]
fn test_get_root_identifier_from_remote() {
    let SetUp {
        home,
        config,
        network_env,
    } = set_up();
    let home_path = home.path().to_path_buf();
    let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let stdout = "* remote origin\n  Fetch URL: https://example.org/acme.git\n  Push  URL: https://example.org/acme.git\n  HEAD branch: main\n  Remote branches:\n    1.10                       tracked\n    2.2                        tracked\n    main                       tracked";

    let (process, _process_guard): (_, ProcessExecutorMockGuard) = get_process_executor_mock(
        vec![
            cmd_full(["git", "remote", "-v"], 0, "", ""),
            cmd_full(
                [
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://example.org/acme.git",
                ],
                0,
                "",
                "",
            ),
            cmd_full(["git", "remote", "show", "origin"], 0, stdout, ""),
            cmd_full(
                [
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://example.org/acme.git",
                ],
                0,
                "",
                "",
            ),
        ],
        false,
        MockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/acme.git")),
    );

    let mut driver = GitDriver::new(repo_config, io, config, http_downloader, process);
    driver.__set_repo_dir(bstr::BString::from(path_to_bytes(&home_path)));

    assert_eq!("main", driver.get_root_identifier().unwrap());
}

/// The directory GitDriver mirrors https://example.org/acme.git into.
fn mirror_dir(config: &Config) -> BString {
    bformat!(
        "{}/https---example.org-acme.git/",
        config.get_path("cache-vcs-dir").unwrap()
    )
}

#[test]
#[serial_test::serial]
fn test_get_root_identifier_after_mirror_sync() {
    for (name, git_version, existing_mirror, expect_remote_show) in [
        (
            "fresh clone on old git uses mirror HEAD",
            "2.47.0",
            false,
            false,
        ),
        (
            "updated mirror on old git asks the remote",
            "2.47.0",
            true,
            true,
        ),
        (
            "updated mirror on git 2.48+ uses mirror HEAD",
            "2.48.0",
            true,
            false,
        ),
    ] {
        let SetUp {
            home,
            config,
            network_env,
        } = set_up();
        let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

        Platform::clear_env("COMPOSER_DISABLE_NETWORK").unwrap();
        GitUtil::__set_version(Some(git_version.into()));

        let url = "https://example.org/acme.git";
        let repo_dir = mirror_dir(&config);
        if existing_mirror {
            std::fs::create_dir_all(path_from_bytes(&repo_dir)).unwrap();
        }

        let mut expected = Vec::new();
        if existing_mirror {
            expected.extend([
                cmd_full(["git", "rev-parse", "--git-dir"], 0, ".\n", ""),
                cmd(["git", "remote", "-v"]),
                cmd([
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://example.org/acme.git",
                ]),
                cmd([
                    "git",
                    "-c",
                    "remote.origin.followRemoteHEAD=always",
                    "remote",
                    "update",
                    "--prune",
                    "origin",
                ]),
                cmd(["git", "gc", "--auto"]),
            ]);
        } else {
            expected.push(cmd([
                BStr::new("git"),
                BStr::new("clone"),
                BStr::new("--mirror"),
                BStr::new("--"),
                BStr::new(url),
                repo_dir.as_bstr(),
            ]));
        }
        expected.extend([
            cmd(["git", "remote", "-v"]),
            cmd([
                "git",
                "remote",
                "set-url",
                "origin",
                "--",
                "https://example.org/acme.git",
            ]),
            cmd(["git", "show-ref", "--tags", "--dereference"]),
            cmd(["git", "branch", "--no-color", "--no-abbrev", "-v"]),
        ]);
        if expect_remote_show {
            expected.extend([
                cmd(["git", "remote", "-v"]),
                cmd([
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://example.org/acme.git",
                ]),
                cmd_full(
                    ["git", "remote", "show", "origin"],
                    0,
                    "* remote origin\n  HEAD branch: main\n",
                    "",
                ),
                cmd(["git", "remote", "-v"]),
                cmd([
                    "git",
                    "remote",
                    "set-url",
                    "origin",
                    "--",
                    "https://example.org/acme.git",
                ]),
            ]);
        } else {
            expected.push(cmd_full(
                ["git", "branch", "--no-color"],
                0,
                "  2.2\n* main\n",
                "",
            ));
        }
        let (process, _process_guard) =
            get_process_executor_mock(expected, true, MockHandler::default());

        // errors swallowed by GitUtil would otherwise hide unexpected commands
        let (io, _io_guard) = get_io_mock(io_interface::DEBUG).unwrap();
        io.expects(vec![], true).unwrap();

        let (http_downloader, _http_guard) =
            get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

        let mut driver = GitDriver::new(
            IndexMap::from([(BString::from("url"), PhpMixed::string(url))]),
            io,
            std::rc::Rc::new(config),
            http_downloader,
            process,
        );
        driver.initialize().unwrap();

        assert_eq!("main", driver.get_root_identifier().unwrap(), "{name}");
    }
}

#[test]
#[serial_test::serial]
fn test_get_root_identifier_asks_remote_after_failed_mirror_sync() {
    let SetUp {
        home,
        config,
        network_env,
    } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

    Platform::clear_env("COMPOSER_DISABLE_NETWORK").unwrap();
    GitUtil::__set_version(Some("2.48.0".into()));

    std::fs::create_dir_all(path_from_bytes(&mirror_dir(&config))).unwrap();

    let (process, _process_guard) = get_process_executor_mock(
        vec![
            cmd_full(["git", "rev-parse", "--git-dir"], 0, ".\n", ""),
            cmd(["git", "remote", "-v"]),
            cmd([
                "git",
                "remote",
                "set-url",
                "origin",
                "--",
                "https://example.org/acme.git",
            ]),
            cmd_full(
                [
                    "git",
                    "-c",
                    "remote.origin.followRemoteHEAD=always",
                    "remote",
                    "update",
                    "--prune",
                    "origin",
                ],
                1,
                "",
                "",
            ),
            cmd(["git", "remote", "-v"]),
            cmd([
                "git",
                "remote",
                "set-url",
                "origin",
                "--",
                "https://example.org/acme.git",
            ]),
            cmd(["git", "show-ref", "--tags", "--dereference"]),
            cmd(["git", "branch", "--no-color", "--no-abbrev", "-v"]),
            cmd(["git", "remote", "-v"]),
            cmd([
                "git",
                "remote",
                "set-url",
                "origin",
                "--",
                "https://example.org/acme.git",
            ]),
            cmd_full(
                ["git", "remote", "show", "origin"],
                0,
                "* remote origin\n  HEAD branch: main\n",
                "",
            ),
            cmd(["git", "remote", "-v"]),
            cmd([
                "git",
                "remote",
                "set-url",
                "origin",
                "--",
                "https://example.org/acme.git",
            ]),
        ],
        true,
        MockHandler::default(),
    );
    let (io, _io_guard) = get_io_mock(io_interface::DEBUG).unwrap();
    let (http_downloader, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let mut driver = GitDriver::new(
        IndexMap::from([(
            BString::from("url"),
            PhpMixed::string("https://example.org/acme.git"),
        )]),
        io,
        std::rc::Rc::new(config),
        http_downloader,
        process,
    );
    driver.initialize().unwrap();

    assert_eq!("main", driver.get_root_identifier().unwrap());
}

#[test]
#[serial_test::serial]
fn test_get_root_identifier_from_local_with_network_disabled() {
    let SetUp {
        home,
        config,
        network_env,
    } = set_up();
    let home_path = home.path().to_path_buf();
    let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

    Platform::put_env("COMPOSER_DISABLE_NETWORK", "1").unwrap();

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let stdout = "* main\n  2.2\n  1.10";

    let (process, _process_guard): (_, ProcessExecutorMockGuard) = get_process_executor_mock(
        vec![cmd_full(["git", "branch", "--no-color"], 0, stdout, "")],
        false,
        MockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/acme.git")),
    );

    let mut driver = GitDriver::new(repo_config, io, config, http_downloader, process);
    driver.__set_repo_dir(bstr::BString::from(path_to_bytes(&home_path)));

    assert_eq!("main", driver.get_root_identifier().unwrap());
}

#[test]
fn test_get_branches_filter_invalid_branch_names() {
    let SetUp {
        home,
        config,
        network_env,
    } = set_up();
    let home_path = home.path().to_path_buf();
    let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    // Branches starting with a - character are not valid git branch names.
    // Still assert that they get filtered to prevent issues later on.
    let stdout = "* main 089681446ba44d6d9004350192486f2ceb4eaa06 commit\n  2.2  12681446ba44d6d9004350192486f2ceb4eaa06 commit\n  -h   089681446ba44d6d9004350192486f2ceb4eaa06 commit";

    let (process, _process_guard): (_, ProcessExecutorMockGuard) = get_process_executor_mock(
        vec![cmd_full(
            ["git", "branch", "--no-color", "--no-abbrev", "-v"],
            0,
            stdout,
            "",
        )],
        false,
        MockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/acme.git")),
    );

    let mut driver = GitDriver::new(repo_config, io, config, http_downloader, process);
    driver.__set_repo_dir(bstr::BString::from(path_to_bytes(&home_path)));

    let branches = driver.get_branches().unwrap();
    let mut expected: IndexMap<BString, BString> = IndexMap::new();
    expected.insert(
        BString::from("main"),
        BString::from("089681446ba44d6d9004350192486f2ceb4eaa06"),
    );
    expected.insert(
        BString::from("2.2"),
        BString::from("12681446ba44d6d9004350192486f2ceb4eaa06"),
    );
    assert_eq!(
        expected
            .iter()
            .map(|(k, v)| (
                bstr::BString::from(k.as_bstr()),
                bstr::BString::from(v.as_bstr())
            ))
            .collect::<indexmap::IndexMap<_, _>>(),
        branches
    );
}

#[test]
fn test_file_get_content_invalid_identifier() {
    let SetUp {
        home,
        config,
        network_env,
    } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let (process, _process_guard): (_, ProcessExecutorMockGuard) =
        get_process_executor_mock(vec![], false, MockHandler::default());

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/acme.git")),
    );

    let mut driver = GitDriver::new(repo_config, io, config, http_downloader, process);

    assert_eq!(
        None,
        driver
            .get_file_content(bstr::BStr::new("file.txt"), bstr::BStr::new("h"))
            .unwrap()
    );

    let err = driver
        .get_file_content(bstr::BStr::new("file.txt"), bstr::BStr::new("-h"))
        .unwrap_err();
    assert!(err.is_instanceof::<RuntimeException>());
}

#[test]
fn test_get_change_date_invalid_identifier() {
    let SetUp {
        home,
        config,
        network_env,
    } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf(), network_env);

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let (process, _process_guard): (_, ProcessExecutorMockGuard) =
        get_process_executor_mock(vec![], false, MockHandler::default());

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/acme.git")),
    );

    let mut driver = GitDriver::new(repo_config, io, config, http_downloader, process);

    let err = driver
        .get_change_date(bstr::BStr::new("-n1 --format=%at HEAD"))
        .unwrap_err();
    assert!(err.is_instanceof::<RuntimeException>());
}
