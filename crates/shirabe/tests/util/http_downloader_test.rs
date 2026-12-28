//! ref: composer/tests/Composer/Test/Util/HttpDownloaderTest.php sha1:e24c4886eaf989ec4574661bfeb4d6638232a9d3

use crate::config_stub::ConfigStubBuilder;
use crate::io_mock::{Expectation, get_io_mock};
use bstr::BString;
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::downloader::TransportException;
use shirabe::io::{IOInterface, io_interface};
use shirabe::util::{HttpDownloader, Platform};
use shirabe_php_shim::{Catch as _, PhpMixed};

// PHP performs a live HTTP get to assert the URL's user:pass is captured via
// setAuthentication. The credential capture happens in `add_job`, before any
// network I/O, so COMPOSER_DISABLE_NETWORK short-circuits the actual request
// (yielding a non-200 TransportException, as PHP's live 404 would) while the
// setAuthentication side effect still runs and is verified through the IOMock.
#[test]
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
#[ignore = "replaces the CurlDownloader of an HttpDownloader with mocks, which the native downloader has no seam for"]
fn test_parked_retries_do_not_hold_up_queued_requests() {
    // TODO(mock): NativeHttpDownloader is a concrete type, so its download(), countDelayedJobs() and
    // isOriginOnHold() cannot be replaced.
    todo!()
}

#[test]
#[ignore = "replaces the CurlDownloader of an HttpDownloader with mocks, which the native downloader has no seam for"]
fn test_no_request_is_started_to_an_origin_which_asked_to_be_left_alone() {
    // TODO(mock): NativeHttpDownloader is a concrete type, so its download(), countDelayedJobs() and
    // isOriginOnHold() cannot be replaced.
    todo!()
}
