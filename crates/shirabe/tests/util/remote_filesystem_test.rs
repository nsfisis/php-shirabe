//! ref: composer/tests/Composer/Test/Util/RemoteFilesystemTest.php sha1:630624757f745ec3ff1f459a2889d649511cebf2
//!
//! `RemoteFilesystem` lives in the PHP worker, so the mocks of the upstream tests are built there as
//! subclasses, and the bodies of the tests run there too.

use crate::php_worker::{load_composer_php_runtime, lock_php_worker, php_eval};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_rpc::{FromRpcValue as _, RpcValue};
use shirabe_php_shim::{
    PhpMixed, STREAM_NOTIFY_FAILURE, STREAM_NOTIFY_FILE_SIZE_IS, STREAM_NOTIFY_PROGRESS, bformat,
    parse_url, path_to_bytes, php_str, strpos, var_export, var_export_str,
};

/// PHP code which sets `$io` and `$config` to the mocks of `getRemoteFilesystemWithMockedMethods`.
const MOCK_IO_AND_CONFIG: &BStr = php_str(
    br#"
$io = new class implements \Composer\IO\IOInterface {
    use \Psr\Log\LoggerTrait;
    public $calls = [];
    public $returns = [];
    private function call($method) {
        $this->calls[$method] = ($this->calls[$method] ?? 0) + 1;

        return $this->returns[$method] ?? null;
    }
    public function log($level, $message, array $context = array()) {}
    public function isInteractive() {}
    public function isVerbose() {}
    public function isVeryVerbose() {}
    public function isDebug() {}
    public function isDecorated() {}
    public function write($messages, bool $newline = true, int $verbosity = self::NORMAL) {}
    public function writeError($messages, bool $newline = true, int $verbosity = self::NORMAL) {}
    public function writeRaw($messages, bool $newline = true, int $verbosity = self::NORMAL) {}
    public function writeErrorRaw($messages, bool $newline = true, int $verbosity = self::NORMAL) {}
    public function overwrite($messages, bool $newline = true, ?int $size = null, int $verbosity = self::NORMAL) {}
    public function overwriteError($messages, bool $newline = true, ?int $size = null, int $verbosity = self::NORMAL) { $this->call(__FUNCTION__); }
    public function ask(string $question, $default = null) {}
    public function askConfirmation(string $question, bool $default = true) {}
    public function askAndValidate(string $question, callable $validator, ?int $attempts = null, $default = null) {}
    public function askAndHideAnswer(string $question) {}
    public function select(string $question, array $choices, $default, $attempts = false, string $errorMessage = 'Value "%s" is invalid', bool $multiselect = false) {}
    public function getAuthentications() {}
    public function hasAuthentication(string $repositoryName) { return $this->call(__FUNCTION__); }
    public function getAuthentication(string $repositoryName) { return $this->call(__FUNCTION__); }
    public function setAuthentication(string $repositoryName, string $username, ?string $password = null) {}
    public function loadConfiguration(\Composer\Config $config) {}
};
$config = new class extends \Composer\Config {
    public function __construct() {}
    public function get(string $key, int $flags = 0) {
        return $key === 'github-domains' || $key === 'gitlab-domains' ? [] : null;
    }
    public function getAuthConfigSource(): \Composer\Config\ConfigSourceInterface {
        return new class implements \Composer\Config\ConfigSourceInterface {
            public function addRepository(string $name, $config, bool $append = true): void {}
            public function insertRepository(string $name, $config, string $referenceName, int $offset = 0): void {}
            public function setRepositoryUrl(string $name, string $url): void {}
            public function removeRepository(string $name): void {}
            public function addConfigSetting(string $name, $value): void {}
            public function removeConfigSetting(string $name): void {}
            public function addProperty(string $name, $value): void {}
            public function removeProperty(string $name): void {}
            public function addLink(string $type, string $name, string $value): void {}
            public function removeLink(string $type, string $name): void {}
            public function getName(): string { return ''; }
        };
    }
    public function prohibitUrlByConfig(string $url, ?\Composer\IO\IOInterface $io = null, array $repoOptions = []): void {}
};
"#,
);

/// Runs PHP code after `MOCK_IO_AND_CONFIG`, and returns its `return` value.
fn eval(code: impl AsRef<[u8]>) -> RpcValue {
    let _worker = lock_php_worker();
    load_composer_php_runtime();
    php_eval(bformat!("{MOCK_IO_AND_CONFIG}{}", BStr::new(&code)))
}

/// Like `eval()`, for code which is expected to throw a TransportException. Returns its message and
/// the value of `$calls`.
fn eval_transport_exception(code: impl AsRef<[u8]>) -> (BString, i64) {
    let result = eval(bformat!(
        r#"
        $calls = 0;
        try {{
            {}
        }} catch (\Composer\Downloader\TransportException $e) {{
            return [$e->getMessage(), $calls];
        }}

        return null;
        "#,
        BStr::new(&code)
    ));
    match result {
        RpcValue::List(result) => match &result[..] {
            [RpcValue::String(message), RpcValue::Int(calls)] => (message.clone(), *calls),
            _ => panic!("unexpected result {result:?}"),
        },
        _ => panic!("expected a TransportException, got {result:?}"),
    }
}

/// The path of the upstream test, which the tests read as `__FILE__`.
fn upstream_test_file() -> BString {
    BString::from(path_to_bytes(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../composer/tests/Composer/Test/Util/RemoteFilesystemTest.php")
            .canonicalize()
            .unwrap(),
    ))
}

/// ref: RemoteFilesystemTest::callGetOptionsForUrl
///
/// `io_returns` holds the return value of every method of the IO mock which has to be called exactly
/// once.
fn call_get_options_for_url(
    io_returns: IndexMap<BString, PhpMixed>,
    origin_url: &BStr,
    additional_options: IndexMap<BString, PhpMixed>,
    options: IndexMap<BString, PhpMixed>,
    file_url: &BStr,
) -> IndexMap<BString, PhpMixed> {
    let result = eval(bformat!(
        r#"
        $io->returns = {};
        $fs = new \Composer\Util\RemoteFilesystem($io, $config, {});
        (new ReflectionProperty($fs, 'fileUrl'))->setValue($fs, {});
        $options = (new ReflectionMethod($fs, 'getOptionsForUrl'))->invokeArgs($fs, [{}, {}]);
        foreach ($io->returns as $method => $_) {{
            if (($io->calls[$method] ?? 0) !== 1) {{
                throw new \LogicException($method.' was not called exactly once');
            }}
        }}

        return $options;
        "#,
        var_export(&PhpMixed::Array(io_returns), true),
        var_export(&PhpMixed::Array(options), true),
        var_export_str(file_url, true),
        var_export_str(origin_url, true),
        var_export(&PhpMixed::Array(additional_options), true),
    ));
    match PhpMixed::from_rpc_value(&result).unwrap() {
        PhpMixed::Array(options) => options,
        options => panic!("unexpected options {options:?}"),
    }
}

/// The return values of an IO mock which has the given credentials.
fn authentication(username: PhpMixed, password: PhpMixed) -> IndexMap<BString, PhpMixed> {
    IndexMap::from([
        ("hasAuthentication".into(), PhpMixed::Bool(true)),
        (
            "getAuthentication".into(),
            PhpMixed::Array(IndexMap::from([
                ("username".into(), username),
                ("password".into(), password),
            ])),
        ),
    ])
}

fn http_header_list(res: &IndexMap<BString, PhpMixed>) -> Option<Vec<BString>> {
    res.get(B("http"))
        .and_then(|v| v.as_array())
        .and_then(|http| http.get(B("header")))
        .and_then(|v| v.as_list())
        .map(|list| {
            list.iter()
                .map(|v| BString::from(v.as_string().unwrap_or_default()))
                .collect()
        })
}

#[test]
fn test_get_options_for_url() {
    let io = IndexMap::from([("hasAuthentication".into(), PhpMixed::Bool(false))]);

    let res = call_get_options_for_url(
        io,
        BStr::new("http://example.org"),
        IndexMap::new(),
        IndexMap::new(),
        BStr::new(""),
    );

    assert!(
        http_header_list(&res).is_some(),
        "getOptions must return an array with headers"
    );
}

#[test]
fn test_get_options_for_url_with_authorization() {
    let io = authentication(PhpMixed::string("login"), PhpMixed::string("password"));

    let options = call_get_options_for_url(
        io,
        BStr::new("http://example.org"),
        IndexMap::new(),
        IndexMap::new(),
        BStr::new(""),
    );

    let mut found = false;
    for header in http_header_list(&options).unwrap_or_default() {
        if strpos(&header, "Authorization: Basic") == Some(0) {
            found = true;
        }
    }
    assert!(found, "getOptions must have an Authorization header");
}

#[test]
fn test_get_options_for_url_with_stream_options() {
    let io = authentication(PhpMixed::Null, PhpMixed::Null);

    let mut ssl: IndexMap<BString, PhpMixed> = IndexMap::new();
    ssl.insert("allow_self_signed".into(), PhpMixed::Bool(true));
    let mut stream_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    stream_options.insert("ssl".into(), PhpMixed::Array(ssl));

    let res = call_get_options_for_url(
        io,
        BStr::new("https://example.org"),
        IndexMap::new(),
        stream_options,
        BStr::new(""),
    );

    let allow_self_signed = res
        .get(B("ssl"))
        .and_then(|v| v.as_array())
        .and_then(|ssl| ssl.get(B("allow_self_signed")))
        .and_then(|v| v.as_bool());
    assert_eq!(
        allow_self_signed,
        Some(true),
        "getOptions must return an array with a allow_self_signed set to true"
    );
}

#[test]
fn test_get_options_for_url_with_call_options_keeps_header() {
    let io = authentication(PhpMixed::Null, PhpMixed::Null);

    let mut http: IndexMap<BString, PhpMixed> = IndexMap::new();
    http.insert("header".into(), PhpMixed::string(BString::from("Foo: bar")));
    let mut additional_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    additional_options.insert("http".into(), PhpMixed::Array(http));

    let res = call_get_options_for_url(
        io,
        BStr::new("https://example.org"),
        additional_options,
        IndexMap::new(),
        BStr::new(""),
    );

    let headers = http_header_list(&res);
    assert!(
        headers.is_some(),
        "getOptions must return an array with a http.header key"
    );
    let headers = headers.unwrap();

    let found = headers.iter().any(|header| header == "Foo: bar");
    assert!(found, "getOptions must have a Foo: bar header");
    assert!(headers.len() > 1);
}

/// ref: RemoteFilesystemTest::callCallbackGet, on `$fs`.
fn call_callback_get(
    notification_code: i64,
    message: &BStr,
    message_code: i64,
    bytes_transferred: i64,
    bytes_max: i64,
) -> BString {
    bformat!(
        "(new ReflectionMethod($fs, 'callbackGet'))->invoke($fs, {notification_code}, 0, {}, {message_code}, {bytes_transferred}, {bytes_max});",
        var_export_str(message, true)
    )
}

#[test]
fn test_callback_get_file_size() {
    let result = eval(bformat!(
        r#"
        $fs = new \Composer\Util\RemoteFilesystem($io, $config);
        {}

        return (new ReflectionProperty($fs, 'bytesMax'))->getValue($fs);
        "#,
        call_callback_get(STREAM_NOTIFY_FILE_SIZE_IS, BStr::new(""), 0, 0, 20)
    ));
    assert_eq!(RpcValue::Int(20), result);
}

#[test]
fn test_callback_get_notify_progress() {
    let result = eval(bformat!(
        r#"
        $fs = new \Composer\Util\RemoteFilesystem($io, $config);
        (new ReflectionProperty($fs, 'bytesMax'))->setValue($fs, 20);
        (new ReflectionProperty($fs, 'progress'))->setValue($fs, true);
        {}

        return [
            (new ReflectionProperty($fs, 'lastProgress'))->getValue($fs),
            $io->calls['overwriteError'] ?? 0,
        ];
        "#,
        call_callback_get(STREAM_NOTIFY_PROGRESS, BStr::new(""), 0, 10, 20)
    ));
    assert_eq!(
        RpcValue::List(vec![RpcValue::Int(50), RpcValue::Int(1)]),
        result
    );
}

#[test]
fn test_callback_get_passes_through404() {
    eval(bformat!(
        r#"
        $fs = new \Composer\Util\RemoteFilesystem($io, $config);
        {}
        "#,
        call_callback_get(
            STREAM_NOTIFY_FAILURE,
            BStr::new("HTTP/1.1 404 Not Found"),
            404,
            0,
            0
        )
    ));
}

#[test]
fn test_get_contents() {
    let result = eval(bformat!(
        r#"
        $fs = new \Composer\Util\RemoteFilesystem($io, $config);

        return (string) $fs->getContents('http://example.org', 'file://'.{});
        "#,
        var_export_str(upstream_test_file(), true)
    ));
    let RpcValue::String(contents) = result else {
        panic!("unexpected contents {result:?}");
    };
    assert!(contents.contains_str("testGetContents"));
}

#[test]
fn test_copy() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    let result = eval(bformat!(
        r#"
        $fs = new \Composer\Util\RemoteFilesystem($io, $config);

        return $fs->copy('http://example.org', 'file://'.{}, {});
        "#,
        var_export_str(upstream_test_file(), true),
        var_export_str(path_to_bytes(&file), true)
    ));
    assert_eq!(RpcValue::Bool(true), result);
    assert!(std::fs::read(&file).unwrap().contains_str("testCopy"));
}

#[test]
fn test_copy_with_no_retry_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (_message, calls) = eval_transport_exception(bformat!(
        r#"
        $fs = new class($io, $config) extends \Composer\Util\RemoteFilesystem {{
            protected function getRemoteContents(string $originUrl, string $fileUrl, $context, ?array &$responseHeaders = null, ?int $maxFileSize = null) {{
                $GLOBALS['calls']++;
                $responseHeaders = ['http/1.1 401 unauthorized'];

                return '';
            }}
        }};
        $GLOBALS['calls'] = &$calls;
        $fs->copy('http://example.org', 'file://'.{}, {}, true, ['retry-auth-failure' => false]);
        "#,
        var_export_str(upstream_test_file(), true),
        var_export_str(path_to_bytes(&dir.path().join("file")), true)
    ));
    assert_eq!(1, calls);
}

#[test]
fn test_copy_with_success_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, "").unwrap();
    let result = eval(bformat!(
        r#"
        $authHelper = new class($io, $config) extends \Composer\Util\AuthHelper {{
            public $calls = 0;
            public function promptAuthIfNeeded(string $url, string $origin, int $statusCode, ?string $reason = null, array $headers = [], int $retryCount = 0, ?string $responseBody = null): array {{
                $this->calls++;

                return ['storeAuth' => true, 'retry' => true];
            }}
        }};
        $fs = new class($io, $config, [], false, $authHelper) extends \Composer\Util\RemoteFilesystem {{
            public $calls = 0;
            protected function getRemoteContents(string $originUrl, string $fileUrl, $context, ?array &$responseHeaders = null, ?int $maxFileSize = null) {{
                if ($this->calls++ === 0) {{
                    $responseHeaders = ['http/1.1 401 unauthorized'];

                    return '';
                }}
                $responseHeaders = ['http/1.1 200 OK'];

                return '<?php $copied = "Copied"; ';
            }}
        }};
        $copyResult = $fs->copy('http://example.org', 'file://'.{}, {}, true, ['retry-auth-failure' => true]);

        return [$copyResult, $authHelper->calls, $fs->calls];
        "#,
        var_export_str(upstream_test_file(), true),
        var_export_str(path_to_bytes(&file), true)
    ));
    assert_eq!(
        RpcValue::List(vec![
            RpcValue::Bool(true),
            RpcValue::Int(1),
            RpcValue::Int(2)
        ]),
        result
    );
    assert!(std::fs::read(&file).unwrap().contains_str("Copied"));
}

#[test]
fn test_redirect_to_disallowed_scheme_is_rejected() {
    // provideDisallowedRedirectSchemes
    for location in [
        "file://localhost/etc/passwd",
        "phar://archive.phar/file",
        "data://text/plain;base64,Zm9v",
    ] {
        let (message, calls) = eval_transport_exception(bformat!(
            r#"
            $fs = new class($io, $config) extends \Composer\Util\RemoteFilesystem {{
                protected function getRemoteContents(string $originUrl, string $fileUrl, $context, ?array &$responseHeaders = null, ?int $maxFileSize = null) {{
                    $GLOBALS['calls']++;
                    $responseHeaders = ['HTTP/1.1 302 Found', 'Location: {location}'];

                    return '';
                }}
            }};
            $GLOBALS['calls'] = &$calls;
            $fs->getContents('http://example.org', 'http://example.org/packages.json', false);
            "#
        ));
        assert!(
            message.contains_str("only http and https redirects are supported"),
            "{location}: {message:?}"
        );
        assert_eq!(1, calls, "{location}");
    }
}

#[test]
fn test_credential_headers_are_only_kept_on_same_origin_redirects() {
    // provideRedirectHeaderCases
    for (name, location, expect_auth_header) in [
        ("same origin, absolute path", "/other.json", true),
        (
            "same origin, absolute url",
            "https://example.org:443/other.json",
            true,
        ),
        ("other host", "https://example.net/other.json", false),
        ("other scheme", "http://example.org/other.json", false),
        ("other port", "https://example.org:8443/other.json", false),
    ] {
        let result = eval(bformat!(
            r#"
            $fs = new class($io, $config) extends \Composer\Util\RemoteFilesystem {{
                public $sentHeaders = [];
                protected function getRemoteContents(string $originUrl, string $fileUrl, $context, ?array &$responseHeaders = null, ?int $maxFileSize = null) {{
                    $this->sentHeaders[] = implode("\n", (array) stream_context_get_options($context)['http']['header']);
                    $responseHeaders = count($this->sentHeaders) === 1 ? ['HTTP/1.1 302 Found', 'Location: {location}'] : ['HTTP/1.1 200 OK'];

                    return 'ok';
                }}
            }};
            $fs->getContents('example.org', 'https://example.org/packages.json', false, ['http' => ['header' => ['Authorization: Bearer abc', 'X-Custom: 1']]]);

            return $fs->sentHeaders;
            "#
        ));
        let RpcValue::List(sent_headers) = result else {
            panic!("{name}: unexpected result {result:?}");
        };
        let [RpcValue::String(first), RpcValue::String(second)] = &sent_headers[..] else {
            panic!("{name}: unexpected headers {sent_headers:?}");
        };
        assert!(first.contains_str("Authorization: Bearer abc"), "{name}");
        assert_eq!(
            expect_auth_header,
            second.contains_str("Authorization: Bearer abc"),
            "{name}"
        );
        assert!(second.contains_str("X-Custom: 1"), "{name}");
    }
}

#[test]
fn test_error_messages_do_not_contain_url_credentials() {
    for (name, response_header) in [
        ("not found", "HTTP/1.1 404 Not Found"),
        ("redirect without location", "HTTP/1.1 302 Found"),
    ] {
        let result = eval(bformat!(
            r#"
            $fs = new class($io, $config) extends \Composer\Util\RemoteFilesystem {{
                public $calls = 0;
                protected function getRemoteContents(string $originUrl, string $fileUrl, $context, ?array &$responseHeaders = null, ?int $maxFileSize = null) {{
                    $this->calls++;
                    $responseHeaders = ['{response_header}'];

                    return '';
                }}
            }};
            try {{
                $fs->getContents('example.org', 'https://user:secret@example.org/packages.json', false);
            }} catch (\Composer\Downloader\TransportException $e) {{
                return [$fs->calls, $e->getMessage()];
            }}

            return null;
            "#
        ));

        let RpcValue::List(result) = result else {
            panic!("{name}: expected a TransportException, got {result:?}");
        };
        let [RpcValue::Int(calls), RpcValue::String(message)] = &result[..] else {
            panic!("{name}: unexpected result {result:?}");
        };
        assert_eq!(1, *calls, "{name}");
        assert!(!message.contains_str("secret"), "{name}: {message:?}");
        assert!(
            message.contains_str("https://user:***@example.org/packages.json"),
            "{name}: {message:?}"
        );
    }
}

#[test]
fn test_redirect_target_origin_includes_port() {
    // provideRedirectOrigins
    for (name, location, expected_origin) in [
        ("same origin", "/other.json", "example.org:8443"),
        (
            "other port",
            "https://example.org:9443/other.json",
            "example.org:9443",
        ),
        (
            "default port",
            "https://example.org/other.json",
            "example.org",
        ),
        (
            "other host",
            "https://example.net:8443/other.json",
            "example.net:8443",
        ),
    ] {
        let result = eval(bformat!(
            r#"
            $fs = new class($io, $config) extends \Composer\Util\RemoteFilesystem {{
                public $origins = [];
                protected function getRemoteContents(string $originUrl, string $fileUrl, $context, ?array &$responseHeaders = null, ?int $maxFileSize = null) {{
                    $this->origins[] = $originUrl;
                    $responseHeaders = count($this->origins) === 1 ? ['HTTP/1.1 302 Found', 'Location: {location}'] : ['HTTP/1.1 200 OK'];

                    return 'ok';
                }}
            }};
            $fs->getContents('example.org:8443', 'https://example.org:8443/packages.json', false);

            return $fs->origins;
            "#
        ));

        let RpcValue::List(origins) = result else {
            panic!("{name}: unexpected result {result:?}");
        };
        let origins: Vec<&BString> = origins
            .iter()
            .map(|origin| match origin {
                RpcValue::String(origin) => origin,
                _ => panic!("{name}: unexpected origin {origin:?}"),
            })
            .collect();
        assert_eq!(vec!["example.org:8443", expected_origin], origins, "{name}");
    }
}

#[test]
fn test_get_options_for_url_creates_secure_tls_defaults() {
    let mut ssl: IndexMap<BString, PhpMixed> = IndexMap::new();
    ssl.insert(
        "cafile".into(),
        PhpMixed::string(BString::from("/some/path/file.crt")),
    );
    let mut additional_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    additional_options.insert("ssl".into(), PhpMixed::Array(ssl));

    let res = call_get_options_for_url(
        IndexMap::new(),
        BStr::new("example.org"),
        additional_options,
        IndexMap::new(),
        BStr::new("http://www.example.org"),
    );

    let ssl_res = res.get(B("ssl")).and_then(|v| v.as_array()).unwrap();
    let ciphers = ssl_res
        .get(B("ciphers"))
        .and_then(|v| v.as_string())
        .unwrap();
    assert!(ciphers.contains_str(
        "!aNULL:!eNULL:!EXPORT:!DES:!3DES:!RC4:!MD5:!PSK:!aECDH:!EDH-DSS-DES-CBC3-SHA:!EDH-RSA-DES-CBC3-SHA:!KRB5-DES-CBC3-SHA"
    ));
    assert_eq!(
        Some(true),
        ssl_res.get(B("verify_peer")).and_then(|v| v.as_bool())
    );
    assert_eq!(
        Some(true),
        ssl_res.get(B("SNI_enabled")).and_then(|v| v.as_bool())
    );
    assert_eq!(
        Some(7),
        ssl_res.get(B("verify_depth")).and_then(|v| v.as_int())
    );
    assert_eq!(
        Some("/some/path/file.crt".into()),
        ssl_res.get(B("cafile")).and_then(|v| v.as_string())
    );
    assert_eq!(
        Some(true),
        ssl_res
            .get(B("disable_compression"))
            .and_then(|v| v.as_bool())
    );
}

// Mirrors RemoteFilesystemTest::provideBitbucketPublicDownloadUrls.
fn provide_bitbucket_public_download_urls() -> Vec<(&'static BStr, &'static BStr)> {
    vec![(
        BStr::new(
            "https://bitbucket.org/seldaek/composer-live-test-repo/raw/master/composer-unit-test-download-me.txt",
        ),
        BStr::new("1234"),
    )]
}

#[test]
#[ignore = "performs a real network download"]
fn test_bit_bucket_public_download() {
    for (url, contents) in provide_bitbucket_public_download_urls() {
        let hostname = parse_url(url).and_then(|parsed| parsed.host).unwrap();
        let result = eval(bformat!(
            r#"
            $rfs = new \Composer\Util\RemoteFilesystem($io, $config);
            try {{
                return $rfs->getContents({}, {}, false);
            }} catch (\Exception $e) {{
                if (str_contains($e->getMessage(), 'Connection timed out')) {{
                    return null;
                }}

                throw $e;
            }}
            "#,
            var_export_str(hostname, true),
            var_export_str(url, true)
        ));
        if result == RpcValue::Null {
            eprintln!("skipping: Bitbucket unreliability skip");
            continue;
        }

        assert_eq!(RpcValue::string(contents), result);
    }
}
