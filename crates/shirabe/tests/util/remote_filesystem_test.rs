//! ref: composer/tests/Composer/Test/Util/RemoteFilesystemTest.php sha1:630624757f745ec3ff1f459a2889d649511cebf2

use crate::config_stub::ConfigStubBuilder;
use crate::io_stub::IOStub;
use crate::php_worker::{load_composer_php_runtime, lock_php_worker, php_eval};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::io::IOInterface;
use shirabe::util::{GetResult, RemoteFilesystem};
use shirabe_php_rpc::RpcValue;
use shirabe_php_shim::{
    PhpMixed, STREAM_NOTIFY_FAILURE, STREAM_NOTIFY_FILE_SIZE_IS, STREAM_NOTIFY_PROGRESS, bformat,
    error_message, parse_url, php_str, strpos,
};

// Mirrors RemoteFilesystemTest::getConfigMock: get('github-domains') and
// get('gitlab-domains') return [], everything else returns null. add_authentication_options
// reads gitlab-domains, so seed it as an empty list.
fn config_mock() -> std::rc::Rc<shirabe::config::Config> {
    ConfigStubBuilder::new()
        .with("github-domains", PhpMixed::List(vec![]))
        .with("gitlab-domains", PhpMixed::List(vec![]))
        .build_shared()
}

// Mirrors RemoteFilesystemTest::callGetOptionsForUrl: build a RemoteFilesystem, set the
// private file_url, then invoke the private get_options_for_url with the given args.
fn call_get_options_for_url(
    io: std::rc::Rc<dyn IOInterface>,
    origin_url: &BStr,
    additional_options: IndexMap<BString, PhpMixed>,
    options: IndexMap<BString, PhpMixed>,
    file_url: &BStr,
) -> IndexMap<BString, PhpMixed> {
    let fs = RemoteFilesystem::new(io, config_mock(), options.try_into().unwrap(), false);
    fs.__set_file_url(file_url).unwrap();
    fs.__get_options_for_url(origin_url, additional_options.try_into().unwrap())
        .unwrap()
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
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_get_options_for_url() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let io: std::rc::Rc<dyn IOInterface> =
        std::rc::Rc::new(IOStub::new().with_has_authentication(false));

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
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_get_options_for_url_with_authorization() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let mut auth: IndexMap<bstr::BString, Option<bstr::BString>> = IndexMap::new();
    auth.insert(
        BString::from("username"),
        Some(bstr::BString::from("login")),
    );
    auth.insert(
        BString::from("password"),
        Some(bstr::BString::from("password")),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_get_authentication(auth),
    );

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
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_get_options_for_url_with_stream_options() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let mut auth: IndexMap<bstr::BString, Option<bstr::BString>> = IndexMap::new();
    auth.insert(BString::from("username"), None);
    auth.insert(BString::from("password"), None);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_get_authentication(auth),
    );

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
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_get_options_for_url_with_call_options_keeps_header() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let mut auth: IndexMap<bstr::BString, Option<bstr::BString>> = IndexMap::new();
    auth.insert(BString::from("username"), None);
    auth.insert(BString::from("password"), None);
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new()
            .with_has_authentication(true)
            .with_get_authentication(auth),
    );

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

#[test]
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_callback_get_file_size() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
    let fs = RemoteFilesystem::new(
        io,
        config_mock(),
        shirabe::util::StreamContextOptions::new(),
        false,
    );
    fs.__callback_get(
        STREAM_NOTIFY_FILE_SIZE_IS,
        0,
        Some(BString::default()),
        0,
        0,
        20,
    )
    .unwrap();
    assert_eq!(20, fs.__bytes_max().unwrap());
}

#[test]
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_callback_get_notify_progress() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
    let fs = RemoteFilesystem::new(
        io,
        config_mock(),
        shirabe::util::StreamContextOptions::new(),
        false,
    );
    fs.__set_bytes_max(20).unwrap();
    fs.__set_progress(true).unwrap();

    fs.__callback_get(
        STREAM_NOTIFY_PROGRESS,
        0,
        Some(BString::default()),
        0,
        10,
        20,
    )
    .unwrap();
    assert_eq!(Some(50), fs.__last_progress().unwrap());
}

#[test]
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_callback_get_passes_through404() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
    let fs = RemoteFilesystem::new(
        io,
        config_mock(),
        shirabe::util::StreamContextOptions::new(),
        false,
    );

    fs.__callback_get(
        STREAM_NOTIFY_FAILURE,
        0,
        Some(BString::from("HTTP/1.1 404 Not Found")),
        404,
        0,
        0,
    )
    .unwrap();
}

// Mirrors PHP's `(string)` cast of getContents()'s string|true|false result.
fn get_result_to_string(res: &GetResult) -> bstr::BString {
    match res {
        GetResult::Content(s) => s.clone().into(),
        GetResult::True => "1".into(),
        GetResult::False => bstr::BString::default(),
    }
}

#[test]
#[ignore = "requires a PHPUnit mock of RemoteFilesystem overriding getRemoteContents; the instance lives in the PHP worker, which has no mock-building seam"]
fn test_copy_with_no_retry_on_failure() {
    // TODO(mock): the test replaces the protected getRemoteContents of RemoteFilesystem with a
    // PHPUnit mock. The instance lives in the PHP worker, which offers no seam to build one.
    todo!()
}

#[test]
#[ignore = "requires PHPUnit mocks of RemoteFilesystem::getRemoteContents and AuthHelper::promptAuthIfNeeded; the instances live in the PHP worker, which has no mock-building seam"]
fn test_copy_with_success_on_retry() {
    // TODO(mock): the test replaces the protected getRemoteContents of RemoteFilesystem and
    // AuthHelper::promptAuthIfNeeded with PHPUnit mocks. The instances live in the PHP worker,
    // which offers no seam to build them.
    todo!()
}

#[test]
#[ignore = "requires a PHPUnit mock of RemoteFilesystem overriding getRemoteContents; the instance lives in the PHP worker, which has no mock-building seam"]
fn test_redirect_to_disallowed_scheme_is_rejected() {
    // TODO(mock): the test replaces the protected getRemoteContents of RemoteFilesystem with a
    // PHPUnit mock. The instance lives in the PHP worker, which offers no seam to build one.
    todo!()
}

#[test]
#[ignore = "requires a PHPUnit mock of RemoteFilesystem overriding getRemoteContents; the instance lives in the PHP worker, which has no mock-building seam"]
fn test_credential_headers_are_only_kept_on_same_origin_redirects() {
    // TODO(mock): the test replaces the protected getRemoteContents of RemoteFilesystem with a
    // PHPUnit mock. The instance lives in the PHP worker, which offers no seam to build one.
    todo!()
}

/// PHP code which sets `$io` and `$config` to the mocks of `getRemoteFilesystemWithMockedMethods`.
const MOCK_IO_AND_CONFIG: &BStr = php_str(
    br#"
$io = new class implements \Composer\IO\IOInterface {
    use \Psr\Log\LoggerTrait;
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
    public function overwriteError($messages, bool $newline = true, ?int $size = null, int $verbosity = self::NORMAL) {}
    public function ask(string $question, $default = null) {}
    public function askConfirmation(string $question, bool $default = true) {}
    public function askAndValidate(string $question, callable $validator, ?int $attempts = null, $default = null) {}
    public function askAndHideAnswer(string $question) {}
    public function select(string $question, array $choices, $default, $attempts = false, string $errorMessage = 'Value "%s" is invalid', bool $multiselect = false) {}
    public function getAuthentications() {}
    public function hasAuthentication(string $repositoryName) {}
    public function getAuthentication(string $repositoryName) {}
    public function setAuthentication(string $repositoryName, string $username, ?string $password = null) {}
    public function loadConfiguration(\Composer\Config $config) {}
};
$config = new class extends \Composer\Config {
    public function __construct() {}
    public function get(string $key, int $flags = 0) {
        return $key === 'github-domains' || $key === 'gitlab-domains' ? [] : null;
    }
    public function prohibitUrlByConfig(string $url, ?\Composer\IO\IOInterface $io = null, array $repoOptions = []): void {}
};
"#,
);

/// The instance lives in the PHP worker, so the mocks of `getRemoteFilesystemWithMockedMethods` are
/// built there as subclasses, and the body of the upstream test runs there too.
#[test]
fn test_error_messages_do_not_contain_url_credentials() {
    let _worker = lock_php_worker();
    load_composer_php_runtime();

    for (name, response_header) in [
        ("not found", "HTTP/1.1 404 Not Found"),
        ("redirect without location", "HTTP/1.1 302 Found"),
    ] {
        let result = php_eval(bformat!(
            r#"
            {MOCK_IO_AND_CONFIG}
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

/// Runs in the PHP worker, like `test_error_messages_do_not_contain_url_credentials`.
#[test]
fn test_redirect_target_origin_includes_port() {
    let _worker = lock_php_worker();
    load_composer_php_runtime();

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
        let result = php_eval(bformat!(
            r#"
            {MOCK_IO_AND_CONFIG}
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
#[ignore = "the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_get_options_for_url_creates_secure_tls_defaults() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());

    let mut ssl: IndexMap<BString, PhpMixed> = IndexMap::new();
    ssl.insert(
        "cafile".into(),
        PhpMixed::string(BString::from("/some/path/file.crt")),
    );
    let mut additional_options: IndexMap<BString, PhpMixed> = IndexMap::new();
    additional_options.insert("ssl".into(), PhpMixed::Array(ssl));

    let res = call_get_options_for_url(
        io,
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
#[ignore = "performs a real network download; the PHP RemoteFilesystem instance cannot be built in the worker: the IOStub mock has no proxy stub, construction calls IOInterface::debug, which is not served over RPC, and the AuthHelper it builds is guarded"]
fn test_bit_bucket_public_download() {
    // TODO(plugin): the PHP RemoteFilesystem instance cannot be built in the worker yet: the
    // IOStub mock has no proxy stub, IOInterface::debug is not served over RPC, and the
    // AuthHelper the constructor builds is guarded there.
    for (url, contents) in provide_bitbucket_public_download_urls() {
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(IOStub::new());
        let rfs = RemoteFilesystem::new(
            io,
            config_mock(),
            shirabe::util::StreamContextOptions::new(),
            false,
        );
        let hostname = parse_url(url)
            .and_then(|parsed| parsed.host)
            .unwrap_or_default();

        let result = match rfs.get_contents(
            &hostname,
            url,
            false,
            shirabe::util::StreamContextOptions::new(),
        ) {
            Ok(result) => result,
            Err(e) if error_message(&e).contains_str("Connection timed out") => {
                eprintln!("skipping: Bitbucket unreliability skip");
                continue;
            }
            Err(e) => panic!("{e:?}"),
        };

        assert_eq!(contents, get_result_to_string(&result));
    }
}
