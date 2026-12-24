//! ref: composer/tests/Composer/Test/Util/Http/CurlDownloaderTest.php sha1:9088400cf3ee09103c0aae06953ac5e5f5e13c96
//!
//! These tests run against `NativeHttpDownloader`, the counterpart of `CurlDownloader`. A job is a
//! future there: polling the futures stands for `tick()` and `restartDueJobs()`, a future that
//! finished waiting stands for a job in `$jobs`, and dropping one stands for `abortRequest()`.

use crate::config_stub::ConfigStubBuilder;
use crate::io_stub::IOStub;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::downloader::TransportException;
use shirabe::io::{BufferIO, IOInterface};
use shirabe::util::http::{NativeHttpDownloader, Response};
use shirabe::util::{HttpOptions, StoreAuth, StreamContextOptions};
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PHP_EOL, PhpMixed, bformat, display_to_bytes, php_str,
    time,
};
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

/// A retry which waits for its delay.
struct Retry<'a>(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>>);

fn create_response(status_code: i64, headers: &[&BStr]) -> Response {
    let mut lines = vec![bformat!("HTTP/1.1 {status_code} Status")];
    lines.extend(headers.iter().map(|header| BString::from(*header)));

    Response::new(
        BString::from("https://example.org/packages.json"),
        Some(status_code),
        lines,
        Some(vec![]),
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
    let config = ConfigStubBuilder::new()
        .with("github-domains", PhpMixed::Array(IndexMap::new()))
        .with("gitlab-domains", PhpMixed::Array(IndexMap::new()))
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
            &create_response(429, &[BStr::new("Retry-After: 5")]),
        )
    );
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
