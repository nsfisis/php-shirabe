//! ref: composer/src/Composer/Util/Http/CurlDownloader.php sha1:bceb96118c6756c117362da7fea7778e62cef0b6
//!
//! The downloader `HttpDownloader` hands http(s) requests to, in the place of Composer's
//! `CurlDownloader`. It performs the requests in-process over reqwest instead of libcurl, so it
//! works whether or not the PHP runtime has the curl extension. Plugin code that names
//! `CurlDownloader` itself gets the real PHP class in the worker, not this one.
//!
//! Unlike the libcurl multi-handle event loop of the PHP original, `download()` is a single `async fn`: it sends the request, hands the result to
//! `decide()` (retry / redirect / fail / succeed), and loops until it resolves. There is no job
//! table or `tick()` driver anymore, except that the retries waiting for a delay are recorded; the caller `.await`s `download()` directly and gets the
//! final `Response` (or `TransportException`) back.
//!
//! The PHP control flow (insecure-URL check, redirect following, transport/status retries,
//! authenticated-retry detection, max_file_size enforcement, atomic rename of the `~` temp file)
//! is preserved. The TLS, proxy and IP-resolve settings PHP sets on each curl handle are taken by
//! reqwest only per Client, so a request is sent through a Client built for its settings.
//!
//! TODO(async): PHP's `CurlDownloader::abortRequest()`, which `HttpDownloader`'s canceler calls,
//! has no counterpart here. A request is cancelled by dropping the `download()` future instead, which
//! closes the connection and the file handle but skips the `@unlink($filename.'~')` PHP does, so
//! a cancelled file download leaves its partial `~` file behind.

use crate::config::Config;
use crate::downloader::{MaxFileSizeExceededException, TransportException};
use crate::io::{DEBUG, IOInterface, IOInterfaceWrite};
use crate::util::http::{NativeHttpResponse, ProxyManager, Response, ResponseWarnings};
use crate::util::{
    AuthHelper, HttpOptions, Platform, PromptAuthResult, SslOptions, StoreAuth,
    StreamContextFactory, StreamContextOptions, Url,
};
use bstr::{B, BStr, BString, ByteSlice as _, ByteVec as _};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_shim::{
    CURLOPT_PROXY, CURLOPT_PROXYUSERPWD, InvalidArgumentException, PHP_EOL, PhpMixed,
    RuntimeException, ToPhpString, TypeError, base64_encode, bformat, boolval, ctype_digit,
    date_create_from_http_date, display_to_bytes, get_debug_type, in_array_loose, in_array_strict,
    intval, json_decode_assoc, microtime, parse_url, path_from_bytes, path_to_bytes, php_regex,
    preg_is_match, preg_match, preg_quote, preg_replace, rawurldecode, rename, stripos, strlen,
    strpos, strtolower, substr, time, trim, unlink, utf8_text,
};

#[derive(Debug)]
pub struct NativeHttpDownloader {
    io: std::rc::Rc<dyn IOInterface>,
    config: std::rc::Rc<Config>,
    auth_helper: std::cell::RefCell<AuthHelper>,
    max_redirects: i64,
    max_retries: i64,
    /// Seconds a transfer may go without receiving anything before it is given up on and retried, so a server
    /// which accepted the connection but stopped answering does not hold the request for the whole CURLOPT_TIMEOUT
    /// (0 disables it)
    stall_timeout: u64,
    /// Retries which are waiting for their delay to elapse, see `restart_job_with_delay()`.
    delayed_jobs: std::cell::RefCell<IndexMap<u64, DelayedJob>>,
    next_delayed_job_id: std::cell::Cell<u64>,
    /// Origins which asked for requests to be retried later, keyed by origin, see
    /// `restart_job_with_delay()`.
    retry_after_origins: std::cell::RefCell<IndexMap<BString, RetryAfterOrigin>>,
    /// Notified when a retry starts or stops waiting.
    delayed_jobs_changed: tokio::sync::Notify,
    /// Responses in which GitHub refused the token, keyed by origin and repository owner, see
    /// `get_repository_key()`.
    refused_tokens: std::cell::RefCell<IndexMap<BString, std::rc::Rc<NativeHttpResponse>>>,
    /// Repositories which answered a request without the token, keyed by origin, owner and name.
    public_repositories: std::cell::RefCell<IndexSet<BString>>,
}

/// The entries of PHP's `$job` which change when it is restarted, apart from its attributes.
#[derive(Debug)]
struct Job {
    url: BString,
    origin: BString,
    /// The options the request was made with, without the ones initDownload() adds.
    options: StreamContextOptions,
    /// The `authFailure` attribute: the response which refused the credentials, when the request
    /// is retried without credentials.
    auth_failure: Option<std::rc::Rc<NativeHttpResponse>>,
    authenticated: bool,
}

#[derive(Debug)]
struct DelayedJob {
    origin: BString,
    at: f64,
}

#[derive(Debug)]
struct RetryAfterOrigin {
    status_code: i64,
    announced: bool,
    /// The latest point in time the origin asked to be left alone for, see `get_due_at()`.
    until: f64,
}

/// Keeps a retry in `NativeHttpDownloader::delayed_jobs` until it is started, or cancelled by
/// dropping its `download()` future.
struct DelayedJobGuard<'a> {
    downloader: &'a NativeHttpDownloader,
    id: u64,
}

impl Drop for DelayedJobGuard<'_> {
    fn drop(&mut self) {
        let mut delayed_jobs = self.downloader.delayed_jobs.borrow_mut();
        if let Some(job) = delayed_jobs.shift_remove(&self.id)
            && !delayed_jobs
                .values()
                .any(|other| other.origin == job.origin)
        {
            self.downloader
                .retry_after_origins
                .borrow_mut()
                .shift_remove(&job.origin);
        }
        self.downloader.delayed_jobs_changed.notify_waiters();
    }
}

/// The return value of PHP's `isStatusCodeRetryNeeded()`.
#[derive(Debug)]
struct StatusCodeRetry {
    retry: bool,
    /// `None` when the default backoff applies.
    delay: Option<f64>,
}

/// The `$retryAfter` and `$statusCode` arguments of PHP's `restartJobWithDelay()`.
#[derive(Debug)]
struct RetryDelay {
    /// The seconds the response asked to wait before retrying, `None` to use the default backoff.
    retry_after: Option<f64>,
    status_code: i64,
}

/// The outcome of one send attempt, decided by `decide()`. Replaces the PHP promise
/// resolve/reject callbacks (and this crate's former restart_job/resolve_job/reject_job side
/// effects): `download()`'s loop matches on this instead.
enum Decision {
    /// `delay` is `None` for a job PHP restarts straight away.
    Retry {
        url: BString,
        delay: Option<RetryDelay>,
    },
    Done(Response),
    Failed(anyhow::Error),
}

/// The settings PHP sets on each curl handle that reqwest only takes per Client: the `ssl` options
/// of `CurlDownloader::$options`, the proxy of `RequestProxy::getCurlOptions()` and
/// CURLOPT_IPRESOLVE.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ConnectionOptions {
    cafile: Option<std::path::PathBuf>,
    capath: Option<std::path::PathBuf>,
    verify_peer: bool,
    verify_peer_name: bool,
    local_cert: Option<std::path::PathBuf>,
    local_pk: Option<std::path::PathBuf>,
    /// CURLOPT_PROXY, `None` for the empty string (no proxy).
    proxy: Option<BString>,
    /// CURLOPT_PROXYUSERPWD.
    proxy_auth: Option<BString>,
    /// CURLOPT_IPRESOLVE: 4 or 6.
    ip_resolve: Option<i64>,
}

/// The reqwest Client to send a request with the given connection settings on the calling thread's
/// tokio runtime.
///
/// Clients are cached by their settings, so every NativeHttpDownloader a run builds shares them and
/// their connection pools. PHP instead hands each CurlDownloader its own curl multi handle.
///
/// A pooled connection is driven by a task on the runtime that opened it and hangs if it is later
/// handed to another one, so the Clients are cached per runtime: `main.rs` enters one runtime for
/// the whole process, while the disposable per-call runtimes `sync_executor::block_on` falls back
/// to outside `main` get their own.
fn runtime_client(connection: &ConnectionOptions) -> Result<reqwest::Client, BString> {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return build_client(connection);
    };
    static CACHED: std::sync::Mutex<
        Option<(
            tokio::runtime::Id,
            IndexMap<ConnectionOptions, reqwest::Client>,
        )>,
    > = std::sync::Mutex::new(None);
    let mut cached = CACHED.lock().unwrap();
    if cached.as_ref().is_none_or(|(id, _)| *id != handle.id()) {
        *cached = Some((handle.id(), IndexMap::new()));
    }
    let (_, clients) = cached.as_mut().unwrap();
    if let Some(client) = clients.get(connection) {
        return Ok(client.clone());
    }
    let client = build_client(connection)?;
    clients.insert(connection.clone(), client.clone());
    Ok(client)
}

fn build_client(connection: &ConnectionOptions) -> Result<reqwest::Client, BString> {
    let mut builder = reqwest::Client::builder()
        .pool_max_idle_per_host(8)
        // Redirects are followed manually (to control auth-header re-attachment), matching
        // CURLOPT_FOLLOWLOCATION = false.
        .redirect(reqwest::redirect::Policy::none())
        // CURLOPT_CONNECTTIMEOUT
        .connect_timeout(std::time::Duration::from_secs(10))
        // CURLOPT_ENCODING = "": advertise and transparently decode every encoding curl
        // supports. The body is decoded before read_body_with_limit sees it, so max_file_size
        // applies to the decoded size, as in PHP.
        .brotli(true)
        .deflate(true)
        .gzip(true)
        .zstd(true)
        // PHP always sets CURLOPT_PROXY, even to an empty string, so curl ignores the proxy
        // environment variables: ProxyManager has already read them.
        .no_proxy();

    if connection.verify_peer {
        // CURLOPT_CAINFO and CURLOPT_CAPATH replace curl's default CA store.
        if connection.cafile.is_some() || connection.capath.is_some() {
            let mut roots = Vec::new();
            if let Some(cafile) = &connection.cafile {
                roots.extend(read_pem_certificates(cafile)?);
            }
            if let Some(capath) = &connection.capath {
                roots.extend(read_capath(capath)?);
            }
            builder = builder.tls_certs_only(roots);
        }
        if !connection.verify_peer_name {
            // TODO(http): rustls skips only the host name check against explicitly given roots,
            // so without a cafile or capath the Client fails to build.
            builder = builder.tls_danger_accept_invalid_hostnames(true);
        }
    } else {
        // TODO(http): curl still checks the host name when only CURLOPT_SSL_VERIFYPEER is off,
        // while reqwest skips every check of the server certificate.
        builder = builder.tls_danger_accept_invalid_certs(true);
    }

    // curl reads the private key from the CURLOPT_SSLCERT file unless CURLOPT_SSLKEY names another.
    // TODO(http): `ssl.passphrase` (CURLOPT_SSLKEYPASSWD) is not applied: an encrypted private
    // key cannot be read.
    if let Some(local_cert) = &connection.local_cert {
        let mut pem = read_file(local_cert)?;
        if let Some(local_pk) = &connection.local_pk {
            pem.push(b'\n');
            pem.extend(read_file(local_pk)?);
        }
        builder = builder.identity(reqwest::Identity::from_pem(&pem).map_err(|e| error_chain(&e))?);
    }

    // TODO(http): reqwest verifies an `https://` proxy with the same settings as the server, while
    // curl keeps verifying the proxy (CURLOPT_PROXY_SSL_VERIFYPEER) when `ssl.verify_peer` is off.
    if let Some(proxy_url) = &connection.proxy {
        let proxy_url = utf8_text(proxy_url).ok_or_else(|| {
            display_to_bytes(format_args!("proxy URL is not valid UTF-8: {proxy_url:?}"))
        })?;
        let mut proxy = reqwest::Proxy::all(proxy_url).map_err(|e| error_chain(&e))?;
        if let Some(auth) = &connection.proxy_auth {
            // curl splits CURLOPT_PROXYUSERPWD at the first colon and URL-decodes both halves.
            let (user, password) = auth.split_once_str(":").unwrap_or((auth.as_slice(), b""));
            let credentials = bformat!("{}:{}", rawurldecode(user), rawurldecode(password));
            let header = reqwest::header::HeaderValue::from_bytes(&bformat!(
                "Basic {}",
                base64_encode(credentials)
            ))
            .map_err(|e| display_to_bytes(&e))?;
            proxy = proxy.custom_http_auth(header);
        }
        builder = builder.proxy(proxy);
    }

    // Binding the unspecified address of one family makes the connector try only the addresses of
    // that family, which is what CURL_IPRESOLVE_V4 / CURL_IPRESOLVE_V6 do.
    match connection.ip_resolve {
        Some(4) => {
            builder = builder.local_address(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
        }
        Some(6) => {
            builder = builder.local_address(std::net::IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED));
        }
        _ => {}
    }

    builder.build().map_err(|e| error_chain(&e))
}

fn read_file(path: &std::path::Path) -> Result<Vec<u8>, BString> {
    std::fs::read(path)
        .map_err(|e| display_to_bytes(format_args!("could not read {}: {e}", path.display())))
}

fn read_pem_certificates(path: &std::path::Path) -> Result<Vec<reqwest::Certificate>, BString> {
    reqwest::Certificate::from_pem_bundle(&read_file(path)?).map_err(|e| {
        bformat!(
            "could not load certificates from {}: {}",
            path_to_bytes(path),
            error_chain(&e)
        )
    })
}

/// OpenSSL finds a CA in a capath by its subject-hash file name (`<8 hex digits>.<n>`), so the
/// files named that way hold every certificate it can find there.
fn read_capath(capath: &std::path::Path) -> Result<Vec<reqwest::Certificate>, BString> {
    let entries = std::fs::read_dir(capath)
        .map_err(|e| display_to_bytes(format_args!("could not read {}: {e}", capath.display())))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| {
            display_to_bytes(format_args!("could not read {}: {e}", capath.display()))
        })?;
        let name = entry.file_name();
        let is_hash_name = name
            .as_encoded_bytes()
            .split_once_str(".")
            .is_some_and(|(hash, n)| {
                hash.len() == 8
                    && hash.iter().all(u8::is_ascii_hexdigit)
                    && !n.is_empty()
                    && n.iter().all(u8::is_ascii_digit)
            });
        if is_hash_name {
            paths.push(entry.path());
        }
    }
    paths.sort();
    let mut certs = Vec::new();
    for path in paths {
        certs.extend(read_pem_certificates(&path)?);
    }
    Ok(certs)
}

/// The message of an error followed by those of its sources, which hold the detail of a reqwest
/// builder error.
fn error_chain(error: &dyn std::error::Error) -> BString {
    let mut message = display_to_bytes(error);
    let mut source = error.source();
    while let Some(e) = source {
        message.extend_from_slice(b": ");
        message.extend_from_slice(&display_to_bytes(e));
        source = e.source();
    }
    message
}

/// Whether curl would report the error as CURLE_COULDNT_CONNECT: the TCP connection was not
/// established. `reqwest::Error::is_connect()` also covers failed host name lookups, TLS handshakes
/// and timeouts, which curl tells apart.
fn could_not_connect(error: &reqwest::Error) -> bool {
    if !error.is_connect() || error.is_timeout() {
        return false;
    }
    let mut source = std::error::Error::source(error);
    while let Some(e) = source {
        if let Some(e) = e.downcast_ref::<std::io::Error>()
            && e.raw_os_error().is_some()
        {
            return e.kind() != std::io::ErrorKind::ConnectionReset;
        }
        source = e.source();
    }
    false
}

impl NativeHttpDownloader {
    /// Longest Retry-After interval which is waited out, in seconds
    ///
    /// Without a ceiling a server could park an install for as long as it likes, see
    /// `is_status_code_retry_needed()`.
    const MAX_RETRY_AFTER: i64 = 60;

    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        _options: StreamContextOptions,
        _disable_tls: bool,
    ) -> Self {
        // PHP set up the multi/share handle here (CURLMOPT_PIPELINING, MAX_HOST_CONNECTIONS,
        // CURLSHOPT_SHARE). reqwest folds all of that into the Client builder:
        //   - pool_max_idle_per_host(8) ~ CURLMOPT_MAX_HOST_CONNECTIONS = 8
        //   - cookie_store(true)        ~ CURL_LOCK_DATA_COOKIE
        //   - redirect(none)            ~ CURLOPT_FOLLOWLOCATION = false (we follow manually)
        // The libcurl version-specific multiplexing / accept-encoding workarounds are not needed.
        // TODO(http): cookie sharing (CURL_LOCK_DATA_COOKIE) would need reqwest's `cookies` feature
        // (.cookie_store(true)); omitted as it is not required for package downloads.

        let auth_helper = std::cell::RefCell::new(AuthHelper::new(io.clone(), config.clone()));

        let stall_timeout = Platform::get_env("COMPOSER_HTTP_STALL_TIMEOUT")
            .filter(|stall_timeout| ctype_digit(stall_timeout))
            .map_or(30, |stall_timeout| {
                intval(&PhpMixed::string(stall_timeout)).max(0) as u64
            });

        Self {
            io,
            config,
            auth_helper,
            max_redirects: 20,
            max_retries: 3,
            stall_timeout,
            delayed_jobs: std::cell::RefCell::new(IndexMap::new()),
            next_delayed_job_id: std::cell::Cell::new(0),
            retry_after_origins: std::cell::RefCell::new(IndexMap::new()),
            delayed_jobs_changed: tokio::sync::Notify::new(),
            refused_tokens: std::cell::RefCell::new(IndexMap::new()),
            public_repositories: std::cell::RefCell::new(IndexSet::new()),
        }
    }

    /// The number of retries waiting for their delay, which hold no transfer open.
    pub fn count_delayed_jobs(&self) -> usize {
        self.delayed_jobs.borrow().len()
    }

    /// Whether the origin asked for requests to be held back until later, see
    /// `restart_job_with_delay()`.
    pub fn is_origin_on_hold(&self, origin: &BStr) -> bool {
        self.held_until(origin) > microtime()
    }

    /// Until when the origin asked to be left alone, as a timestamp.
    pub(crate) fn held_until(&self, origin: &BStr) -> f64 {
        self.retry_after_origins
            .borrow()
            .get(origin)
            .map_or(0.0, |retry_after_origin| retry_after_origin.until)
    }

    pub(crate) fn delayed_jobs_changed(&self) -> &tokio::sync::Notify {
        &self.delayed_jobs_changed
    }

    /// Runs the request through the redirect/retry/status state machine until it resolves,
    /// mirroring what the PHP promise resolver + `tick()` loop used to do together.
    pub async fn download(
        &self,
        origin: &BStr,
        url: &BStr,
        mut options: StreamContextOptions,
        copy_to: Option<&std::path::Path>,
    ) -> anyhow::Result<Result<Response, anyhow::Error>> {
        let mut attributes: IndexMap<BString, PhpMixed> = {
            let mut m = IndexMap::new();
            m.insert("retryAuthFailure".into(), PhpMixed::Bool(true));
            // set by callers whose non-GET requests are safe to send again, so they get retried like GETs
            m.insert("idempotent".into(), PhpMixed::Bool(false));
            m.insert("redirects".into(), PhpMixed::Int(0));
            m.insert("retries".into(), PhpMixed::Int(0));
            m.insert("authRetries".into(), PhpMixed::Int(0));
            m.insert("storeAuth".into(), PhpMixed::Bool(false));
            m.insert("ipResolve".into(), PhpMixed::Null);
            m
        };
        if options.isset("retry-auth-failure")
            && let Some(retry_auth_failure) = options.remove("retry-auth-failure")
        {
            attributes.insert("retryAuthFailure".into(), retry_auth_failure);
        }
        if options.isset("idempotent")
            && let Some(idempotent) = options.remove("idempotent")
        {
            attributes.insert("idempotent".into(), PhpMixed::Bool(boolval(&idempotent)));
        }

        if attributes
            .get(B("ipResolve"))
            .map(|v| v.is_null())
            .unwrap_or(true)
            && Platform::get_env("COMPOSER_IPRESOLVE").is_some_and(|v| v == "4")
        {
            attributes.insert("ipResolve".into(), PhpMixed::Int(4));
        } else if attributes
            .get(B("ipResolve"))
            .map(|v| v.is_null())
            .unwrap_or(true)
            && Platform::get_env("COMPOSER_IPRESOLVE").is_some_and(|v| v == "6")
        {
            attributes.insert("ipResolve".into(), PhpMixed::Int(6));
        }

        for callable_option in ["prevent_url_access_callable", "prevent_ip_access_callable"] {
            // A closure is no PhpMixed, so a set option is never one.
            if options.isset(callable_option) {
                return Err(InvalidArgumentException::new(bformat!(
                    "The \"{callable_option}\" transport option must be a Closure, got {}.",
                    get_debug_type(&options.get(callable_option).unwrap_or_default())
                ))
                .into());
            }
        }

        // check URL can be accessed (i.e. is not insecure), but allow insecure Packagist calls to
        // $hashed providers as file integrity is verified with sha256
        if !preg_is_match(php_regex!(r"{^http://(repo\.)?packagist\.org/p/}"), url)
            || (strpos(url, "$").is_none() && strpos(url, "%24").is_none())
        {
            self.config
                .prohibit_url_by_config(url, Some(self.io.clone()), &options.to_array())?;
        }

        // TODO(http): PHP refuses a connection whose certificate chain holds a distrusted
        // intermediate (TlsChainDenylist), before the request is sent where curl allows it, and
        // every later request to the same host. reqwest exposes the server's own certificate only,
        // not the chain it presents, so the chain is not checked.

        // TODO(type-model): PHP throws `Access to "<url>" is blocked.` when the
        // `prevent_url_access_callable` closure returns true for the URL, and rejects the job with
        // `IP "<ip>" is blocked for "<url>".` when the `prevent_ip_access_callable` closure returns
        // true for the primary IP, before the request is sent where curl allows it.
        // StreamContextOptions holds no closures, so neither option can be honored.

        // PHP added the auth options and ran StreamContextFactory::initOptions here, and would fail
        // up-front if the body temp file could not be opened. reqwest opens no file until
        // send_once(), so the auth/stream-context merge happens once per attempt inside the loop.

        // PHP runs `array_diff()` on a set header before anything converts it.
        if let Some(header) = options.http().and_then(HttpOptions::header)
            && !matches!(header, PhpMixed::List(_) | PhpMixed::Array(_))
        {
            return Err(TypeError::new(bformat!(
                "array_diff(): Argument #1 ($array) must be of type array, {} given",
                get_debug_type(header)
            ))
            .into());
        }
        let if_modified = match options.http() {
            Some(http)
                if http.header().is_some()
                    && stripos(http.implode_header(",")?, "if-modified-since:").is_some() =>
            {
                " if modified"
            }
            _ => "",
        };
        let using_proxy = ProxyManager::get_instance()
            .as_ref()
            .map(|pm| pm.get_proxy_for_request(url))
            .transpose()?
            .and_then(|p| p.get_status(Some(BStr::new(" using proxy (%s)"))).ok())
            .unwrap_or_default();
        // PHP's check that `redirects`, `retries` and `authRetries` are all 0 is always true here since
        // this runs exactly once, before the retry loop below has a chance to advance any of them.
        self.io.write_error_with_verbosity(
            bformat!(
                "Downloading {}{using_proxy}{if_modified}",
                Url::sanitize(url)
            ),
            DEBUG,
        );

        let mut job = Job {
            url: url.to_owned(),
            origin: origin.to_owned(),
            options,
            auth_failure: None,
            authenticated: false,
        };
        loop {
            // PHP merges auth options + stream-context options at curl_setopt time. We need the
            // resulting header/method/content/timeout/ssl/max_file_size, so do it here per send.
            let send_options = self.authenticate_job(&mut job, &attributes)?;
            let send_options = StreamContextFactory::init_options(&job.url, send_options, true)??;

            let request = Self::curl_request_options(&send_options)?;
            let connection =
                Self::connection_options(job.url.as_bstr(), &send_options, &attributes)?;
            let send_result = self
                .send_once(
                    job.url.as_bstr(),
                    &request,
                    &connection,
                    // when retrying, do not re-use a kept-alive connection from the pool as it may be the cause of the failure
                    attributes
                        .get(B("retries"))
                        .and_then(|v| v.as_int())
                        .unwrap_or(0)
                        > 0,
                    copy_to,
                )
                .await;

            match self
                .decide(send_result, &mut job, copy_to, &mut attributes)
                .await?
            {
                Decision::Retry {
                    url: new_url,
                    delay,
                } => {
                    if let Some(delay) = delay {
                        let retries = attributes
                            .get(B("retries"))
                            .and_then(|v| v.as_int())
                            .unwrap_or(0);
                        self.restart_job_with_delay(
                            job.origin.as_bstr(),
                            retries,
                            delay.retry_after,
                            delay.status_code,
                        )
                        .await;
                    }
                    job = self.restart_job(job, new_url)?;
                    continue;
                }
                Decision::Done(response) => return Ok(Ok(response)),
                Decision::Failed(e) => return Ok(Err(e)),
            }
        }
    }

    /// The part of PHP's `initDownload()` which adds the credentials to the options of the request.
    fn authenticate_job(
        &self,
        job: &mut Job,
        attributes: &IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<StreamContextOptions> {
        let mut options = job.options.clone();
        let http = options.http_mut();
        if http.header().is_none() {
            http.set_header(PhpMixed::List(vec![]));
        }

        // GitHub refused the token for another repository of this owner, so save a request by trying without it first
        if attributes.get(B("authRetries")).and_then(PhpMixed::as_int) == Some(0)
            && attributes
                .get(B("retryAuthFailure"))
                .and_then(PhpMixed::as_bool)
                .unwrap_or(false)
            && job.auth_failure.is_none()
            && let Some(owner_key) =
                Self::get_repository_key(job.origin.as_bstr(), job.url.as_bstr(), true)
        {
            job.auth_failure = self.refused_tokens.borrow().get(&owner_key).cloned();
        }

        job.authenticated = false;
        if job.auth_failure.is_none() {
            let without_auth = options.to_array();
            options = self.auth_helper.borrow_mut().add_authentication_options(
                options,
                job.origin.as_bstr(),
                job.url.as_bstr(),
            )?;
            job.authenticated = options.to_array() != without_auth;
        }

        Ok(options)
    }

    fn restart_job(&self, job: Job, url: BString) -> anyhow::Result<Job> {
        // a retry of the same URL keeps its origin and thus every header
        let options = AuthHelper::strip_credential_headers_on_redirect(
            job.options,
            job.url.as_bstr(),
            url.as_bstr(),
        );
        let origin = Url::get_origin(&self.config, &url)?;
        // another origin did not refuse anything, and gets its own credentials
        let auth_failure = job.auth_failure.filter(|_| origin == job.origin);

        Ok(Job {
            url,
            origin,
            options,
            auth_failure,
            authenticated: false,
        })
    }

    /// Decides what to do with one send attempt's result: retry (transport error, auth-retry,
    /// redirect, retryable status code), fail, or succeed. Mirrors the body of the former
    /// `run_job` loop, minus the resolve/reject/restart side effects, which are now expressed as
    /// the returned `Decision`.
    async fn decide(
        &self,
        send_result: Result<RawResponse, TransportError>,
        job: &mut Job,
        filename: Option<&std::path::Path>,
        attributes: &mut IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<Decision> {
        let url = &job.url.clone();
        let url = url.as_bstr();
        let origin = &job.origin.clone();
        let origin = origin.as_bstr();
        let response = match send_result {
            Ok(resp) => resp,
            Err(transport_err) => {
                // PHP retried on a set of curl errnos (7/16/92/6/28 and 56/35 with "Connection
                // reset by peer"); reqwest does not expose those errnos, so approximate with
                // is_connect/is_timeout/is_request on retryable requests.
                let retries = attributes
                    .get(B("retries"))
                    .and_then(|v| v.as_int())
                    .unwrap_or(0);
                if transport_err.retryable
                    && Self::is_retryable_method(&job.options, attributes)
                    && retries < self.max_retries
                {
                    attributes.insert("retries".into(), PhpMixed::Int(retries + 1));
                    // CURLE_COULDNT_CONNECT analogue: force IPv4 if no IP stack chosen.
                    if transport_err.could_not_connect
                        && attributes.get(B("ipResolve")).is_none_or(PhpMixed::is_null)
                    {
                        attributes.insert("ipResolve".into(), PhpMixed::Int(4));
                    }
                    self.io.write_error_with_verbosity(
                        bformat!(
                            "Retrying ({}) {} due to {}",
                            retries + 1,
                            Url::sanitize(url),
                            match transport_err.errno {
                                Some(errno) => bformat!("curl error {errno}"),
                                None => "connection error".into(),
                            }
                        ),
                        DEBUG,
                    );
                    if let Some(filename) = filename {
                        let _ = unlink(Self::temp_file(filename));
                    }
                    return Ok(Decision::Retry {
                        url: url.to_owned(),
                        delay: Some(RetryDelay {
                            retry_after: None,
                            status_code: 0,
                        }),
                    });
                }

                if let Some(filename) = filename {
                    let _ = unlink(Self::temp_file(filename));
                }
                // The message carries the raw "Maximum allowed download size reached..." text
                // rather than the generic curl-error wrapper used below.
                if transport_err.is_max_file_size {
                    return Ok(Decision::Failed(
                        MaxFileSizeExceededException::new(transport_err.message).into(),
                    ));
                }
                let mut message = transport_err.message;
                if transport_err.is_stalled {
                    message.push_str(" (if the server is merely slow to respond, set COMPOSER_HTTP_STALL_TIMEOUT to a higher number of seconds, or 0 to disable this check)");
                }
                return Ok(Decision::Failed(
                    TransportException::new(
                        bformat!(
                            "curl error{} while downloading {}: {message}",
                            transport_err
                                .errno
                                .map(|errno| bformat!(" {errno}"))
                                .unwrap_or_default(),
                            Url::sanitize(url)
                        ),
                        0,
                    )
                    .into(),
                ));
            }
        };

        let status_code = response.status;
        let native_response = std::rc::Rc::new(response.into_native_http_response(url));

        self.io
            .write_error_with_verbosity(bformat!("[{status_code}] {}", Url::sanitize(url)), DEBUG);

        let mut warnings_output = false;
        // Output JSON warnings for >= 300 JSON bodies.
        if native_response.inner.get_status_code() >= 300
            && Self::is_json_response(&native_response.inner)
            && let Some(body) = native_response.inner.get_body()
        {
            let decoded = json_decode_assoc(body)?;
            warnings_output =
                ResponseWarnings::output(self.io.clone(), origin, decoded.as_array())?;
        }

        if self.is_retry_without_auth_needed(job, attributes, &native_response.inner)? {
            self.io.write_error_with_verbosity(
                bformat!(
                    "Retrying {} without authentication as GitHub refused the token",
                    Url::sanitize(url)
                ),
                DEBUG,
            );
            if let Some(owner_key) = Self::get_repository_key(origin, url, true) {
                self.refused_tokens
                    .borrow_mut()
                    .insert(owner_key, native_response.clone());
            }
            // the token counts as tried so it is not sent again if this fails too, and the connection is fine so retries is left alone
            attributes.insert("authRetries".into(), PhpMixed::Int(1));
            job.auth_failure = Some(native_response);
            if let Some(filename) = filename {
                let _ = unlink(Self::temp_file(filename));
            }
            return Ok(Decision::Retry {
                url: url.to_owned(),
                delay: None,
            });
        }

        if job.auth_failure.is_some()
            && status_code < 400
            && let Some(repo_key) = Self::get_repository_key(origin, url, false)
        {
            self.public_repositories.borrow_mut().insert(repo_key);
        }

        // Authenticated-retry detection (401/403, Bitbucket login page, GitLab archive 404).
        let auth_result =
            self.is_authenticated_retry_needed(job, filename, attributes, &native_response)?;
        match auth_result {
            Ok(prompt) if prompt.retry => {
                attributes.insert(
                    "storeAuth".into(),
                    match prompt.store_auth {
                        StoreAuth::Bool(b) => PhpMixed::Bool(b),
                        StoreAuth::Prompt => PhpMixed::string(BString::from("prompt")),
                    },
                );
                let retries = attributes
                    .get(B("retries"))
                    .and_then(|v| v.as_int())
                    .unwrap_or(0);
                attributes.insert("retries".into(), PhpMixed::Int(retries + 1));
                let auth_retries = attributes
                    .get(B("authRetries"))
                    .and_then(|v| v.as_int())
                    .unwrap_or(0);
                attributes.insert("authRetries".into(), PhpMixed::Int(auth_retries + 1));
                job.auth_failure = None;
                if let Some(filename) = filename {
                    let _ = unlink(Self::temp_file(filename));
                }
                return Ok(Decision::Retry {
                    url: url.to_owned(),
                    delay: None,
                });
            }
            Ok(_) => {}
            Err(e) => return Ok(Decision::Failed((*e).into())),
        }

        // Handle 3xx redirects, 304 Not Modified excluded.
        let redirects = attributes
            .get(B("redirects"))
            .and_then(|v| v.as_int())
            .unwrap_or(0);
        if (300..=399).contains(&status_code)
            && status_code != 304
            && redirects < self.max_redirects
        {
            match self.handle_redirect(url, attributes, &native_response)? {
                Ok(location) if !location.is_empty() => {
                    attributes.insert("redirects".into(), PhpMixed::Int(redirects + 1));
                    if let Some(filename) = filename {
                        let _ = unlink(Self::temp_file(filename));
                    }
                    return Ok(Decision::Retry {
                        url: location,
                        delay: None,
                    });
                }
                Ok(_) => {}
                Err(e) => {
                    if let Some(filename) = filename {
                        let _ = unlink(Self::temp_file(filename));
                    }
                    return Ok(Decision::Failed((*e).into()));
                }
            }
        }

        // Fail 4xx and 5xx responses (some are retried).
        if (400..=599).contains(&status_code) {
            let retries = attributes
                .get(B("retries"))
                .and_then(|v| v.as_int())
                .unwrap_or(0);
            let status_retry = self.is_status_code_retry_needed(
                url,
                &job.options,
                attributes,
                &native_response.inner,
            );
            if status_retry.retry {
                self.io.write_error_with_verbosity(
                    bformat!(
                        "Retrying ({}) {} due to status code {status_code}{}",
                        retries + 1,
                        Url::sanitize(url),
                        match status_retry.delay {
                            Some(delay) =>
                                bformat!(" in {}s as requested by Retry-After", delay as i64),
                            None => BString::default(),
                        }
                    ),
                    DEBUG,
                );
                attributes.insert("retries".into(), PhpMixed::Int(retries + 1));
                if let Some(filename) = filename {
                    let _ = unlink(Self::temp_file(filename));
                }
                return Ok(Decision::Retry {
                    url: url.to_owned(),
                    delay: Some(RetryDelay {
                        retry_after: status_retry.delay,
                        status_code,
                    }),
                });
            }

            let status_msg = Self::get_status_failure_message(&native_response.inner);
            // Enrich with the response headers/status/body, mirroring PHP's catch block that
            // calls setHeaders/setStatusCode/setResponse before reject().
            let mut e = self.fail_response(
                url,
                filename,
                &native_response,
                &status_msg,
                warnings_output,
            );
            e.set_headers(native_response.inner.get_headers().clone());
            e.set_status_code(Some(native_response.inner.get_status_code()));
            e.set_response(native_response.inner.get_body().map(<[u8]>::to_vec));
            return Ok(Decision::Failed((*e).into()));
        }

        // storeAuth on success.
        let store_auth = attributes.get(B("storeAuth")).cloned();
        if !matches!(store_auth, Some(PhpMixed::Bool(false))) {
            let store_auth = match store_auth {
                Some(PhpMixed::String(ref s)) if s == "prompt" => StoreAuth::Prompt,
                Some(PhpMixed::Bool(b)) => StoreAuth::Bool(b),
                _ => StoreAuth::Bool(false),
            };
            self.auth_helper.borrow().store_auth(origin, store_auth)?;
        }

        // Atomic rename of the `~` temp file to its final name (file mode).
        if let Some(filename) = filename {
            let _ = rename(Self::temp_file(filename), filename);
        }

        let native_response = std::rc::Rc::into_inner(native_response)
            .expect("only a response which refused the credentials is kept");
        Ok(Decision::Done(native_response.inner))
    }

    /// Performs one non-blocking HTTP request via reqwest, enforcing max_file_size and streaming
    /// the body to the `~` temp file when in file mode. Replaces PHP's curl_setopt block + curl I/O.
    async fn send_once(
        &self,
        url: &BStr,
        request: &CurlRequestOptions,
        connection: &ConnectionOptions,
        // CURLOPT_FRESH_CONNECT: a newly built Client has no kept-alive connection to reuse.
        fresh_connect: bool,
        filename: Option<&std::path::Path>,
    ) -> Result<RawResponse, TransportError> {
        let CurlRequestOptions {
            method,
            body,
            timeout_secs,
            headers,
            max_file_size,
        } = request;
        let (body, max_file_size) = (body.clone(), *max_file_size);

        // curl reports a CA file, client certificate or proxy it cannot use as an error of the
        // transfer.
        let client = if fresh_connect {
            build_client(connection)
        } else {
            runtime_client(connection)
        }
        .map_err(TransportError::new)?;

        let reqwest_method = reqwest::Method::from_bytes(method).unwrap_or(reqwest::Method::GET);

        // TODO(http): reqwest parses the URL as text, so a URL that is not valid UTF-8 fails here
        // as a transport error, where curl would send its bytes.
        let Some(url) = utf8_text(url) else {
            return Err(TransportError::new(display_to_bytes(format_args!(
                "URL is not valid UTF-8: {:?}",
                url
            ))));
        };
        // reqwest would percent-encode these
        if url.bytes().any(|byte| byte <= b' ' || byte == 0x7f) {
            return Err(TransportError {
                errno: Some(3),
                ..TransportError::new("URL rejected: Malformed input to a URL function")
            });
        }
        let mut builder = client.request(reqwest_method, url);
        for header in headers {
            if let Some((name, value)) = header.split_once_str(":") {
                // Skip the Connection header reqwest manages itself.
                let name = trim(name);
                if name.eq_ignore_ascii_case(b"connection") {
                    continue;
                }
                builder = builder.header(name.as_slice(), trim(value).as_slice());
            }
        }
        if let Some(timeout_secs) = timeout_secs {
            builder = builder.timeout(std::time::Duration::from_secs(*timeout_secs));
        }
        if let Some(body) = body {
            builder = builder.body(body);
        }

        let resp = self
            .unless_stalled(builder.send())
            .await?
            .map_err(|e| TransportError {
                retryable: e.is_timeout() || e.is_connect() || e.is_request(),
                could_not_connect: could_not_connect(&e),
                ..TransportError::new(display_to_bytes(&e))
            })?;

        let status = resp.status().as_u16() as i64;
        let status_line = bformat!(
            "HTTP/{} {}",
            match resp.version() {
                reqwest::Version::HTTP_09 => "0.9",
                reqwest::Version::HTTP_10 => "1.0",
                reqwest::Version::HTTP_11 => "1.1",
                reqwest::Version::HTTP_2 => "2",
                reqwest::Version::HTTP_3 => "3",
                _ => "1.1",
            },
            display_to_bytes(resp.status())
        );
        // Header lines start with the status line so Response::get_status_message can find it.
        // TODO(http): reqwest drops Content-Encoding and Content-Length from a response it decodes,
        // while curl reports the headers as received.
        let mut headers_out: Vec<BString> = vec![status_line];
        for (k, v) in resp.headers().iter() {
            headers_out.push(bformat!("{}: {}", k.as_str(), v.as_bytes()));
        }

        let body = self
            .read_body_with_limit(resp, url.into(), max_file_size, filename)
            .await?;

        Ok(RawResponse {
            status,
            headers: headers_out,
            body,
        })
    }

    /// Waits for the next part of a transfer, giving up after `stall_timeout` seconds without one,
    /// as CURLOPT_LOW_SPEED_LIMIT and CURLOPT_LOW_SPEED_TIME do.
    async fn unless_stalled<F: std::future::Future>(
        &self,
        part: F,
    ) -> Result<F::Output, TransportError> {
        if self.stall_timeout == 0 {
            return Ok(part.await);
        }

        let mut part = std::pin::pin!(part);
        // Counted second by second: while the event loop itself is blocked, for example by a
        // prompt, the time that passes says nothing about the server.
        for _ in 0..self.stall_timeout {
            if let Ok(output) =
                tokio::time::timeout(std::time::Duration::from_secs(1), part.as_mut()).await
            {
                return Ok(output);
            }
        }

        Err(TransportError {
            errno: Some(28),
            retryable: true,
            is_stalled: true,
            ..TransportError::new(bformat!(
                "Operation too slow. Less than 1 bytes/sec transferred the last {} seconds",
                self.stall_timeout
            ))
        })
    }

    /// Reads the body, enforcing max_file_size, writing to the `~` temp file when in file mode.
    async fn read_body_with_limit(
        &self,
        mut resp: reqwest::Response,
        url: &BStr,
        max_file_size: Option<u64>,
        filename: Option<&std::path::Path>,
    ) -> Result<Body, TransportError> {
        use tokio::io::AsyncWriteExt as _;

        let io_error = |e: std::io::Error| TransportError::new(display_to_bytes(&e));
        let max_file_size_exceeded = |message: BString| TransportError {
            is_max_file_size: true,
            ..TransportError::new(message)
        };

        // TODO(http): reqwest drops the length of a response it decodes, so such a body is only
        // rejected once it has grown over the limit.
        if let Some(max) = max_file_size
            && let Some(content_length) = resp.content_length()
            && content_length > max
        {
            return Err(max_file_size_exceeded(bformat!(
                "Maximum allowed download size reached. Content-length header indicates {content_length} bytes. Allowed {max} bytes for {}",
                Url::sanitize(url)
            )));
        }

        let mut written: u64 = 0;
        enum Sink {
            File(tokio::fs::File),
            Memory(Vec<u8>),
        }
        let mut sink = match filename {
            Some(f) => Sink::File(
                tokio::fs::File::create(Self::temp_file(f))
                    .await
                    .map_err(io_error)?,
            ),
            None => Sink::Memory(Vec::new()),
        };

        loop {
            let chunk = match self.unless_stalled(resp.chunk()).await? {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(e) => return Err(TransportError::new(display_to_bytes(&e))),
            };
            written += chunk.len() as u64;
            if let Some(max) = max_file_size
                && written > max
            {
                return Err(max_file_size_exceeded(bformat!(
                    "Maximum allowed download size reached. Downloaded {written} of allowed {max} bytes for {}",
                    Url::sanitize(url)
                )));
            }
            match &mut sink {
                Sink::File(f) => f.write_all(&chunk).await.map_err(io_error)?,
                Sink::Memory(buf) => buf.extend_from_slice(&chunk),
            }
        }

        Ok(match sink {
            Sink::File(mut f) => {
                // tokio's File returns from write_all once the blocking write is queued, so the
                // tail of the body can still be in flight after the loop above. flush waits for it
                // and reports its error; without it the caller renames and copies a short file.
                f.flush().await.map_err(io_error)?;
                Body::File
            }
            Sink::Memory(buf) => Body::Memory(buf),
        })
    }

    fn handle_redirect(
        &self,
        url: &BStr,
        attributes: &IndexMap<BString, PhpMixed>,
        response: &NativeHttpResponse,
    ) -> anyhow::Result<Result<BString, Box<TransportException>>> {
        let mut target_url = BString::default();
        if let Some(location_header) = response.inner.get_header(BStr::new("location"))
            && !location_header.is_empty()
        {
            let location_parsed = parse_url(&location_header);
            if boolval(
                &location_parsed
                    .as_ref()
                    .and_then(|parsed| parsed.scheme.as_ref()),
            ) {
                // Absolute URL; e.g. https://example.com/composer
                target_url = location_header;
            } else if boolval(
                &location_parsed
                    .as_ref()
                    .and_then(|parsed| parsed.host.as_ref()),
            ) {
                // Scheme relative; e.g. //example.com/foo
                target_url = bformat!(
                    "{}:{location_header}",
                    parse_url(url)
                        .and_then(|parsed| parsed.scheme)
                        .unwrap_or_default()
                );
            } else if location_header.starts_with(b"/") {
                // Absolute path; e.g. /foo
                let url_host = parse_url(url).and_then(|parsed| parsed.host);
                let url_host_str = url_host.unwrap_or_default();
                target_url = preg_replace(
                    bformat!(
                        "{{^(.+(?://|@){}(?::\\d+)?)(?:[/\\?].*)?$}}",
                        preg_quote(url_host_str, None)
                    ),
                    bformat!("\\1{location_header}"),
                    url,
                );
            } else {
                // Relative path; e.g. foo
                target_url = preg_replace(
                    php_regex!(r"{^(.+/)[^/?]*(?:\?.*)?$}"),
                    bformat!("\\1{location_header}"),
                    url,
                );
            }
        }

        if !target_url.is_empty() {
            if !Url::is_allowed_redirect(&target_url) {
                return Ok(Err(Box::new(TransportException::new(
                    bformat!(
                        "Could not follow the redirect to \"{}\" because only http and https redirects are supported.",
                        Url::sanitize(target_url)
                    ),
                    0,
                ))));
            }

            self.io.write_error_with_verbosity(
                bformat!(
                    "Following redirect ({}) {}",
                    attributes
                        .get(B("redirects"))
                        .and_then(|v| v.as_int())
                        .unwrap_or(0)
                        + 1,
                    Url::sanitize(target_url.clone())
                ),
                DEBUG,
            );

            return Ok(Ok(target_url));
        }

        Ok(Err(Box::new(TransportException::new(
            bformat!(
                "The \"{}\" file could not be downloaded, got redirect without Location ({})",
                Url::sanitize(url),
                response.inner.get_status_message().unwrap_or_default()
            ),
            0,
        ))))
    }

    /// GitHub can refuse a token for a public repository, for example when its organization forbids classic tokens,
    /// see <https://github.com/composer/composer/issues/12915>
    fn is_retry_without_auth_needed(
        &self,
        job: &Job,
        attributes: &IndexMap<BString, PhpMixed>,
        response: &Response,
    ) -> anyhow::Result<bool> {
        if response.get_status_code() != 403
            || !attributes
                .get(B("retryAuthFailure"))
                .and_then(PhpMixed::as_bool)
                .unwrap_or(false)
            || attributes.get(B("authRetries")).and_then(PhpMixed::as_int) != Some(0)
            || job.auth_failure.is_some()
            || !in_array_strict(
                PhpMixed::string(job.origin.clone()),
                &self.config.get_list("github-domains")?,
            )
            || !job.authenticated
        {
            return Ok(false);
        }

        // a rate limit or a missing SSO authorization is reported by AuthHelper::prompt_auth_if_needed()
        // secondary rate limits come with a Retry-After and quota left, the token is not their cause either
        Ok(response
            .get_header(BStr::new("x-ratelimit-remaining"))
            .is_none_or(|remaining| remaining != "0")
            && response.get_header(BStr::new("retry-after")).is_none()
            && !preg_is_match(
                php_regex!(r"{^required\b}i"),
                response
                    .get_header(BStr::new("x-github-sso"))
                    .unwrap_or_default(),
            ))
    }

    /// Identifies the repository a GitHub API URL is about, or its owner.
    fn get_repository_key(origin: &BStr, url: &BStr, owner_only: bool) -> Option<BString> {
        let matches = preg_match(
            php_regex!(r"{^https?://[^/]+/(?:api/v3/)?repos/([^/]+)/([^/?]+)}"),
            url,
        )?;
        let owner = BStr::new(matches.get(1).unwrap_or_default());
        let name = BStr::new(matches.get(2).unwrap_or_default());

        Some(strtolower(if owner_only {
            bformat!("{origin}/{owner}")
        } else {
            bformat!("{origin}/{owner}/{name}")
        }))
    }

    fn is_authenticated_retry_needed(
        &self,
        job: &Job,
        filename: Option<&std::path::Path>,
        attributes: &IndexMap<BString, PhpMixed>,
        response: &NativeHttpResponse,
    ) -> anyhow::Result<Result<PromptAuthResult, Box<TransportException>>> {
        let url = job.url.as_bstr();
        let origin = job.origin.as_bstr();

        let mut response = response;
        // the request failed without credentials too, so report why GitHub refused the token
        if let Some(auth_failure) = &job.auth_failure
            && matches!(response.inner.get_status_code(), 401 | 403 | 404)
        {
            // unless the repository is known to be public, as its 404s are then about the file or ref
            if response.inner.get_status_code() != 404
                || Self::get_repository_key(origin, url, false)
                    .is_none_or(|repo_key| !self.public_repositories.borrow().contains(&repo_key))
            {
                response = auth_failure;
            }
        }

        let retry_auth_failure = attributes
            .get(B("retryAuthFailure"))
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let auth_retries = attributes
            .get(B("authRetries"))
            .and_then(|b| b.as_int())
            .unwrap_or(0);

        if in_array_loose(
            response.inner.get_status_code(),
            &[PhpMixed::Int(401), PhpMixed::Int(403)],
        ) && retry_auth_failure
        {
            let status_message = response.inner.get_status_message();
            let result = self.auth_helper.borrow_mut().prompt_auth_if_needed(
                url,
                origin,
                response.inner.get_status_code(),
                status_message.as_ref().map(|message| message.as_bstr()),
                response.inner.get_headers().clone(),
                auth_retries,
                response.inner.get_body().map(BStr::new),
            )?;

            if result.retry {
                return Ok(Ok(result));
            }
        }

        let location_header = response.inner.get_header(BStr::new("location"));
        let mut needs_auth_retry: Option<&'static BStr> = None;

        // check for bitbucket login page asking to authenticate
        if origin == "bitbucket.org"
            && !self.auth_helper.borrow().is_public_bit_bucket_download(url)
            && substr(url, -4, None) == ".zip"
            && (location_header.is_none()
                || substr(location_header.as_ref().unwrap(), -4, None) != ".zip")
            && preg_is_match(
                php_regex!(r"{^text/html\b}i"),
                response
                    .inner
                    .get_header(BStr::new("content-type"))
                    .unwrap_or_default(),
            )
        {
            needs_auth_retry = Some(BStr::new(
                "Bitbucket requires authentication and it was not provided",
            ));
        }

        // check for gitlab 404 when downloading archives
        if response.inner.get_status_code() == 404
            && in_array_strict(
                PhpMixed::string(origin),
                &self.config.get_list("gitlab-domains")?,
            )
            && strpos(url, "archive.zip").is_some()
        {
            needs_auth_retry = Some(BStr::new(
                "GitLab requires authentication and it was not provided",
            ));
        }

        if let Some(msg) = needs_auth_retry {
            if retry_auth_failure {
                let result = self.auth_helper.borrow_mut().prompt_auth_if_needed(
                    url,
                    origin,
                    401,
                    None,
                    Vec::new(),
                    auth_retries,
                    None,
                )?;
                if result.retry {
                    return Ok(Ok(result));
                }
            }

            return Ok(Err(self.fail_response(
                url,
                filename,
                response,
                msg.as_bytes(),
                false,
            )));
        }

        Ok(Ok(PromptAuthResult {
            retry: false,
            store_auth: StoreAuth::Bool(false),
        }))
    }

    fn is_retryable_method(
        options: &StreamContextOptions,
        attributes: &IndexMap<BString, PhpMixed>,
    ) -> bool {
        Self::method_is_get(options)
            || attributes
                .get(B("idempotent"))
                .and_then(PhpMixed::as_bool)
                .unwrap_or(false)
    }

    /// Decides whether a 4xx/5xx response should be retried, and how long to wait beforehand
    fn is_status_code_retry_needed(
        &self,
        url: &BStr,
        options: &StreamContextOptions,
        attributes: &IndexMap<BString, PhpMixed>,
        response: &Response,
    ) -> StatusCodeRetry {
        let no_retry = StatusCodeRetry {
            retry: false,
            delay: None,
        };

        if !Self::is_retryable_method(options, attributes) {
            return no_retry;
        }

        let retries = attributes
            .get(B("retries"))
            .and_then(PhpMixed::as_int)
            .unwrap_or(0);
        if retries >= self.max_retries {
            return no_retry;
        }

        let status_code = response.get_status_code();
        let mut retry_after = Self::get_retry_after_delay(response);

        let retryable_by_status = matches!(
            status_code,
            423 | 425 | 500 | 502 | 503 | 504 | 507 | 510
        )
            // codeload.github.com intermittently returns 400 on reused connections, retry those specifically, see #12958
            || (status_code == 400
                && parse_url(url)
                    .and_then(|parsed| parsed.host)
                    .is_some_and(|host| host == "codeload.github.com"));

        // a rate limit is only retried when the server said when to come back
        let retryable_by_header = status_code == 429 && retry_after.is_some();

        if !retryable_by_status && !retryable_by_header {
            return no_retry;
        }

        // an interval beyond the cap is not waited for: a status which is retryable anyway falls
        // back to the usual backoff, a rate limit has nothing else to go on and fails
        if retry_after.is_some_and(|retry_after| retry_after > Self::MAX_RETRY_AFTER) {
            if !retryable_by_status {
                return no_retry;
            }

            retry_after = None;
        }

        // a wait of 0s is no wait, so the usual backoff spaces such retries out instead
        StatusCodeRetry {
            retry: true,
            delay: retry_after
                .filter(|retry_after| *retry_after > 0)
                .map(|retry_after| retry_after as f64),
        }
    }

    /// Reads the Retry-After header, in either of the forms RFC 9110 allows, as a number of seconds
    /// to wait
    fn get_retry_after_delay(response: &Response) -> Option<i64> {
        let retry_after = response.get_header(BStr::new("retry-after"))?;

        // more digits would overflow an int, and are no interval anyone can mean
        if preg_is_match(php_regex!(r"{^\d{1,9}$}"), &retry_after) {
            return Some(intval(&PhpMixed::string(retry_after)));
        }

        // a date which has already passed means the wait is over and we can retry straight away
        date_create_from_http_date(&retry_after)
            .map(|retry_at| 0.max(retry_at.timestamp() - time()))
    }

    /// A Retry-After speaks for the whole origin, so a retry also waits for a later hold the origin
    /// asked for
    fn get_due_at(&self, delayed_job: &DelayedJob) -> f64 {
        delayed_job
            .at
            .max(self.held_until(delayed_job.origin.as_bstr()))
    }

    /// Waits until a retry may be started. `retries` is the retry count it is started with.
    ///
    /// Only the future of the request being retried waits here, so the other transfers go on, which
    /// PHP needs `restartDueJobs()` and a shortened `curl_multi_select()` for.
    async fn restart_job_with_delay(
        &self,
        origin: &BStr,
        retries: i64,
        retry_after: Option<f64>,
        status_code: i64,
    ) {
        let now = microtime();
        let delay = if let Some(retry_after) = retry_after {
            let until = now + retry_after;
            let mut origins = self.retry_after_origins.borrow_mut();
            match origins.get_mut(origin) {
                Some(retry_after_origin) if retry_after_origin.until > now => {
                    retry_after_origin.until = retry_after_origin.until.max(until);
                }
                // a hold which has already run out is over, so the origin is announced anew rather than extended
                _ => {
                    origins.insert(
                        origin.to_owned(),
                        RetryAfterOrigin {
                            status_code,
                            announced: false,
                            until,
                        },
                    );
                }
            }
            retry_after
        } else if retries >= 3 {
            0.5 // half a second delay for 3rd retry and beyond
        } else if retries >= 2 {
            0.1 // 100ms delay for 2nd retry
        } else {
            0.0 // no delay for the first retry
        };

        if delay <= 0.0 && self.held_until(origin) <= now {
            return;
        }

        let id = self.next_delayed_job_id.get();
        self.next_delayed_job_id.set(id + 1);
        self.delayed_jobs.borrow_mut().insert(
            id,
            DelayedJob {
                origin: origin.to_owned(),
                at: now + delay,
            },
        );
        let _guard = DelayedJobGuard {
            downloader: self,
            id,
        };
        self.delayed_jobs_changed.notify_waiters();

        // PHP announces the waits once every response a tick received has been handled, so that the
        // message counts them all.
        tokio::task::yield_now().await;
        self.announce_retry_after_waits();

        loop {
            let changed = self.delayed_jobs_changed.notified();
            let remaining = self.get_due_at(&self.delayed_jobs.borrow()[&id]) - microtime();
            if remaining <= 0.0 {
                break;
            }
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs_f64(remaining), changed).await;
        }
    }

    /// Tells the user when an origin asked for requests to be retried later, once per origin and
    /// episode
    ///
    /// The wait can last up to MAX_RETRY_AFTER seconds, which without a word would look like a hang
    fn announce_retry_after_waits(&self) {
        let now = microtime();
        let mut messages = Vec::new();
        let announced: Vec<BString> = self
            .retry_after_origins
            .borrow()
            .iter()
            .filter(|(_, retry_after_origin)| !retry_after_origin.announced)
            .filter_map(|(origin, retry_after_origin)| {
                let mut pending = 0;
                let mut last_due = now;
                for delayed_job in self.delayed_jobs.borrow().values() {
                    if delayed_job.origin == *origin {
                        pending += 1;
                        last_due = last_due.max(self.get_due_at(delayed_job));
                    }
                }

                if pending == 0 {
                    return None;
                }

                let reason = if retry_after_origin.status_code == 429 {
                    BString::from("is rate limiting requests")
                } else {
                    bformat!(
                        "responded with status code {}",
                        retry_after_origin.status_code
                    )
                };
                messages.push(bformat!(
                    "<warning>{origin} {reason} ({pending} pending), waiting {}s before retrying</warning>",
                    (last_due - now).ceil() as i64
                ));

                Some(origin.clone())
            })
            .collect();
        for origin in announced {
            self.retry_after_origins.borrow_mut()[&origin].announced = true;
        }
        for message in messages {
            self.io.write_error(message);
        }
    }

    fn fail_response(
        &self,
        url: &BStr,
        filename: Option<&std::path::Path>,
        response: &NativeHttpResponse,
        error_message: &[u8],
        warnings_output: bool,
    ) -> Box<TransportException> {
        if let Some(filename) = filename {
            let _ = unlink(Self::temp_file(filename));
        }

        let mut details = BString::default();
        // skip dumping the raw JSON body when ResponseWarnings::output() already presented it cleanly, to avoid duplicate/messy output
        if !warnings_output && Self::is_json_response(&response.inner) {
            let body = response.inner.get_body().unwrap_or_default();
            details = bformat!(
                ":{PHP_EOL}{}{}",
                substr(body, 0, Some(200)),
                if strlen(body) > 200 { "..." } else { "" }
            );
        }

        Box::new(TransportException::new(
            bformat!(
                "The \"{}\" file could not be downloaded ({}){details}",
                Url::sanitize(url),
                error_message.as_bstr()
            ),
            response.inner.get_status_code(),
        ))
    }

    /// Describes why a 4xx/5xx response failed the request
    ///
    /// A Retry-After which is longer than we wait for is spelled out, as it tells the user whether
    /// trying again straight away can help or whether to come back later.
    fn get_status_failure_message(response: &Response) -> BString {
        let mut message = response.get_status_message().unwrap_or_default();
        if let Some(retry_after) = Self::get_retry_after_delay(response)
            && retry_after > Self::MAX_RETRY_AFTER
        {
            message.extend_from_slice(&bformat!(
                ", the server asked to retry in {retry_after}s which is longer than the {}s Composer is willing to wait, try again later",
                Self::MAX_RETRY_AFTER
            ));
        }

        message
    }

    fn is_json_response(response: &Response) -> bool {
        matches!(
            strtolower(
                response
                    .get_header(BStr::new("content-type"))
                    .unwrap_or_default()
            )
            .as_slice(),
            b"application/json" | b"application/json; charset=utf-8"
        )
    }

    /// For testing only: invoke the private `get_retry_after_delay`.
    pub fn __get_retry_after_delay(response: &Response) -> Option<i64> {
        Self::get_retry_after_delay(response)
    }

    /// For testing only: invoke the private `is_status_code_retry_needed`, answering its `retry` and
    /// `delay`.
    pub fn __is_status_code_retry_needed(
        &self,
        url: &BStr,
        options: &StreamContextOptions,
        retries: i64,
        idempotent: bool,
        response: &Response,
    ) -> (bool, Option<f64>) {
        let attributes = IndexMap::from([
            ("idempotent".into(), PhpMixed::Bool(idempotent)),
            ("retries".into(), PhpMixed::Int(retries)),
        ]);
        let result = self.is_status_code_retry_needed(url, options, &attributes, response);
        (result.retry, result.delay)
    }

    /// For testing only: invoke the private `is_retryable_method`.
    pub fn __is_retryable_method(options: &StreamContextOptions, idempotent: bool) -> bool {
        Self::is_retryable_method(
            options,
            &IndexMap::from([("idempotent".into(), PhpMixed::Bool(idempotent))]),
        )
    }

    /// For testing only: the job of a request whose `authFailure` attribute is `auth_failure`.
    fn job_for_testing(url: &BStr, origin: &BStr, auth_failure: Option<Response>) -> Job {
        Job {
            url: url.to_owned(),
            origin: origin.to_owned(),
            options: StreamContextOptions::new(),
            auth_failure: auth_failure
                .map(|response| std::rc::Rc::new(Self::native_response_for_testing(response))),
            authenticated: false,
        }
    }

    /// For testing only: `response` as `is_authenticated_retry_needed` takes it.
    fn native_response_for_testing(response: Response) -> NativeHttpResponse {
        let (url, code, headers, body) = response.into_parts();
        NativeHttpResponse::new(url, Some(code), headers, body, IndexMap::new())
    }

    /// For testing only: invoke the private `is_retry_without_auth_needed`.
    pub fn __is_retry_without_auth_needed(
        &self,
        url: &BStr,
        origin: &BStr,
        auth_retries: i64,
        auth_failure: Option<Response>,
        authenticated: bool,
        response: &Response,
    ) -> anyhow::Result<bool> {
        let attributes = IndexMap::from([
            ("retryAuthFailure".into(), PhpMixed::Bool(true)),
            ("authRetries".into(), PhpMixed::Int(auth_retries)),
        ]);
        let job = Job {
            authenticated,
            ..Self::job_for_testing(url, origin, auth_failure)
        };
        self.is_retry_without_auth_needed(&job, &attributes, response)
    }

    /// For testing only: the options a request without options of its own is sent with, and whether
    /// it carries credentials.
    pub fn __authenticate_job(
        &self,
        url: &BStr,
        origin: &BStr,
        auth_failure: Option<Response>,
    ) -> anyhow::Result<(StreamContextOptions, bool)> {
        let attributes = IndexMap::from([
            ("retryAuthFailure".into(), PhpMixed::Bool(true)),
            ("authRetries".into(), PhpMixed::Int(0)),
        ]);
        let mut job = Self::job_for_testing(url, origin, auth_failure);
        let options = self.authenticate_job(&mut job, &attributes)?;
        Ok((options, job.authenticated))
    }

    /// For testing only: whether a job which is restarted with another URL keeps its `authFailure`
    /// attribute.
    pub fn __is_auth_failure_kept_on_restart(
        &self,
        url: &BStr,
        origin: &BStr,
        auth_failure: Response,
        new_url: &BStr,
    ) -> anyhow::Result<bool> {
        let job = Self::job_for_testing(url, origin, Some(auth_failure));
        let auth_failure = job.auth_failure.clone().unwrap();
        let restarted = self.restart_job(job, new_url.to_owned())?;
        Ok(restarted
            .auth_failure
            .is_some_and(|kept| std::rc::Rc::ptr_eq(&kept, &auth_failure)))
    }

    /// For testing only: invoke the private `is_authenticated_retry_needed` for a request that has
    /// already been retried with credentials `auth_retries` times.
    pub fn __is_authenticated_retry_needed(
        &self,
        url: &BStr,
        origin: &BStr,
        auth_retries: i64,
        auth_failure: Option<Response>,
        response: Response,
    ) -> anyhow::Result<PromptAuthResult> {
        let mut attributes = IndexMap::new();
        attributes.insert("retryAuthFailure".into(), PhpMixed::Bool(true));
        attributes.insert("authRetries".into(), PhpMixed::Int(auth_retries));
        let job = Self::job_for_testing(url, origin, auth_failure);
        let response = Self::native_response_for_testing(response);

        self.is_authenticated_retry_needed(&job, None, &attributes, &response)?
            .map_err(|e| (*e).into())
    }

    /// For testing only: invoke the private `restart_job_with_delay`.
    pub async fn __restart_job_with_delay(
        &self,
        origin: &BStr,
        retries: i64,
        retry_after: Option<f64>,
        status_code: i64,
    ) {
        self.restart_job_with_delay(origin, retries, retry_after, status_code)
            .await;
    }

    /// For testing only: invoke the private `announce_retry_after_waits`.
    pub fn __announce_retry_after_waits(&self) {
        self.announce_retry_after_waits();
    }

    /// For testing only: the private `stall_timeout`.
    pub fn __get_stall_timeout(&self) -> u64 {
        self.stall_timeout
    }

    /// For testing only: sets the private `stall_timeout`.
    pub fn __set_stall_timeout(&mut self, stall_timeout: u64) {
        self.stall_timeout = stall_timeout;
    }

    /// For testing only: the origins of the retries waiting for their delay.
    pub fn __get_delayed_job_origins(&self) -> Vec<BString> {
        self.delayed_jobs
            .borrow()
            .values()
            .map(|delayed_job| delayed_job.origin.clone())
            .collect()
    }

    /// For testing only: moves every delayed retry and origin hold into the past, as if their wait
    /// had run out.
    pub fn __let_waits_run_out(&self) {
        for delayed_job in self.delayed_jobs.borrow_mut().values_mut() {
            delayed_job.at = 0.0;
        }
        for retry_after_origin in self.retry_after_origins.borrow_mut().values_mut() {
            retry_after_origin.until = 0.0;
        }
        self.delayed_jobs_changed.notify_waiters();
    }

    /// For testing only: invoke the private `is_json_response`.
    pub fn __is_json_response(response: &Response) -> bool {
        Self::is_json_response(response)
    }

    /// For testing only: invoke the private `get_status_failure_message`.
    pub fn __get_status_failure_message(response: &Response) -> BString {
        Self::get_status_failure_message(response)
    }

    /// The `curl_setopt()` conversions of the options `CurlDownloader` maps to curl options.
    fn curl_request_options(options: &StreamContextOptions) -> anyhow::Result<CurlRequestOptions> {
        let http = options.http();
        let method = http
            .and_then(HttpOptions::method)
            .map_or_else(|| BString::from("GET"), ToPhpString::to_php_string);
        let body = match http.and_then(HttpOptions::content) {
            None => None,
            // TODO(http): curl sends an array CURLOPT_POSTFIELDS as a multipart/form-data body.
            Some(PhpMixed::List(_) | PhpMixed::Array(_)) => {
                return Err(RuntimeException::new(
                    "An array http.content (a multipart/form-data body) is not supported",
                )
                .into());
            }
            Some(content) => Some(content.to_php_string().into()),
        };
        // CURLOPT_TIMEOUT is max(default_socket_timeout, 300) unless http.timeout overrides it,
        // and curl reads 0 as no timeout.
        let timeout_secs = match http.and_then(HttpOptions::timeout) {
            None => Some(300),
            Some(timeout) => u64::try_from(intval(timeout)).ok().filter(|secs| *secs > 0),
        };
        let headers = match http {
            Some(http) if http.header().is_some() => http.header_lines()?,
            _ => Vec::new(),
        };
        let max_file_size = options.max_file_size()?.map(|n| n.max(0) as u64);

        Ok(CurlRequestOptions {
            method,
            body,
            timeout_secs,
            headers,
            max_file_size,
        })
    }

    /// The `ssl` part of PHP's `curl_setopt` loop over `self::$options`, and
    /// `curl_setopt_array($curlHandle, $proxy->getCurlOptions($options['ssl'] ?? []))`.
    fn connection_options(
        url: &BStr,
        options: &StreamContextOptions,
        attributes: &IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<ConnectionOptions> {
        let ssl = options.ssl();
        let isset = |name: &[u8]| ssl.and_then(|ssl| ssl.isset(name));
        let path = |name: &[u8]| {
            isset(name).map(|value| path_from_bytes(&value.to_php_string()).to_owned())
        };
        // curl_setopt() converts the value of a long option with zval_get_long(), and curl reads
        // 0 as off. PHP passes 2 for a `verify_peer_name` of true.
        let enabled = |name: &[u8]| isset(name).is_none_or(|value| intval(value) != 0);

        let proxy = ProxyManager::get_instance()
            .as_ref()
            .expect("ProxyManager::get_instance() always creates the instance")
            .get_proxy_for_request(url)?;
        let proxy_options =
            proxy.get_curl_options(&ssl.map(SslOptions::to_array).unwrap_or_default())?;

        Ok(ConnectionOptions {
            cafile: path(b"cafile"),
            capath: path(b"capath"),
            verify_peer: enabled(b"verify_peer"),
            verify_peer_name: enabled(b"verify_peer_name"),
            local_cert: path(b"local_cert"),
            local_pk: path(b"local_pk"),
            proxy: proxy_options
                .get(&CURLOPT_PROXY)
                .map(ToPhpString::to_php_string)
                .filter(|proxy| !proxy.is_empty()),
            proxy_auth: proxy_options
                .get(&CURLOPT_PROXYUSERPWD)
                .map(ToPhpString::to_php_string),
            ip_resolve: attributes.get(B("ipResolve")).and_then(PhpMixed::as_int),
        })
    }

    fn method_is_get(options: &StreamContextOptions) -> bool {
        match options.http().and_then(HttpOptions::method) {
            None => true,
            Some(method) => matches!(method, PhpMixed::String(method) if method == "GET"),
        }
    }

    /// The `~` file a download is written to before it is renamed to `filename`.
    fn temp_file(filename: &std::path::Path) -> std::path::PathBuf {
        path_from_bytes(&bformat!("{}~", path_to_bytes(filename))).to_owned()
    }
}

/// What one request sends, converted from its options.
#[derive(Debug)]
struct CurlRequestOptions {
    method: BString,
    body: Option<Vec<u8>>,
    /// `None` for no timeout.
    timeout_secs: Option<u64>,
    headers: Vec<BString>,
    max_file_size: Option<u64>,
}

/// A transport-layer failure approximating the curl errno branches PHP inspected.
struct TransportError {
    message: BString,
    /// The curl errno, `None` for the failures of reqwest, which does not expose one.
    errno: Option<i64>,
    retryable: bool,
    /// The analogue of CURLE_COULDNT_CONNECT, see `could_not_connect()`.
    could_not_connect: bool,
    /// The transfer was given up on after the stall timeout.
    is_stalled: bool,
    /// The failure is a max_file_size violation (PHP MaxFileSizeExceededException), not a curl error.
    is_max_file_size: bool,
}

impl TransportError {
    fn new(message: impl Into<BString>) -> Self {
        Self {
            message: message.into(),
            errno: None,
            retryable: false,
            could_not_connect: false,
            is_stalled: false,
            is_max_file_size: false,
        }
    }
}

/// Raw send result before conversion to `NativeHttpResponse`.
struct RawResponse {
    status: i64,
    headers: Vec<BString>,
    body: Body,
}

enum Body {
    /// Body read into memory.
    Memory(Vec<u8>),
    /// Body streamed to the `~` temp file (contents reference the final filename via the job).
    File,
}

impl RawResponse {
    fn into_native_http_response(self, url: &BStr) -> NativeHttpResponse {
        let body = match self.body {
            Body::Memory(b) => Some(b),
            // File mode: PHP stores `$filename.'~'` as the contents string; the actual bytes live
            // on disk. We do not have the filename here, so leave the body empty — the caller's
            // rename/read handling does not consult the body for successful file downloads.
            Body::File => None,
        };
        NativeHttpResponse::new(
            url.to_owned(),
            Some(self.status),
            self.headers,
            body,
            IndexMap::new(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::NullIO;
    use shirabe_php_shim::error_message;
    use std::io::{Read as _, Write as _};

    // Serves one HTTP/1.1 request on a loopback port with a fixed response, and hands the request
    // it received to the returned receiver.
    fn serve_once() -> (std::net::SocketAddr, std::sync::mpsc::Receiver<Vec<u8>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
            sender.send(request).unwrap();
        });
        (addr, receiver)
    }

    fn connection() -> ConnectionOptions {
        ConnectionOptions {
            cafile: None,
            capath: None,
            verify_peer: true,
            verify_peer_name: true,
            local_cert: None,
            local_pk: None,
            proxy: None,
            proxy_auth: None,
            ip_resolve: None,
        }
    }

    fn get(connection: &ConnectionOptions, url: &BStr) -> Result<Vec<u8>, BString> {
        let client = build_client(connection)?;
        let url = utf8_text(url).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let response = client.get(url).send().await?;
                Ok(response.bytes().await?.to_vec())
            })
            .map_err(|e: reqwest::Error| error_chain(&e))
    }

    #[test]
    fn sends_requests_through_the_proxy_with_its_credentials() {
        let (addr, request) = serve_once();
        let connection = ConnectionOptions {
            proxy: Some(bformat!("http://{}", display_to_bytes(addr))),
            proxy_auth: Some(BString::from("us%3Aer:p%40ss:word")),
            ..connection()
        };

        assert_eq!(
            get(&connection, BStr::new("http://example.invalid/foo")).unwrap(),
            b"ok"
        );

        let request = BString::from(request.recv().unwrap());
        assert!(
            request.starts_with(b"GET http://example.invalid/foo HTTP/1.1\r\n"),
            "{request:?}"
        );
        let header = bformat!(
            "proxy-authorization: Basic {}\r\n",
            base64_encode("us:er:p@ss:word")
        );
        assert!(request.contains_str(&header), "{request:?}");
    }

    #[test]
    fn redirects_are_followed_to_http_urls_only() {
        let downloader = NativeHttpDownloader::new(
            std::rc::Rc::new(NullIO::new()),
            std::rc::Rc::new(Config::new(false, None)),
            StreamContextOptions::new(),
            false,
        );
        let handle_redirect = |location: &BStr| {
            let response = NativeHttpResponse::new(
                BString::from("http://example.org/packages.json"),
                Some(302),
                vec![
                    BString::from("HTTP/1.1 302 Found"),
                    bformat!("Location: {location}"),
                ],
                None,
                IndexMap::new(),
            );
            downloader
                .handle_redirect(
                    BStr::new("http://example.org/packages.json"),
                    &IndexMap::new(),
                    &response,
                )
                .unwrap()
        };

        for location in [
            "file://localhost/etc/passwd",
            "phar://archive.phar/file",
            "data://text/plain;base64,Zm9v",
        ] {
            let error = handle_redirect(BStr::new(location)).unwrap_err();
            assert!(
                error_message(&(*error).into())
                    .contains_str("only http and https redirects are supported"),
                "{location}"
            );
        }
        assert_eq!(
            handle_redirect(BStr::new("https://example.org/foo")).unwrap(),
            "https://example.org/foo"
        );
        assert_eq!(
            handle_redirect(BStr::new("/foo")).unwrap(),
            "http://example.org/foo"
        );
    }

    #[tokio::test]
    async fn bad_requests_are_retried_for_codeload_only() {
        let downloader = NativeHttpDownloader::new(
            std::rc::Rc::new(NullIO::new()),
            std::rc::Rc::new(Config::new(false, None)),
            StreamContextOptions::new(),
            false,
        );
        for (url, retries, retried) in [
            ("https://codeload.github.com/foo/bar/zip/1234", 0, true),
            ("https://codeload.github.com/foo/bar/zip/1234", 3, false),
            ("https://example.org/foo/bar/zip/1234", 0, false),
        ] {
            let mut attributes = IndexMap::new();
            attributes.insert(BString::from("retries"), PhpMixed::Int(retries));
            attributes.insert(BString::from("storeAuth"), PhpMixed::Bool(false));
            let decision = downloader
                .decide(
                    Ok(RawResponse {
                        status: 400,
                        headers: vec![BString::from("HTTP/1.1 400 Bad Request")],
                        body: Body::Memory(vec![]),
                    }),
                    &mut NativeHttpDownloader::job_for_testing(
                        BStr::new(url),
                        BStr::new("github.com"),
                        None,
                    ),
                    None,
                    &mut attributes,
                )
                .await
                .unwrap();
            assert_eq!(matches!(decision, Decision::Retry { .. }), retried, "{url}");
        }
    }

    #[test]
    fn ip_resolve_restricts_the_address_family() {
        let (addr, _request) = serve_once();
        let url = bformat!("http://{}/", display_to_bytes(addr));

        let ipv6 = ConnectionOptions {
            ip_resolve: Some(6),
            ..connection()
        };
        assert!(get(&ipv6, url.as_bstr()).is_err());

        let ipv4 = ConnectionOptions {
            ip_resolve: Some(4),
            ..connection()
        };
        assert_eq!(get(&ipv4, url.as_bstr()).unwrap(), b"ok");
    }

    #[tokio::test]
    async fn only_a_failure_to_connect_is_retried_over_ipv4() {
        let url = |scheme: &BStr, addr: std::net::SocketAddr| {
            let url = bformat!("{scheme}://{}/", display_to_bytes(addr));
            utf8_text(&url).unwrap().to_owned()
        };
        let client = build_client(&connection()).unwrap();

        let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = unused.local_addr().unwrap();
        drop(unused);
        let refused = client.get(url("http".into(), addr)).send().await;
        assert!(could_not_connect(&refused.unwrap_err()));

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(b"not a TLS server").unwrap();
        });
        let error = client.get(url("https".into(), addr)).send().await;
        let error = error.unwrap_err();
        assert!(error.is_connect(), "{error:?}");
        assert!(!could_not_connect(&error), "{error:?}");
    }

    #[tokio::test]
    async fn a_retry_after_a_failure_to_connect_forces_ipv4_unless_an_ip_stack_is_chosen() {
        let downloader = NativeHttpDownloader::new(
            std::rc::Rc::new(NullIO::new()),
            std::rc::Rc::new(Config::new(false, None)),
            StreamContextOptions::new(),
            false,
        );
        for (could_not_connect, ip_resolve, expected) in [
            (true, PhpMixed::Null, PhpMixed::Int(4)),
            (true, PhpMixed::Int(6), PhpMixed::Int(6)),
            (false, PhpMixed::Null, PhpMixed::Null),
        ] {
            let mut attributes = IndexMap::from([
                (BString::from("retries"), PhpMixed::Int(0)),
                (BString::from("ipResolve"), ip_resolve),
            ]);
            let decision = downloader
                .decide(
                    Err(TransportError {
                        retryable: true,
                        could_not_connect,
                        ..TransportError::new("failed")
                    }),
                    &mut NativeHttpDownloader::job_for_testing(
                        BStr::new("https://example.org/"),
                        BStr::new("example.org"),
                        None,
                    ),
                    None,
                    &mut attributes,
                )
                .await
                .unwrap();
            assert!(matches!(decision, Decision::Retry { .. }));
            assert_eq!(attributes[B("ipResolve")], expected);
        }
    }

    #[test]
    fn an_unreadable_cafile_fails_to_build_the_client() {
        let connection = ConnectionOptions {
            cafile: Some("/nonexistent/cafile.pem".into()),
            ..connection()
        };
        let message = build_client(&connection).unwrap_err();
        assert!(
            message.contains_str("/nonexistent/cafile.pem"),
            "{message:?}"
        );
    }

    #[test]
    fn reads_the_ssl_options_as_curl_setopt_does() {
        let mut ssl = SslOptions::new();
        ssl.set_cafile("/ca/file.pem");
        ssl.insert("capath", PhpMixed::Null);
        ssl.insert("verify_peer", PhpMixed::string("0"));
        ssl.insert("verify_peer_name", PhpMixed::Bool(true));
        ssl.insert("local_cert", PhpMixed::string("/client.pem"));
        let mut options = StreamContextOptions::new();
        options.set_ssl(ssl);
        let mut attributes = IndexMap::new();
        attributes.insert(BString::from("ipResolve"), PhpMixed::Int(4));

        let connection = NativeHttpDownloader::connection_options(
            BStr::new("https://example.org/"),
            &options,
            &attributes,
        )
        .unwrap();

        assert_eq!(connection.cafile, Some("/ca/file.pem".into()));
        assert_eq!(connection.capath, None);
        assert!(!connection.verify_peer);
        assert!(connection.verify_peer_name);
        assert_eq!(connection.local_cert, Some("/client.pem".into()));
        assert_eq!(connection.local_pk, None);
        assert_eq!(connection.ip_resolve, Some(4));
    }
}
