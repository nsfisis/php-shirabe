//! ref: composer/tests/Composer/Test/Repository/Vcs/FossilDriverTest.php sha1:9caf3d5035cea6f5030300e95dce4d6991f82fb5

use crate::http_downloader_mock::{HttpDownloaderMockGuard, get_http_downloader_mock};
use crate::process_executor_mock::{
    ProcessExecutorMockGuard, cmd, cmd_full, get_process_executor_mock,
};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::io::{IOInterface, NullIO};
use shirabe::repository::vcs::FossilDriver;
use shirabe::util::{Filesystem, HttpDownloaderMockHandler, MockHandler};
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, bformat, error_message, path_to_bytes,
};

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

fn support_provider() -> Vec<(&'static BStr, bool)> {
    vec![
        (BStr::new("http://fossil.kd2.org/kd2fw/"), true),
        (
            BStr::new("https://chiselapp.com/user/rkeene/repository/flint/index"),
            true,
        ),
        (BStr::new("ssh://fossil.kd2.org/kd2fw.fossil"), true),
    ]
}

#[test]
fn test_support() {
    for (url, assertion) in support_provider() {
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
        let config = std::rc::Rc::new(Config::new(true, None));
        let result = FossilDriver::supports(io, config, bstr::BStr::new(url), false).unwrap();
        assert_eq!(assertion, result);
    }
}

#[test]
fn test_clone_failure_output_is_sanitized() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let url = BStr::new("https://user:secret@example.org/acme");
    let repo_file = bformat!(
        "{}/https---user-----example-org-acme.fossil",
        config.get_path("cache-repo-dir").unwrap()
    );

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let (process, _process_guard): (_, ProcessExecutorMockGuard) = get_process_executor_mock(
        vec![
            cmd(["fossil", "version"]),
            cmd_full(
                [
                    BStr::new("fossil"),
                    BStr::new("clone"),
                    BStr::new("--"),
                    url,
                    repo_file.as_bstr(),
                ],
                1,
                "",
                bformat!("Error: unable to connect to \"{url}\""),
            ),
        ],
        true,
        MockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert("url".into(), PhpMixed::string(url.to_owned()));
    let mut driver = FossilDriver::new(
        repo_config,
        std::rc::Rc::new(NullIO::new()),
        std::rc::Rc::new(config),
        http_downloader,
        process,
    );

    let e = driver.initialize().expect_err("Expected an exception");
    assert!(e.is_instanceof::<RuntimeException>());
    let message = error_message(&e);
    assert!(
        message.contains_str("unable to connect to \"https://user:***@example.org/acme\""),
        "got: {message:?}"
    );
    assert!(!message.contains_str("secret"));
}
