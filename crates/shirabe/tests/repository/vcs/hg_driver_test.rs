//! ref: composer/tests/Composer/Test/Repository/Vcs/HgDriverTest.php sha1:a558ea8338c54f8e607b3e808bcc9900fccec5f6

use crate::http_downloader_mock::{HttpDownloaderMockGuard, get_http_downloader_mock};
use crate::io_stub::IOStub;
use crate::process_executor_mock::{
    ProcessExecutorMockGuard, cmd, cmd_full, get_process_executor_mock,
};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::io::{BufferIO, IOInterface, NullIO};
use shirabe::repository::vcs::HgDriver;
use shirabe::util::{Filesystem, HttpDownloaderMockHandler, MockHandler};
use shirabe_php_shim::{Catch as _, PhpMixed, RuntimeException, path_from_bytes, path_to_bytes};
use shirabe_symfony_console::output::output_interface;

struct SetUp {
    home: tempfile::TempDir,
    config: Config,
}

fn set_up() -> SetUp {
    let home = get_unique_tmp_directory();
    let config = Config::new(true, None);
    let mut top: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut config_section: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_section.insert("home".into(), PhpMixed::string(path_to_bytes(&home.path())));
    top.insert("config".into(), PhpMixed::Array(config_section));
    config.merge(&top, Config::SOURCE_UNKNOWN);

    SetUp { home, config }
}

fn tear_down(home: &std::path::Path) {
    let fs = Filesystem::new(None);
    fs.remove_directory(home).unwrap();
}

struct TearDown {
    home: std::path::PathBuf,
}

impl TearDown {
    fn new(home: std::path::PathBuf) -> Self {
        TearDown { home }
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down(&self.home);
    }
}

fn supports_data_provider() -> Vec<&'static BStr> {
    vec![
        BStr::new("ssh://bitbucket.org/user/repo"),
        BStr::new("ssh://hg@bitbucket.org/user/repo"),
        BStr::new("ssh://user@bitbucket.org/user/repo"),
        BStr::new("https://bitbucket.org/user/repo"),
        BStr::new("https://user@bitbucket.org/user/repo"),
    ]
}

#[test]
fn test_supports() {
    for repository_url in supports_data_provider() {
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
        let config = std::rc::Rc::new(Config::new(true, None));

        assert!(HgDriver::supports(io, config, bstr::BStr::new(repository_url), false).unwrap());
    }
}

#[test]
fn test_get_branches_filter_invalid_branch_names() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let stdout = "default 1:dbf6c8acb640\n--help  1:dbf6c8acb640";
    let stdout1 = "help    1:dbf6c8acb641\n--help  1:dbf6c8acb641\n";

    let (process, _process_guard): (_, ProcessExecutorMockGuard) = get_process_executor_mock(
        vec![
            cmd_full(["hg", "branches"], 0, stdout, ""),
            cmd_full(["hg", "bookmarks"], 0, stdout1, ""),
        ],
        false,
        MockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/acme.git")),
    );

    let mut driver = HgDriver::new(repo_config, io, config, http_downloader, process);

    let branches = driver.get_branches().unwrap();
    let mut expected: IndexMap<BString, BString> = IndexMap::new();
    expected.insert(BString::from("help"), BString::from("dbf6c8acb641"));
    expected.insert(BString::from("default"), BString::from("dbf6c8acb640"));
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
fn test_update_failure_output_is_sanitized() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let url = "https://example.org/acme";
    let repo_dir = config
        .get_path("cache-vcs-dir")
        .map(|dir| path_from_bytes(&dir).join("https---example-org-acme"))
        .unwrap();
    std::fs::create_dir_all(&repo_dir).unwrap();

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let (process, _process_guard): (_, ProcessExecutorMockGuard) = get_process_executor_mock(
        vec![
            cmd(["hg", "summary"]),
            cmd_full(
                ["hg", "pull"],
                255,
                "",
                "pulling from https://user:secret@example.org/acme\nabort: HTTP Error 500\n",
            ),
        ],
        false,
        MockHandler::default(),
    );

    let io = std::rc::Rc::new(BufferIO::new("", output_interface::VERBOSITY_NORMAL, None).unwrap());
    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert("url".into(), PhpMixed::string(BString::from(url)));
    let mut driver = HgDriver::new(
        repo_config,
        io.clone() as std::rc::Rc<dyn IOInterface>,
        std::rc::Rc::new(config),
        http_downloader,
        process,
    );
    driver.initialize().unwrap();

    let output = io.get_output();
    assert!(
        output.contains_str("pulling from https://user:***@example.org/acme"),
        "got: {output:?}"
    );
    assert!(!output.contains_str("secret"));
}

#[test]
fn test_file_get_content_invalid_identifier() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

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

    let driver = HgDriver::new(repo_config, io, config, http_downloader, process);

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
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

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

    let driver = HgDriver::new(repo_config, io, config, http_downloader, process);

    let err = driver
        .get_change_date(bstr::BStr::new("-r foo"))
        .unwrap_err();
    assert!(err.is_instanceof::<RuntimeException>());
}
