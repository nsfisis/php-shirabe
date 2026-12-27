//! ref: composer/tests/Composer/Test/Util/StreamContextFactoryTest.php sha1:8353dd3fab288de21d99f241409b399ced234076
//!
//! `testEnsureThatfixHttpHeaderFieldMovesContentTypeToEndOfOptions` is not ported, since
//! `StreamContextFactory::fix_http_header_field()` does not reorder the headers (see its doc
//! comment).

// These build a stream context and assert proxy/option handling driven by HTTP(S)_PROXY /
// no_proxy environment variables. PHP's setUp/tearDown isolation (which resets the env vars and
// the ProxyManager singleton before/after every test method) is emulated per-test via
// set_up()/tear_down()+TearDown below; since env vars and the ProxyManager singleton are global
// process state, and cargo runs tests in parallel by default (unlike PHPUnit's default serial
// execution), every test here is also tagged `#[serial_test::serial]` to avoid racing other
// serial-tagged tests in this binary that touch the same global state (see
// util/http/proxy_manager_test.rs and http_downloader_test.rs).
use crate::php_worker::{load_composer_php_runtime, lock_php_worker, php_call_static};
use crate::platform_test::CodingAgentEnv;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::composer;
use shirabe::util::http::ProxyManager;
use shirabe::util::{Platform, StreamContextFactory};
use shirabe_php_rpc::RpcValue;
use shirabe_php_shim::{
    PhpMixed, ToPhpString, base64_encode, bformat, error_message, extension_loaded, implode,
    php_regex, preg_is_match, stream_context_get_options, stripos,
};

fn s(value: &BStr) -> PhpMixed {
    PhpMixed::string(value.to_php_string())
}

fn arr(entries: Vec<(&BStr, PhpMixed)>) -> PhpMixed {
    PhpMixed::Array(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_php_string(), v))
            .collect(),
    )
}

fn list(items: Vec<PhpMixed>) -> PhpMixed {
    PhpMixed::List(items)
}

fn map(entries: Vec<(&BStr, PhpMixed)>) -> IndexMap<BString, PhpMixed> {
    entries
        .into_iter()
        .map(|(k, v)| (k.to_php_string(), v))
        .collect()
}

// `PhpMixed`'s `PartialEq` models PHP's `===` (order-sensitive for associative arrays). These
// tests port PHPUnit's `assertEquals`, which compares associative arrays by key/value regardless
// of insertion order (PHP `List`/sequential arrays are still position-sensitive, since reordering
// them changes which value is at which index). This mirrors that PHPUnit semantics for the
// `IndexMap<BString, PhpMixed>` results `stream_context_get_options` returns.
fn php_equals(a: &PhpMixed, b: &PhpMixed) -> bool {
    match (a, b) {
        (PhpMixed::Array(a), PhpMixed::Array(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|bv| php_equals(v, bv)))
        }
        (PhpMixed::List(a), PhpMixed::List(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| php_equals(x, y))
        }
        _ => a == b,
    }
}

#[track_caller]
fn assert_options_eq(expected: &IndexMap<BString, PhpMixed>, actual: &IndexMap<BString, PhpMixed>) {
    let matches = expected.len() == actual.len()
        && expected
            .iter()
            .all(|(k, v)| actual.get(k).is_some_and(|av| php_equals(v, av)));
    assert!(
        matches,
        "options mismatch (order-insensitive):\n  expected: {:?}\n  actual:   {:?}",
        expected, actual
    );
}

fn set_up() {
    shirabe::php_worker::install();
    Platform::clear_env("HTTP_PROXY").unwrap();
    Platform::clear_env("http_proxy").unwrap();
    Platform::clear_env("HTTPS_PROXY").unwrap();
    Platform::clear_env("https_proxy").unwrap();
    Platform::clear_env("NO_PROXY").unwrap();
    Platform::clear_env("no_proxy").unwrap();
    ProxyManager::reset();
    composer::set_running_command(None).unwrap();
    composer::set_running_operation(None).unwrap();
}

fn tear_down() {
    Platform::clear_env("HTTP_PROXY").unwrap();
    Platform::clear_env("http_proxy").unwrap();
    Platform::clear_env("HTTPS_PROXY").unwrap();
    Platform::clear_env("https_proxy").unwrap();
    Platform::clear_env("NO_PROXY").unwrap();
    Platform::clear_env("no_proxy").unwrap();
    ProxyManager::reset();
    composer::set_running_command(None).unwrap();
    composer::set_running_operation(None).unwrap();
}

struct TearDown {
    _coding_agent_env: CodingAgentEnv,
}

impl TearDown {
    fn new() -> Self {
        Self {
            _coding_agent_env: CodingAgentEnv::clear(),
        }
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down();
    }
}

// TODO(type-model): PHP's dataGetContext second data set passes a `notification` closure in both
// the default and expected params; PhpMixed has no closure variant, so that data set (and thus
// the all-or-nothing testGetContext, which a data provider test cannot partially skip) cannot be
// expressed.
#[test]
#[serial_test::serial]
#[ignore = "dataGetContext passes a notification closure in params; PhpMixed cannot represent a PHP closure, so the data set is unportable"]
fn test_get_context() {
    let _tear_down = TearDown::new();
    set_up();
    // TODO(type-model): dataGetContext's second data set passes a `notification` closure in
    // params; PhpMixed cannot represent a PHP closure, so that data set (and thus the
    // all-or-nothing testGetContext, which a data provider test cannot partially skip) is
    // unportable.
    todo!()
}

#[test]
#[serial_test::serial]
fn test_http_proxy() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env(
        "http_proxy",
        "http://username:p%40ssword@proxyserver.net:3128/",
    )
    .unwrap();
    Platform::put_env("HTTP_PROXY", "http://proxyserver/").unwrap();

    let default_options = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("method"), s(BStr::new("GET"))),
            (BStr::new("header"), s(BStr::new("User-Agent: foo"))),
        ]),
    )]);
    let context = StreamContextFactory::get_context(
        "http://example.org",
        default_options.try_into().unwrap(),
        IndexMap::new(),
    )
    .unwrap()
    .unwrap();
    let options = stream_context_get_options(&context);

    let expected = map(vec![(
        BStr::new("http"),
        arr(vec![
            (
                BStr::new("proxy"),
                s(BStr::new("tcp://proxyserver.net:3128")),
            ),
            (BStr::new("request_fulluri"), PhpMixed::Bool(true)),
            (BStr::new("method"), s(BStr::new("GET"))),
            (
                BStr::new("header"),
                list(vec![
                    s(BStr::new("User-Agent: foo")),
                    s(bformat!(
                        "Proxy-Authorization: Basic {}",
                        base64_encode("username:p@ssword")
                    )
                    .as_bstr()),
                ]),
            ),
            (BStr::new("max_redirects"), PhpMixed::Int(20)),
            (BStr::new("follow_location"), PhpMixed::Int(1)),
        ]),
    )]);
    assert_options_eq(&expected, &options);
}

#[test]
#[serial_test::serial]
fn test_http_proxy_with_no_proxy() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env(
        "http_proxy",
        "http://username:password@proxyserver.net:3128/",
    )
    .unwrap();
    Platform::put_env("no_proxy", "foo,example.org").unwrap();

    let default_options = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("method"), s(BStr::new("GET"))),
            (BStr::new("header"), s(BStr::new("User-Agent: foo"))),
        ]),
    )]);
    let context = StreamContextFactory::get_context(
        "http://example.org",
        default_options.try_into().unwrap(),
        IndexMap::new(),
    )
    .unwrap()
    .unwrap();
    let options = stream_context_get_options(&context);

    let expected = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("method"), s(BStr::new("GET"))),
            (BStr::new("max_redirects"), PhpMixed::Int(20)),
            (BStr::new("follow_location"), PhpMixed::Int(1)),
            (
                BStr::new("header"),
                list(vec![s(BStr::new("User-Agent: foo"))]),
            ),
        ]),
    )]);
    assert_options_eq(&expected, &options);
}

#[test]
#[serial_test::serial]
fn test_http_proxy_with_no_proxy_wildcard() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env(
        "http_proxy",
        "http://username:password@proxyserver.net:3128/",
    )
    .unwrap();
    Platform::put_env("no_proxy", "*").unwrap();

    let default_options = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("method"), s(BStr::new("GET"))),
            (BStr::new("header"), s(BStr::new("User-Agent: foo"))),
        ]),
    )]);
    let context = StreamContextFactory::get_context(
        "http://example.org",
        default_options.try_into().unwrap(),
        IndexMap::new(),
    )
    .unwrap()
    .unwrap();
    let options = stream_context_get_options(&context);

    let expected = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("method"), s(BStr::new("GET"))),
            (BStr::new("max_redirects"), PhpMixed::Int(20)),
            (BStr::new("follow_location"), PhpMixed::Int(1)),
            (
                BStr::new("header"),
                list(vec![s(BStr::new("User-Agent: foo"))]),
            ),
        ]),
    )]);
    assert_options_eq(&expected, &options);
}

#[test]
#[serial_test::serial]
fn test_options_are_preserved() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env(
        "http_proxy",
        "http://username:password@proxyserver.net:3128/",
    )
    .unwrap();

    let default_options = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("method"), s(BStr::new("GET"))),
            (
                BStr::new("header"),
                list(vec![
                    s(BStr::new("User-Agent: foo")),
                    s(BStr::new("X-Foo: bar")),
                ]),
            ),
            (BStr::new("request_fulluri"), PhpMixed::Bool(false)),
        ]),
    )]);
    let context = StreamContextFactory::get_context(
        "http://example.org",
        default_options.try_into().unwrap(),
        IndexMap::new(),
    )
    .unwrap()
    .unwrap();
    let options = stream_context_get_options(&context);

    let expected = map(vec![(
        BStr::new("http"),
        arr(vec![
            (
                BStr::new("proxy"),
                s(BStr::new("tcp://proxyserver.net:3128")),
            ),
            (BStr::new("request_fulluri"), PhpMixed::Bool(false)),
            (BStr::new("method"), s(BStr::new("GET"))),
            (
                BStr::new("header"),
                list(vec![
                    s(BStr::new("User-Agent: foo")),
                    s(BStr::new("X-Foo: bar")),
                    s(bformat!(
                        "Proxy-Authorization: Basic {}",
                        base64_encode("username:password")
                    )
                    .as_bstr()),
                ]),
            ),
            (BStr::new("max_redirects"), PhpMixed::Int(20)),
            (BStr::new("follow_location"), PhpMixed::Int(1)),
        ]),
    )]);
    assert_options_eq(&expected, &options);
}

#[test]
#[serial_test::serial]
fn test_http_proxy_without_port() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env("https_proxy", "http://username:password@proxyserver.net").unwrap();

    let default_options = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("method"), s(BStr::new("GET"))),
            (BStr::new("header"), s(BStr::new("User-Agent: foo"))),
        ]),
    )]);
    let context = StreamContextFactory::get_context(
        "https://example.org",
        default_options.try_into().unwrap(),
        IndexMap::new(),
    )
    .unwrap()
    .unwrap();
    let options = stream_context_get_options(&context);

    let expected = map(vec![(
        BStr::new("http"),
        arr(vec![
            (BStr::new("proxy"), s(BStr::new("tcp://proxyserver.net:80"))),
            (BStr::new("method"), s(BStr::new("GET"))),
            (
                BStr::new("header"),
                list(vec![
                    s(BStr::new("User-Agent: foo")),
                    s(bformat!(
                        "Proxy-Authorization: Basic {}",
                        base64_encode("username:password")
                    )
                    .as_bstr()),
                ]),
            ),
            (BStr::new("max_redirects"), PhpMixed::Int(20)),
            (BStr::new("follow_location"), PhpMixed::Int(1)),
        ]),
    )]);
    assert_options_eq(&expected, &options);
}

#[test]
#[serial_test::serial]
fn test_https_proxy_override() {
    let _tear_down = TearDown::new();
    set_up();
    if !extension_loaded("openssl") {
        // markTestSkipped('Requires openssl')
        return;
    }

    Platform::put_env("http_proxy", "http://username:password@proxyserver.net").unwrap();
    Platform::put_env("https_proxy", "https://woopproxy.net").unwrap();

    // Pointless test replaced by ProxyHelperTest.php
    // expectException('Composer\Downloader\TransportException')
    let result = StreamContextFactory::get_context(
        "https://example.org",
        (map(vec![(
            BStr::new("http"),
            arr(vec![
                (BStr::new("method"), s(BStr::new("GET"))),
                (BStr::new("header"), s(BStr::new("User-Agent: foo"))),
            ]),
        )]))
        .try_into()
        .unwrap(),
        IndexMap::new(),
    );
    assert!(result.unwrap().is_err());
}

#[test]
#[serial_test::serial]
fn test_ssl_proxy() {
    let _tear_down = TearDown::new();
    for (expected, proxy) in [
        (BStr::new("ssl://proxyserver:443"), "https://proxyserver/"),
        (
            BStr::new("ssl://proxyserver:8443"),
            "https://proxyserver:8443",
        ),
    ] {
        set_up();
        Platform::put_env("http_proxy", proxy).unwrap();

        if extension_loaded("openssl") {
            let context = StreamContextFactory::get_context(
                "http://example.org",
                (map(vec![(
                    BStr::new("http"),
                    arr(vec![(BStr::new("header"), s(BStr::new("User-Agent: foo")))]),
                )]))
                .try_into()
                .unwrap(),
                IndexMap::new(),
            )
            .unwrap()
            .unwrap();
            let options = stream_context_get_options(&context);

            let expected_options = map(vec![(
                BStr::new("http"),
                arr(vec![
                    (BStr::new("proxy"), s(expected)),
                    (BStr::new("request_fulluri"), PhpMixed::Bool(true)),
                    (BStr::new("max_redirects"), PhpMixed::Int(20)),
                    (BStr::new("follow_location"), PhpMixed::Int(1)),
                    (
                        BStr::new("header"),
                        list(vec![s(BStr::new("User-Agent: foo"))]),
                    ),
                ]),
            )]);
            assert_options_eq(&expected_options, &options);
        } else {
            // The catch in PHP asserts the exception is a TransportException; the return type
            // here already guarantees that.
            assert!(
                StreamContextFactory::get_context(
                    "http://example.org",
                    shirabe::util::StreamContextOptions::new(),
                    IndexMap::new(),
                )
                .unwrap()
                .is_err()
            );
        }
    }
}

#[test]
#[serial_test::serial]
fn test_init_options_does_include_proxy_auth_headers() {
    shirabe::php_worker::install();
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env(
        "https_proxy",
        "http://username:password@proxyserver.net:3128/",
    )
    .unwrap();

    let options: IndexMap<BString, PhpMixed> = IndexMap::new();
    let options = StreamContextFactory::init_options(
        "https://example.org",
        options.try_into().unwrap(),
        false,
    )
    .unwrap()
    .unwrap()
    .into_array();
    let header_list: Vec<BString> = options
        .get(B("http"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(B("header")))
        .and_then(|v| v.as_list())
        .unwrap()
        .iter()
        .filter_map(|item| item.as_string().map(BString::from))
        .collect();
    let headers = implode(" ", &header_list);

    assert!(stripos(&headers, "Proxy-Authorization").is_some());
}

#[test]
#[serial_test::serial]
fn test_init_options_for_curl_does_not_include_proxy_auth_headers() {
    shirabe::php_worker::install();
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env(
        "http_proxy",
        "http://username:password@proxyserver.net:3128/",
    )
    .unwrap();

    let options: IndexMap<BString, PhpMixed> = IndexMap::new();
    let options = StreamContextFactory::init_options(
        "https://example.org",
        options.try_into().unwrap(),
        true,
    )
    .unwrap()
    .unwrap()
    .into_array();
    let header_list: Vec<BString> = options
        .get(B("http"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.get(B("header")))
        .and_then(|v| v.as_list())
        .unwrap()
        .iter()
        .filter_map(|item| item.as_string().map(BString::from))
        .collect();
    let headers = implode(" ", &header_list);

    assert!(stripos(&headers, "Proxy-Authorization").is_none());
}

// Not in Composer's test suite: the header handling of initOptions() and fixHttpHeaderField() for
// values PHP converts or rejects.
#[test]
#[serial_test::serial]
fn test_init_options_finds_the_user_agent_in_a_keyed_header_array() {
    let _tear_down = TearDown::new();
    set_up();

    let options = map(vec![(
        BStr::new("http"),
        arr(vec![(
            BStr::new("header"),
            arr(vec![(BStr::new("ua"), s(BStr::new("User-Agent: foo")))]),
        )]),
    )]);
    let options = StreamContextFactory::init_options(
        "https://example.org",
        options.try_into().unwrap(),
        true,
    )
    .unwrap()
    .unwrap()
    .into_array();

    assert_eq!(
        Some(&arr(vec![(
            BStr::new("ua"),
            s(BStr::new("User-Agent: foo"))
        )])),
        options
            .get(B("http"))
            .and_then(|http| http.get(B("header")))
    );
}

#[test]
#[serial_test::serial]
fn test_init_options_rejects_a_scalar_header() {
    let _tear_down = TearDown::new();
    set_up();

    let options = map(vec![(
        BStr::new("http"),
        arr(vec![(BStr::new("header"), PhpMixed::Int(1))]),
    )]);
    let error = StreamContextFactory::init_options(
        "https://example.org",
        options.try_into().unwrap(),
        true,
    )
    .unwrap_err();

    assert!(
        error_message(&error)
            .contains_str("implode(): Argument #2 ($array) must be of type ?array, int given")
    );
}

#[test]
#[serial_test::serial]
fn test_get_context_rejects_a_header_line_that_is_not_a_string() {
    let _tear_down = TearDown::new();
    set_up();

    let options = map(vec![(
        BStr::new("http"),
        arr(vec![(
            BStr::new("header"),
            list(vec![s(BStr::new("X-Foo: bar")), PhpMixed::Int(1)]),
        )]),
    )]);
    let error = StreamContextFactory::get_context(
        "http://example.org",
        options.try_into().unwrap(),
        IndexMap::new(),
    )
    .unwrap_err();

    assert!(
        error_message(&error)
            .contains_str("stripos(): Argument #1 ($haystack) must be of type string, int given")
    );
}

// Not in Composer's test suite: getTlsDefaults() rejects ssl options PHP's functions do not
// accept, instead of leaving them out.
#[test]
fn test_get_tls_defaults_rejects_a_cafile_that_is_not_a_string() {
    let options = map(vec![(
        BStr::new("ssl"),
        arr(vec![(BStr::new("cafile"), PhpMixed::Int(1))]),
    )]);
    let error = StreamContextFactory::get_tls_defaults(
        &shirabe::util::StreamContextOptions::try_from(options.clone()).unwrap(),
        (),
    )
    .unwrap_err();

    assert!(error_message(&error).contains_str(
        "Composer\\Util\\Filesystem::isReadable(): Argument #1 ($path) must be of type string, int given"
    ));
}

#[test]
#[serial_test::serial]
fn test_user_agent_includes_running_command() {
    let _tear_down = TearDown::new();
    set_up();
    composer::set_running_command(Some(BString::from("install"))).unwrap();

    let options = init_options();

    assert!(preg_is_match(
        php_regex!(r"{User-Agent: Composer/\S.*; cmd:install\)}"),
        get_user_agent(&options)
    ));
}

#[test]
#[serial_test::serial]
fn test_user_agent_omits_command_when_not_set() {
    let _tear_down = TearDown::new();
    set_up();
    composer::set_running_command(None).unwrap();

    let options = init_options();

    assert!(!get_user_agent(&options).contains_str("cmd:"));
}

#[test]
#[serial_test::serial]
fn test_user_agent_sanitizes_running_command() {
    let _tear_down = TearDown::new();
    set_up();
    composer::set_running_command(Some(BString::from("foo bar\r\nInjected: header"))).unwrap();

    let options = init_options();
    let user_agent = get_user_agent(&options);

    assert!(!user_agent.contains_str("\r"));
    assert!(!user_agent.contains_str("\n"));
    assert!(user_agent.contains_str("; cmd:foobarInjected:header)"));
}

#[test]
#[serial_test::serial]
fn test_user_agent_appends_running_operation() {
    let _tear_down = TearDown::new();
    set_up();
    composer::set_running_command(Some(BString::from("require"))).unwrap();
    composer::set_running_operation(Some(BString::from("update"))).unwrap();

    let options = init_options();

    assert!(get_user_agent(&options).contains_str("; cmd:require,update)"));
}

#[test]
#[serial_test::serial]
fn test_user_agent_omits_running_operation_when_same_as_command() {
    let _tear_down = TearDown::new();
    set_up();
    composer::set_running_command(Some(BString::from("install"))).unwrap();
    composer::set_running_operation(Some(BString::from("install"))).unwrap();

    let options = init_options();

    assert!(get_user_agent(&options).contains_str("; cmd:install)"));
    assert!(!get_user_agent(&options).contains_str("install,install"));
}

#[test]
#[serial_test::serial]
fn test_user_agent_uses_running_operation_when_no_command() {
    let _tear_down = TearDown::new();
    set_up();
    composer::set_running_operation(Some(BString::from("update"))).unwrap();

    let options = init_options();

    assert!(get_user_agent(&options).contains_str("; cmd:update)"));
}

#[test]
#[serial_test::serial]
fn test_user_agent_includes_agent_flag_when_run_by_a_coding_agent() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env("CLAUDECODE", "1").unwrap();

    let options = init_options();

    assert!(preg_is_match(
        php_regex!(r"{; agent:claude-code[;)]}"),
        get_user_agent(&options)
    ));
}

#[test]
#[serial_test::serial]
fn test_user_agent_includes_unknown_agent_when_agent_cannot_be_identified() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env("AI_AGENT", "1").unwrap();

    let options = init_options();

    assert!(preg_is_match(
        php_regex!(r"{; agent:unknown[;)]}"),
        get_user_agent(&options)
    ));
}

#[test]
#[serial_test::serial]
fn test_user_agent_includes_sanitized_unknown_agent_name() {
    let _tear_down = TearDown::new();
    set_up();
    Platform::put_env("AI_AGENT", "Some-Agent/1.0; (evil)").unwrap();

    let options = init_options();

    assert!(preg_is_match(
        php_regex!(r"{; agent:some-agent[;)]}"),
        get_user_agent(&options)
    ));
}

#[test]
#[serial_test::serial]
fn test_user_agent_omits_agent_flag_when_run_by_a_human() {
    let _tear_down = TearDown::new();
    set_up();

    let options = init_options();

    assert!(!get_user_agent(&options).contains_str("; agent"));
}

fn init_options() -> IndexMap<BString, PhpMixed> {
    StreamContextFactory::init_options(
        "https://example.org",
        IndexMap::new().try_into().unwrap(),
        false,
    )
    .unwrap()
    .unwrap()
    .into_array()
}

fn get_user_agent(options: &IndexMap<BString, PhpMixed>) -> BString {
    let headers = options[B("http")].as_array().unwrap()[B("header")]
        .as_list()
        .unwrap();
    for header in headers {
        let header = header.as_string().unwrap();
        if stripos(header, "User-Agent:") == Some(0) {
            return BString::from(header);
        }
    }

    panic!("No User-Agent header was built");
}

// The requests that PHP code makes in the worker report the command and operation set here.
#[test]
#[serial_test::serial]
fn running_command_and_operation_reach_the_php_worker() {
    let _worker = lock_php_worker();
    let _tear_down = TearDown::new();
    set_up();
    let get = |getter: &BStr| php_call_static(r"Composer\Composer", getter, vec![]);

    // whether the runtime is already loaded into the worker depends on the tests that ran before
    composer::set_running_command(Some(BString::from("require"))).unwrap();
    composer::set_running_operation(Some(BString::from("update"))).unwrap();
    load_composer_php_runtime();
    assert_eq!(
        RpcValue::string("require"),
        get(BStr::new("getRunningCommand"))
    );
    assert_eq!(
        RpcValue::string("update"),
        get(BStr::new("getRunningOperation"))
    );

    composer::set_running_command(Some(BString::from("install"))).unwrap();
    assert_eq!(
        RpcValue::string("install"),
        get(BStr::new("getRunningCommand"))
    );
    assert_eq!(RpcValue::Null, get(BStr::new("getRunningOperation")));
}
