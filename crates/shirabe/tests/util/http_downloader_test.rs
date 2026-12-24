//! ref: composer/tests/Composer/Test/Util/HttpDownloaderTest.php sha1:5e67a6bbecb0a8a754ea78cc050e0c870ef57645

use crate::config_stub::ConfigStubBuilder;
use crate::io_mock::{Expectation, get_io_mock};
use bstr::BString;
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::downloader::TransportException;
use shirabe::io::{BufferIO, IOInterface, io_interface};
use shirabe::util::{HttpDownloader, Platform};
use shirabe_php_shim::{Catch as _, PHP_EOL, PhpMixed, bformat};
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

// PHP performs a live HTTP get to assert the URL's user:pass is captured via
// setAuthentication. The credential capture happens in `add_job`, before any
// network I/O, so COMPOSER_DISABLE_NETWORK short-circuits the actual request
// (yielding a non-200 TransportException, as PHP's live 404 would) while the
// setAuthentication side effect still runs and is verified through the IOMock.
#[test]
#[serial_test::serial]
fn test_capture_authentication_params_from_url() {
    let (io_mock, _io_guard) = get_io_mock(io_interface::NORMAL).unwrap();
    io_mock
        .expects(
            vec![Expectation::auth(
                "github.com",
                "user",
                Some(BString::from("pass")),
            )],
            false,
        )
        .unwrap();

    // The PHP Config mock returns [] for github-domains/gitlab-domains.
    let config: std::rc::Rc<Config> = ConfigStubBuilder::new()
        .with("github-domains", PhpMixed::Array(IndexMap::new()))
        .with("gitlab-domains", PhpMixed::Array(IndexMap::new()))
        .build_shared();

    let io: std::rc::Rc<dyn IOInterface> = io_mock;

    Platform::put_env("COMPOSER_DISABLE_NETWORK", "1").unwrap();
    let fs = HttpDownloader::new(
        io,
        config,
        shirabe::util::StreamContextOptions::new(),
        false,
    )
    .unwrap();
    Platform::clear_env("COMPOSER_DISABLE_NETWORK").unwrap();

    if let Err(e) = fs.get(
        "https://user:pass@github.com/composer/composer/404",
        shirabe::util::StreamContextOptions::new(),
    ) && let Some(te) = e.catch::<TransportException>()
    {
        assert_ne!(200, te.get_code());
    }
}

#[test]
#[ignore = "passes a closure as the prevent_url_access_callable option, which StreamContextOptions cannot hold"]
fn test_prevent_url_access_callable_blocks_download() {
    // TODO(type-model): StreamContextOptions holds PhpMixed values only, so the
    // prevent_url_access_callable closure this test passes to HttpDownloader::get() cannot be
    // expressed, and the native downloader does not honor the option.
    todo!()
}

#[test]
fn test_output_warnings() {
    let io: std::rc::Rc<BufferIO> =
        std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap());
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();

    assert!(!HttpDownloader::output_warnings(io_dyn.clone(), "$URL", &IndexMap::new()).unwrap());
    assert_eq!("", io.get_output());

    // warning/info keys present but filtered out by version constraints => nothing written
    let mut filtered_out_warning = IndexMap::new();
    filtered_out_warning.insert(
        "message".into(),
        PhpMixed::string(BString::from("should not appear")),
    );
    filtered_out_warning.insert("versions".into(), PhpMixed::string(BString::from("<2.2")));
    let mut filtered_out: IndexMap<BString, PhpMixed> = IndexMap::new();
    filtered_out.insert(
        "warning".into(),
        PhpMixed::string(BString::from("old warning msg")),
    );
    filtered_out.insert(
        "warning-versions".into(),
        PhpMixed::string(BString::from("<2.0")),
    );
    filtered_out.insert(
        "warnings".into(),
        PhpMixed::List(vec![PhpMixed::Array(filtered_out_warning)]),
    );
    assert!(!HttpDownloader::output_warnings(io_dyn.clone(), "$URL", &filtered_out).unwrap());
    assert_eq!("", io.get_output());

    let mut data: IndexMap<BString, PhpMixed> = IndexMap::new();
    data.insert(
        "warning".into(),
        PhpMixed::string(BString::from("old warning msg")),
    );
    data.insert(
        "warning-versions".into(),
        PhpMixed::string(BString::from(">=2.0")),
    );
    data.insert(
        "info".into(),
        PhpMixed::string(BString::from("old info msg")),
    );
    data.insert(
        "info-versions".into(),
        PhpMixed::string(BString::from(">=2.0")),
    );

    let mut warning_should_not = IndexMap::new();
    warning_should_not.insert(
        "message".into(),
        PhpMixed::string(BString::from("should not appear")),
    );
    warning_should_not.insert("versions".into(), PhpMixed::string(BString::from("<2.2")));
    let mut warning_visible = IndexMap::new();
    warning_visible.insert(
        "message".into(),
        PhpMixed::string(BString::from("visible warning")),
    );
    warning_visible.insert(
        "versions".into(),
        PhpMixed::string(BString::from(">=2.2-dev")),
    );
    data.insert(
        "warnings".into(),
        PhpMixed::List(vec![
            PhpMixed::Array(warning_should_not),
            PhpMixed::Array(warning_visible),
        ]),
    );

    let mut info_should_not = IndexMap::new();
    info_should_not.insert(
        "message".into(),
        PhpMixed::string(BString::from("should not appear")),
    );
    info_should_not.insert("versions".into(), PhpMixed::string(BString::from("<2.2")));
    let mut info_visible = IndexMap::new();
    info_visible.insert(
        "message".into(),
        PhpMixed::string(BString::from("visible info")),
    );
    info_visible.insert(
        "versions".into(),
        PhpMixed::string(BString::from(">=2.2-dev")),
    );
    data.insert(
        "infos".into(),
        PhpMixed::List(vec![
            PhpMixed::Array(info_should_not),
            PhpMixed::Array(info_visible),
        ]),
    );

    assert!(HttpDownloader::output_warnings(io_dyn.clone(), "$URL", &data).unwrap());

    // the <info> tag are consumed by the OutputFormatter, but not <warning> as that is not a default output format
    assert_eq!(
        bformat!(
            "<warning>Warning from $URL: old warning msg</warning>{PHP_EOL}Info from $URL: old info msg{PHP_EOL}<warning>Warning from $URL: visible warning</warning>{PHP_EOL}Info from $URL: visible info{PHP_EOL}"
        ),
        io.get_output()
    );
}

// Not in Composer's test suite: the constructor throws the TransportException of
// StreamContextFactory::getTlsDefaults(), which Factory::createHttpDownloader() catches.
#[test]
fn test_constructor_rejects_an_unreadable_cafile() {
    let io: std::rc::Rc<dyn IOInterface> =
        std::rc::Rc::new(BufferIO::new("", VERBOSITY_NORMAL, None).unwrap());
    let config = std::rc::Rc::new(Config::new(false, None));
    let mut ssl = IndexMap::new();
    ssl.insert(
        BString::from("cafile"),
        PhpMixed::string("/nonexistent/shirabe/cafile.pem"),
    );
    let mut options = IndexMap::new();
    options.insert(BString::from("ssl"), PhpMixed::Array(ssl));

    let error = HttpDownloader::new(io, config, options.try_into().unwrap(), false).unwrap_err();

    assert_eq!(
        "The configured cafile was not valid or could not be read.",
        error.catch::<TransportException>().unwrap().get_message()
    );
}
