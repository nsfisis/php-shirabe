//! ref: composer/src/Composer/Downloader/FileDownloader.php sha1:5386d28933434b686029ebdcbb7ed962722b20fd

use crate::cache::Cache;
use crate::config::Config;
use crate::dependency_resolver::operation::{
    InstallOperation, UninstallOperation, UpdateOperation,
};
use crate::downloader::{
    ChangeReportInterface, DownloaderInterface, MaxFileSizeExceededException, TransportException,
};
use crate::event_dispatcher::EventDispatcher;
use crate::exception::IrrecoverableDownloadException;
use crate::installer::BinaryInstaller;
use crate::io::{IOInterface, IOInterfaceWrite, NullIO, VERY_VERBOSE, io_interface};
use crate::package::comparer::Comparer;
use crate::package::{DisplayMode, PackageInterfaceHandle};
use crate::plugin::{
    FileDownloadContext, PluginEvents, PostFileDownloadEvent, PreFileDownloadEvent,
};
use crate::util::{
    Filesystem, HttpDownloader, Platform, ProcessExecutor, StreamContextOptions, Url as UrlUtil,
};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    AnyThrowable, Catch as _, InvalidArgumentException, PATHINFO_BASENAME, PATHINFO_EXTENSION,
    PhpClass, PhpMixed, RuntimeException, ToPhpString, UnexpectedValueException, bformat, chmod,
    dirname, error_message, explode, extension_loaded, file_exists, filesize, hash, hash_file,
    impl_php_class, is_dir, is_executable, parse_url, path_from_bytes, path_to_bytes, pathinfo,
    php_regex, preg_is_match, realpath, rtrim_chars, strlen, strpos, strtolower, strtr, trim,
    umask, usleep,
};

pub static DOWNLOAD_METADATA: std::sync::LazyLock<std::sync::Mutex<IndexMap<BString, PhpMixed>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(IndexMap::new()));

/// Collects response headers when running on GH Actions
pub static RESPONSE_HEADERS: std::sync::LazyLock<
    std::sync::Mutex<IndexMap<BString, Vec<BString>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(IndexMap::new()));

/// Base downloader for files
#[derive(Debug)]
pub struct FileDownloader {
    pub(crate) io: std::cell::RefCell<std::rc::Rc<dyn IOInterface>>,
    pub(crate) config: std::rc::Rc<Config>,
    http_downloader: std::rc::Rc<HttpDownloader>,
    pub(crate) filesystem: std::rc::Rc<Filesystem>,
    cache: Option<std::rc::Rc<std::cell::RefCell<Cache>>>,
    event_dispatcher: Option<std::rc::Rc<EventDispatcher>>,
    pub(crate) process: std::rc::Rc<ProcessExecutor>,
    last_cache_writes: std::sync::Mutex<IndexMap<BString, BString>>,
    additional_cleanup_paths: std::cell::RefCell<IndexMap<BString, Vec<std::path::PathBuf>>>,
}

impl_php_class!(FileDownloader, r"Composer\Downloader\FileDownloader");

impl FileDownloader {
    pub fn reset_download_metadata() {
        DOWNLOAD_METADATA.lock().unwrap().clear();
    }

    pub fn download_metadata() -> IndexMap<BString, PhpMixed> {
        DOWNLOAD_METADATA.lock().unwrap().clone()
    }

    /// Constructor.
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        config: std::rc::Rc<Config>,
        http_downloader: std::rc::Rc<HttpDownloader>,
        event_dispatcher: Option<std::rc::Rc<EventDispatcher>>,
        cache: Option<std::rc::Rc<std::cell::RefCell<Cache>>>,
        filesystem: Option<std::rc::Rc<Filesystem>>,
        process: Option<std::rc::Rc<ProcessExecutor>>,
    ) -> anyhow::Result<Self> {
        let process =
            process.unwrap_or_else(|| std::rc::Rc::new(ProcessExecutor::new(Some(io.clone()))));
        let filesystem =
            filesystem.unwrap_or_else(|| std::rc::Rc::new(Filesystem::new(Some(process.clone()))));

        let this = Self {
            io: std::cell::RefCell::new(io),
            config,
            http_downloader,
            event_dispatcher,
            cache,
            process,
            filesystem,
            last_cache_writes: std::sync::Mutex::new(IndexMap::new()),
            additional_cleanup_paths: std::cell::RefCell::new(IndexMap::new()),
        };

        if let Some(cache) = &this.cache
            && cache.borrow().gc_is_necessary()
        {
            this.io
                .borrow()
                .write_error_with_verbosity("Running cache garbage collection", VERY_VERBOSE);
            let ttl = this.config.get_cache_files_ttl();
            let max_size = this.config.get_cache_files_maxsize()?;
            cache.borrow_mut().gc(ttl, max_size);
        }

        Ok(this)
    }

    /// Shared body of `ChangeReportInterface::get_local_changes`.
    ///
    /// PHP's `getLocalChanges` calls `$this->download()` / `$this->install()`, which late-bind
    /// to the concrete downloader class (e.g. `ArchiveDownloader::install` extracts the archive
    /// instead of copying the dist file). The Rust port embeds the parent class as `inner`, so
    /// delegating downloaders must pass themselves as `this` to preserve that dispatch.
    pub(crate) async fn base_get_local_changes(
        &self,
        this: &dyn DownloaderInterface,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<bstr::BString>> {
        let prev_io =
            std::mem::replace(&mut *self.io.borrow_mut(), std::rc::Rc::new(NullIO::new()));
        self.io.borrow().load_configuration(&self.config)?;

        let target_dir = Filesystem::trim_trailing_slash(path);
        // PHP attaches an onRejected handler to capture the error and drives the promise via
        // httpDownloader->wait() / process->wait(); awaiting the download/install futures
        // surfaces a rejection directly as the Err captured below.
        let compare_dir =
            std::path::PathBuf::from(path_from_bytes(&bformat!("{target_dir}_compare")));
        let result: anyhow::Result<BString> = async {
            if is_dir(&compare_dir) {
                self.filesystem.remove_directory(&compare_dir)?;
            }

            this.download_with_output(package.clone(), &compare_dir, None, false)
                .await?;
            this.install_with_output(package.clone(), &compare_dir, false)
                .await?;

            let mut comparer = Comparer::new();
            comparer.set_source(compare_dir.clone());
            comparer.set_update(target_dir.clone());
            comparer.do_compare()?;
            let output = comparer.get_changed_as_string(true, false);
            self.filesystem.remove_directory(&compare_dir)?;
            Ok(output)
        }
        .await;

        *self.io.borrow_mut() = prev_io;

        let (e, output) = match result {
            Ok(output) => (None, output),
            Err(err) => (Some(err), BString::default()),
        };

        if let Some(err) = e {
            if self.io.borrow().is_debug() {
                return Err(err);
            }

            return Ok(Some(bformat!(
                "Failed to detect changes: [{}] {}",
                AnyThrowable::of(&err)
                    .map_or_else(|| BStr::new("Exception"), PhpClass::php_class_name),
                error_message(&err)
            )));
        }

        let output = trim(&output);

        Ok(if strlen(&output) > 0 {
            Some(output)
        } else {
            None
        })
    }

    /// Shared body of `DownloaderInterface::update`; see `base_get_local_changes` for why the
    /// concrete downloader is threaded in as `this`. The appendix is computed by the caller
    /// because `getInstallOperationAppendix` is protected and not part of `DownloaderInterface`.
    pub(crate) async fn base_update(
        &self,
        this: &dyn DownloaderInterface,
        install_operation_appendix: &BStr,
        initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.io.borrow().write_error(bformat!(
            "  - {}{install_operation_appendix}",
            UpdateOperation::format(initial.clone(), target.clone(), false)
        ));

        // PHP: return $this->remove($initial, $path, false)->then(fn () => $this->install($target, $path, false));
        let _ = this.remove_with_output(initial, path, false).await?;
        this.install_with_output(target, path, false).await
    }

    /// Shared body of `DownloaderInterface::download`. `validate_downloaded_file` checks that a
    /// downloaded file is usable, e.g. not truncated, before it is written to the cache; it is
    /// passed in because `validateDownloadedFile` is protected and not part of
    /// `DownloaderInterface`. A TransportException from it makes the file get downloaded again.
    pub(crate) async fn base_download(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        _prev_package: Option<PackageInterfaceHandle>,
        output: bool,
        validate_downloaded_file: &dyn Fn(
            &PackageInterfaceHandle,
            &std::path::Path,
        ) -> anyhow::Result<()>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        if package.get_dist_url().is_none() {
            return Err(InvalidArgumentException::new(BString::from(
                "The given package is missing url information",
            ))
            .into());
        }

        let cache_key_generator = |package: PackageInterfaceHandle, key: &BStr| -> BString {
            let cache_key = hash("sha1", key);

            bformat!(
                "{}/{cache_key}.{}",
                package.get_name(),
                package.get_dist_type().unwrap_or_default()
            )
        };

        // scheme://host:port of a URL, with default ports normalized, used to decide whether a
        // candidate URL belongs to the same origin as the repository the package was resolved from
        let url_origin = |url: &BStr| -> BString {
            let Some((parts, host)) = parse_url(url).and_then(|mut parts| {
                let host = parts.host.take()?;
                Some((parts, host))
            }) else {
                return BString::default();
            };
            let scheme = parts.scheme.map(strtolower).unwrap_or_default();
            let host = strtolower(host);
            let port = parts.port.or(match scheme.as_slice() {
                b"http" => Some(80),
                b"https" => Some(443),
                b"ftp" => Some(21),
                b"ftps" => Some(990),
                _ => None,
            });

            match port {
                Some(port) => bformat!("{scheme}://{host}:{port}"),
                None => bformat!("{scheme}://{host}"),
            }
        };

        let mut retries: i64 = 3;
        let dist_urls = package.get_dist_urls();
        // @var array<array{base: non-empty-string, processed: non-empty-string, cacheKey: string}> $urls
        let mut urls: Vec<UrlEntry> = vec![];
        for url in dist_urls {
            let processed_url = self.process_url(package.clone(), &url)?;
            let cache_key = cache_key_generator(package.clone(), processed_url.as_bstr());
            urls.push(UrlEntry {
                base: url,
                processed: processed_url,
                // we use the complete download url here to avoid conflicting entries
                // from different packages, which would potentially allow a given package
                // in a third party repo to pre-populate the cache for the same package in
                // packagist for example.
                cache_key,
            });
        }
        debug_assert!(!urls.is_empty());

        // repository http headers may carry credentials, so remember the canonical dist origin
        // to ensure they are only ever sent to the repository's own origin, not to a dist mirror
        let canonical_dist_url =
            self.process_url(package.clone(), package.get_dist_url().unwrap_or_default())?;
        let canonical_dist_origin = url_origin(canonical_dist_url.as_bstr());

        let file_name = self.get_file_name(package.clone(), path)?;
        self.filesystem.ensure_directory_exists(path)?;
        let dir_of_file = dirname(path_to_bytes(&file_name));
        self.filesystem
            .ensure_directory_exists(path_from_bytes(&dir_of_file))?;

        // The PHP $download/$accept/$reject closures form a retry loop driven by recursion; here it
        // is expressed as a loop. $reject's "return $download()" maps to `continue`, "throw" to
        // `return Err`, and the success path runs the verification block and returns the file name.
        loop {
            // === $download() ===
            let mut url = urls[0].clone();

            if let Some(event_dispatcher) = self.event_dispatcher.as_ref() {
                let pre_file_download_event = std::rc::Rc::new(PreFileDownloadEvent::new(
                    PluginEvents::PRE_FILE_DOWNLOAD.to_php_string(),
                    self.http_downloader.clone(),
                    url.processed.clone(),
                    "package".into(),
                    Some(FileDownloadContext::Package(package.clone())),
                ));
                let pre_file_download_event_name = pre_file_download_event.get_name().to_owned();
                event_dispatcher.dispatch(
                    Some(pre_file_download_event_name.as_ref()),
                    Some(pre_file_download_event.clone()),
                )?;
                if let Some(custom_cache_key) = pre_file_download_event.get_custom_cache_key() {
                    url.cache_key =
                        cache_key_generator(package.clone(), custom_cache_key.as_bstr());
                } else if pre_file_download_event.get_processed_url() != url.processed {
                    url.cache_key = cache_key_generator(
                        package.clone(),
                        pre_file_download_event.get_processed_url().as_bstr(),
                    );
                }
                url.processed = pre_file_download_event.get_processed_url();
            }

            urls[0] = url.clone();

            let checksum = package.get_dist_sha1_checksum();
            let cache_key = url.cache_key.clone();

            // use from cache if it is present and has a valid checksum or we have no checksum to check against
            let mut from_cache = false;
            if let Some(cache) = self.cache.clone() {
                let checksum_matches = match checksum.as_ref() {
                    None => true,
                    Some(c) if c.is_empty() => true,
                    Some(c) => cache.borrow_mut().sha1(&cache_key).as_ref() == Some(c),
                };
                if checksum_matches && cache.borrow_mut().copy_to(&cache_key, &file_name)? {
                    from_cache = true;
                }
            }

            if from_cache {
                if output {
                    self.io.borrow().write_error_with_verbosity(
                        bformat!(
                            "  - Loading <info>{}</info> (<comment>{}</comment>) from cache",
                            package.get_name(),
                            package.get_full_pretty_version(true, DisplayMode::SourceRefIfDev)
                        ),
                        io_interface::VERY_VERBOSE,
                    );
                }
                // mark the file as having been written in cache even though it is only read from cache, so that if
                // the cache is corrupt the archive will be deleted and the next attempt will re-download it
                // see https://github.com/composer/composer/issues/10028
                if let Some(cache) = self.cache.as_ref()
                    && !cache.borrow().is_read_only()
                {
                    self.last_cache_writes
                        .lock()
                        .unwrap()
                        .insert(package.get_name(), cache_key.clone());
                }
            } else {
                if output {
                    self.io.borrow().write_error(bformat!(
                        "  - Downloading <info>{}</info> (<comment>{}</comment>)",
                        package.get_name(),
                        package.get_full_pretty_version(true, DisplayMode::SourceRefIfDev)
                    ));
                }

                let mut transport_options = StreamContextOptions::from_array(
                    std::rc::Rc::unwrap_or_clone(package.get_transport_options()),
                )?;
                // do not send repository http headers (which may carry credentials) to a dist
                // mirror on a different origin than the repository the package was resolved from,
                // an origin which cannot be determined never matches
                if transport_options
                    .http()
                    .is_some_and(|http| http.header().is_some())
                    && (canonical_dist_origin.is_empty()
                        || url_origin(url.processed.as_bstr()) != canonical_dist_origin)
                {
                    let http = transport_options.http_mut();
                    http.remove("header");
                    if http.is_empty() {
                        transport_options.remove("http");
                    }
                }

                let add_copy_result = self
                    .http_downloader
                    .add_copy(&url.processed, &file_name, transport_options)
                    .await;
                let result = match add_copy_result {
                    Ok(mut response) => {
                        // === $accept($response) ===
                        let cache_key = urls[0].cache_key.clone();
                        let file_size = match filesize(&file_name) {
                            Some(size) => PhpMixed::Int(size),
                            None => PhpMixed::string(
                                response
                                    .get_header(BStr::new("Content-Length"))
                                    .unwrap_or_else(|| "?".into()),
                            ),
                        };
                        DOWNLOAD_METADATA
                            .lock()
                            .unwrap()
                            .insert(package.get_name(), file_size);

                        if Platform::get_env("GITHUB_ACTIONS").is_some()
                            && Platform::get_env("COMPOSER_TESTS_ARE_RUNNING").is_none()
                        {
                            RESPONSE_HEADERS
                                .lock()
                                .unwrap()
                                .insert(package.get_name(), response.get_headers().clone());
                        }

                        let validation = validate_downloaded_file(&package, &file_name);
                        if let Err(e) = &validation {
                            if !e.is_instanceof::<TransportException>() {
                                return validation.map(|()| None);
                            }

                            // a broken file from a local source will not get better by downloading it again
                            if !preg_is_match(php_regex!("{^https?://}i"), &urls[0].processed) {
                                retries = 0;
                            } else if retries > 0 {
                                self.io.borrow().write_error(bformat!(
                                    "    <warning>{}, retrying</warning>",
                                    error_message(e)
                                ));
                            }
                        } else if let Some(cache) = self.cache.as_ref()
                            && !cache.borrow().is_read_only()
                        {
                            self.last_cache_writes
                                .lock()
                                .unwrap()
                                .insert(package.get_name(), cache_key.clone());
                            cache.borrow_mut().copy_from(&cache_key, &file_name);
                        }

                        response.collect();
                        validation
                    }
                    Err(e) => Err(e),
                };
                if let Err(e) = result {
                    {
                        // === $reject($e) ===
                        // clean up
                        if file_exists(&file_name) {
                            self.filesystem.unlink(&file_name)?;
                        }
                        self.clear_last_cache_write(package.clone());

                        if e.is_instanceof::<IrrecoverableDownloadException>() {
                            return Err(e);
                        }

                        if e.is_instanceof::<MaxFileSizeExceededException>() {
                            return Err(e);
                        }

                        if let Some(te) = e.catch::<TransportException>() {
                            // if we got an http response with a proper code, then requesting again will probably not help, abort
                            if 0 != te.get_code() && !matches!(te.get_code(), 500 | 502 | 503 | 504)
                            {
                                retries = 0;
                            }

                            // special error code returned when network is being artificially disabled
                            if te.get_status_code() == Some(499) {
                                retries = 0;
                                urls.clear();
                            }
                        }

                        if retries > 0 {
                            usleep(500000);
                            retries -= 1;

                            continue;
                        }

                        if !urls.is_empty() {
                            urls.remove(0);
                        }
                        if !urls.is_empty() {
                            let code = e
                                .catch::<TransportException>()
                                .map_or(0, |te| te.get_code());
                            if self.io.borrow().is_debug() {
                                self.io.borrow().write_error(bformat!(
                                    "    Failed downloading {}: [{}] {code}: {}",
                                    package.get_name(),
                                    AnyThrowable::of(&e).map_or_else(
                                        || BStr::new("Exception"),
                                        PhpClass::php_class_name
                                    ),
                                    error_message(&e)
                                ));
                                self.io.borrow().write_error(bformat!(
                                    "    Trying the next URL for {}",
                                    package.get_name()
                                ));
                            } else {
                                self.io.borrow().write_error(bformat!(
                                    "    Failed downloading {}, trying the next URL ({code}: {})",
                                    package.get_name(),
                                    error_message(&e)
                                ));
                            }

                            retries = 3;
                            usleep(100000);

                            continue;
                        }

                        return Err(e);
                    }
                }
            }

            // === $result->then(verify) ===
            if !file_exists(&file_name) {
                return Err(UnexpectedValueException::new(bformat!("{} could not be saved to {file_name}, make sure the directory is writable and you have internet connectivity", UrlUtil::sanitize(&url.base)))
                .into());
            }

            if let Some(checksum) = checksum.as_deref()
                && !checksum.is_empty()
                && hash_file("sha1", &file_name).as_ref().map(|h| h.as_slice())
                    != Some(checksum.as_bytes())
            {
                return Err(UnexpectedValueException::new(bformat!(
                    "The checksum verification of the file failed (downloaded from {})",
                    UrlUtil::sanitize(&url.base)
                ))
                .into());
            }

            if let Some(event_dispatcher) = self.event_dispatcher.as_ref() {
                let post_file_download_event = PostFileDownloadEvent::new(
                    PluginEvents::POST_FILE_DOWNLOAD.to_php_string(),
                    Some(file_name.clone()),
                    checksum.clone(),
                    url.processed.clone(),
                    "package".into(),
                    Some(FileDownloadContext::Package(package.clone())),
                );
                let post_file_download_event_name = post_file_download_event.get_name().to_owned();
                event_dispatcher.dispatch(
                    Some(post_file_download_event_name.as_ref()),
                    Some(std::rc::Rc::new(post_file_download_event)),
                )?;
            }

            return Ok(Some(PhpMixed::string(path_to_bytes(&file_name))));
        }
    }

    fn get_dist_path(&self, package: PackageInterfaceHandle, component: i64) -> BString {
        pathinfo(
            parse_url(strtr(package.get_dist_url().unwrap_or_default(), "\\", "/"))
                .and_then(|url| url.path)
                .unwrap_or_default(),
            component,
        )
    }

    pub(crate) fn clear_last_cache_write(&self, package: PackageInterfaceHandle) {
        let mut last_cache_writes = self.last_cache_writes.lock().unwrap();
        if let Some(cache) = &self.cache
            && last_cache_writes.contains_key(package.get_name().as_bstr())
        {
            let key = last_cache_writes
                .get(package.get_name().as_bstr())
                .unwrap()
                .clone();
            cache.borrow_mut().remove(&key);
            last_cache_writes.shift_remove(package.get_name().as_bstr());
        }
    }

    pub(crate) fn add_cleanup_path(&self, package: PackageInterfaceHandle, path: &std::path::Path) {
        self.additional_cleanup_paths
            .borrow_mut()
            .entry(package.get_name())
            .or_default()
            .push(path.to_path_buf());
    }

    pub(crate) fn remove_cleanup_path(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) {
        if let Some(paths) = self
            .additional_cleanup_paths
            .borrow_mut()
            .get_mut(package.get_name().as_bstr())
        {
            // PHP: array_search($path, ..., true)
            let idx = paths.iter().position(|p| p.as_os_str() == path.as_os_str());
            if let Some(i) = idx {
                paths.remove(i);
            }
        }
    }

    /// Gets file name for specific package
    pub(crate) fn get_file_name(
        &self,
        package: PackageInterfaceHandle,
        _path: &std::path::Path,
    ) -> anyhow::Result<std::path::PathBuf> {
        let extension = self.get_dist_path(package.clone(), PATHINFO_EXTENSION);
        let extension = if extension.is_empty() {
            package.get_dist_type().unwrap_or_default()
        } else {
            extension
        };

        Ok(std::path::PathBuf::from(path_from_bytes(&rtrim_chars(
            bformat!(
                "{}/composer/tmp-{}.{extension}",
                self.config.get_path("vendor-dir")?,
                hash(
                    "md5",
                    bformat!("{}{}", package.to_php_string(), package.ptr_id())
                )
            ),
            ".",
        ))))
    }

    /// Gets appendix message to add to the "- Upgrading x" string being output on update
    fn get_install_operation_appendix(
        &self,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
    ) -> BString {
        BString::default()
    }

    /// For testing only: invoke the crate-private `get_file_name`.
    pub fn __get_file_name(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<std::path::PathBuf> {
        self.get_file_name(package, path)
    }

    /// For testing only: invoke the crate-private `process_url`.
    pub fn __process_url(
        &self,
        package: PackageInterfaceHandle,
        url: impl AsRef<[u8]>,
    ) -> anyhow::Result<BString> {
        self.process_url(package, url)
    }

    /// Process the download url
    pub(crate) fn process_url(
        &self,
        package: PackageInterfaceHandle,
        url: impl AsRef<[u8]>,
    ) -> anyhow::Result<BString> {
        let url = url.as_ref();
        if !extension_loaded("openssl") && Some(0) == strpos(url, "https:") {
            return Err(RuntimeException::new(BString::from(
                "You must enable the openssl extension to download files via https",
            ))
            .into());
        }

        let mut url = BString::from(url);
        if let Some(dist_reference) = package.get_dist_reference() {
            url = UrlUtil::update_dist_reference(&self.config, &url, &dist_reference)?;
        }

        Ok(url)
    }
}

#[async_trait::async_trait(?Send)]
impl DownloaderInterface for FileDownloader {
    fn get_installation_source(&self) -> anyhow::Result<BString> {
        Ok(BString::from("dist"))
    }

    fn as_change_report_interface(&self) -> Option<&dyn ChangeReportInterface> {
        Some(self)
    }

    async fn download_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
        output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.base_download(package, path, prev_package, output, &|_, _| Ok(()))
            .await
    }

    async fn prepare(
        &self,
        _type: &BStr,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        Ok(Some(PhpMixed::Null))
    }

    async fn cleanup(
        &self,
        _type: &BStr,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let file_name = self.get_file_name(package.clone(), path)?;
        if file_exists(&file_name) {
            self.filesystem.unlink(&file_name)?;
        }

        let vendor_dir = self.config.get_path("vendor-dir")?;
        let first_segment = explode("/", package.get_pretty_name())
            .first()
            .cloned()
            .unwrap_or_default();
        let dirs_to_clean_up: Vec<std::path::PathBuf> = vec![
            path.to_path_buf(),
            std::path::PathBuf::from(path_from_bytes(&bformat!("{vendor_dir}/{first_segment}"))),
            std::path::PathBuf::from(path_from_bytes(&bformat!("{vendor_dir}/composer/"))),
            std::path::PathBuf::from(path_from_bytes(&vendor_dir)),
        ];

        if let Some(paths) = self
            .additional_cleanup_paths
            .borrow()
            .get(package.get_name().as_bstr())
            .cloned()
        {
            for path_to_clean in &paths {
                self.filesystem.remove(path_to_clean)?;
            }
        }

        for dir in &dirs_to_clean_up {
            if is_dir(dir)
                && self.filesystem.is_dir_empty(dir)
                && realpath(dir).as_deref().map(std::path::Path::as_os_str)
                    != Some(Platform::get_cwd(false).unwrap_or_default().as_os_str())
            {
                self.filesystem.remove_directory_php(dir)?;
            }
        }

        Ok(Some(PhpMixed::Null))
    }

    async fn install_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        if output {
            self.io.borrow().write_error(bformat!(
                "  - {}",
                InstallOperation::format(package.clone(), false)
            ));
        }

        let vendor_dir = self.config.get_path("vendor-dir")?;

        // clean up the target directory, unless it contains the vendor dir, as the vendor dir contains
        // the file to be installed. This is the case when installing with create-project in the current directory
        // but in that case we ensure the directory is empty already in ProjectInstaller so no need to empty it here.
        if !{
            let normalized_vendor = self.filesystem.normalize_path(path_from_bytes(&vendor_dir));
            let normalized_path = self.filesystem.normalize_path(path_from_bytes(&bformat!(
                "{path}{}",
                std::path::MAIN_SEPARATOR_STR
            )));
            strpos(
                path_to_bytes(&normalized_vendor),
                path_to_bytes(&normalized_path),
            )
            .is_some()
        } {
            self.filesystem.empty_directory(path, true)?;
        }
        self.filesystem.ensure_directory_exists(path)?;
        self.filesystem.rename(
            self.get_file_name(package.clone(), path)?,
            path_from_bytes(&bformat!(
                "{path}/{}",
                self.get_dist_path(package.clone(), PATHINFO_BASENAME)
            )),
        )?;

        // Single files can not have a mode set like files in archives
        // so we make sure if the file is a binary that it is executable
        for bin in package.get_binaries().iter() {
            let bin_path = std::path::PathBuf::from(path_from_bytes(&bformat!("{path}/{bin}")));
            if !file_exists(&bin_path) || is_executable(&bin_path) {
                continue;
            }
            // a bin resolving outside of the package would let it chmod an arbitrary host file, this
            // is reported by BinaryInstaller later in the same install (GHSA-96h3-5x6v-m776)
            if !BinaryInstaller::is_bin_path_inside_package(path, &bin_path) {
                continue;
            }
            chmod(&bin_path, 0o777 & !umask());
        }

        Ok(Some(PhpMixed::Null))
    }

    async fn update(
        &self,
        initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let appendix = self.get_install_operation_appendix(target.clone(), path);
        self.base_update(self, appendix.as_bstr(), initial, target, path)
            .await
    }

    async fn remove_with_output(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        if output {
            self.io.borrow().write_error(bformat!(
                "  - {}",
                UninstallOperation::format(package, false)
            ));
        }
        let result = Filesystem::remove_directory_async_via(&self.filesystem, path).await?;
        if !result {
            return Err(RuntimeException::new(bformat!(
                "Could not completely delete {path}, aborting."
            ))
            .into());
        }

        Ok(None)
    }
}

#[async_trait::async_trait(?Send)]
impl ChangeReportInterface for FileDownloader {
    async fn get_local_changes(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<bstr::BString>> {
        self.base_get_local_changes(self, package, path).await
    }
}

#[derive(Debug, Clone)]
struct UrlEntry {
    base: BString,
    processed: BString,
    cache_key: BString,
}
