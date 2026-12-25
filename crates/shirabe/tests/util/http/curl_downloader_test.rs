//! ref: composer/tests/Composer/Test/Util/Http/CurlDownloaderTest.php sha1:4a63c445ec17b1aff72675b3a97a653cc4769b5a
//!
//! These tests run against `NativeHttpDownloader`, the counterpart of `CurlDownloader`. A job is a
//! future there: polling the futures stands for `tick()` and `restartDueJobs()`, a future that
//! finished waiting stands for a job in `$jobs`, and dropping one stands for `abortRequest()`.

use crate::bootstrap::bootstrap;
use crate::config_stub::ConfigStubBuilder;
use crate::io_stub::IOStub;
use bstr::{BStr, BString, ByteSlice as _};
use futures::StreamExt as _;
use indexmap::IndexMap;
use shirabe::downloader::{MaxFileSizeExceededException, TransportException};
use shirabe::io::{BufferIO, IOInterface};
use shirabe::util::http::{NativeHttpDownloader, Response};
use shirabe::util::{HttpOptions, Platform, StoreAuth, StreamContextOptions};
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PHP_EOL, PhpMixed, bformat, display_to_bytes,
    error_message, php_str, time,
};
use shirabe_symfony_console::output::{VERBOSITY_DEBUG, VERBOSITY_NORMAL};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// A retry which waits for its delay.
struct Retry<'a>(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>>);

const FORBIDDEN_CLASSIC_TOKEN: &BStr = php_str(br#"{"message":"`acme` forbids access via a personal access token (classic). Please use a GitHub App, OAuth App, or a personal access token with fine-grained permissions.","documentation_url":"https://docs.github.com/rest/repos/contents#download-a-repository-archive-zip","status":"403"}"#);

fn create_response(status_code: i64, headers: &[&BStr]) -> Response {
    create_response_with_body(status_code, headers, BStr::new(""))
}

fn create_response_with_body(status_code: i64, headers: &[&BStr], body: &BStr) -> Response {
    let mut lines = vec![bformat!("HTTP/1.1 {status_code} Status")];
    lines.extend(headers.iter().map(|header| BString::from(*header)));

    Response::new(
        BString::from("https://example.org/packages.json"),
        Some(status_code),
        lines,
        Some(body.to_vec()),
    )
}

fn retry_after(value: impl AsRef<[u8]>) -> BString {
    bformat!("Retry-After: {}", BStr::new(&value))
}

fn http_date(timestamp: i64) -> BString {
    let date = chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0).unwrap();
    display_to_bytes(date.format("%a, %d %b %Y %H:%M:%S GMT"))
}

fn create_downloader(io: std::rc::Rc<dyn IOInterface>) -> NativeHttpDownloader {
    create_downloader_with_github_domains(io, &[])
}

fn create_downloader_with_github_domains(
    io: std::rc::Rc<dyn IOInterface>,
    github_domains: &[&BStr],
) -> NativeHttpDownloader {
    // the user agent of a request names the PHP version, which the worker reports
    bootstrap();

    let config = ConfigStubBuilder::new()
        .with(
            "github-domains",
            PhpMixed::List(
                github_domains
                    .iter()
                    .map(|domain| PhpMixed::string(*domain))
                    .collect(),
            ),
        )
        .with("gitlab-domains", PhpMixed::Array(IndexMap::new()))
        // PHP mocks Config, whose prohibitUrlByConfig() then lets every URL through
        .with("secure-http", PhpMixed::Bool(false))
        .build_shared();

    NativeHttpDownloader::new(io, config, StreamContextOptions::new(), false)
}

fn create_downloader_with_stub() -> NativeHttpDownloader {
    create_downloader(std::rc::Rc::new(IOStub::new()))
}

fn create_authenticated_io() -> std::rc::Rc<dyn IOInterface> {
    std::rc::Rc::new(
        IOStub::new()
            .with_is_interactive(true)
            .with_has_authentication(true),
    )
}

fn create_buffer_io() -> std::rc::Rc<BufferIO> {
    std::rc::Rc::new(BufferIO::new("", VERBOSITY_NORMAL, None).unwrap())
}

fn is_started(retry: &mut Retry<'_>) -> bool {
    futures::FutureExt::now_or_never(retry.0.as_mut()).is_some()
}

/// Schedules a retry, and returns the job to be polled if it is not started straight away.
fn schedule_retry<'a>(
    downloader: &'a NativeHttpDownloader,
    origin: &'static BStr,
    retries: i64,
    delay: Option<f64>,
    status_code: i64,
) -> Option<Retry<'a>> {
    let mut retry = Retry(Box::pin(downloader.__restart_job_with_delay(
        origin,
        retries,
        delay,
        status_code,
    )));
    (!is_started(&mut retry)).then_some(retry)
}

fn decide_retry(retries: i64, response: &Response) -> (bool, Option<f64>) {
    create_downloader_with_stub().__is_status_code_retry_needed(
        BStr::new("https://example.org/packages.json"),
        &StreamContextOptions::new(),
        retries,
        false,
        response,
    )
}

fn parse_retry_after(headers: &[&BStr]) -> Option<i64> {
    NativeHttpDownloader::__get_retry_after_delay(&create_response(429, headers))
}

const EXAMPLE_ORG: &BStr = php_str(b"example.org");
const OTHER_ORG: &BStr = php_str(b"other.org");

#[test]
fn test_retry_after_is_read_as_delay_seconds() {
    assert_eq!(Some(42), parse_retry_after(&[BStr::new("Retry-After: 42")]));
}

#[test]
fn test_retry_after_is_read_as_http_date() {
    let delay = parse_retry_after(&[retry_after(http_date(time() + 120)).as_bstr()]).unwrap();

    assert!(delay > 115, "{delay}");
    assert!(delay <= 120, "{delay}");

    // the obsolete RFC 850 format must be accepted too
    assert_eq!(
        Some(0),
        parse_retry_after(&[BStr::new("Retry-After: Sunday, 06-Nov-94 08:49:37 GMT")])
    );
}

#[test]
fn test_retry_after_in_the_past_means_no_wait() {
    assert_eq!(
        Some(0),
        parse_retry_after(&[retry_after(http_date(time() - 120)).as_bstr()])
    );
}

#[test]
fn test_malformed_retry_after_is_ignored() {
    assert_eq!(
        None,
        parse_retry_after(&[BStr::new("Retry-After: not a date")])
    );
    assert_eq!(
        None,
        parse_retry_after(&[BStr::new("Retry-After: 99999999999999999999")])
    );
    assert_eq!(None, parse_retry_after(&[BStr::new("Retry-After: ")]));
    assert_eq!(None, parse_retry_after(&[]));
}

#[test]
fn test_rate_limited_response_is_retried_after_the_interval() {
    assert_eq!(
        (true, Some(5.0)),
        decide_retry(0, &create_response(429, &[BStr::new("Retry-After: 5")]))
    );
}

#[test]
fn test_zero_retry_after_uses_the_default_backoff() {
    assert_eq!(
        (true, None),
        decide_retry(0, &create_response(429, &[BStr::new("Retry-After: 0")]))
    );
}

#[test]
fn test_rate_limited_response_without_retry_after_is_not_retried() {
    assert_eq!((false, None), decide_retry(0, &create_response(429, &[])));
}

#[test]
fn test_retryable_status_code_honors_retry_after() {
    assert_eq!(
        (true, Some(30.0)),
        decide_retry(0, &create_response(503, &[BStr::new("Retry-After: 30")]))
    );
}

#[test]
fn test_retryable_status_code_without_retry_after_uses_the_default_backoff() {
    assert_eq!((true, None), decide_retry(0, &create_response(503, &[])));

    assert_eq!(
        (true, None),
        decide_retry(
            0,
            &create_response(503, &[BStr::new("Retry-After: whenever")])
        )
    );
}

#[test]
fn test_retry_after_beyond_the_cap_is_not_waited_out() {
    // 429 is only retryable because the header says when to come back, so an interval we will
    // not wait for leaves nothing to act on
    assert_eq!(
        (false, None),
        decide_retry(0, &create_response(429, &[BStr::new("Retry-After: 3600")]))
    );

    // a status code which was retryable before this header was read must stay retryable, on the
    // default backoff, so the cap cannot turn a retry we would have made anyway into a failure
    assert_eq!(
        (true, None),
        decide_retry(0, &create_response(503, &[BStr::new("Retry-After: 3600")]))
    );
}

#[test]
fn test_retry_after_does_not_defeat_max_retries() {
    assert_eq!(
        (false, None),
        decide_retry(3, &create_response(429, &[BStr::new("Retry-After: 5")]))
    );
}

#[test]
fn test_non_get_requests_are_not_retried() {
    let mut http = HttpOptions::new();
    http.insert("method", PhpMixed::string("POST"));
    let mut options = StreamContextOptions::new();
    options.set_http(http);

    assert_eq!(
        (false, None),
        create_downloader_with_stub().__is_status_code_retry_needed(
            BStr::new("https://example.org/packages.json"),
            &options,
            0,
            false,
            &create_response(429, &[BStr::new("Retry-After: 5")]),
        )
    );
}

#[test]
fn test_idempotent_non_get_requests_are_retried() {
    let mut http = HttpOptions::new();
    http.insert("method", PhpMixed::string("POST"));
    let mut options = StreamContextOptions::new();
    options.set_http(http);

    assert_eq!(
        (true, Some(5.0)),
        create_downloader_with_stub().__is_status_code_retry_needed(
            BStr::new("https://example.org/packages.json"),
            &options,
            0,
            true,
            &create_response(429, &[BStr::new("Retry-After: 5")]),
        )
    );
    assert!(NativeHttpDownloader::__is_retryable_method(&options, true));
}

#[tokio::test]
async fn test_delayed_retry_does_not_block_the_download_loop() {
    let downloader = create_downloader_with_stub();

    let start = std::time::Instant::now();
    let mut retry = schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(30.0), 429).unwrap();
    assert!(!is_started(&mut retry));
    let elapsed = start.elapsed();

    assert!(elapsed.as_secs_f64() < 1.0);
    assert_eq!(1, downloader.__get_delayed_job_origins().len());
}

#[test]
#[ignore = "checks how long curl_multi_select() may block, and the native downloader has no such call"]
fn test_select_timeout_is_shortened_to_the_next_due_retry() {
    // TODO(async): getSelectTimeout() has no counterpart: each delayed retry waits on a timer of its
    // own instead of a shared event loop that has to wake up for it.
    todo!()
}

#[tokio::test]
async fn test_due_retry_is_started_while_a_later_one_keeps_waiting() {
    let downloader = create_downloader_with_stub();
    let mut later = schedule_retry(&downloader, OTHER_ORG, 0, Some(30.0), 429).unwrap();
    let mut due = schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(0.0001), 429).unwrap();
    std::thread::sleep(std::time::Duration::from_micros(1000));

    assert!(is_started(&mut due), "the due retry must have been started");
    assert!(!is_started(&mut later));

    assert_eq!(
        1,
        downloader.__get_delayed_job_origins().len(),
        "the retry which is not due yet must still be waiting"
    );
}

#[tokio::test]
async fn test_aborted_request_is_not_retried() {
    let downloader = create_downloader_with_stub();
    let retry = schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(30.0), 429).unwrap();

    drop(retry);
    assert!(downloader.__get_delayed_job_origins().is_empty());

    downloader.__let_waits_run_out();
    assert!(downloader.__get_delayed_job_origins().is_empty());
}

#[test]
fn test_unauthorized_request_which_was_only_retried_for_network_errors_gets_credentials_from_another_request()
 {
    // e.g. it timed out while another request to the same origin prompted for credentials
    let result = create_downloader(create_authenticated_io())
        .__is_authenticated_retry_needed(
            BStr::new("https://example.org/packages.json"),
            EXAMPLE_ORG,
            0,
            None,
            create_response(401, &[]),
        )
        .unwrap();

    assert!(result.retry);
    assert_eq!(StoreAuth::Bool(false), result.store_auth);
}

#[test]
fn test_unauthorized_request_which_was_already_retried_with_credentials_fails() {
    let e = create_downloader(create_authenticated_io())
        .__is_authenticated_retry_needed(
            BStr::new("https://example.org/packages.json"),
            EXAMPLE_ORG,
            1,
            None,
            create_response(401, &[]),
        )
        .unwrap_err();

    assert!(
        e.catch::<TransportException>()
            .unwrap()
            .get_message()
            .contains_str("Invalid credentials (HTTP 401)")
    );
}

const GITHUB: &BStr = php_str(b"github.com");
const GITHUB_PACKAGES_JSON: &BStr = php_str(b"https://github.com/packages.json");
const ACME_ZIPBALL: &BStr = php_str(b"https://api.github.com/repos/acme/sdk/zipball/abc");

#[test]
fn test_token_which_github_refused_is_not_sent_again() {
    let response = create_response_with_body(
        403,
        &[BStr::new("content-type: application/json")],
        FORBIDDEN_CLASSIC_TOKEN,
    );

    assert!(
        create_downloader_with_github_domains(create_authenticated_io(), &[GITHUB])
            .__is_retry_without_auth_needed(GITHUB_PACKAGES_JSON, GITHUB, 0, None, true, &response)
            .unwrap()
    );
}

#[test]
fn test_token_is_kept_when_github_asks_to_fix_it() {
    // provideGitHubRefusalsWhichNeedTheToken
    let cases = [
        ("rate limit", vec![BStr::new("X-RateLimit-Remaining: 0")]),
        (
            "secondary rate limit",
            vec![
                BStr::new("X-RateLimit-Remaining: 4987"),
                BStr::new("Retry-After: 60"),
            ],
        ),
        (
            "SSO",
            vec![BStr::new(
                "X-GitHub-SSO: required; url=https://github.com/orgs/acme/sso?authorization_request=abc",
            )],
        ),
    ];
    for (name, headers) in cases {
        assert!(
            !create_downloader_with_github_domains(create_authenticated_io(), &[GITHUB])
                .__is_retry_without_auth_needed(
                    GITHUB_PACKAGES_JSON,
                    GITHUB,
                    0,
                    None,
                    true,
                    &create_response(403, &headers)
                )
                .unwrap(),
            "{name}"
        );
    }
}

#[test]
fn test_request_is_retried_without_the_token_only_once() {
    let downloader = create_downloader_with_github_domains(create_authenticated_io(), &[GITHUB]);
    let response = || create_response_with_body(403, &[], FORBIDDEN_CLASSIC_TOKEN);

    assert!(
        !downloader
            .__is_retry_without_auth_needed(
                GITHUB_PACKAGES_JSON,
                GITHUB,
                0,
                Some(response()),
                false,
                &response()
            )
            .unwrap()
    );

    assert!(
        !downloader
            .__is_retry_without_auth_needed(
                GITHUB_PACKAGES_JSON,
                GITHUB,
                1,
                None,
                true,
                &response()
            )
            .unwrap()
    );
}

/// An IO which holds a GitHub token.
fn create_github_token_io(origin: &BStr) -> std::rc::Rc<BufferIO> {
    let io = create_buffer_io();
    io.set_authentication(
        origin.to_owned(),
        BString::from("abc"),
        Some(BString::from("x-oauth-basic")),
    );
    io
}

fn has_authorization_header(options: &StreamContextOptions) -> bool {
    options
        .http()
        .unwrap()
        .header_lines()
        .unwrap()
        .iter()
        .any(|header| header.starts_with(b"Authorization:"))
}

#[test]
fn test_request_which_carried_no_credentials_is_not_retried_without_them() {
    // a GitHub token is only sent to the API: PHP mocks AuthHelper to do so, the real one is used here
    let downloader =
        create_downloader_with_github_domains(create_github_token_io(GITHUB), &[GITHUB]);
    let response = create_response_with_body(403, &[], FORBIDDEN_CLASSIC_TOKEN);

    for (url, expected) in [
        (ACME_ZIPBALL, true),
        (
            BStr::new("https://github.com/acme/sdk/archive/abc.zip"),
            false,
        ),
    ] {
        let (options, authenticated) = downloader.__authenticate_job(url, GITHUB, None).unwrap();
        assert_eq!(expected, has_authorization_header(&options), "{url:?}");
        assert_eq!(
            expected,
            downloader
                .__is_retry_without_auth_needed(url, GITHUB, 0, None, authenticated, &response)
                .unwrap(),
            "{url:?}"
        );
    }
}

#[test]
fn test_request_retried_without_the_token_is_sent_without_credentials() {
    // PHP asserts that a mocked AuthHelper is not asked for credentials, the real one has some here
    let downloader =
        create_downloader_with_github_domains(create_github_token_io(GITHUB), &[GITHUB]);

    let (options, authenticated) = downloader
        .__authenticate_job(
            ACME_ZIPBALL,
            GITHUB,
            Some(create_response_with_body(403, &[], FORBIDDEN_CLASSIC_TOKEN)),
        )
        .unwrap();

    assert!(!has_authorization_header(&options));
    assert!(!authenticated);
}

#[test]
fn test_refused_token_is_forgotten_when_a_redirect_leaves_the_origin() {
    let downloader =
        create_downloader_with_github_domains(std::rc::Rc::new(IOStub::new()), &[GITHUB]);

    for (new_url, expected) in [
        (ACME_ZIPBALL, true),
        (
            BStr::new("https://codeload.github.com/acme/sdk/legacy.zip/abc"),
            false,
        ),
    ] {
        assert_eq!(
            expected,
            downloader
                .__is_auth_failure_kept_on_restart(
                    GITHUB_PACKAGES_JSON,
                    GITHUB,
                    create_response_with_body(403, &[], FORBIDDEN_CLASSIC_TOKEN),
                    new_url
                )
                .unwrap(),
            "{new_url:?}"
        );
    }
}

#[test]
fn test_reason_why_github_refused_the_token_is_reported_when_the_request_fails_without_it_too() {
    let io = std::rc::Rc::new(
        IOStub::new()
            .with_is_interactive(false)
            .with_has_authentication(true),
    );

    let e = create_downloader_with_github_domains(io, &[GITHUB])
        .__is_authenticated_retry_needed(
            ACME_ZIPBALL,
            GITHUB,
            // the refused attempt counts as an auth retry, so the token is not sent again
            1,
            Some(create_response_with_body(
                403,
                &[BStr::new("content-type: application/json")],
                FORBIDDEN_CLASSIC_TOKEN,
            )),
            create_response(404, &[]),
        )
        .unwrap_err();

    assert!(
        e.catch::<TransportException>()
            .unwrap()
            .get_message()
            .contains_str("`acme` forbids access via a personal access token (classic).")
    );
}

/// Answers every request to the server, and closes its connection. Never returns.
async fn serve_requests(
    server: &tokio::net::TcpListener,
    mut respond: impl FnMut(&BStr) -> BString,
) -> std::convert::Infallible {
    loop {
        let (mut client, _) = server.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.contains_str("\r\n\r\n") {
            if client.read_buf(&mut request).await.unwrap() == 0 {
                break;
            }
        }
        // a connection which was opened ahead of a request it then did not get
        if request.is_empty() {
            continue;
        }
        client
            .write_all(&respond(BStr::new(&request)))
            .await
            .unwrap();
    }
}

fn is_authenticated(request: &BStr) -> bool {
    request
        .to_ascii_lowercase()
        .contains_str("\r\nauthorization:")
}

/// Runs a download while the server answers its requests.
async fn download_from(
    server: &tokio::net::TcpListener,
    respond: impl FnMut(&BStr) -> BString,
    downloader: &NativeHttpDownloader,
    origin: &BStr,
    path: &BStr,
) -> Result<Response, anyhow::Error> {
    let url = bformat!("http://{origin}{path}");
    let download = std::pin::pin!(downloader.download(
        origin,
        url.as_bstr(),
        StreamContextOptions::new(),
        None,
    ));
    let serve = std::pin::pin!(serve_requests(server, respond));
    match within_deadline(futures::future::select(download, serve)).await {
        futures::future::Either::Left((result, _)) => result.and_then(std::convert::identity),
        futures::future::Either::Right((never, _)) => match never {},
    }
}

#[tokio::test]
async fn test_refused_token_is_not_sent_again_when_the_request_fails_without_it_too() {
    let (server, _) = create_local_server().await;
    let origin = display_to_bytes(server.local_addr().unwrap());
    let origin = origin.as_bstr();
    let downloader =
        create_downloader_with_github_domains(create_github_token_io(origin), &[origin]);

    let mut authenticated = Vec::new();
    let error = download_from(
        &server,
        |request| {
            authenticated.push(is_authenticated(request));
            if *authenticated.last().unwrap() {
                return bformat!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{FORBIDDEN_CLASSIC_TOKEN}",
                    FORBIDDEN_CLASSIC_TOKEN.len()
                );
            }

            BString::from("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
        },
        &downloader,
        origin,
        BStr::new("/api/v3/repos/acme/sdk/zipball/abc"),
    )
    .await
    .unwrap_err();

    assert_eq!(vec![true, false], authenticated);
    assert!(
        error_message(&error)
            .contains_str("`acme` forbids access via a personal access token (classic)."),
        "{error:?}"
    );
}

#[tokio::test]
async fn test_token_refused_for_an_owner_is_left_out_of_later_requests_for_that_owner() {
    let (server, _) = create_local_server().await;
    let origin = display_to_bytes(server.local_addr().unwrap());
    let origin = origin.as_bstr();
    let downloader =
        create_downloader_with_github_domains(create_github_token_io(origin), &[origin]);

    let mut requests = Vec::new();
    for repo in [
        "acme/public",
        "acme/other-public",
        "acme/private",
        "other/public",
    ] {
        // the token only works for the private repository
        download_from(
            &server,
            |request| {
                let authenticated = is_authenticated(request);
                let private = request.contains_str("/private/");
                let name = BStr::new(request.split_str("/").nth(5).unwrap());
                requests.push(bformat!(
                    "{name}{}",
                    if authenticated { " with token" } else { "" }
                ));
                if authenticated != private && request.contains_str("/acme/") {
                    return BString::from(if private {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                    } else {
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"
                    });
                }

                BString::from("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            },
            &downloader,
            origin,
            bformat!("/api/v3/repos/{repo}/zipball/abc").as_bstr(),
        )
        .await
        .unwrap();
    }

    assert_eq!(
        vec![
            "public with token",
            "public",
            "other-public",
            "private",
            "private with token",
            "public with token",
        ],
        requests
    );
}

#[tokio::test]
async fn test_missing_file_in_a_repository_known_to_be_public_is_not_reported_as_a_refused_token() {
    let (server, _) = create_local_server().await;
    let origin = display_to_bytes(server.local_addr().unwrap());
    let origin = origin.as_bstr();
    let downloader =
        create_downloader_with_github_domains(create_github_token_io(origin), &[origin]);

    let mut requests = Vec::new();
    let mut results = Vec::new();
    for path in ["", "/contents/composer.json?ref=abc"] {
        let result = download_from(
            &server,
            |request| {
                let authenticated = is_authenticated(request);
                requests.push(authenticated);
                BString::from(if authenticated {
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"
                } else if request.contains_str("/contents/") {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"
                })
            },
            &downloader,
            origin,
            bformat!("/api/v3/repos/acme/sdk{path}").as_bstr(),
        )
        .await;
        results.push(match result {
            Ok(_) => 200,
            Err(e) => e.catch::<TransportException>().unwrap().get_code(),
        });
    }

    assert_eq!(vec![true, false, false], requests);
    assert_eq!(vec![200, 404], results);
}

#[tokio::test]
async fn test_retry_waits_for_the_latest_retry_after_of_its_origin() {
    let io = create_buffer_io();
    let downloader = create_downloader(io.clone());
    // another request to example.org was told to come back in 30s, which holds for the next ones too
    let mut retries = [
        schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(30.0), 429).unwrap(),
        schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(0.0001), 429).unwrap(),
        schedule_retry(&downloader, EXAMPLE_ORG, 3, None, 429).unwrap(),
        schedule_retry(&downloader, OTHER_ORG, 0, Some(0.0001), 429).unwrap(),
    ];
    std::thread::sleep(std::time::Duration::from_micros(1000));

    let started: Vec<bool> = retries.iter_mut().map(is_started).collect();

    // retries to example.org must wait for its deadline, whether or not they got a Retry-After
    assert_eq!(
        vec![EXAMPLE_ORG, EXAMPLE_ORG, EXAMPLE_ORG],
        downloader.__get_delayed_job_origins()
    );
    // a retry to another origin must not be held up
    assert_eq!(vec![false, false, false, true], started);

    downloader.__announce_retry_after_waits();
    assert!(
        io.get_output()
            .contains_str("(3 pending), waiting 30s before retrying")
    );
}

#[tokio::test]
async fn test_first_retry_to_a_blocked_origin_is_not_started_straight_away() {
    let downloader = create_downloader_with_stub();
    let _first = schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(30.0), 429);

    // the first retry has no backoff of its own
    let second = schedule_retry(&downloader, EXAMPLE_ORG, 0, None, 429);

    assert_eq!(2, downloader.__get_delayed_job_origins().len());
    assert!(second.is_some());
}

#[tokio::test]
async fn test_retry_after_wait_is_announced_once_per_origin() {
    let io = create_buffer_io();
    let downloader = create_downloader(io.clone());
    let _retries = [
        schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(10.0), 429),
        schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(30.0), 429),
        schedule_retry(&downloader, OTHER_ORG, 0, Some(30.0), 429),
    ];

    downloader.__announce_retry_after_waits();
    downloader.__announce_retry_after_waits();

    assert_eq!(
        bformat!(
            "<warning>example.org is rate limiting requests (2 pending), waiting 30s before retrying</warning>{PHP_EOL}<warning>other.org is rate limiting requests (1 pending), waiting 30s before retrying</warning>{PHP_EOL}"
        ),
        io.get_output()
    );
}

#[test]
#[ignore = "puts a transfer in flight into the job table of CurlDownloader, which the native downloader does not have"]
fn test_retry_after_wait_is_announced_while_requests_to_the_origin_are_still_in_flight() {
    // TODO(async): the native downloader keeps no table of the transfers in flight, so the state
    // this test sets up cannot be expressed.
    todo!()
}

#[tokio::test]
async fn test_retry_after_wait_is_announced_again_once_the_origin_turns_requests_away_anew() {
    let io = create_buffer_io();
    let downloader = create_downloader(io.clone());
    let mut retry = schedule_retry(&downloader, EXAMPLE_ORG, 0, Some(1.0), 503).unwrap();
    downloader.__announce_retry_after_waits();

    // the wait runs out and the retry is started, which ends the episode
    downloader.__let_waits_run_out();
    assert!(is_started(&mut retry));
    downloader.__announce_retry_after_waits();

    let _retry = schedule_retry(&downloader, EXAMPLE_ORG, 1, Some(5.0), 429);
    downloader.__announce_retry_after_waits();

    assert_eq!(
        bformat!(
            "<warning>example.org responded with status code 503 (1 pending), waiting 1s before retrying</warning>{PHP_EOL}<warning>example.org is rate limiting requests (1 pending), waiting 5s before retrying</warning>{PHP_EOL}"
        ),
        io.get_output()
    );
}

#[tokio::test]
async fn test_default_backoff_is_not_announced() {
    let io = create_buffer_io();
    let downloader = create_downloader(io.clone());
    let _retry = schedule_retry(&downloader, EXAMPLE_ORG, 3, None, 429);

    downloader.__announce_retry_after_waits();

    assert_eq!(1, downloader.__get_delayed_job_origins().len());
    assert_eq!("", io.get_output());
}

#[test]
fn test_json_response_is_recognised_with_charset() {
    for (headers, expected) in [
        (vec![BStr::new("Content-Type: application/json")], true),
        (
            vec![BStr::new("Content-Type: application/json; charset=utf-8")],
            true,
        ),
        (
            vec![BStr::new("Content-Type: Application/JSON; charset=UTF-8")],
            true,
        ),
        (vec![BStr::new("Content-Type: text/html")], false),
        (vec![], false),
    ] {
        assert_eq!(
            expected,
            NativeHttpDownloader::__is_json_response(&create_response(429, &headers)),
            "{headers:?}"
        );
    }
}

#[test]
fn test_failure_reports_a_retry_after_which_was_not_waited_out() {
    let message = |headers: &[&BStr]| {
        NativeHttpDownloader::__get_status_failure_message(&create_response(429, headers))
    };

    assert_eq!(
        "HTTP/1.1 429 Status, the server asked to retry in 3600s which is longer than the 60s Composer is willing to wait, try again later",
        message(&[BStr::new("Retry-After: 3600")])
    );

    // an interval which was waited out, or no interval at all, has nothing to add
    assert_eq!(
        "HTTP/1.1 429 Status",
        message(&[BStr::new("Retry-After: 5")])
    );
    assert_eq!("HTTP/1.1 429 Status", message(&[]));
}

#[tokio::test]
async fn test_curl_error_for_a_url_curl_cannot_parse_names_the_requested_url() {
    let downloader = create_downloader_with_stub();
    // the space makes curl reject the URL before any DNS lookup, so no network access happens
    let url = "https://example.invalid/foo bar";

    let error = downloader
        .download(
            BStr::new("example.invalid"),
            BStr::new(url),
            StreamContextOptions::new(),
            None,
        )
        .await
        .unwrap()
        .expect_err("The download of a malformed URL should not succeed");

    let error = error.catch::<TransportException>().unwrap();
    assert!(
        error
            .get_message()
            .contains_str(bformat!("while downloading {url}:")),
        "{error:?}"
    );
}

#[test]
#[ignore = "needs a prevent_ip_access_callable option, and stream context options hold no closures"]
fn test_request_to_a_blocked_ip_is_removed_from_the_transfers_in_flight() {
    // TODO(type-model): StreamContextOptions holds no closures, so a prevent_ip_access_callable
    // can neither be passed nor honored.
    todo!()
}

#[test]
#[ignore = "needs a prevent_ip_access_callable option, and stream context options hold no closures"]
fn test_request_to_a_blocked_ip_is_not_sent() {
    // TODO(type-model): StreamContextOptions holds no closures, so a prevent_ip_access_callable
    // can neither be passed nor honored.
    todo!()
}

#[test]
#[ignore = "needs a prevent_ip_access_callable option, and stream context options hold no closures"]
fn test_exception_from_the_prevent_ip_access_callable_rejects_the_request() {
    // TODO(type-model): StreamContextOptions holds no closures, so a prevent_ip_access_callable
    // can neither be passed nor honored.
    todo!()
}

/// Listens on a local port, and returns the URL of the server with it.
async fn create_local_server() -> (tokio::net::TcpListener, BString) {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = bformat!("http://{}/", display_to_bytes(server.local_addr().unwrap()));
    (server, url)
}

/// Accepts a connection and waits for the request on it: unlike curl, the native client drops a
/// connection which answers before the request is sent.
async fn accept_client(server: &tokio::net::TcpListener) -> tokio::net::TcpStream {
    let (mut client, _) = server.accept().await.unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        assert_ne!(0, client.read_buf(&mut request).await.unwrap());
    }
    client
}

fn max_file_size_options(max_file_size: i64) -> StreamContextOptions {
    let mut options = StreamContextOptions::new();
    options
        .insert("max_file_size", PhpMixed::Int(max_file_size))
        .unwrap();
    options
}

/// Fails the test instead of waiting for a transfer which does not settle.
async fn within_deadline<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(std::time::Duration::from_secs(5), future)
        .await
        .expect("Timed out waiting for the transfer")
}

#[tokio::test]
async fn test_request_exceeding_the_max_file_size_is_rejected_once_and_removed_from_the_transfers_in_flight()
 {
    let (server, url) = create_local_server().await;
    let downloader = create_downloader_with_stub();
    let mut jobs = futures::stream::FuturesUnordered::from_iter([downloader.download(
        BStr::new("localhost"),
        url.as_bstr(),
        max_file_size_options(10),
        None,
    )]);

    let respond = async {
        let mut client = accept_client(&server).await;
        // only part of the body is sent so the transfer stays in flight, with both the announced and the received size over the limit
        let mut response = b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n".to_vec();
        response.extend([b'a'; 500]);
        client.write_all(&response).await.unwrap();
        client
    };
    let (_client, error) = within_deadline(futures::future::join(respond, jobs.next())).await;

    let error = error.unwrap().unwrap().unwrap_err();
    assert!(
        error.is_instanceof::<MaxFileSizeExceededException>(),
        "{error:?}"
    );
    assert!(
        jobs.is_empty(),
        "a rejected request must not keep transferring"
    );
}

#[tokio::test]
async fn test_rejection_which_aborts_another_transfer_does_not_break_the_progress_loop() {
    let (server, url) = create_local_server().await;
    let downloader = create_downloader_with_stub();
    let mut jobs = futures::stream::FuturesUnordered::from_iter((0..2).map(|_| {
        downloader.download(
            BStr::new("localhost"),
            url.as_bstr(),
            max_file_size_options(10),
            None,
        )
    }));

    let respond = async {
        let mut clients = vec![accept_client(&server).await, accept_client(&server).await];
        // both responses are sent at once so both transfers go over the limit in the same tick
        for client in &mut clients {
            client
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n")
                .await
                .unwrap();
        }
        clients
    };
    let reject = async {
        let mut errors = Vec::new();
        while let Some(result) = jobs.next().await {
            errors.push(result.unwrap().unwrap_err());
            // e.g. a failed download aborting the rest of the batch
            jobs.clear();
        }
        errors
    };
    let (_clients, errors) = within_deadline(futures::future::join(respond, reject)).await;

    assert_eq!(1, errors.len());
    assert!(jobs.is_empty());
}

#[test]
#[serial_test::serial]
fn test_stall_timeout_can_be_configured_via_env() {
    struct ClearEnv;
    impl Drop for ClearEnv {
        fn drop(&mut self) {
            Platform::clear_env("COMPOSER_HTTP_STALL_TIMEOUT").unwrap();
        }
    }
    let _clear_env = ClearEnv;

    Platform::put_env("COMPOSER_HTTP_STALL_TIMEOUT", "0").unwrap();
    assert_eq!(0, create_downloader_with_stub().__get_stall_timeout());
    Platform::put_env("COMPOSER_HTTP_STALL_TIMEOUT", "garbage").unwrap();
    assert_eq!(30, create_downloader_with_stub().__get_stall_timeout());
}

#[tokio::test]
async fn test_server_which_never_answers_is_given_up_on_before_the_transfer_timeout() {
    // nothing ever accepts on this socket, but the kernel completes the TCP handshake and buffers the request
    // anyway, so curl sees a server which took the request and never answers
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = display_to_bytes(server.local_addr().unwrap());
    let io = std::rc::Rc::new(BufferIO::new("", VERBOSITY_DEBUG, None).unwrap());
    let mut downloader = create_downloader(io.clone());
    // give up after 1s without data instead of the default 30s, to keep the test short
    downloader.__set_stall_timeout(1);

    let url = bformat!("http://{origin}/packages.json");
    let mut job = std::pin::pin!(downloader.download(
        origin.as_bstr(),
        url.as_bstr(),
        StreamContextOptions::new(),
        None,
    ));

    // the request must be given up on once nothing arrived for the stall timeout, not held for the whole
    // 300s transfer timeout
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline && !io.get_output().contains_str("Retrying (1)") {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(100), job.as_mut()).await;
    }

    let output = io.get_output();
    assert!(
        output.contains_str(bformat!("Retrying (1) {url} due to curl error 28")),
        "{output:?}"
    );
}

#[tokio::test]
async fn test_access_callable_option_which_is_not_a_closure_is_rejected() {
    for option in ["prevent_url_access_callable", "prevent_ip_access_callable"] {
        let mut options = StreamContextOptions::new();
        options
            .insert(option, PhpMixed::string("is_string"))
            .unwrap();

        let e = create_downloader_with_stub()
            .download(
                EXAMPLE_ORG,
                BStr::new("https://example.org/packages.json"),
                options,
                None,
            )
            .await
            .unwrap_err();

        assert_eq!(
            bformat!("The \"{option}\" transport option must be a Closure, got string."),
            e.catch::<InvalidArgumentException>().unwrap().get_message()
        );
    }
}
