//! ref: composer/tests/Composer/Test/Repository/Vcs/ForgejoDriverTest.php sha1:7c318dda6211b388b3195c424bbd8cd0c7cbf5ca

use crate::http_downloader_mock::{HttpDownloaderMockGuard, expect_full, get_http_downloader_mock};
use crate::process_executor_mock::{ProcessExecutorMockGuard, get_process_executor_mock};
use crate::test_case::get_unique_tmp_directory;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::downloader::TransportException;
use shirabe::io::{IOInterface, NullIO};
use shirabe::repository::vcs::ForgejoDriver;
use shirabe::util::{Filesystem, HttpDownloader, HttpDownloaderMockHandler, MockHandler};
use shirabe_php_shim::{Catch as _, PhpMixed, RuntimeException, ToPhpString, path_to_bytes};

struct SetUp {
    home: tempfile::TempDir,
    config: std::rc::Rc<Config>,
    io: std::rc::Rc<dyn IOInterface>,
}

fn set_up() -> SetUp {
    let home = get_unique_tmp_directory();
    let config = Config::new(true, None);
    let mut top: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut config_section: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_section.insert("home".into(), PhpMixed::string(path_to_bytes(&home.path())));
    config_section.insert(
        "forgejo-domains".into(),
        PhpMixed::List(vec![PhpMixed::string(BString::from("codeberg.org"))]),
    );
    top.insert("config".into(), PhpMixed::Array(config_section));
    config.merge(&top, Config::SOURCE_UNKNOWN);

    // PHP mocks IOInterface with isInteractive() => true; on the passing (200) paths
    // exercised here the interactivity flag is never consulted, so a bare NullIO matches.
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());

    SetUp {
        home,
        config: std::rc::Rc::new(config),
        io,
    }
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

// ref: ForgejoDriverTest::initializeDriver
fn initialize_driver(
    set_up: &SetUp,
    repo_url: &BStr,
    http_downloader: std::rc::Rc<HttpDownloader>,
) -> (ForgejoDriver, ProcessExecutorMockGuard) {
    let (process, process_guard) = get_process_executor_mock(vec![], false, MockHandler::default());

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert("url".into(), PhpMixed::string(repo_url.to_php_string()));
    let mut driver = ForgejoDriver::new(
        repo_config,
        set_up.io.clone(),
        set_up.config.clone(),
        http_downloader,
        process,
    );
    driver.initialize().unwrap();

    (driver, process_guard)
}

fn http_mock(
    expectations: Vec<shirabe::util::http_downloader::HttpDownloaderMockExpectation>,
) -> (std::rc::Rc<HttpDownloader>, HttpDownloaderMockGuard) {
    get_http_downloader_mock(expectations, true, HttpDownloaderMockHandler::default())
}

fn repo_body() -> BString {
    shirabe::json::JsonFile::encode(&PhpMixed::Array({
        let mut m: IndexMap<BString, PhpMixed> = IndexMap::new();
        m.insert(
            "default_branch".into(),
            PhpMixed::string(BString::from("main")),
        );
        m.insert("has_issues".into(), PhpMixed::Bool(true));
        m.insert("archived".into(), PhpMixed::Bool(false));
        m.insert("private".into(), PhpMixed::Bool(false));
        m.insert(
            "html_url".into(),
            PhpMixed::string(BString::from("https://codeberg.org/acme/repo")),
        );
        m.insert(
            "ssh_url".into(),
            PhpMixed::string(BString::from("git@codeberg.org:acme/repo.git")),
        );
        m.insert(
            "clone_url".into(),
            PhpMixed::string(BString::from("https://codeberg.org/acme/repo.git")),
        );
        m
    }))
    .unwrap()
    .to_owned()
}

#[test]
fn test_public_repository() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.home.path().to_path_buf());

    let (http_downloader, _http_guard) = http_mock(vec![expect_full(
        "https://codeberg.org/api/v1/repos/acme/repo",
        None,
        200,
        repo_body(),
        vec![BString::default()],
    )]);

    let (mut driver, _process_guard) = initialize_driver(
        &set_up,
        BStr::new("https://codeberg.org/acme/repo.git"),
        http_downloader,
    );
    assert_eq!("main", driver.get_root_identifier().unwrap());

    let sha = "SOMESHA";
    let dist = driver.get_dist(bstr::BStr::new(sha)).unwrap();
    assert_eq!("zip", dist.get(bstr::B("type")).unwrap());
    assert_eq!(
        "https://codeberg.org/api/v1/repos/acme/repo/archive/SOMESHA.zip",
        dist.get(bstr::B("url")).unwrap()
    );
    assert_eq!(sha, dist.get(bstr::B("reference")).unwrap());

    let source = driver.get_source(bstr::BStr::new(sha));
    assert_eq!("git", source.get(bstr::B("type")).unwrap());
    assert_eq!(
        "https://codeberg.org/acme/repo.git",
        source.get(bstr::B("url")).unwrap()
    );
    assert_eq!(sha, source.get(bstr::B("reference")).unwrap());
}

#[test]
fn test_get_branches() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.home.path().to_path_buf());

    let branches_body = shirabe::json::JsonFile::encode(&PhpMixed::List(vec![PhpMixed::Array({
        let mut commit: IndexMap<BString, PhpMixed> = IndexMap::new();
        commit.insert("id".into(), PhpMixed::string(BString::from("SOMESHA")));
        let mut entry: IndexMap<BString, PhpMixed> = IndexMap::new();
        entry.insert("name".into(), PhpMixed::string(BString::from("main")));
        entry.insert("commit".into(), PhpMixed::Array(commit));
        entry
    })]))
    .unwrap();

    let (http_downloader, _http_guard) = http_mock(vec![
        expect_full(
            "https://codeberg.org/api/v1/repos/acme/repo",
            None,
            200,
            repo_body(),
            vec![BString::default()],
        ),
        expect_full(
            "https://codeberg.org/api/v1/repos/acme/repo/branches?per_page=100",
            None,
            200,
            branches_body.to_owned(),
            vec![BString::default()],
        ),
    ]);

    let (mut driver, _process_guard) = initialize_driver(
        &set_up,
        BStr::new("https://codeberg.org/acme/repo.git"),
        http_downloader,
    );

    let mut expected: IndexMap<BString, BString> = IndexMap::new();
    expected.insert(BString::from("main"), BString::from("SOMESHA"));
    assert_eq!(
        expected
            .iter()
            .map(|(k, v)| (
                bstr::BString::from(k.as_bstr()),
                bstr::BString::from(v.as_bstr())
            ))
            .collect::<indexmap::IndexMap<_, _>>(),
        driver.get_branches().unwrap()
    );
}

#[test]
fn test_get_tags() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.home.path().to_path_buf());

    let tags_body = shirabe::json::JsonFile::encode(&PhpMixed::List(vec![PhpMixed::Array({
        let mut commit: IndexMap<BString, PhpMixed> = IndexMap::new();
        commit.insert("sha".into(), PhpMixed::string(BString::from("SOMESHA")));
        let mut entry: IndexMap<BString, PhpMixed> = IndexMap::new();
        entry.insert("name".into(), PhpMixed::string(BString::from("1.0")));
        entry.insert("commit".into(), PhpMixed::Array(commit));
        entry
    })]))
    .unwrap();

    let (http_downloader, _http_guard) = http_mock(vec![
        expect_full(
            "https://codeberg.org/api/v1/repos/acme/repo",
            None,
            200,
            repo_body(),
            vec![BString::default()],
        ),
        expect_full(
            "https://codeberg.org/api/v1/repos/acme/repo/tags?per_page=100",
            None,
            200,
            tags_body.to_owned(),
            vec![BString::default()],
        ),
    ]);

    let (mut driver, _process_guard) = initialize_driver(
        &set_up,
        BStr::new("https://codeberg.org/acme/repo.git"),
        http_downloader,
    );

    let mut expected: IndexMap<BString, BString> = IndexMap::new();
    expected.insert(BString::from("1.0"), BString::from("SOMESHA"));
    assert_eq!(
        expected
            .iter()
            .map(|(k, v)| (
                bstr::BString::from(k.as_bstr()),
                bstr::BString::from(v.as_bstr())
            ))
            .collect::<indexmap::IndexMap<_, _>>(),
        driver.get_tags().unwrap()
    );
}

#[test]
fn test_get_empty_file_content() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.home.path().to_path_buf());

    let (http_downloader, _http_guard) = http_mock(vec![
        expect_full(
            "https://codeberg.org/api/v1/repos/acme/repo",
            None,
            200,
            repo_body(),
            vec![BString::default()],
        ),
        expect_full(
            "https://codeberg.org/api/v1/repos/acme/repo/contents/composer.json?ref=main",
            None,
            200,
            "{\"encoding\":\"base64\",\"content\":\"\"}",
            vec![BString::default()],
        ),
    ]);

    let (mut driver, _process_guard) = initialize_driver(
        &set_up,
        BStr::new("https://codeberg.org/acme/repo.git"),
        http_downloader,
    );

    assert_eq!(
        Some(bstr::BString::default()),
        driver
            .get_file_content(bstr::BStr::new("composer.json"), bstr::BStr::new("main"))
            .unwrap()
    );
}

fn supports_provider() -> Vec<(bool, &'static BStr)> {
    vec![
        (false, BStr::new("https://example.org/acme/repo")),
        (true, BStr::new("https://codeberg.org/acme/repository")),
    ]
}

#[test]
fn test_supports() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.home.path().to_path_buf());

    for (expected, repo_url) in supports_provider() {
        assert_eq!(
            expected,
            ForgejoDriver::supports(
                set_up.io.clone(),
                set_up.config.clone(),
                bstr::BStr::new(repo_url),
                false
            )
            .unwrap()
        );
    }
}

#[test]
fn test_git_fallback_can_be_disabled() {
    let set_up = set_up();
    let _tear_down = TearDown::new(set_up.home.path().to_path_buf());

    let (http_downloader, _http_guard) = http_mock(vec![expect_full(
        "https://codeberg.org/api/v1/repos/acme/repo",
        None,
        404,
        BString::default(),
        vec![BString::default()],
    )]);
    let (process, _process_guard) =
        get_process_executor_mock(vec![], false, MockHandler::default());

    let mut driver = ForgejoDriver::new(
        IndexMap::from([
            (
                BString::from("url"),
                PhpMixed::string("https://codeberg.org/acme/repo.git"),
            ),
            (BString::from("allow-git-fallback"), PhpMixed::Bool(false)),
        ]),
        set_up.io.clone(),
        set_up.config.clone(),
        http_downloader,
        process,
    );

    let err = driver.initialize().unwrap_err();
    let e = err
        .catch::<RuntimeException>()
        .expect("Expected the disabled git fallback to throw");
    assert_eq!("Fallback to git driver disabled", e.get_message());
    let previous = e.get_previous().unwrap();
    assert_eq!(
        404,
        previous.catch::<TransportException>().unwrap().get_code()
    );
}
