//! ref: composer/tests/Composer/Test/Repository/Vcs/GitBitbucketDriverTest.php sha1:4b5657f9e310c156f9edd485214433f7371045ea

use crate::http_downloader_mock::{HttpDownloaderMockGuard, expect_full, get_http_downloader_mock};
use crate::io_stub::IOStub;
use crate::test_case::get_unique_tmp_directory;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::downloader::TransportException;
use shirabe::io::{IOInterface, NullIO};
use shirabe::repository::vcs::GitBitbucketDriver;
use shirabe::util::{Filesystem, HttpDownloader, HttpDownloaderMockHandler, ProcessExecutor};
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PhpMixed, RuntimeException, ToPhpString, bformat,
    path_to_bytes,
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

// Mirrors PHP's $httpDownloader->expects([...], true): an `['url' => .., 'body' => ..]`
// entry (status defaults to 200).
fn http_body(
    url: &BStr,
    body: impl Into<BString>,
) -> shirabe::util::http_downloader::HttpDownloaderMockExpectation {
    expect_full(url, None, 200, body, vec![BString::default()])
}

// Mirrors PHP's getDriver: constructs the driver from the given repo url with a mocked
// IOInterface, the test config, the mocked HttpDownloader, and a real ProcessExecutor,
// then calls initialize().
fn get_driver(
    url: &BStr,
    io: std::rc::Rc<dyn IOInterface>,
    config: std::rc::Rc<Config>,
    http_downloader: std::rc::Rc<HttpDownloader>,
) -> anyhow::Result<GitBitbucketDriver> {
    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert("url".into(), PhpMixed::string(url.to_php_string()));

    let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));

    let mut driver = GitBitbucketDriver::new(repo_config, io, config, http_downloader, process);
    driver.initialize()?;
    Ok(driver)
}

#[test]
fn test_get_root_identifier_wrong_scm_type() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![http_body(
            BStr::new(
                "https://api.bitbucket.org/2.0/repositories/user/repo?fields=-project%2C-owner",
            ),
            r#"{"scm":"hg","website":"","has_wiki":false,"name":"repo","links":{"branches":{"href":"https:\/\/api.bitbucket.org\/2.0\/repositories\/user\/repo\/refs\/branches"},"tags":{"href":"https:\/\/api.bitbucket.org\/2.0\/repositories\/user\/repo\/refs\/tags"},"clone":[{"href":"https:\/\/user@bitbucket.org\/user\/repo","name":"https"},{"href":"ssh:\/\/hg@bitbucket.org\/user\/repo","name":"ssh"}],"html":{"href":"https:\/\/bitbucket.org\/user\/repo"}},"language":"php","created_on":"2015-02-18T16:22:24.688+00:00","updated_on":"2016-05-17T13:20:21.993+00:00","is_private":true,"has_issues":false}"#,
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut driver = get_driver(
        BStr::new("https://bitbucket.org/user/repo.git"),
        io,
        config,
        http_downloader,
    )
    .unwrap();

    let err = driver.get_root_identifier().unwrap_err();
    let runtime = err
        .catch::<RuntimeException>()
        .expect("expected RuntimeException");
    assert_eq!(
        "https://bitbucket.org/user/repo.git does not appear to be a git repository, use https://bitbucket.org/user/repo but remember that Bitbucket no longer supports the mercurial repositories. https://bitbucket.org/blog/sunsetting-mercurial-support-in-bitbucket",
        runtime.get_message()
    );
}

#[test]
fn test_driver() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let urls = [
        BStr::new("https://api.bitbucket.org/2.0/repositories/user/repo?fields=-project%2C-owner"),
        BStr::new(
            "https://api.bitbucket.org/2.0/repositories/user/repo/refs/tags?pagelen=100&fields=values.name%2Cvalues.target.hash%2Cnext&sort=-target.date",
        ),
        BStr::new(
            "https://api.bitbucket.org/2.0/repositories/user/repo/refs/branches?pagelen=100&fields=values.name%2Cvalues.target.hash%2Cvalues.heads%2Cnext&sort=-target.date",
        ),
        BStr::new("https://api.bitbucket.org/2.0/repositories/user/repo/src/main/composer.json"),
        BStr::new("https://api.bitbucket.org/2.0/repositories/user/repo/commit/main?fields=date"),
    ];
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            http_body(
                urls[0],
                r#"{"mainbranch": {"name": "main"}, "scm":"git","website":"","has_wiki":false,"name":"repo","links":{"branches":{"href":"https:\/\/api.bitbucket.org\/2.0\/repositories\/user\/repo\/refs\/branches"},"tags":{"href":"https:\/\/api.bitbucket.org\/2.0\/repositories\/user\/repo\/refs\/tags"},"clone":[{"href":"https:\/\/user@bitbucket.org\/user\/repo.git","name":"https"},{"href":"ssh:\/\/git@bitbucket.org\/user\/repo.git","name":"ssh"}],"html":{"href":"https:\/\/bitbucket.org\/user\/repo"}},"language":"php","created_on":"2015-02-18T16:22:24.688+00:00","updated_on":"2016-05-17T13:20:21.993+00:00","is_private":true,"has_issues":false}"#,
            ),
            http_body(
                urls[1],
                r#"{"values":[{"name":"1.0.1","target":{"hash":"9b78a3932143497c519e49b8241083838c8ff8a1"}},{"name":"1.0.0","target":{"hash":"d3393d514318a9267d2f8ebbf463a9aaa389f8eb"}}]}"#,
            ),
            http_body(
                urls[2],
                r#"{"values":[{"name":"main","target":{"hash":"937992d19d72b5116c3e8c4a04f960e5fa270b22"}}]}"#,
            ),
            http_body(
                urls[3],
                r#"{"name": "user/repo","description": "test repo","license": "GPL","authors": [{"name": "Name","email": "local@domain.tld"}],"require": {"creator/package": "^1.0"},"require-dev": {"phpunit/phpunit": "~4.8"}}"#,
            ),
            http_body(urls[4], r#"{"date": "2016-05-17T13:19:52+00:00"}"#),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut driver = get_driver(
        BStr::new("https://bitbucket.org/user/repo.git"),
        io,
        config,
        http_downloader,
    )
    .unwrap();

    assert_eq!("main", driver.get_root_identifier().unwrap());

    let mut expected_tags: IndexMap<BString, BString> = IndexMap::new();
    expected_tags.insert(
        BString::from("1.0.1"),
        BString::from("9b78a3932143497c519e49b8241083838c8ff8a1"),
    );
    expected_tags.insert(
        BString::from("1.0.0"),
        BString::from("d3393d514318a9267d2f8ebbf463a9aaa389f8eb"),
    );
    assert_eq!(
        expected_tags
            .iter()
            .map(|(k, v)| (
                bstr::BString::from(k.as_bstr()),
                bstr::BString::from(v.as_bstr())
            ))
            .collect::<indexmap::IndexMap<_, _>>(),
        driver.get_tags().unwrap()
    );

    let mut expected_branches: IndexMap<BString, BString> = IndexMap::new();
    expected_branches.insert(
        BString::from("main"),
        BString::from("937992d19d72b5116c3e8c4a04f960e5fa270b22"),
    );
    assert_eq!(
        expected_branches
            .iter()
            .map(|(k, v)| (
                bstr::BString::from(k.as_bstr()),
                bstr::BString::from(v.as_bstr())
            ))
            .collect::<indexmap::IndexMap<_, _>>(),
        driver.get_branches().unwrap()
    );

    let data = driver
        .get_composer_information(bstr::BStr::new("main"))
        .unwrap()
        .unwrap();
    assert_eq!(
        Some("user/repo".into()),
        data.get(B("name")).and_then(|v| v.as_string())
    );
    assert_eq!(
        Some("test repo".into()),
        data.get(B("description")).and_then(|v| v.as_string())
    );
    assert_eq!(
        Some("2016-05-17T13:19:52+00:00".into()),
        data.get(B("time")).and_then(|v| v.as_string())
    );
    let support = data.get(B("support")).and_then(|v| v.as_array()).unwrap();
    assert_eq!(
        Some(
            "https://bitbucket.org/user/repo/src/937992d19d72b5116c3e8c4a04f960e5fa270b22/?at=main"
                .into()
        ),
        support.get(B("source")).and_then(|v| v.as_string())
    );
    assert_eq!(
        Some("https://bitbucket.org/user/repo".into()),
        data.get(B("homepage")).and_then(|v| v.as_string())
    );

    // testGetParams (PHP @depends testDriver): assertions over the same driver.
    let url = "https://bitbucket.org/user/repo.git";
    assert_eq!(url, driver.get_url().unwrap());

    let dist = driver
        .get_dist(bstr::BStr::new("reference"))
        .unwrap()
        .unwrap();
    assert_eq!(
        Some(bstr::BStr::new("zip")),
        dist.get(bstr::B("type")).map(|v| v.as_bstr())
    );
    assert_eq!(
        Some(bstr::BStr::new(
            "https://bitbucket.org/user/repo/get/reference.zip"
        )),
        dist.get(bstr::B("url")).map(|v| v.as_bstr())
    );
    assert_eq!(
        Some(bstr::BStr::new("reference")),
        dist.get(bstr::B("reference")).map(|v| v.as_bstr())
    );
    assert_eq!(
        Some(bstr::BStr::new("")),
        dist.get(bstr::B("shasum")).map(|v| v.as_bstr())
    );

    let source = driver.get_source(bstr::BStr::new("reference")).unwrap();
    assert_eq!(
        Some(bstr::BStr::new("git")),
        source.get(bstr::B("type")).map(|v| v.as_bstr())
    );
    assert_eq!(
        Some(bstr::BStr::new(url)),
        source.get(bstr::B("url")).map(|v| v.as_bstr())
    );
    assert_eq!(
        Some(bstr::BStr::new("reference")),
        source.get(bstr::B("reference")).map(|v| v.as_bstr())
    );
}

#[test]
fn test_initialize_invalid_repository_url() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard) =
        get_http_downloader_mock(vec![], true, HttpDownloaderMockHandler::default());

    let result = get_driver(
        BStr::new("https://bitbucket.org/acme"),
        io,
        config,
        http_downloader,
    );
    let err = result.unwrap_err();
    assert!(
        err.is_instanceof::<InvalidArgumentException>(),
        "expected InvalidArgumentException, got: {err:?}"
    );
}

#[test]
fn test_invalid_support_data() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let repo_url = BStr::new("https://bitbucket.org/user/repo.git");

    let urls = [
        BStr::new("https://api.bitbucket.org/2.0/repositories/user/repo?fields=-project%2C-owner"),
        BStr::new("https://api.bitbucket.org/2.0/repositories/user/repo/src/main/composer.json"),
        BStr::new("https://api.bitbucket.org/2.0/repositories/user/repo/commit/main?fields=date"),
        BStr::new(
            "https://api.bitbucket.org/2.0/repositories/user/repo/refs/tags?pagelen=100&fields=values.name%2Cvalues.target.hash%2Cnext&sort=-target.date",
        ),
        BStr::new(
            "https://api.bitbucket.org/2.0/repositories/user/repo/refs/branches?pagelen=100&fields=values.name%2Cvalues.target.hash%2Cvalues.heads%2Cnext&sort=-target.date",
        ),
    ];
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            http_body(
                urls[0],
                r#"{"mainbranch": {"name": "main"}, "scm":"git","website":"","has_wiki":false,"name":"repo","links":{"branches":{"href":"https:\/\/api.bitbucket.org\/2.0\/repositories\/user\/repo\/refs\/branches"},"tags":{"href":"https:\/\/api.bitbucket.org\/2.0\/repositories\/user\/repo\/refs\/tags"},"clone":[{"href":"https:\/\/user@bitbucket.org\/user\/repo.git","name":"https"},{"href":"ssh:\/\/git@bitbucket.org\/user\/repo.git","name":"ssh"}],"html":{"href":"https:\/\/bitbucket.org\/user\/repo"}},"language":"php","created_on":"2015-02-18T16:22:24.688+00:00","updated_on":"2016-05-17T13:20:21.993+00:00","is_private":true,"has_issues":false}"#,
            ),
            http_body(urls[1], bformat!("{{\"support\": \"{repo_url}\"}}")),
            http_body(urls[2], r#"{"date": "2016-05-17T13:19:52+00:00"}"#),
            http_body(
                urls[3],
                r#"{"values":[{"name":"1.0.1","target":{"hash":"9b78a3932143497c519e49b8241083838c8ff8a1"}},{"name":"1.0.0","target":{"hash":"d3393d514318a9267d2f8ebbf463a9aaa389f8eb"}}]}"#,
            ),
            http_body(
                urls[4],
                r#"{"values":[{"name":"main","target":{"hash":"937992d19d72b5116c3e8c4a04f960e5fa270b22"}}]}"#,
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut driver = get_driver(repo_url, io, config, http_downloader).unwrap();

    driver.get_root_identifier().unwrap();
    let data = driver
        .get_composer_information(bstr::BStr::new("main"))
        .unwrap()
        .unwrap();

    let support = data.get(B("support")).and_then(|v| v.as_array()).unwrap();
    assert_eq!(
        Some(
            "https://bitbucket.org/user/repo/src/937992d19d72b5116c3e8c4a04f960e5fa270b22/?at=main"
                .into()
        ),
        support.get(B("source")).and_then(|v| v.as_string())
    );
}

#[test]
fn test_supports() {
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let config = std::rc::Rc::new(Config::new(true, None));

    assert!(
        GitBitbucketDriver::supports(
            io.clone(),
            config.clone(),
            bstr::BStr::new("https://bitbucket.org/user/repo.git"),
            false
        )
        .unwrap()
    );

    // should not be changed, see https://github.com/composer/composer/issues/9400
    assert!(
        !GitBitbucketDriver::supports(
            io.clone(),
            config.clone(),
            bstr::BStr::new("git@bitbucket.org:user/repo.git"),
            false
        )
        .unwrap()
    );

    assert!(
        !GitBitbucketDriver::supports(
            io,
            config,
            bstr::BStr::new("https://github.com/user/repo.git"),
            false
        )
        .unwrap()
    );
}

#[test]
fn test_git_fallback_can_be_disabled() {
    let SetUp { home, config } = set_up();
    let _tear_down = TearDown::new(home.path().to_path_buf());

    let config = std::rc::Rc::new(config);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![expect_full(
            "https://api.bitbucket.org/2.0/repositories/user/repo?fields=-project%2C-owner",
            None,
            404,
            BString::default(),
            vec![BString::default()],
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));
    let mut driver = GitBitbucketDriver::new(
        IndexMap::from([
            (
                BString::from("url"),
                PhpMixed::string("https://bitbucket.org/user/repo.git"),
            ),
            (BString::from("allow-git-fallback"), PhpMixed::Bool(false)),
        ]),
        io,
        config,
        http_downloader,
        process,
    );
    driver.initialize().unwrap();

    let err = driver.get_root_identifier().unwrap_err();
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
