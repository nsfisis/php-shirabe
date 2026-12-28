//! ref: composer/src/Composer/Repository/ComposerRepository.php sha1:ce478f60a13c76b44535c8b443bae52259d4f845

use crate::advisory::{AnySecurityAdvisory, PartialSecurityAdvisory};
use crate::cache::Cache;
use crate::config::Config;
use crate::downloader::TransportException;
use crate::event_dispatcher::EventDispatcher;
use crate::exception::SecurityException;
use crate::filter_list::{
    ComposerRepositoryFilterInformation, FilterListApiClient, FilterListEntry,
    FilterListEntryBuilder,
};
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::json::{JsonEncodeOptions, JsonFile};
use crate::package::loader::{ArrayLoader, VersionFields};
use crate::package::version::{StabilityFilter, VersionParser};
use crate::package::{BasePackageHandle, Mirror, PackageInterfaceHandle, base_package};
use crate::plugin::{
    FileDownloadContext, PluginEvents, PostFileDownloadEvent, PreFileDownloadEvent,
};
use crate::policy::{ArrayKey, array_entries};
use crate::repository::{
    AbandonedInfo, AdvisoryProviderInterface, ArrayRepository, ConfigurableRepositoryInterface,
    FilterListProviderInterface, FindPackageConstraint, LoadPackagesResult, PlatformRepository,
    ProviderInfo, RepositoryInterface, RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle,
    RepositorySecurityException, SEARCH_FULLTEXT, SEARCH_VENDOR, SearchResult,
    SecurityAdvisoryResult,
};
use crate::util::http::{Response, ResponseWarnings};
use crate::util::r#loop::Loop;
use crate::util::{HttpDownloader, StreamContextOptions, Url, sync_executor};
use bstr::{B, BStr, BString, ByteSlice as _};
use futures::StreamExt as _;
use indexmap::IndexMap;
use shirabe_metadata_minifier::{ExpandedVersion, ExpandedVersions, MetadataMinifier};
use shirabe_php_shim::{
    AnyThrowable, Catch as _, CmpOp, InvalidArgumentException, LogicException, PhpClass, PhpMixed,
    PhpProp, RuntimeException, ToPhpString, UnexpectedValueException, bformat, empty,
    error_message, explode, extension_loaded, hash, http_build_query_mixed, impl_php_class,
    implode, json_decode_assoc, json_decode_assoc_discarding, parse_url, path_from_bytes,
    php_regex, preg_grep, preg_is_match, preg_match, preg_quote, preg_replace, preg_split,
    realpath, rtrim_chars, str_replace, strpos, strtolower, strtr, urlencode, var_export,
};
use shirabe_semver::CompilingMatcher;
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint, SimpleConstraint};

#[derive(Debug, Clone)]
pub enum RootData {
    Data(IndexMap<BString, PhpMixed>),
    True,
}

#[derive(Debug, Clone)]
pub struct SecurityAdvisoryConfig {
    pub metadata: bool,
    pub api_url: Option<BString>,
}

/// PHP's `false|array<string, false>` per-repo user filter config.
#[derive(Debug, Clone)]
enum UserFilterConfig {
    /// `false`: every advertised list from this repo is disabled.
    Disabled,
    /// The advertised lists set to `false` to opt out of them.
    Skipped(Vec<BString>),
}

#[derive(Debug, Clone)]
pub struct SourceMirror {
    pub url: BString,
    pub preferred: bool,
}

#[derive(Debug, Clone)]
pub struct DistMirror {
    pub url: BString,
    pub preferred: bool,
}

#[derive(Debug, Clone)]
pub struct ProviderListingEntry {
    pub sha256: BString,
}

#[derive(Debug)]
pub struct ComposerRepository {
    inner: ArrayRepository,
    /// Weak reference to the outermost repository handle wrapping this `ComposerRepository`,
    /// injected via `set_self_handle`. Used to wire package -> repository back-references.
    self_weak: PhpProp<Option<RepositoryInterfaceWeakHandle>>,
    repo_config: IndexMap<BString, PhpMixed>,
    options: StreamContextOptions,
    /// non-empty-string
    url: PhpProp<BString>,
    /// non-empty-string
    base_url: PhpProp<BString>,
    io: std::rc::Rc<dyn IOInterface>,
    http_downloader: std::rc::Rc<HttpDownloader>,
    r#loop: std::rc::Rc<Loop>,
    cache: PhpProp<Cache>,
    notify_url: PhpProp<Option<BString>>,
    search_url: PhpProp<Option<BString>>,
    providers_api_url: PhpProp<Option<BString>>,
    has_providers: PhpProp<bool>,
    providers_url: PhpProp<Option<BString>>,
    list_url: PhpProp<Option<BString>>,
    has_available_package_list: PhpProp<bool>,
    available_packages: PhpProp<Option<std::rc::Rc<IndexMap<BString, BString>>>>,
    available_package_patterns: PhpProp<Option<std::rc::Rc<Vec<BString>>>>,
    lazy_providers_url: PhpProp<Option<BString>>,
    provider_listing: PhpProp<Option<std::rc::Rc<IndexMap<BString, ProviderListingEntry>>>>,
    loader: ArrayLoader,
    allow_ssl_downgrade: PhpProp<bool>,
    require_published_time: bool,
    event_dispatcher: Option<std::rc::Rc<EventDispatcher>>,
    source_mirrors: PhpProp<Option<std::rc::Rc<IndexMap<BString, Vec<SourceMirror>>>>>,
    dist_mirrors: PhpProp<Option<std::rc::Rc<Vec<DistMirror>>>>,
    degraded_mode: PhpProp<bool>,
    root_data: PhpProp<Option<RootData>>,
    has_partial_packages: PhpProp<bool>,
    partial_packages_by_name:
        PhpProp<Option<std::rc::Rc<IndexMap<BString, Vec<IndexMap<BString, PhpMixed>>>>>>,
    displayed_warning_about_non_matching_package_index: PhpProp<bool>,
    security_advisory_config: PhpProp<Option<SecurityAdvisoryConfig>>,
    filter_config: PhpProp<Option<ComposerRepositoryFilterInformation>>,
    /// Per-repo user filter config from the composer.json:
    /// - `false` disables every advertised list from this repo entirely.
    /// - An array names advertised lists set to `false` to opt out of them.
    user_filter_config: UserFilterConfig,
    /// list of package names which are fresh and can be loaded from the cache directly in case loadPackage is called several times
    /// useful for v2 metadata repositories with lazy providers
    fresh_metadata_urls: PhpProp<std::rc::Rc<IndexMap<BString, bool>>>,
    /// list of package names which returned a 404 and should not be re-fetched in case loadPackage is called several times
    /// useful for v2 metadata repositories with lazy providers
    packages_not_found_cache: PhpProp<std::rc::Rc<IndexMap<BString, bool>>>,
    /// security-advisories API results by package name, None if the API returned nothing for the name
    security_advisory_api_results:
        PhpProp<std::rc::Rc<IndexMap<BString, Option<Vec<std::rc::Rc<AnySecurityAdvisory>>>>>>,
    version_parser: VersionParser,
    filter_api_client: PhpProp<Option<std::rc::Rc<FilterListApiClient>>>,
    filter_entry_builder: PhpProp<Option<std::rc::Rc<FilterListEntryBuilder>>>,
}

#[derive(Debug)]
pub enum FindPackageReturn {
    Package(BasePackageHandle),
    Packages(Vec<BasePackageHandle>),
    None,
}

#[derive(Debug)]
pub struct LoadAsyncPackagesResult {
    pub names_found: IndexMap<BString, bool>,
    pub packages: IndexMap<BString, BasePackageHandle>,
}

/// The version list `load_async_packages` walks. A response in the minified format is expanded
/// lazily, so a version is copied out only once the filters accept it; any other response is
/// walked as it was decoded.
#[derive(Debug)]
enum VersionList {
    Plain(Vec<IndexMap<BString, PhpMixed>>),
    Minified(ExpandedVersions),
}

impl VersionList {
    fn len(&self) -> usize {
        match self {
            Self::Plain(versions) => versions.len(),
            Self::Minified(expanded) => expanded.len(),
        }
    }

    fn version(&self, index: usize) -> Version<'_> {
        match self {
            Self::Plain(versions) => Version::Plain(&versions[index]),
            Self::Minified(expanded) => Version::Minified(expanded.version(index)),
        }
    }

    fn set(&mut self, index: usize, key: &BStr, val: PhpMixed) {
        match self {
            Self::Plain(versions) => {
                versions[index].insert(key.to_php_string(), val);
            }
            Self::Minified(expanded) => expanded.set(index, key, val),
        }
    }

    /// Copies the version out for `create_packages`. It is not read again afterwards.
    fn take(&mut self, index: usize) -> IndexMap<BString, PhpMixed> {
        match self {
            Self::Plain(versions) => std::mem::take(&mut versions[index]),
            Self::Minified(expanded) => expanded.materialize(index),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Version<'a> {
    Plain(&'a IndexMap<BString, PhpMixed>),
    Minified(ExpandedVersion<'a>),
}

impl<'a> Version<'a> {
    fn get(&self, key: &BStr) -> Option<&'a PhpMixed> {
        match self {
            Self::Plain(version) => version.get(B(key)),
            Self::Minified(version) => version.get(key),
        }
    }

    fn get_string(&self, key: &BStr) -> Option<&'a bstr::BStr> {
        self.get(key).and_then(|v| v.as_string())
    }

    fn contains_key(&self, key: &BStr) -> bool {
        match self {
            Self::Plain(version) => version.contains_key(B(key)),
            Self::Minified(version) => version.contains_key(key),
        }
    }
}

impl VersionFields for Version<'_> {
    fn get(&self, key: &BStr) -> Option<&PhpMixed> {
        Version::get(self, key)
    }

    fn contains_key(&self, key: &BStr) -> bool {
        Version::contains_key(self, key)
    }
}

impl ConfigurableRepositoryInterface for ComposerRepository {
    fn get_repo_config(&self) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        Ok(self.repo_config.clone())
    }
}

impl ComposerRepository {
    /// Package names per security-advisories API request
    ///
    /// Each name costs one form input var, and PHP silently truncates $_POST past
    /// max_input_vars (1000 by default), which would drop advisories without any error.
    const ADVISORY_API_BATCH_SIZE: usize = 500;

    pub fn new(
        mut repo_config: IndexMap<BString, PhpMixed>,
        io: std::rc::Rc<dyn IOInterface>,
        config: &Config,
        http_downloader: std::rc::Rc<HttpDownloader>,
        event_dispatcher: Option<std::rc::Rc<EventDispatcher>>,
    ) -> anyhow::Result<Self> {
        // parent::__construct();
        let inner = ArrayRepository::new(Vec::new());

        let url_str = BString::from(
            repo_config
                .get(B("url"))
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
        );
        if !preg_is_match(php_regex!(r"{^[\w.]+\??://}"), &url_str) {
            if let Some(local_file_path) = realpath(path_from_bytes(&url_str)) {
                // it is a local path, add file scheme
                repo_config.insert(
                    "url".into(),
                    PhpMixed::string(bformat!("file://{local_file_path}")),
                );
            } else {
                // otherwise, assume http as the default protocol
                repo_config.insert("url".into(), PhpMixed::string(bformat!("http://{url_str}")));
            }
        }
        let url_after = rtrim_chars(
            repo_config
                .get(B("url"))
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
            "/",
        );
        repo_config.insert("url".into(), PhpMixed::string(url_after.clone()));
        if url_after.is_empty() {
            return Err(InvalidArgumentException::new(BString::from(
                "The repository url must not be an empty string",
            ))
            .into());
        }

        if let Some(rest) = url_after.strip_prefix(b"https?") {
            let scheme = if extension_loaded("openssl") {
                "https"
            } else {
                "http"
            };
            repo_config.insert("url".into(), PhpMixed::string(bformat!("{scheme}{rest}")));
        }

        let current_url = BString::from(
            repo_config
                .get(B("url"))
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
        );
        let url_bits = parse_url(strtr(&current_url, "\\", "/"));
        let scheme_present = url_bits
            .as_ref()
            .and_then(|url_bits| url_bits.scheme.as_deref())
            .is_some_and(|scheme| !scheme.is_empty());
        if url_bits.is_none() || !scheme_present {
            return Err(UnexpectedValueException::new(bformat!(
                "Invalid url given for Composer repository: {}",
                Url::sanitize(&current_url)
            ))
            .into());
        }

        if repo_config.get(B("options")).is_none_or(PhpMixed::is_null) {
            repo_config.insert("options".into(), PhpMixed::Array(IndexMap::new()));
        }
        let mut allow_ssl_downgrade = false;
        if let Some(v) = repo_config.get(B("allow_ssl_downgrade"))
            && v.as_bool() == Some(true)
        {
            allow_ssl_downgrade = true;
        }

        let mut require_published_time = true;
        if let Some(v) = repo_config.get(B("require-published-time"))
            && v.as_bool() == Some(false)
        {
            require_published_time = false;
        }

        let options = StreamContextOptions::from_mixed(repo_config[B("options")].clone())?;
        let mut url = BString::from(
            repo_config
                .get(B("url"))
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
        );

        // force url for packagist.org to repo.packagist.org
        if let Some(match_packagist) = preg_match(
            php_regex!(r"{^(?P<proto>https?)://packagist\.org/?$}i"),
            &url,
        ) {
            url = bformat!(
                "{}://repo.packagist.org",
                match_packagist.name("proto").unwrap_or_default()
            );
        }

        let base_url_trimmed =
            preg_replace(php_regex!(r"{(?:/[^/\\]+\.json)?(?:[?#].*)?$}"), "", &url);
        let base_url = rtrim_chars(&base_url_trimmed, "/");
        assert!(!base_url.is_empty());

        let cache_dir = bformat!(
            "{}/{}",
            config.get_path("cache-repo-dir")?.as_bstr(),
            preg_replace(r"{[^a-z0-9.]}i", "-", Url::sanitize(&url))
        );
        let cache_dir = path_from_bytes(&cache_dir);
        let cache = Cache::new(
            io.clone(),
            cache_dir,
            Some(BStr::new("a-z0-9.$~_")),
            None,
            false,
        );
        let version_parser = VersionParser::new();
        let loader = ArrayLoader::new(Some(version_parser.clone()), true);

        let r#loop = std::rc::Rc::new(Loop::new(http_downloader.clone(), None));
        let user_filter_config = Self::parse_user_filter_config(repo_config.get(B("filter")))?;

        let this = Self {
            inner: inner?,
            self_weak: PhpProp::new(None),
            repo_config,
            options,
            url: PhpProp::new(url),
            base_url: PhpProp::new(base_url),
            io,
            http_downloader,
            r#loop,
            cache: PhpProp::new(cache),
            notify_url: PhpProp::new(None),
            search_url: PhpProp::new(None),
            providers_api_url: PhpProp::new(None),
            has_providers: PhpProp::new(false),
            providers_url: PhpProp::new(None),
            list_url: PhpProp::new(None),
            has_available_package_list: PhpProp::new(false),
            available_packages: PhpProp::new(None),
            available_package_patterns: PhpProp::new(None),
            lazy_providers_url: PhpProp::new(None),
            provider_listing: PhpProp::new(None),
            loader,
            allow_ssl_downgrade: PhpProp::new(allow_ssl_downgrade),
            require_published_time,
            event_dispatcher,
            source_mirrors: PhpProp::new(None),
            dist_mirrors: PhpProp::new(None),
            degraded_mode: PhpProp::new(false),
            root_data: PhpProp::new(None),
            has_partial_packages: PhpProp::new(false),
            partial_packages_by_name: PhpProp::new(None),
            displayed_warning_about_non_matching_package_index: PhpProp::new(false),
            security_advisory_config: PhpProp::new(None),
            filter_config: PhpProp::new(None),
            user_filter_config,
            fresh_metadata_urls: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            packages_not_found_cache: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            security_advisory_api_results: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            version_parser,
            filter_api_client: PhpProp::new(None),
            filter_entry_builder: PhpProp::new(None),
        };
        this.cache
            .update(|cache| cache.set_read_only(config.get_bool("cache-read-only")));
        Ok(this)
    }

    /// `$rawFilter`: the `filter` value from the user's repo config.
    fn parse_user_filter_config(raw_filter: Option<&PhpMixed>) -> anyhow::Result<UserFilterConfig> {
        let raw_filter = raw_filter.unwrap_or(&PhpMixed::Null);
        if matches!(raw_filter, PhpMixed::Bool(false)) {
            return Ok(UserFilterConfig::Disabled);
        }

        if matches!(raw_filter, PhpMixed::Null | PhpMixed::Bool(true)) {
            return Ok(UserFilterConfig::Skipped(Vec::new()));
        }

        let Some(entries) = array_entries(raw_filter) else {
            return Err(UnexpectedValueException::new(BString::from(
                "Repository \"filter\" must be a boolean or an object mapping advertised list names to false.",
            ))
            .into());
        };

        let mut parsed = Vec::new();
        for (list_name, value) in entries {
            let list_name = match list_name {
                ArrayKey::String(list_name) if !list_name.is_empty() => list_name,
                _ => {
                    return Err(UnexpectedValueException::new(BString::from(
                        "Repository \"filter\" keys must be non-empty list-name strings.",
                    ))
                    .into());
                }
            };
            if matches!(value, PhpMixed::Bool(true)) {
                continue;
            }

            if !matches!(value, PhpMixed::Bool(false)) {
                return Err(UnexpectedValueException::new(bformat!(
                    "Repository \"filter\" entry for \"{}\" must be a boolean; got {}.",
                    list_name,
                    var_export(value, true)
                ))
                .into());
            }

            parsed.push(list_name.to_owned());
        }

        Ok(UserFilterConfig::Skipped(parsed))
    }

    pub fn get_repo_name(&self) -> BString {
        bformat!("composer repo ({})", Url::sanitize(self.url.cloned()))
    }

    pub fn get_repo_config_pub(&self) -> IndexMap<BString, PhpMixed> {
        self.repo_config.clone()
    }

    fn filter_packages(
        &self,
        packages: Vec<BasePackageHandle>,
        constraint: Option<&AnyConstraint>,
        return_first_match: bool,
    ) -> FindPackageReturn {
        if constraint.is_none() {
            if return_first_match {
                return match packages.into_iter().next() {
                    Some(p) => FindPackageReturn::Package(p),
                    None => FindPackageReturn::None,
                };
            }

            return FindPackageReturn::Packages(packages);
        }
        let constraint = constraint.unwrap();

        let mut filtered_packages: Vec<BasePackageHandle> = Vec::new();

        for package in packages.into_iter() {
            let pkg_constraint = SimpleConstraint::new("==", package.get_version(), None);

            if constraint.matches(&pkg_constraint.into()) {
                if return_first_match {
                    return FindPackageReturn::Package(package);
                }

                filtered_packages.push(package);
            }
        }

        if return_first_match {
            return FindPackageReturn::None;
        }

        FindPackageReturn::Packages(filtered_packages)
    }

    pub fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        let has_providers = self.has_providers()?;

        if self.lazy_providers_url.cloned().is_some() {
            if let Some(ref available_packages) = self.available_packages.cloned()
                && self.available_package_patterns.cloned().is_none()
            {
                let mut package_map: IndexMap<BString, Option<AnyConstraint>> = IndexMap::new();
                for name in available_packages.values() {
                    package_map.insert(name.clone(), Some(MatchAllConstraint::new(None).into()));
                }

                let result = self.load_async_packages(package_map, None, None, IndexMap::new())?;

                return Ok(result.packages.into_values().collect());
            }

            if self.has_partial_packages()? {
                if self.partial_packages_by_name.cloned().is_none() {
                    return Err(LogicException::new(BString::from(
                        "hasPartialPackages failed to initialize $this->partialPackagesByName",
                    ))
                    .into());
                }

                let partial = self.partial_packages_by_name.cloned().unwrap();
                let flat: Vec<IndexMap<BString, PhpMixed>> =
                    partial.values().flatten().cloned().collect();
                return self.create_packages(flat, Some("packages.json inline packages".into()));
            }

            return Err(LogicException::new(BString::from("Composer repositories that have lazy providers and no available-packages list can not load the complete list of packages, use getPackageNames instead.")).into());
        }

        if has_providers {
            return Err(LogicException::new(BString::from("Composer repositories that have providers can not load the complete list of packages, use getPackageNames instead.")).into());
        }

        // PHP relies on ArrayRepository::getPackages() invoking the virtual initialize(),
        // which ComposerRepository overrides. Embedded inheritance does not dispatch back to
        // the wrapper, so initialize the wrapper explicitly before delegating.
        if !self.inner.is_initialized() {
            self.initialize()?;
        }

        self.inner.get_packages()
    }

    pub fn get_package_names(&self, package_filter: Option<&BStr>) -> anyhow::Result<Vec<BString>> {
        let has_providers = self.has_providers()?;

        let package_filter_regex: Option<BString> = match package_filter {
            Some(p) if !p.is_empty() => Some(base_package::package_name_to_regexp(p)),
            _ => None,
        };
        let filter_results = |results: Vec<BString>| -> anyhow::Result<Vec<BString>> {
            match &package_filter_regex {
                Some(regex) => Ok(preg_grep(regex, results).collect()),
                None => Ok(results),
            }
        };

        if self.lazy_providers_url.cloned().is_some() {
            if let Some(ref available_packages) = self.available_packages.cloned() {
                let keys: Vec<BString> = available_packages.keys().cloned().collect();
                return filter_results(keys);
            }

            if self.list_url.cloned().is_some() {
                // no need to call $filterResults here as the $packageFilter is applied in the function itself
                return self.load_package_list(package_filter);
            }

            if self.has_partial_packages()? && self.partial_packages_by_name.cloned().is_some() {
                let keys: Vec<BString> = self
                    .partial_packages_by_name
                    .cloned()
                    .as_ref()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect();
                return filter_results(keys);
            }

            return Ok(vec![]);
        }

        if has_providers {
            return filter_results(self.get_provider_names()?);
        }

        let mut names: Vec<BString> = Vec::new();
        for package in self.get_packages()? {
            names.push(package.get_pretty_name());
        }

        filter_results(names)
    }

    fn get_vendor_names(&self) -> anyhow::Result<Vec<BString>> {
        let cache_key = "vendor-list.txt";
        let cache_age = self.cache.update(|cache| cache.get_age(cache_key));
        if let Some(age) = cache_age
            && age < 600
            && let Some(cached_data) = self.cache.update(|cache| cache.read(cache_key))
        {
            return Ok(explode("\n", &cached_data));
        }

        let names = self.get_package_names(None)?;

        let mut uniques: IndexMap<BString, bool> = IndexMap::new();
        for name in &names {
            let vendor = BString::from(name.split_str("/").next().unwrap_or_default());
            uniques.insert(vendor, true);
        }

        let vendors: Vec<BString> = uniques.keys().cloned().collect();

        if !self.cache.update(|cache| cache.is_read_only()) {
            self.cache
                .update(|cache| cache.write(cache_key, implode("\n", &vendors)))?;
        }

        Ok(vendors)
    }

    fn load_package_list(&self, package_filter: Option<&BStr>) -> anyhow::Result<Vec<BString>> {
        if self.list_url.cloned().is_none() {
            return Err(LogicException::new(BString::from(
                "Make sure to call loadRootServerFile before loadPackageList",
            ))
            .into());
        }

        let url = self.list_url.cloned().unwrap();
        if let Some(filter) = package_filter
            && !filter.is_empty()
        {
            let url = bformat!("{url}?filter={}", urlencode(filter));
            let result = self
                .http_downloader
                .get(&url, self.options.clone())?
                .decode_json()?;

            ResponseWarnings::output(self.io.clone(), self.url.cloned(), result.as_array())?;
            let package_names: Vec<BString> = result
                .as_array()
                .and_then(|a| a.get(B("packageNames")))
                .and_then(|v| v.as_list())
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_string().map(BString::from))
                        .collect()
                })
                .unwrap_or_default();

            return Ok(package_names);
        }

        let cache_key = "package-list.txt";
        let cache_age = self.cache.update(|cache| cache.get_age(cache_key));
        if let Some(age) = cache_age
            && age < 600
            && let Some(cached_data) = self.cache.update(|cache| cache.read(cache_key))
        {
            return Ok(explode("\n", &cached_data));
        }

        let result = self
            .http_downloader
            .get(&url, self.options.clone())?
            .decode_json()?;

        ResponseWarnings::output(self.io.clone(), self.url.cloned(), result.as_array())?;
        let package_names: Vec<BString> = result
            .as_array()
            .and_then(|a| a.get(B("packageNames")))
            .and_then(|v| v.as_list())
            .map(|l| {
                l.iter()
                    .filter_map(|v| v.as_string().map(BString::from))
                    .collect()
            })
            .unwrap_or_default();
        if !self.cache.update(|cache| cache.is_read_only()) {
            self.cache
                .update(|cache| cache.write(cache_key, implode("\n", &package_names)))?;
        }

        Ok(package_names)
    }

    pub fn load_packages(
        &self,
        mut package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        // this call initializes loadRootServerFile which is needed for the rest below to work
        let has_providers = self.has_providers()?;

        if !has_providers
            && !self.has_partial_packages()?
            && self.lazy_providers_url.cloned().is_none()
        {
            // PHP relies on ArrayRepository::loadPackages() invoking the virtual getPackages()
            // (which in turn invokes the virtual initialize()), both overridden by
            // ComposerRepository. Embedded inheritance does not dispatch back to the wrapper, so
            // initialize the wrapper explicitly before delegating; see get_packages() above.
            if !self.inner.is_initialized() {
                self.initialize()?;
            }
            let inner_result = self.inner.load_packages(
                package_name_map,
                acceptable_stabilities,
                stability_flags,
                already_loaded,
            )?;
            return Ok(inner_result);
        }

        let mut packages: IndexMap<BString, BasePackageHandle> = IndexMap::new();
        let mut names_found: IndexMap<BString, bool> = IndexMap::new();

        if has_providers || self.has_partial_packages()? {
            let names: Vec<BString> = package_name_map.keys().cloned().collect();
            for name in names {
                let mut matches: IndexMap<BString, BasePackageHandle> = IndexMap::new();

                // if a repo has no providers but only partial packages and the partial packages are missing
                // then we don't want to call whatProvides as it would try to load from the providers and fail
                if !has_providers
                    && !self
                        .partial_packages_by_name
                        .cloned()
                        .as_ref()
                        .is_some_and(|m| m.contains_key(&name))
                {
                    continue;
                }

                let candidates = self.what_provides(
                    name.as_bstr(),
                    Some(&acceptable_stabilities),
                    Some(&stability_flags),
                    already_loaded.clone(),
                )?;
                let constraint = package_name_map.get(&name).and_then(|c| c.clone());
                for (_uid, candidate) in candidates.iter() {
                    if candidate.get_name() != name {
                        return Err(LogicException::new(BString::from("whatProvides should never return a package with a different name than the requested one")).into());
                    }
                    names_found.insert(name.clone(), true);

                    let matches_constraint = match &constraint {
                        None => true,
                        Some(c) => {
                            let pkg_c = SimpleConstraint::new("==", candidate.get_version(), None);
                            c.matches(&pkg_c.into())
                        }
                    };
                    if matches_constraint {
                        let hash_c = candidate.ptr_id().to_php_string();
                        matches.insert(hash_c, candidate.clone());
                        if let Some(alias) = candidate.as_alias() {
                            let aliased = alias.get_alias_of();
                            let aliased_hash = aliased.ptr_id().to_php_string();
                            if !matches.contains_key(&aliased_hash) {
                                matches.insert(aliased_hash, aliased.into());
                            }
                        }
                    }
                }

                // add aliases of matched packages even if they did not match the constraint
                for (_uid, candidate) in candidates.iter() {
                    if let Some(alias) = candidate.as_alias() {
                        let aliased = alias.get_alias_of();
                        let aliased_hash = aliased.ptr_id().to_php_string();
                        if matches.contains_key(&aliased_hash) {
                            let hash_c = candidate.ptr_id().to_php_string();
                            matches.insert(hash_c, candidate.clone());
                        }
                    }
                }
                for (k, v) in matches.into_iter() {
                    packages.insert(k, v);
                }

                package_name_map.shift_remove(&name);
            }
        }

        if self.lazy_providers_url.cloned().is_some() && !package_name_map.is_empty() {
            if self.has_available_package_list.cloned() {
                let names: Vec<BString> = package_name_map.keys().cloned().collect();
                for name in names {
                    if !self.lazy_providers_repo_contains(strtolower(&name).as_bstr())? {
                        package_name_map.shift_remove(&name);
                    }
                }
            }

            let result = self.load_async_packages(
                package_name_map,
                Some(&acceptable_stabilities),
                Some(&stability_flags),
                already_loaded,
            )?;
            for (k, v) in result.packages.into_iter() {
                packages.insert(k, v);
            }
            for (k, v) in result.names_found.into_iter() {
                names_found.insert(k, v);
            }
        }

        Ok(LoadPackagesResult {
            names_found: names_found.keys().cloned().collect(),
            packages,
        })
    }

    pub fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<IndexMap<BString, PhpMixed>>> {
        self.load_root_server_file(Some(600))?;

        if let Some(search_url) = self.search_url.cloned()
            && mode == SEARCH_FULLTEXT
        {
            let url = str_replace("%query%", urlencode(&query), &search_url);
            let url = str_replace("%type%", r#type.clone().unwrap_or_default(), &url);

            let search = self
                .http_downloader
                .get(&url, self.options.clone())?
                .decode_json()?;

            ResponseWarnings::output(self.io.clone(), self.url.cloned(), search.as_array())?;

            let results_arr = search
                .as_array()
                .and_then(|a| a.get(B("results")))
                .and_then(|v| v.as_list())
                .cloned()
                .unwrap_or_default();
            if results_arr.is_empty() {
                return Ok(vec![]);
            }

            let mut results: Vec<IndexMap<BString, PhpMixed>> = Vec::new();
            for result in results_arr.iter() {
                let arr = match result.as_array() {
                    Some(a) => a,
                    None => continue,
                };
                // do not show virtual packages in results as they are not directly useful from a composer perspective
                if let Some(v) = arr.get(B("virtual")) {
                    let is_empty = empty(v);
                    if !is_empty {
                        continue;
                    }
                }

                results.push(arr.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
            }

            return Ok(results);
        }

        if mode == SEARCH_VENDOR {
            let mut results: Vec<IndexMap<BString, PhpMixed>> = Vec::new();
            let parts = preg_split(php_regex!(r"{\s+}"), &query);
            let regex = bformat!("{{(?:{})}}i", implode("|", &parts));

            let vendor_names = self.get_vendor_names()?;
            for name in preg_grep(&regex, vendor_names) {
                let mut entry = IndexMap::new();
                entry.insert("name".into(), PhpMixed::string(name));
                entry.insert("description".into(), PhpMixed::string(BString::default()));
                results.push(entry);
            }

            return Ok(results);
        }

        if self.has_providers()? || self.lazy_providers_url.cloned().is_some() {
            // optimize search for "^foo/bar" where at least "^foo/" is present by loading this directly from the listUrl if present
            if let Some(match_groups) = preg_match(
                php_regex!(r"{^\^(?P<query>(?P<vendor>[a-z0-9_.-]+)/[a-z0-9_.-]*)\*?$}i"),
                &query,
            ) && let Some(list_url) = self.list_url.cloned().as_ref()
            {
                let q = match_groups.name("query").unwrap_or_default();
                let vendor = match_groups.name("vendor").unwrap_or_default();
                let url = bformat!(
                    "{list_url}?vendor={}&filter={}",
                    urlencode(vendor),
                    urlencode(bformat!("{q}*"))
                );
                let result = self
                    .http_downloader
                    .get(&url, self.options.clone())?
                    .decode_json()?;

                ResponseWarnings::output(self.io.clone(), self.url.cloned(), result.as_array())?;

                let mut results: Vec<IndexMap<BString, PhpMixed>> = Vec::new();
                if let Some(list) = result
                    .as_array()
                    .and_then(|a| a.get(B("packageNames")))
                    .and_then(|v| v.as_list())
                {
                    for name_mixed in list.iter() {
                        if let Some(name) = name_mixed.as_string() {
                            let mut entry = IndexMap::new();
                            entry.insert("name".into(), PhpMixed::string(name));
                            entry
                                .insert("description".into(), PhpMixed::string(BString::default()));
                            results.push(entry);
                        }
                    }
                }

                return Ok(results);
            }

            let mut results: Vec<IndexMap<BString, PhpMixed>> = Vec::new();
            let parts = preg_split(php_regex!(r"{\s+}"), &query);
            let regex = bformat!("{{(?:{})}}i", implode("|", &parts));

            let package_names = self.get_package_names(None)?;
            for name in preg_grep(&regex, package_names) {
                let mut entry = IndexMap::new();
                entry.insert("name".into(), PhpMixed::string(name));
                entry.insert("description".into(), PhpMixed::string(BString::default()));
                results.push(entry);
            }

            return Ok(results);
        }

        // PHP's ArrayRepository::search() calls $this->getPackages(), which
        // virtual-dispatches to ComposerRepository::initialize(); the guard restores that
        // (same guard as in count()).
        if !self.inner.is_initialized() {
            self.initialize()?;
        }
        let inner_results = self.inner.search(query, mode, None)?;
        let converted: Vec<IndexMap<BString, PhpMixed>> = inner_results
            .into_iter()
            .map(|sr| {
                let mut m: IndexMap<BString, PhpMixed> = IndexMap::new();
                m.insert("name".into(), PhpMixed::string(sr.name));
                m.insert(
                    "description".into(),
                    match sr.description {
                        Some(d) => PhpMixed::string(d),
                        None => PhpMixed::Null,
                    },
                );
                if let Some(ab) = sr.abandoned {
                    m.insert(
                        "abandoned".into(),
                        match ab {
                            AbandonedInfo::Replacement(r) => PhpMixed::string(r),
                            AbandonedInfo::Abandoned => PhpMixed::Bool(true),
                        },
                    );
                }
                m
            })
            .collect();
        Ok(converted)
    }

    pub fn has_security_advisories(&self) -> anyhow::Result<bool> {
        self.load_root_server_file(Some(600))?;

        Ok(self
            .security_advisory_config
            .cloned()
            .as_ref()
            .is_some_and(|c| c.metadata || c.api_url.is_some()))
    }

    pub fn get_security_advisories(
        &self,
        mut package_constraint_map: IndexMap<BString, AnyConstraint>,
        allow_partial_advisories: bool,
    ) -> anyhow::Result<SecurityAdvisoryResult> {
        self.load_root_server_file(Some(600))?;
        if self.security_advisory_config.cloned().is_none() {
            return Ok(SecurityAdvisoryResult {
                names_found: vec![],
                advisories: IndexMap::new(),
            });
        }

        let mut advisories = IndexMap::new();
        let mut names_found: IndexMap<BString, bool> = IndexMap::new();

        let api_url = self
            .security_advisory_config
            .cloned()
            .as_ref()
            .and_then(|c| c.api_url.clone());

        // respect available-package-patterns / available-packages directives from the repo
        if self.has_available_package_list.cloned() {
            let names: Vec<BString> = package_constraint_map.keys().cloned().collect();
            for name in names {
                if !self.lazy_providers_repo_contains(strtolower(&name).as_bstr())? {
                    package_constraint_map.shift_remove(&name);
                }
            }
        }

        let parser = VersionParser::new();
        let repo_name = self.get_repo_name();
        let create = |data: &IndexMap<BString, PhpMixed>,
                      name: &BStr,
                      package_constraint_map: &IndexMap<BString, AnyConstraint>|
         -> anyhow::Result<Option<std::rc::Rc<AnySecurityAdvisory>>> {
            let advisory = PartialSecurityAdvisory::create(name, data, &parser)?;
            let affected_versions: &AnyConstraint = advisory.affected_versions();
            let constraint = package_constraint_map.get(name);
            if let Some(c) = constraint {
                if !affected_versions.matches(c) {
                    return Ok(None);
                }
            } else {
                return Ok(None);
            }

            Ok(Some(std::rc::Rc::new(advisory)))
        };

        if self
            .security_advisory_config
            .cloned()
            .as_ref()
            .is_some_and(|c| c.metadata)
            && (allow_partial_advisories || api_url.is_none())
        {
            let names: Vec<BString> = package_constraint_map
                .keys()
                .map(strtolower)
                // skip platform packages, root package and composer-plugin-api
                .filter(|name| !PlatformRepository::is_platform_package(name) && name != "__root__")
                .collect();

            // PHP fires off `startCachedAsyncDownload(...)->then(...)` for every name up front and
            // then does a single `$this->loop->wait($promises)`; mirror that here by polling all
            // downloads concurrently via FuturesOrdered (submission order preserved) before doing
            // any of the per-name response processing below.
            // TODO(async): `PoolBuilder` and `Problem` reach this through the synchronous
            // `AdvisoryProviderInterface`, so the fan-out is driven from a bridge here rather than
            // awaited by the caller (see util/sync_executor.rs).
            let this: &ComposerRepository = self;
            let specs: Vec<anyhow::Result<PhpMixed>> = sync_executor::block_on(async {
                let downloads: futures::stream::FuturesOrdered<_> = names
                    .iter()
                    .map(|name| {
                        let name = name.clone();
                        async move {
                            this.start_cached_async_download(
                                name.as_bstr(),
                                Some(name.as_bstr()),
                                false,
                            )
                            .await
                        }
                    })
                    .collect();
                downloads.collect().await
            });

            for (name, spec) in names.into_iter().zip(specs) {
                let spec = spec?;

                // [$response] = $spec;
                let response = match spec {
                    PhpMixed::List(mut l) if !l.is_empty() => l.remove(0),
                    _ => PhpMixed::Null,
                };
                let mut response_arr = match response {
                    PhpMixed::Array(a) => a,
                    _ => continue,
                };
                let sec_advs_arr = match response_arr.shift_remove(B("security-advisories")) {
                    Some(PhpMixed::List(l)) => l,
                    Some(PhpMixed::Array(a)) => a.into_values().collect(),
                    _ => continue,
                };

                names_found.insert(name.clone(), true);
                if !sec_advs_arr.is_empty() {
                    let mut entries: Vec<std::rc::Rc<AnySecurityAdvisory>> = Vec::new();
                    for data_mixed in sec_advs_arr.into_iter() {
                        if let PhpMixed::Array(data_map) = data_mixed
                            && let Some(adv) =
                                create(&data_map, name.as_bstr(), &package_constraint_map)?
                        {
                            entries.push(adv);
                        }
                    }
                    advisories.insert(name.clone(), entries);
                }
                package_constraint_map.shift_remove(&name);
            }
        }

        if let Some(api_url) = api_url {
            // lowercase names so the results cache does not depend on the caller's casing
            let constraints_by_name: IndexMap<BString, AnyConstraint> = package_constraint_map
                .into_iter()
                .map(|(name, constraint)| (strtolower(name), constraint))
                .collect();

            let api_results = self.security_advisory_api_results.cloned();
            let names: Vec<&BString> = constraints_by_name
                .keys()
                .filter(|name| !api_results.contains_key(*name))
                .collect();
            if !names.is_empty() {
                let mut options = self.options.clone();
                let http = options.http_mut();
                http.set_method("POST");
                http.cast_header_to_array();
                http.push_header(PhpMixed::string(
                    "Content-type: application/x-www-form-urlencoded",
                ))?;
                http.set_timeout(10);
                options.set_idempotent(true);

                let responses: Vec<anyhow::Result<Response>> = sync_executor::block_on(async {
                    let requests: futures::stream::FuturesOrdered<_> = names
                        .chunks(Self::ADVISORY_API_BATCH_SIZE)
                        .map(|batch| {
                            let query: IndexMap<BString, PhpMixed> = IndexMap::from([(
                                "packages".into(),
                                PhpMixed::List(
                                    batch
                                        .iter()
                                        .map(|name| PhpMixed::string((*name).clone()))
                                        .collect(),
                                ),
                            )]);
                            let mut batch_options = options.clone();
                            batch_options
                                .http_mut()
                                .set_content(http_build_query_mixed(&query, "", "&"));

                            self.http_downloader.add(&api_url, batch_options)
                        })
                        .collect();
                    requests.collect().await
                });
                let responses: Vec<PhpMixed> = responses
                    .into_iter()
                    .map(|response| response?.decode_json())
                    .collect::<anyhow::Result<_>>()?;

                let mut repo_warnings_shown = false;
                let mut warned_about_unrequested_names = false;
                for decoded in responses {
                    if !repo_warnings_shown {
                        ResponseWarnings::output(
                            self.io.clone(),
                            self.url.cloned(),
                            decoded.as_array(),
                        )?;
                        repo_warnings_shown = true;
                    }

                    let advisories_response = decoded
                        .as_array()
                        .and_then(|a| a.get(B("advisories")))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    for (name, list) in advisories_response.iter() {
                        let name = strtolower(name);
                        if !names.contains(&&name) {
                            // names the caller asked for but which were served from the cache are not unexpected
                            if !warned_about_unrequested_names
                                && !constraints_by_name.contains_key(&name)
                            {
                                let requested_list = if names.len() > 20 {
                                    bformat!(
                                        "{} and {} more",
                                        implode(", ", &names[..20]),
                                        names.len() - 20
                                    )
                                } else {
                                    implode(", ", &names)
                                };
                                self.io.write_error(bformat!("<warning>{} returned names which were not requested in response to the security-advisories API. {name} was not requested but is present in the response. Requested names were: {requested_list}</warning>", self.get_repo_name()));
                                warned_about_unrequested_names = true;
                            }
                            continue;
                        }
                        let Some(list) = list.as_list() else {
                            continue;
                        };
                        let mut entries: Vec<std::rc::Rc<AnySecurityAdvisory>> = Vec::new();
                        for data in list.iter().filter_map(|data| data.as_array()) {
                            entries.push(std::rc::Rc::new(PartialSecurityAdvisory::create(
                                name.as_bstr(),
                                data,
                                &parser,
                            )?));
                        }
                        self.security_advisory_api_results.update(|results| {
                            std::rc::Rc::make_mut(results).insert(name, Some(entries));
                        });
                    }
                }

                self.security_advisory_api_results.update(|results| {
                    let results = std::rc::Rc::make_mut(results);
                    for name in names {
                        results.entry(name.clone()).or_insert(None);
                    }
                });
            }

            let api_results = self.security_advisory_api_results.cloned();
            for (name, constraint) in &constraints_by_name {
                let Some(Some(list)) = api_results.get(name) else {
                    continue;
                };
                if !list.is_empty() {
                    advisories.insert(
                        name.clone(),
                        list.iter()
                            .filter(|advisory| advisory.affected_versions().matches(constraint))
                            .cloned()
                            .collect(),
                    );
                }
                names_found.insert(name.clone(), true);
            }
        }

        let advisories_filtered: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
            advisories
                .into_iter()
                .filter(|(_, adv)| !adv.is_empty())
                .collect();

        Ok(SecurityAdvisoryResult {
            names_found: names_found.keys().cloned().collect(),
            advisories: advisories_filtered,
        })
    }

    pub fn has_filter(&self) -> anyhow::Result<bool> {
        if matches!(self.user_filter_config, UserFilterConfig::Disabled) {
            return Ok(false);
        }

        self.load_root_server_file(Some(600))?;

        Ok(self
            .filter_config
            .cloned()
            .is_some_and(|filter_config| filter_config.metadata))
    }

    pub fn get_filter(
        &self,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        configured_lists: &[BString],
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        self.load_root_server_file(Some(600))?;
        let mut package_constraint_map = package_constraint_map.clone();

        // respect available-package-patterns / available-packages directives from the repo
        if self.has_available_package_list.cloned() {
            let names: Vec<BString> = package_constraint_map.keys().cloned().collect();
            for name in names {
                if !self.lazy_providers_repo_contains(strtolower(&name).as_bstr())? {
                    package_constraint_map.shift_remove(&name);
                }
            }
        }

        let filter_config = self.filter_config.cloned();

        // api-url returns the matched filter entries directly: skip the summary + per-package
        // metadata path entirely. As with summary-url below, fall through to the cached metadata
        // path if package metadata was already pulled in this run.
        if let Some(api_url) = filter_config.as_ref().and_then(|c| c.api_url.as_ref())
            && self.fresh_metadata_urls.cloned().is_empty()
        {
            let response = self.get_filter_api_client().post_purls(
                api_url.as_ref(),
                &package_constraint_map,
                configured_lists,
            )?;
            let decoded = response.decode_json()?;

            ResponseWarnings::output(self.io.clone(), self.url.cloned(), decoded.as_array())?;
            let filter = match decoded.get("filter") {
                Some(filter @ (PhpMixed::List(_) | PhpMixed::Array(_))) => filter,
                _ => {
                    return Err(TransportException::new(
                        bformat!(
                            "Filter api-url {} returned an unexpected response for {}",
                            api_url,
                            self.get_repo_name()
                        ),
                        0,
                    )
                    .into());
                }
            };

            return self
                .get_filter_entry_builder()
                .build(filter, &package_constraint_map, None);
        }

        // skip the summary fetch if we already pulled package metadata in this run; per-package
        // calls below will short-circuit on the cache, so the summary would be wasted work.
        if filter_config
            .as_ref()
            .is_some_and(|c| c.summary_url.is_some())
            && self.fresh_metadata_urls.cloned().is_empty()
        {
            let summary = self.load_filter_summary()?;

            let mut candidates: IndexMap<BString, bool> = IndexMap::new();
            for list_name in configured_lists {
                let Some(list_summary) = summary.get(list_name) else {
                    continue;
                };

                for (package_name, summary_constraint) in list_summary {
                    let Some(package_constraint) = package_constraint_map.get(package_name) else {
                        continue;
                    };

                    if !matches!(package_constraint, AnyConstraint::MatchAll(_))
                        && !self
                            .version_parser
                            .parse_constraints(summary_constraint)?
                            .matches(package_constraint)
                    {
                        continue;
                    }

                    candidates.insert(package_name.clone(), true);
                }
            }
            package_constraint_map.retain(|name, _| candidates.contains_key(name));
        }

        let entry_builder = self.get_filter_entry_builder();
        let names: Vec<BString> = package_constraint_map
            .keys()
            .map(strtolower)
            // skip platform packages, root package and composer-plugin-api
            .filter(|name| !PlatformRepository::is_platform_package(name) && name != "__root__")
            .collect();

        // TODO(async): `PoolBuilder` and `FilterListProviderSet` reach this through the synchronous
        // `FilterListProviderInterface`, so the fan-out is driven from a bridge here rather than
        // awaited by the caller (see util/sync_executor.rs).
        let this: &ComposerRepository = self;
        let specs: Vec<anyhow::Result<PhpMixed>> = sync_executor::block_on(async {
            let downloads: futures::stream::FuturesOrdered<_> = names
                .iter()
                .map(|name| async move {
                    this.start_cached_async_download(name.as_bstr(), Some(name.as_bstr()), false)
                        .await
                })
                .collect();
            downloads.collect().await
        });

        let mut filter: IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>> = IndexMap::new();
        for (name, spec) in names.iter().zip(specs) {
            // [$response] = $spec;
            let response = match spec? {
                PhpMixed::List(mut l) if !l.is_empty() => l.remove(0),
                _ => PhpMixed::Null,
            };

            let response_filter = match response.get("filter") {
                Some(response_filter @ (PhpMixed::List(_) | PhpMixed::Array(_))) => response_filter,
                _ => continue,
            };

            for (list_name, entries) in entry_builder.build(
                response_filter,
                &package_constraint_map,
                Some(name.as_bstr()),
            )? {
                filter.entry(list_name).or_default().extend(entries);
            }
        }

        Ok(filter)
    }

    fn get_filter_api_client(&self) -> std::rc::Rc<FilterListApiClient> {
        if let Some(filter_api_client) = self.filter_api_client.cloned() {
            return filter_api_client;
        }

        let filter_api_client = std::rc::Rc::new(FilterListApiClient::new(
            self.http_downloader.clone(),
            self.options.clone(),
        ));
        self.filter_api_client.set(Some(filter_api_client.clone()));

        filter_api_client
    }

    fn get_filter_entry_builder(&self) -> std::rc::Rc<FilterListEntryBuilder> {
        if let Some(filter_entry_builder) = self.filter_entry_builder.cloned() {
            return filter_entry_builder;
        }

        let filter_entry_builder = std::rc::Rc::new(FilterListEntryBuilder::new(Some(
            self.version_parser.clone(),
        )));
        self.filter_entry_builder
            .set(Some(filter_entry_builder.clone()));

        filter_entry_builder
    }

    /// Returns list name → package name → constraint
    fn load_filter_summary(&self) -> anyhow::Result<IndexMap<BString, IndexMap<BString, BString>>> {
        let Some(summary_url) = self
            .filter_config
            .cloned()
            .and_then(|filter_config| filter_config.summary_url)
        else {
            return Ok(IndexMap::new());
        };

        let cache_key = "filter-summary.json";
        let mut contents: Option<PhpMixed> = None;
        let mut last_modified: Option<BString> = None;
        if let Some(cached) = self.cache.update(|cache| cache.read(cache_key)) {
            let cached = json_decode_assoc(&cached)?;
            if matches!(cached, PhpMixed::List(_) | PhpMixed::Array(_)) {
                last_modified = cached
                    .get("last-modified")
                    .and_then(|v| v.as_string())
                    .map(BString::from);
                contents = Some(cached);
            }
        }

        let response = sync_executor::block_on(self.async_fetch_file(
            summary_url.as_bstr(),
            BStr::new(cache_key),
            last_modified.as_ref().map(|l| l.as_bstr()),
        ))?;
        let data = if response.as_bool() == Some(true) {
            contents.unwrap_or(PhpMixed::Null)
        } else {
            response
        };

        let data_filter = match data.get("filter") {
            Some(data_filter @ (PhpMixed::List(_) | PhpMixed::Array(_))) => data_filter,
            _ => {
                return Err(TransportException::new(
                    bformat!(
                        "Filter summary URL {} returned 404 for {}",
                        summary_url,
                        self.get_repo_name()
                    ),
                    404,
                )
                .into());
            }
        };

        let mut summary: IndexMap<BString, IndexMap<BString, BString>> = IndexMap::new();
        for (list_name, packages) in
            array_entries(data_filter).expect("the filter key holds an array")
        {
            let (ArrayKey::String(list_name), Some(packages)) =
                (&list_name, array_entries(packages))
            else {
                let list_name = match list_name {
                    ArrayKey::String(list_name) => list_name.to_owned(),
                    ArrayKey::Int(_) => BString::default(),
                };
                return Err(UnexpectedValueException::new(bformat!(
                    "Invalid filter summary received from {}: list \"{}\" must map to an object of package => constraint",
                    self.get_repo_name(),
                    list_name
                ))
                .into());
            };

            for (package_name, constraint_string) in packages {
                let (ArrayKey::String(package_name), PhpMixed::String(constraint_string)) =
                    (package_name, constraint_string)
                else {
                    return Err(UnexpectedValueException::new(bformat!(
                        "Invalid filter summary received from {}: list \"{}\" entries must be strings",
                        self.get_repo_name(),
                        list_name
                    ))
                    .into());
                };
                summary
                    .entry(BString::from(*list_name))
                    .or_default()
                    .insert(strtolower(package_name), constraint_string.clone());
            }
        }

        Ok(summary)
    }

    pub fn get_filter_lists(&self) -> anyhow::Result<Vec<BString>> {
        let UserFilterConfig::Skipped(skipped) = &self.user_filter_config else {
            return Ok(Vec::new());
        };

        self.load_root_server_file(Some(600))?;

        let Some(filter_config) = self.filter_config.cloned() else {
            return Ok(Vec::new());
        };

        if skipped.is_empty() {
            return Ok(filter_config.lists);
        }

        Ok(filter_config
            .lists
            .into_iter()
            .filter(|list_name| !skipped.contains(list_name))
            .collect())
    }

    pub fn get_providers(
        &self,
        package_name: &BStr,
    ) -> anyhow::Result<IndexMap<BString, IndexMap<BString, PhpMixed>>> {
        self.load_root_server_file(None)?;
        let mut result: IndexMap<BString, IndexMap<BString, PhpMixed>> = IndexMap::new();

        if let Some(providers_api_url) = self.providers_api_url.cloned() {
            let api_result = match self.http_downloader.get(
                str_replace("%package%", package_name, &providers_api_url),
                self.options.clone(),
            ) {
                Ok(resp) => resp.decode_json()?,
                Err(e) => {
                    if let Some(te) = e.catch::<TransportException>()
                        && te.get_status_code() == Some(404)
                    {
                        return Ok(result);
                    }
                    return Err(e);
                }
            };

            ResponseWarnings::output(self.io.clone(), self.url.cloned(), api_result.as_array())?;

            if let Some(providers) = api_result
                .as_array()
                .and_then(|a| a.get(B("providers")))
                .and_then(|v| v.as_list())
            {
                for provider_mixed in providers.iter() {
                    if let Some(provider) = provider_mixed.as_array()
                        && let Some(name) = provider.get(B("name")).and_then(|v| v.as_string())
                    {
                        let entry: IndexMap<BString, PhpMixed> = provider
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        result.insert(BString::from(name), entry);
                    }
                }
            }

            return Ok(result);
        }

        if self.has_partial_packages()? {
            if self.partial_packages_by_name.cloned().is_none() {
                return Err(LogicException::new(BString::from(
                    "hasPartialPackages failed to initialize $this->partialPackagesByName",
                ))
                .into());
            }
            for (_name, versions) in self
                .partial_packages_by_name
                .cloned()
                .as_ref()
                .unwrap()
                .iter()
            {
                for candidate in versions.iter() {
                    let candidate_name = BString::from(
                        candidate
                            .get(B("name"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                    );
                    if result.contains_key(&candidate_name)
                        || !candidate
                            .get(B("provide"))
                            .and_then(|v| v.as_array())
                            .is_some_and(|a| a.contains_key(package_name))
                    {
                        continue;
                    }
                    let mut entry: IndexMap<BString, PhpMixed> = IndexMap::new();
                    entry.insert("name".into(), PhpMixed::string(candidate_name.clone()));
                    entry.insert(
                        "description".into(),
                        candidate
                            .get(B("description"))
                            .cloned()
                            .unwrap_or(PhpMixed::string(BString::default())),
                    );
                    entry.insert(
                        "type".into(),
                        candidate
                            .get(B("type"))
                            .cloned()
                            .unwrap_or(PhpMixed::string(BString::default())),
                    );
                    result.insert(candidate_name, entry);
                }
            }
        }

        // PHP checks the raw $this->packages property (`if ($this->packages)`); going through
        // count() would run ArrayRepository::initialize() and freeze the initialization flag,
        // so the root file would never be loaded afterwards.
        if self.inner.packages.cloned().is_some_and(|p| !p.is_empty()) {
            for (k, v) in self.inner.get_providers(BString::from(package_name))? {
                let mut entry: IndexMap<BString, PhpMixed> = IndexMap::new();
                entry.insert("name".into(), PhpMixed::string(v.name));
                entry.insert(
                    "description".into(),
                    match v.description {
                        Some(d) => PhpMixed::string(d),
                        None => PhpMixed::Null,
                    },
                );
                entry.insert("type".into(), PhpMixed::string(v.r#type));
                result.insert(k, entry);
            }
        }

        Ok(result)
    }

    fn get_provider_names(&self) -> anyhow::Result<Vec<BString>> {
        self.load_root_server_file(None)?;

        if self.provider_listing.cloned().is_none() {
            let data = self.load_root_server_file(None)?;
            if let RootData::Data(arr) = &data {
                let arr_clone = arr.clone();
                self.load_provider_listings(&arr_clone)?;
            }
        }

        if self.lazy_providers_url.cloned().is_some() {
            // Can not determine list of provided packages for lazy repositories
            return Ok(vec![]);
        }

        if self.providers_url.cloned().is_some()
            && let Some(provider_listing) = self.provider_listing.cloned().as_ref()
        {
            return Ok(provider_listing.keys().cloned().collect());
        }

        Ok(vec![])
    }

    fn configure_package_transport_options(&self, package: PackageInterfaceHandle) {
        if self.is_own_dist_url(&package) {
            package.set_transport_options(self.options.to_array());
        }
    }

    /// For testing only. Exposes the protected `configurePackageTransportOptions` method, mirroring
    /// the `ReflectionMethod` invocation in
    /// `ComposerRepositoryTest::testTransportOptionsOnlyApplyToDistUrlsUnderTheRepositoryUrl`.
    pub fn __configure_package_transport_options(&self, package: PackageInterfaceHandle) {
        self.configure_package_transport_options(package);
    }

    /// Returns true if the package's dist URL belongs to this repository
    pub fn is_own_dist_url(&self, package: &PackageInterfaceHandle) -> bool {
        let Some(url) = package.get_dist_url() else {
            return false;
        };

        // only match on the canonical dist URL, never on mirrors, which may come from untrusted
        // lock/installed data; require a boundary after the base URL so e.g.
        // https://example.org.example.net does not match https://example.org
        let pattern = bformat!(
            "{{^{}(?:[/?#]|$)}}",
            preg_quote(self.base_url.cloned(), None)
        );
        preg_is_match(&pattern, url)
    }

    /// Whether the cooldown policy must refuse versions from this repository that carry no published-time
    pub fn requires_published_time(&self) -> bool {
        self.require_published_time
    }

    pub fn get_base_url(&self) -> BString {
        self.base_url.cloned()
    }

    fn has_providers(&self) -> anyhow::Result<bool> {
        self.load_root_server_file(None)?;

        Ok(self.has_providers.cloned())
    }

    fn what_provides(
        &self,
        name: &BStr,
        acceptable_stabilities: Option<&IndexMap<BString, i64>>,
        stability_flags: Option<&IndexMap<BString, i64>>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<IndexMap<BString, BasePackageHandle>> {
        let mut packages_source: Option<BString> = None;
        let packages: IndexMap<BString, PhpMixed>;
        let loading_partial_package: bool;
        if !self.has_partial_packages()?
            || !self
                .partial_packages_by_name
                .cloned()
                .as_ref()
                .is_some_and(|m| m.contains_key(name))
        {
            // skip platform packages, root package and composer-plugin-api
            if PlatformRepository::is_platform_package(name) || name == "__root__" {
                return Ok(IndexMap::new());
            }

            if self.provider_listing.cloned().is_none() {
                let data = self.load_root_server_file(None)?;
                if let RootData::Data(arr) = &data {
                    let arr_clone = arr.clone();
                    self.load_provider_listings(&arr_clone)?;
                }
            }

            let mut use_last_modified_check = false;
            let hash_opt: Option<BString>;
            let url: BString;
            let cache_key: BString;
            if let Some(lazy_providers_url) = self.lazy_providers_url.cloned().as_ref()
                && !self
                    .provider_listing
                    .cloned()
                    .as_ref()
                    .is_some_and(|m| m.contains_key(name))
            {
                hash_opt = None;
                url = str_replace("%package%", name, lazy_providers_url);
                cache_key = bformat!("provider-{}.json", strtr(name, "/", "$"));
                use_last_modified_check = true;
            } else if let Some(providers_url) = self.providers_url.cloned() {
                // package does not exist in this repo
                if !self
                    .provider_listing
                    .cloned()
                    .as_ref()
                    .is_some_and(|m| m.contains_key(name))
                {
                    return Ok(IndexMap::new());
                }

                let listing = self.provider_listing.cloned().unwrap();
                let entry = listing.get(name).unwrap();
                hash_opt = Some(entry.sha256.clone());
                url = str_replace(
                    "%hash%",
                    &entry.sha256,
                    str_replace("%package%", name, &providers_url),
                );
                cache_key = bformat!("provider-{}.json", strtr(name, "/", "$"));
            } else {
                return Ok(IndexMap::new());
            }

            let mut packages_opt: Option<IndexMap<BString, PhpMixed>> = None;
            if !use_last_modified_check
                && hash_opt.is_some()
                && self.cache.update(|cache| cache.sha256(&cache_key)) == hash_opt
            {
                if let Some(raw) = self.cache.update(|cache| cache.read(&cache_key))
                    && let PhpMixed::Array(map) = json_decode_assoc(&raw)?
                {
                    packages_opt = Some(map);
                    packages_source = Some(bformat!(
                        "cached file ({cache_key} originating from {})",
                        Url::sanitize(&url)
                    ));
                }
            } else if use_last_modified_check {
                let contents_raw_opt = self.cache.update(|cache| cache.read(&cache_key));
                if let Some(contents_raw) = contents_raw_opt
                    && let PhpMixed::Array(contents) = json_decode_assoc(&contents_raw)?
                {
                    // we already loaded some packages from this file, so assume it is fresh and avoid fetching it again
                    if already_loaded.contains_key(name) {
                        packages_opt = Some(contents);
                        packages_source = Some(bformat!(
                            "cached file ({cache_key} originating from {})",
                            Url::sanitize(&url)
                        ));
                    } else if let Some(last_modified) = contents
                        .get(B("last-modified"))
                        .and_then(|v| v.as_string())
                        .map(BString::from)
                    {
                        let response = self.fetch_file_if_last_modified(
                            url.as_bstr(),
                            cache_key.as_bstr(),
                            last_modified.as_bstr(),
                        )?;
                        match response {
                            FetchFileIfLastModifiedResult::NotModified => {
                                packages_opt = Some(contents);
                                packages_source = Some(bformat!(
                                    "cached file ({cache_key} originating from {})",
                                    Url::sanitize(&url)
                                ));
                            }
                            FetchFileIfLastModifiedResult::Data(data) => {
                                packages_opt = Some(data);
                                packages_source =
                                    Some(bformat!("downloaded file ({})", Url::sanitize(&url)));
                            }
                        }
                    }
                }
            }

            if packages_opt.is_none() {
                match self.fetch_file(
                    url.as_bstr(),
                    Some(cache_key.as_bstr()),
                    hash_opt.as_ref().map(|h| h.as_bstr()),
                    use_last_modified_check,
                ) {
                    Ok(p) => {
                        packages_opt = Some(p);
                        packages_source =
                            Some(bformat!("downloaded file ({})", Url::sanitize(&url)));
                    }
                    Err(e) => {
                        // 404s are acceptable for lazy provider repos
                        if let Some(te) = e.catch::<TransportException>() {
                            let status_code = te.get_status_code();
                            if self.lazy_providers_url.cloned().is_some()
                                && matches!(status_code, Some(404 | 499))
                            {
                                let mut p: IndexMap<BString, PhpMixed> = IndexMap::new();
                                p.insert("packages".into(), PhpMixed::Array(IndexMap::new()));
                                packages_opt = Some(p);
                                packages_source =
                                    Some(bformat!("not-found file ({})", Url::sanitize(&url)));
                                if status_code == Some(499) {
                                    self.io.error(
                                        bformat!("<warning>{}</warning>", te.get_message()),
                                        &[],
                                    );
                                }
                            } else {
                                return Err(e);
                            }
                        } else {
                            return Err(e);
                        }
                    }
                }
            }

            packages = packages_opt.unwrap();
            loading_partial_package = false;
        } else {
            let mut versions_map: IndexMap<BString, PhpMixed> = IndexMap::new();
            let mut packages_inner: IndexMap<BString, PhpMixed> = IndexMap::new();
            let entries = self
                .partial_packages_by_name
                .cloned()
                .as_ref()
                .unwrap()
                .get(name)
                .cloned()
                .unwrap_or_default();
            let entries_mixed: Vec<PhpMixed> = entries
                .into_iter()
                .map(|m| PhpMixed::Array(m.into_iter().collect()))
                .collect();
            versions_map.insert("versions".into(), PhpMixed::List(entries_mixed));
            packages_inner.insert(
                "packages".into(),
                PhpMixed::Array(versions_map.into_iter().collect()),
            );
            packages = packages_inner;
            packages_source = Some(bformat!(
                "root file ({})",
                Url::sanitize(self.get_packages_json_url())
            ));
            loading_partial_package = true;
        }

        let mut result: IndexMap<BString, BasePackageHandle> = IndexMap::new();
        let mut versions_to_load: IndexMap<BString, IndexMap<BString, PhpMixed>> = IndexMap::new();
        let mut next_index: i64 = 0;
        // $packages['packages'] can be either array<string, mixed> or list<mixed>
        let packages_inner: Vec<PhpMixed> = match packages.get(B("packages")) {
            Some(PhpMixed::Array(a)) => a.values().cloned().collect(),
            Some(PhpMixed::List(l)) => l.clone(),
            _ => Vec::new(),
        };
        for versions_mixed in packages_inner.iter() {
            // $versions can be either array<string, array> or list<array>
            let iter_versions: Vec<PhpMixed> = match versions_mixed {
                PhpMixed::Array(a) => a.values().cloned().collect(),
                PhpMixed::List(l) => l.clone(),
                _ => continue,
            };
            for version_mixed in iter_versions.iter() {
                let version_arr = match version_mixed.as_array() {
                    Some(a) => a,
                    None => continue,
                };
                let mut version: IndexMap<BString, PhpMixed> = version_arr
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let normalized_name = strtolower(
                    version
                        .get(B("name"))
                        .and_then(|v| v.as_string())
                        .unwrap_or_default(),
                );

                // only load the actual named package, not other packages that might find themselves in the same file
                if normalized_name != name {
                    continue;
                }

                if !loading_partial_package
                    && self.has_partial_packages()?
                    && self
                        .partial_packages_by_name
                        .cloned()
                        .as_ref()
                        .is_some_and(|m| m.contains_key(&normalized_name))
                {
                    continue;
                }

                let uid_key = match version.get(B("uid")) {
                    Some(PhpMixed::Null) | None => None,
                    Some(uid) => Some(uid.to_php_string()),
                };
                if uid_key
                    .as_ref()
                    .is_none_or(|uid_key| !versions_to_load.contains_key(uid_key))
                {
                    let has_version_normalized = version.contains_key(B("version_normalized"));
                    if !has_version_normalized {
                        let v = BString::from(
                            version
                                .get(B("version"))
                                .and_then(|v| v.as_string())
                                .unwrap_or_default(),
                        );
                        let normalized = self.version_parser.normalize(&v, None)?;
                        version.insert("version_normalized".into(), PhpMixed::string(normalized));
                    } else if version
                        .get(B("version_normalized"))
                        .and_then(|v| v.as_string())
                        == Some(VersionParser::DEFAULT_BRANCH_ALIAS)
                    {
                        // handling of existing repos which need to remain composer v1 compatible, in case the version_normalized contained VersionParser::DEFAULT_BRANCH_ALIAS, we renormalize it
                        let v = BString::from(
                            version
                                .get(B("version"))
                                .and_then(|v| v.as_string())
                                .unwrap_or_default(),
                        );
                        let normalized = self.version_parser.normalize(&v, None)?;
                        version.insert("version_normalized".into(), PhpMixed::string(normalized));
                    }

                    let version_normalized = BString::from(
                        version
                            .get(B("version_normalized"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                    );
                    // avoid loading packages which have already been loaded
                    if already_loaded
                        .get(name)
                        .is_some_and(|m| m.contains_key(&version_normalized))
                    {
                        continue;
                    }

                    if self.is_version_acceptable(
                        None,
                        normalized_name.as_bstr(),
                        &version,
                        acceptable_stabilities,
                        stability_flags,
                    )? {
                        // inline packages have no uid and need no dedup
                        let uid_key = uid_key.unwrap_or_else(|| next_index.to_php_string());
                        if let Some(PhpMixed::Int(index)) = version.get(B("uid")) {
                            next_index = next_index.max(index + 1);
                        } else if matches!(version.get(B("uid")), None | Some(PhpMixed::Null)) {
                            next_index += 1;
                        }
                        versions_to_load.insert(uid_key, version);
                    }
                }
            }
        }

        // load acceptable packages in the providers
        let versions_to_load_vec: Vec<IndexMap<BString, PhpMixed>> =
            versions_to_load.values().cloned().collect();
        let loaded_packages = self.create_packages(versions_to_load_vec, packages_source)?;
        let uids: Vec<BString> = versions_to_load.keys().cloned().collect();
        let self_handle = self.self_handle();

        for (index, package) in loaded_packages.into_iter().enumerate() {
            if let Some(h) = self_handle.as_ref() {
                package.set_repository(h.clone())?;
            }
            let uid = &uids[index];

            if let Some(alias) = package.as_alias() {
                let aliased = alias.get_alias_of();
                if let Some(h) = self_handle.as_ref() {
                    let aliased_pkg: PackageInterfaceHandle = aliased.clone().into();
                    aliased_pkg.set_repository(h.clone())?;
                }
                result.insert(uid.clone(), aliased.into());
                result.insert(bformat!("{uid}-alias"), package);
            } else {
                result.insert(uid.clone(), package);
            }
        }

        Ok(result)
    }

    pub fn initialize(&self) -> anyhow::Result<()> {
        self.inner.initialize();

        let repo_data = self.load_data_from_server()?;

        let source = bformat!(
            "root file ({})",
            Url::sanitize(self.get_packages_json_url())
        );
        for package in self.create_packages(repo_data, Some(source))? {
            self.add_package(package)?;
        }
        Ok(())
    }

    /// Adds a new package to the repository
    pub fn add_package(&self, package: BasePackageHandle) -> anyhow::Result<()> {
        self.configure_package_transport_options(package.clone());
        // PHP: ArrayRepository::addPackage() calls the late-bound $this->initialize(), which
        // resolves to ComposerRepository::initialize (loading the root file).
        if !self.inner.is_initialized() {
            self.initialize()?;
        }
        self.inner.add_package(package)
    }

    /// Forwards the outermost handle's weak to the inner `ArrayRepository` so that packages added
    /// through `add_package` get the back-reference to this `ComposerRepository` wrapper.
    pub fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        self.self_weak.set(Some(weak.clone()));
        self.inner.set_self_handle(weak);
    }

    fn self_handle(&self) -> Option<RepositoryInterfaceHandle> {
        self.self_weak
            .cloned()
            .as_ref()
            .and_then(std::rc::Weak::upgrade)
            .map(RepositoryInterfaceHandle::from_rc)
    }

    /// For testing only. Exposes the private `whatProvides` method, mirroring the
    /// `ReflectionMethod` invocation in `ComposerRepositoryTest::testWhatProvides`.
    pub fn __what_provides(
        &self,
        name: &BStr,
    ) -> anyhow::Result<IndexMap<BString, BasePackageHandle>> {
        self.what_provides(name, None, None, IndexMap::new())
    }

    /// For testing only. Exposes the private `canonicalizeUrl` method, mirroring the
    /// `ReflectionMethod` invocation in `ComposerRepositoryTest::testCanonicalizeUrl`.
    pub fn __canonicalize_url(&self, url: &BStr) -> anyhow::Result<BString> {
        self.canonicalize_url(url)
    }

    /// For testing only. Sets the private `url` property, mirroring the
    /// `ReflectionProperty` write in `ComposerRepositoryTest::testCanonicalizeUrl`.
    pub fn __set_url(&self, url: impl Into<BString>) {
        self.url.set(url.into());
    }

    /// For testing only. Sets the private `providerListing` property, mirroring the
    /// `ReflectionProperty` write in `ComposerRepositoryTest::testWhatProvides`.
    pub fn __set_provider_listing(
        &self,
        provider_listing: IndexMap<BString, ProviderListingEntry>,
    ) {
        self.provider_listing
            .set(Some(std::rc::Rc::new(provider_listing)));
    }

    /// For testing only. Sets the private `providersUrl` property, mirroring the
    /// `ReflectionProperty` write in `ComposerRepositoryTest::testWhatProvides`.
    pub fn __set_providers_url(&self, providers_url: impl Into<BString>) {
        self.providers_url.set(Some(providers_url.into()));
    }

    /// For testing only. Sets the private `freshMetadataUrls` property, mirroring the
    /// `ReflectionProperty` write in
    /// `ComposerRepositoryTest::testGetFilterSkipsApiUrlWhenMetadataAlreadyFetched`.
    pub fn __set_fresh_metadata_urls(&self, fresh_metadata_urls: IndexMap<BString, bool>) {
        self.fresh_metadata_urls
            .set(std::rc::Rc::new(fresh_metadata_urls));
    }

    #[tracing::instrument(skip_all)]
    fn load_async_packages(
        &self,
        mut package_names: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: Option<&IndexMap<BString, i64>>,
        stability_flags: Option<&IndexMap<BString, i64>>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadAsyncPackagesResult> {
        self.load_root_server_file(None)?;

        let mut packages: IndexMap<BString, BasePackageHandle> = IndexMap::new();
        let mut names_found: IndexMap<BString, bool> = IndexMap::new();

        if self.lazy_providers_url.cloned().is_none() {
            return Err(LogicException::new(BString::from(
                "loadAsyncPackages only supports v2 protocol composer repos with a metadata-url",
            ))
            .into());
        }

        // load ~dev versions of the packages as well if needed
        let names_snapshot: Vec<BString> = package_names.keys().cloned().collect();
        for name in names_snapshot {
            let constraint = package_names.get(&name).and_then(|c| c.clone());
            if acceptable_stabilities.is_none()
                || stability_flags.is_none()
                || StabilityFilter::is_package_acceptable(
                    acceptable_stabilities.unwrap(),
                    stability_flags.unwrap(),
                    std::slice::from_ref(&name),
                    bstr::BStr::new("dev"),
                )
            {
                package_names.insert(bformat!("{name}~dev"), constraint);
            }
            // if only dev stability is requested, we skip loading the non dev file
            if acceptable_stabilities.is_some_and(|m| m.contains_key(B("dev")) && m.len() == 1)
                && stability_flags.is_some_and(|m| m.is_empty())
            {
                package_names.shift_remove(&name);
            }
        }

        let names_iter: Vec<(BString, Option<AnyConstraint>)> = package_names
            .iter()
            .map(|(k, v)| {
                let cloned: Option<AnyConstraint> = v.clone();
                (k.clone(), cloned)
            })
            .collect();
        let download_targets: Vec<(BString, BString, Option<AnyConstraint>)> = names_iter
            .into_iter()
            .filter_map(|(name, constraint)| {
                let name = strtolower(&name);
                let real_name = preg_replace(php_regex!(r"{~dev$}"), "", &name);
                // skip platform packages, root package and composer-plugin-api
                if PlatformRepository::is_platform_package(&real_name) || real_name == "__root__" {
                    None
                } else {
                    Some((name, real_name, constraint))
                }
            })
            .collect();

        // PHP fires off `startCachedAsyncDownload(...)->then(...)` for every name up front and then
        // does a single `$this->loop->wait($promises)`; mirror that here by polling all downloads
        // concurrently via FuturesOrdered (submission order preserved) before doing any of the
        // per-name response processing below.
        // TODO(async): the callers (`load_packages`, `find_packages`, `search`, ...) are the
        // synchronous `RepositoryInterface`, so the fan-out is driven from a bridge here rather
        // than awaited by the caller (see util/sync_executor.rs).
        let this: &ComposerRepository = self;
        let specs: Vec<anyhow::Result<PhpMixed>> = sync_executor::block_on(async {
            let downloads: futures::stream::FuturesOrdered<_> = download_targets
                .iter()
                .map(|(name, real_name, _)| {
                    let name = name.clone();
                    let real_name = real_name.clone();
                    async move {
                        this.start_cached_async_download(
                            name.as_bstr(),
                            Some(real_name.as_bstr()),
                            true,
                        )
                        .await
                    }
                })
                .collect();
            downloads.collect().await
        });

        for ((_name, real_name, constraint), spec) in download_targets.into_iter().zip(specs) {
            let spec = spec?;
            let version_parser = self.version_parser.clone();

            // [$response, $packagesSource] = $spec;
            let mut spec_list = match spec {
                PhpMixed::List(l) => l,
                _ => Vec::new(),
            };
            let packages_source_val = if spec_list.len() > 1 {
                spec_list.remove(1)
            } else {
                PhpMixed::Null
            };
            let response = if !spec_list.is_empty() {
                spec_list.remove(0)
            } else {
                PhpMixed::Null
            };
            let packages_source: Option<BString> =
                packages_source_val.as_string().map(BString::from);
            if response.is_null() {
                continue;
            }
            let mut response_arr = match response {
                PhpMixed::Array(a) => a,
                _ => continue,
            };
            let versions_mixed =
                match response_arr
                    .shift_remove(B("packages"))
                    .and_then(|mut v| match &mut v {
                        PhpMixed::Array(m) => m.shift_remove(&real_name),
                        _ => None,
                    }) {
                    Some(b) => b,
                    None => continue,
                };

            let versions: Vec<IndexMap<BString, PhpMixed>> = match versions_mixed {
                PhpMixed::List(l) => l
                    .into_iter()
                    .filter_map(|v| match v {
                        PhpMixed::Array(a) => Some(a),
                        _ => None,
                    })
                    .collect(),
                PhpMixed::Array(a) => a
                    .into_values()
                    .filter_map(|v| match v {
                        PhpMixed::Array(a) => Some(a),
                        _ => None,
                    })
                    .collect(),
                _ => continue,
            };

            let minified = response_arr.get(B("minified")).and_then(|v| v.as_string())
                == Some("composer/2.0".into());
            let mut versions = if minified {
                VersionList::Minified(MetadataMinifier::expand(versions))
            } else {
                VersionList::Plain(versions)
            };

            names_found.insert(real_name.clone(), true);
            let mut versions_to_load: Vec<IndexMap<BString, PhpMixed>> = Vec::new();
            for index in 0..versions.len() {
                let has_vn = versions
                    .version(index)
                    .contains_key(BStr::new("version_normalized"));
                if !has_vn {
                    let v = BString::from(
                        versions
                            .version(index)
                            .get_string(BStr::new("version"))
                            .unwrap_or_default(),
                    );
                    let normalized = version_parser.normalize(&v, None)?;
                    versions.set(
                        index,
                        BStr::new("version_normalized"),
                        PhpMixed::string(normalized),
                    );
                } else if versions
                    .version(index)
                    .get_string(BStr::new("version_normalized"))
                    == Some(VersionParser::DEFAULT_BRANCH_ALIAS)
                {
                    // handling of existing repos which need to remain composer v1 compatible, in case the version_normalized contained VersionParser::DEFAULT_BRANCH_ALIAS, we renormalize it
                    let v = BString::from(
                        versions
                            .version(index)
                            .get_string(BStr::new("version"))
                            .unwrap_or_default(),
                    );
                    let normalized = version_parser.normalize(&v, None)?;
                    versions.set(
                        index,
                        BStr::new("version_normalized"),
                        PhpMixed::string(normalized),
                    );
                }

                let version_normalized = BString::from(
                    versions
                        .version(index)
                        .get_string(BStr::new("version_normalized"))
                        .unwrap_or_default(),
                );
                // avoid loading packages which have already been loaded
                if already_loaded
                    .get(&real_name)
                    .is_some_and(|m| m.contains_key(&version_normalized))
                {
                    continue;
                }

                let acceptable = ComposerRepository::is_version_acceptable_static(
                    constraint.as_ref(),
                    real_name.as_bstr(),
                    &versions.version(index),
                    acceptable_stabilities,
                    stability_flags,
                )?;
                if acceptable {
                    versions_to_load.push(versions.take(index));
                }
            }

            let loaded_packages: Vec<BasePackageHandle> =
                self.create_packages(versions_to_load, packages_source)?;
            let self_handle = self.self_handle();
            for package in loaded_packages.into_iter() {
                if let Some(h) = self_handle.as_ref() {
                    package.set_repository(h.clone())?;
                }
                packages.insert(package.ptr_id().to_php_string(), package.clone());

                if let Some(alias) = package.as_alias() {
                    let aliased = alias.get_alias_of();
                    let aliased_hash = aliased.ptr_id().to_php_string();
                    if !packages.contains_key(&aliased_hash) {
                        if let Some(h) = self_handle.as_ref() {
                            let aliased_pkg: PackageInterfaceHandle = aliased.clone().into();
                            aliased_pkg.set_repository(h.clone())?;
                        }
                        packages.insert(aliased_hash, aliased.into());
                    }
                }
            }
        }

        Ok(LoadAsyncPackagesResult {
            names_found,
            packages,
        })
    }

    #[tracing::instrument(skip_all)]
    async fn start_cached_async_download(
        &self,
        file_name: &BStr,
        package_name: Option<&BStr>,
        needs_packages: bool,
    ) -> anyhow::Result<PhpMixed> {
        if self.lazy_providers_url.cloned().is_none() {
            return Err(LogicException::new(BString::from("startCachedAsyncDownload only supports v2 protocol composer repos with a metadata-url")).into());
        }

        let name = strtolower(file_name);
        let package_name = package_name.map_or_else(|| name.clone(), BString::from);

        let url = str_replace(
            "%package%",
            &name,
            self.lazy_providers_url.cloned().as_ref().unwrap(),
        );
        let cache_key = bformat!("provider-{}.json", strtr(&name, "/", "~"));

        let mut last_modified: Option<BString> = None;
        let contents_opt: Option<IndexMap<BString, PhpMixed>>;
        if let Some(raw) = self.cache.update(|cache| cache.read(&cache_key)) {
            let decoded = if needs_packages {
                json_decode_assoc(&raw)?
            } else {
                json_decode_assoc_discarding(&raw, BStr::new("packages"))?
            };
            if let PhpMixed::Array(map) = decoded {
                last_modified = map
                    .get(B("last-modified"))
                    .and_then(|v| v.as_string())
                    .map(BString::from);
                contents_opt = Some(map);
            } else {
                contents_opt = None;
            }
        } else {
            contents_opt = None;
        }

        // PHP: return $this->asyncFetchFile(...)->then(function ($response) use (...): array { ... });
        let response = self
            .async_fetch_file(
                url.as_bstr(),
                cache_key.as_bstr(),
                last_modified.as_ref().map(|l| l.as_bstr()),
            )
            .await?;

        let mut packages_source = bformat!("downloaded file ({})", Url::sanitize(&url));

        let response_data = if response.as_bool() == Some(true) {
            packages_source = bformat!(
                "cached file ({cache_key} originating from {})",
                Url::sanitize(&url)
            );
            contents_opt.map(PhpMixed::Array).unwrap_or(PhpMixed::Null)
        } else {
            response
        };

        let response_arr = response_data.as_array();
        let has_pkg = response_arr
            .and_then(|a| a.get(B("packages")))
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.contains_key(&package_name));
        let has_advisories = response_arr.is_some_and(|a| a.contains_key(B("security-advisories")));
        let has_filter = response_arr
            .and_then(|a| a.get(B("filter")))
            .is_some_and(|v| !v.is_null());
        if !has_pkg && !has_advisories && !has_filter {
            return Ok(PhpMixed::List(vec![
                PhpMixed::Null,
                PhpMixed::string(packages_source),
            ]));
        }

        Ok(PhpMixed::List(vec![
            response_data,
            PhpMixed::string(packages_source),
        ]))
    }

    fn is_version_acceptable(
        &self,
        constraint: Option<&AnyConstraint>,
        name: &BStr,
        version_data: &impl VersionFields,
        acceptable_stabilities: Option<&IndexMap<BString, i64>>,
        stability_flags: Option<&IndexMap<BString, i64>>,
    ) -> anyhow::Result<bool> {
        Self::is_version_acceptable_with_loader(
            &self.loader,
            constraint,
            name,
            version_data,
            acceptable_stabilities,
            stability_flags,
        )
    }

    fn is_version_acceptable_static(
        constraint: Option<&AnyConstraint>,
        name: &BStr,
        version_data: &impl VersionFields,
        acceptable_stabilities: Option<&IndexMap<BString, i64>>,
        stability_flags: Option<&IndexMap<BString, i64>>,
    ) -> anyhow::Result<bool> {
        Self::is_version_acceptable_with_loader(
            &ArrayLoader::new(Some(VersionParser::new()), true),
            constraint,
            name,
            version_data,
            acceptable_stabilities,
            stability_flags,
        )
    }

    fn is_version_acceptable_with_loader(
        loader: &ArrayLoader,
        constraint: Option<&AnyConstraint>,
        name: &BStr,
        version_data: &impl VersionFields,
        acceptable_stabilities: Option<&IndexMap<BString, i64>>,
        stability_flags: Option<&IndexMap<BString, i64>>,
    ) -> anyhow::Result<bool> {
        let mut versions: Vec<BString> = vec![BString::from(
            version_data
                .get(BStr::new("version_normalized"))
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
        )];

        if let Some(alias) = loader.get_branch_alias(version_data)? {
            versions.push(alias);
        }

        for version in versions.iter() {
            if acceptable_stabilities.is_some()
                && stability_flags.is_some()
                && !StabilityFilter::is_package_acceptable(
                    acceptable_stabilities.unwrap(),
                    stability_flags.unwrap(),
                    &[BString::from(name)],
                    VersionParser::parse_stability(version).as_bstr(),
                )
            {
                continue;
            }

            if let Some(c) = constraint
                && !CompilingMatcher::r#match(c, CmpOp::Eq, version)
            {
                continue;
            }

            return Ok(true);
        }

        Ok(false)
    }

    pub fn get_packages_json_url(&self) -> BString {
        let json_url_parts = parse_url(strtr(self.url.cloned(), "\\", "/"));

        let has_json = json_url_parts
            .and_then(|json_url_parts| json_url_parts.path)
            .is_some_and(|path| path.contains_str(".json"));
        if has_json {
            return self.url.cloned();
        }

        bformat!("{}/packages.json", self.url.cloned())
    }

    fn load_root_server_file(&self, root_max_age: Option<i64>) -> anyhow::Result<RootData> {
        if let Some(rd) = &self.root_data.cloned() {
            return Ok(rd.clone());
        }

        if !extension_loaded("openssl") && self.url.cloned().starts_with(b"https") {
            return Err(RuntimeException::new(bformat!(
                "You must enable the openssl extension in your php.ini to load information from {}",
                Url::sanitize(self.url.cloned())
            ))
            .into());
        }

        let mut data: Option<IndexMap<BString, PhpMixed>> = None;
        let cached_raw_opt = self.cache.update(|cache| cache.read("packages.json"));
        if let Some(cached_raw) = cached_raw_opt
            && let PhpMixed::Array(cached_data) = json_decode_assoc(&cached_raw)?
        {
            let age = self.cache.update(|cache| cache.get_age("packages.json"));
            if root_max_age.is_some() && age.is_some() && age.unwrap() <= root_max_age.unwrap() {
                data = Some(cached_data);
            } else if let Some(last_modified) = cached_data
                .get(B("last-modified"))
                .and_then(|v| v.as_string())
                .map(BString::from)
            {
                let response = self.fetch_file_if_last_modified(
                    self.get_packages_json_url().as_bstr(),
                    "packages.json".into(),
                    last_modified.as_bstr(),
                )?;
                data = Some(match response {
                    FetchFileIfLastModifiedResult::NotModified => cached_data,
                    FetchFileIfLastModifiedResult::Data(d) => d,
                });
            }
        }

        if data.is_none() {
            data = Some(self.fetch_file(
                self.get_packages_json_url().as_bstr(),
                Some("packages.json".into()),
                None,
                true,
            )?);
        }

        let mut data = data.unwrap();

        if let Some(notify_batch) = data
            .get(B("notify-batch"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.notify_url
                .set(Some(self.canonicalize_url(notify_batch.as_bstr())?));
        } else if let Some(notify) = data
            .get(B("notify"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.notify_url
                .set(Some(self.canonicalize_url(notify.as_bstr())?));
        }

        if let Some(search) = data
            .get(B("search"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.search_url
                .set(Some(self.canonicalize_url(search.as_bstr())?));
        }

        if let Some(mirrors) = data.get(B("mirrors")).and_then(|v| v.as_list()).cloned() {
            for mirror_mixed in mirrors.iter() {
                let mirror = match mirror_mixed.as_array() {
                    Some(a) => a,
                    None => continue,
                };
                if let Some(git_url) = mirror
                    .get(B("git-url"))
                    .and_then(|v| v.as_string())
                    .filter(|s| !s.is_empty())
                    .map(BString::from)
                {
                    let preferred = mirror
                        .get(B("preferred"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    self.source_mirrors.update(|source_mirrors| {
                        std::rc::Rc::make_mut(
                            source_mirrors.get_or_insert_with(|| std::rc::Rc::new(IndexMap::new())),
                        )
                        .entry("git".into())
                        .or_default()
                        .push(SourceMirror {
                            url: git_url,
                            preferred,
                        })
                    });
                }
                if let Some(hg_url) = mirror
                    .get(B("hg-url"))
                    .and_then(|v| v.as_string())
                    .filter(|s| !s.is_empty())
                    .map(BString::from)
                {
                    let preferred = mirror
                        .get(B("preferred"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    self.source_mirrors.update(|source_mirrors| {
                        std::rc::Rc::make_mut(
                            source_mirrors.get_or_insert_with(|| std::rc::Rc::new(IndexMap::new())),
                        )
                        .entry("hg".into())
                        .or_default()
                        .push(SourceMirror {
                            url: hg_url,
                            preferred,
                        })
                    });
                }
                if let Some(dist_url) = mirror
                    .get(B("dist-url"))
                    .and_then(|v| v.as_string())
                    .filter(|s| !s.is_empty())
                    .map(BString::from)
                {
                    let preferred = mirror
                        .get(B("preferred"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let url = self.canonicalize_url(dist_url.as_bstr())?;
                    self.dist_mirrors.update(|dist_mirrors| {
                        std::rc::Rc::make_mut(
                            dist_mirrors.get_or_insert_with(|| std::rc::Rc::new(Vec::new())),
                        )
                        .push(DistMirror { url, preferred })
                    });
                }
            }
        }

        if let Some(providers_lazy_url) = data
            .get(B("providers-lazy-url"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.lazy_providers_url
                .set(Some(self.canonicalize_url(providers_lazy_url.as_bstr())?));
            self.has_providers.set(true);

            self.has_partial_packages.set(
                data.get(B("packages"))
                    .map(|v| match v {
                        PhpMixed::Array(a) => !a.is_empty(),
                        PhpMixed::List(l) => !l.is_empty(),
                        _ => false,
                    })
                    .unwrap_or(false),
            );
        }

        // metadata-url indicates V2 repo protocol so it takes over from all the V1 types
        // V2 only has lazyProviders and possibly partial packages, but no ability to process anything else,
        // V2 also supports async loading
        if let Some(metadata_url) = data
            .get(B("metadata-url"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.lazy_providers_url
                .set(Some(self.canonicalize_url(metadata_url.as_bstr())?));
            self.providers_url.set(None);
            self.has_providers.set(false);
            self.has_partial_packages.set(
                data.get(B("packages"))
                    .map(|v| match v {
                        PhpMixed::Array(a) => !a.is_empty(),
                        PhpMixed::List(l) => !l.is_empty(),
                        _ => false,
                    })
                    .unwrap_or(false),
            );
            self.allow_ssl_downgrade.set(false);

            // provides a list of package names that are available in this repo
            // this disables lazy-provider behavior in the sense that if a list is available we assume it is finite and won't search for other packages in that repo
            // while if no list is there lazyProvidersUrl is used when looking for any package name to see if the repo knows it
            if let Some(available) = data
                .get(B("available-packages"))
                .and_then(|v| v.as_list())
                .cloned()
                && !available.is_empty()
            {
                let avail_packages: Vec<BString> = available
                    .iter()
                    .filter_map(|v| v.as_string().map(strtolower))
                    .collect();
                let mut combined: IndexMap<BString, BString> = IndexMap::new();
                for k in avail_packages.iter() {
                    combined.insert(k.clone(), k.clone());
                }
                self.available_packages
                    .set(Some(std::rc::Rc::new(combined)));
                self.has_available_package_list.set(true);
            }

            // Provides a list of package name patterns (using * wildcards to match any substring, e.g. "vendor/*") that are available in this repo
            // Disables lazy-provider behavior as with available-packages, but may allow much more compact expression of packages covered by this repository.
            // Over-specifying covered packages is safe, but may result in increased traffic to your repository.
            if let Some(patterns) = data
                .get(B("available-package-patterns"))
                .and_then(|v| v.as_list())
                .cloned()
                && !patterns.is_empty()
            {
                let mapped: Vec<BString> = patterns
                    .iter()
                    .filter_map(|v| v.as_string())
                    .map(base_package::package_name_to_regexp)
                    .collect();
                self.available_package_patterns
                    .set(Some(std::rc::Rc::new(mapped)));
                self.has_available_package_list.set(true);
            }

            // Remove legacy keys as most repos need to be compatible with Composer v1
            // as well but we are not interested in the old format anymore at this point
            data.shift_remove(B("providers-url"));
            data.shift_remove(B("providers"));
            data.shift_remove(B("providers-includes"));

            if let Some(sec) = data
                .get(B("security-advisories"))
                .and_then(|v| v.as_array())
                .cloned()
            {
                let metadata = sec
                    .get(B("metadata"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let api_url_str = sec
                    .get(B("api-url"))
                    .and_then(|v| v.as_string())
                    .filter(|s| !s.is_empty());
                let api_url = if let Some(s) = api_url_str {
                    Some(self.canonicalize_url(s)?)
                } else {
                    None
                };
                self.security_advisory_config
                    .set(Some(SecurityAdvisoryConfig {
                        metadata,
                        api_url: api_url.clone(),
                    }));
                if api_url.is_none() && !self.has_available_package_list.cloned() {
                    return Err(UnexpectedValueException::new(bformat!("Invalid security advisory configuration on {}: If the repository does not provide a security-advisories.api-url then available-packages or available-package-patterns are required to be provided for performance reason.", self.get_repo_name())).into());
                }
            }

            if let Some(filter @ (PhpMixed::List(_) | PhpMixed::Array(_))) = data.get(B("filter")) {
                let filter_config = ComposerRepositoryFilterInformation::from_data(
                    filter,
                    Some(&|url: &BStr| self.canonicalize_url(url)),
                )?;
                self.filter_config.set(Some(filter_config));
            }
        }

        if self.allow_ssl_downgrade.cloned() {
            self.url
                .set(str_replace("https://", "http://", self.url.cloned()));
            self.base_url
                .set(str_replace("https://", "http://", self.base_url.cloned()));
        }

        if let Some(providers_url) = data
            .get(B("providers-url"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.providers_url
                .set(Some(self.canonicalize_url(providers_url.as_bstr())?));
            self.has_providers.set(true);
        }

        if let Some(list) = data
            .get(B("list"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.list_url
                .set(Some(self.canonicalize_url(list.as_bstr())?));
        }

        let providers_non_empty = data
            .get(B("providers"))
            .map(|v| match v {
                PhpMixed::Array(a) => !a.is_empty(),
                PhpMixed::List(l) => !l.is_empty(),
                _ => false,
            })
            .unwrap_or(false);
        let providers_includes_non_empty = data
            .get(B("providers-includes"))
            .map(|v| match v {
                PhpMixed::Array(a) => !a.is_empty(),
                PhpMixed::List(l) => !l.is_empty(),
                _ => false,
            })
            .unwrap_or(false);
        if providers_non_empty || providers_includes_non_empty {
            self.has_providers.set(true);
        }

        if let Some(providers_api) = data
            .get(B("providers-api"))
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .map(BString::from)
        {
            self.providers_api_url
                .set(Some(self.canonicalize_url(providers_api.as_bstr())?));
        }

        self.root_data.set(Some(RootData::Data(data.clone())));
        Ok(RootData::Data(data))
    }

    fn canonicalize_url(&self, url: &BStr) -> anyhow::Result<BString> {
        if url.is_empty() {
            return Err(InvalidArgumentException::new(BString::from(
                "Expected a string with a value and not an empty string",
            ))
            .into());
        }

        if url.starts_with(b"/") {
            if let Some(matches) = preg_match(php_regex!(r"{^[^:]++://[^/]*+}"), &self.url.cloned())
            {
                return Ok(bformat!("{}{url}", matches.get(0).unwrap_or_default()));
            }

            return Ok(self.url.cloned());
        }

        Ok(BString::from(url))
    }

    fn load_data_from_server(&self) -> anyhow::Result<Vec<IndexMap<BString, PhpMixed>>> {
        let data = self.load_root_server_file(None)?;
        let data = match data {
            RootData::True => {
                return Err(LogicException::new(BString::from(
                    "loadRootServerFile should not return true during initialization",
                ))
                .into());
            }
            RootData::Data(d) => d,
        };

        self.load_includes(&data)
    }

    fn has_partial_packages(&self) -> anyhow::Result<bool> {
        if self.has_partial_packages.cloned() && self.partial_packages_by_name.cloned().is_none() {
            self.initialize_partial_packages()?;
        }

        Ok(self.has_partial_packages.cloned())
    }

    fn load_provider_listings(&self, data: &IndexMap<BString, PhpMixed>) -> anyhow::Result<()> {
        if let Some(providers) = data.get(B("providers")).and_then(|v| v.as_array()) {
            self.provider_listing.update(|provider_listing| {
                let listing = std::rc::Rc::make_mut(
                    provider_listing.get_or_insert_with(|| std::rc::Rc::new(IndexMap::new())),
                );
                for (k, v) in providers.iter() {
                    if let Some(arr) = v.as_array()
                        && let Some(sha256) = arr.get(B("sha256")).and_then(|v| v.as_string())
                    {
                        listing.insert(
                            k.clone(),
                            ProviderListingEntry {
                                sha256: BString::from(sha256),
                            },
                        );
                    }
                }
            });
        }

        if self.providers_url.cloned().is_some()
            && let Some(includes) = data
                .get(B("provider-includes"))
                .and_then(|v| v.as_array())
                .cloned()
        {
            for (include, metadata_mixed) in includes.iter() {
                let metadata = match metadata_mixed.as_array() {
                    Some(a) => a,
                    None => continue,
                };
                let sha256 = BString::from(
                    metadata
                        .get(B("sha256"))
                        .and_then(|v| v.as_string())
                        .unwrap_or_default(),
                );
                let url = bformat!(
                    "{}/{}",
                    self.base_url.cloned(),
                    str_replace("%hash%", &sha256, include)
                );
                let cache_key = str_replace("$", "", str_replace("%hash%", "", include));
                let included_data: IndexMap<BString, PhpMixed> = if self
                    .cache
                    .update(|cache| cache.sha256(&cache_key))
                    .as_ref()
                    == Some(&sha256)
                {
                    let raw = self
                        .cache
                        .update(|cache| cache.read(&cache_key))
                        .unwrap_or_default();
                    match json_decode_assoc(&raw)? {
                        PhpMixed::Array(a) => a,
                        _ => IndexMap::new(),
                    }
                } else {
                    self.fetch_file(
                        url.as_bstr(),
                        Some(cache_key.as_bstr()),
                        Some(sha256.as_bstr()),
                        false,
                    )?
                };

                self.load_provider_listings(&included_data)?;
            }
        }
        Ok(())
    }

    fn load_includes(
        &self,
        data: &IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<Vec<IndexMap<BString, PhpMixed>>> {
        let mut packages: Vec<IndexMap<BString, PhpMixed>> = Vec::new();

        // legacy repo handling
        if !data.contains_key(B("packages")) && !data.contains_key(B("includes")) {
            for (_k, pkg_mixed) in data.iter() {
                let pkg = match pkg_mixed.as_array() {
                    Some(a) => a,
                    None => continue,
                };
                if let Some(versions) = pkg.get(B("versions")).and_then(|v| v.as_array()) {
                    for (_, metadata) in versions.iter() {
                        if let Some(m) = metadata.as_array() {
                            packages.push(m.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
                        }
                    }
                }
            }

            return Ok(packages);
        }

        if let Some(pkgs) = data.get(B("packages")).and_then(|v| v.as_array()).cloned() {
            for (package, versions_mixed) in pkgs.iter() {
                let package_name = strtolower(package);
                // $versions can be either array<string, array> or list<array>
                let versions: Vec<PhpMixed> = match versions_mixed {
                    PhpMixed::Array(a) => a.values().cloned().collect(),
                    PhpMixed::List(l) => l.clone(),
                    _ => continue,
                };
                for metadata_mixed in versions.iter() {
                    let metadata = match metadata_mixed.as_array() {
                        Some(a) => a.clone(),
                        None => continue,
                    };
                    let metadata_map: IndexMap<BString, PhpMixed> = metadata
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    packages.push(metadata_map.clone());
                    let meta_name = BString::from(
                        metadata_map
                            .get(B("name"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                    );
                    if !self
                        .displayed_warning_about_non_matching_package_index
                        .cloned()
                        && package_name != strtolower(&meta_name)
                    {
                        self.displayed_warning_about_non_matching_package_index
                            .set(true);
                        self.io.write_error(bformat!("<warning>Warning: the packages key '{package}' doesn't match the name defined in the package metadata '{meta_name}' in repository {}</warning>", self.base_url.cloned()));
                    }
                }
            }
        }

        if let Some(includes) = data.get(B("includes")).and_then(|v| v.as_array()).cloned() {
            for (include, metadata_mixed) in includes.iter() {
                let metadata = match metadata_mixed.as_array() {
                    Some(a) => a,
                    None => continue,
                };
                let sha1 = metadata
                    .get(B("sha1"))
                    .and_then(|v| v.as_string())
                    .map(BString::from);
                let included_data: IndexMap<BString, PhpMixed> = if let Some(ref sha1) = sha1 {
                    if self.cache.update(|cache| cache.sha1(include)).as_ref() == Some(sha1) {
                        let raw = self
                            .cache
                            .update(|cache| cache.read(include))
                            .unwrap_or_default();
                        match json_decode_assoc(&raw)? {
                            PhpMixed::Array(a) => a,
                            _ => IndexMap::new(),
                        }
                    } else {
                        self.fetch_file(include.as_bstr(), None, None, false)?
                    }
                } else {
                    self.fetch_file(include.as_bstr(), None, None, false)?
                };
                let included_packages = self.load_includes(&included_data)?;
                for p in included_packages.into_iter() {
                    packages.push(p);
                }
            }
        }

        Ok(packages)
    }

    #[tracing::instrument(skip_all)]
    fn create_packages(
        &self,
        packages: Vec<IndexMap<BString, PhpMixed>>,
        source: Option<BString>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        if packages.is_empty() {
            return Ok(vec![]);
        }

        let mut packages = packages;
        let result = (|| -> anyhow::Result<Vec<BasePackageHandle>> {
            for data in packages.iter_mut() {
                if !data.contains_key(B("notification-url")) {
                    data.insert(
                        "notification-url".into(),
                        match &self.notify_url.cloned() {
                            Some(s) => PhpMixed::string(s.clone()),
                            None => PhpMixed::Null,
                        },
                    );
                }
            }

            let package_instances = self.loader.load_packages(packages)?;

            let mut results: Vec<BasePackageHandle> = Vec::new();
            for package in package_instances.into_iter() {
                if let Some(src_type) = package.get_source_type()
                    && let Some(mirrors) = self
                        .source_mirrors
                        .cloned()
                        .as_ref()
                        .and_then(|m| m.get(&src_type))
                {
                    let converted: Vec<Mirror> = mirrors
                        .iter()
                        .map(|m| Mirror {
                            url: m.url.clone(),
                            preferred: m.preferred,
                        })
                        .collect();
                    package.set_source_mirrors(Some(converted));
                }
                if let Some(dist_mirrors) = self.dist_mirrors.cloned().as_ref() {
                    let converted: Vec<Mirror> = dist_mirrors
                        .iter()
                        .map(|m| Mirror {
                            url: m.url.clone(),
                            preferred: m.preferred,
                        })
                        .collect();
                    package.set_dist_mirrors(Some(converted));
                }
                self.configure_package_transport_options(package.clone());
                results.push(package);
            }
            Ok(results)
        })();

        result.map_err(|e| {
            let message = bformat!(
                "Could not load packages in {}{}: [{}] {}",
                self.get_repo_name(),
                source
                    .as_ref()
                    .map(|s| bformat!(" from {s}"))
                    .unwrap_or_default(),
                AnyThrowable::of(&e)
                    .map_or_else(|| BStr::new("Exception"), PhpClass::php_class_name),
                error_message(&e)
            );
            RuntimeException::with_code_and_previous(message, 0, Some(std::sync::Arc::new(e)))
                .into()
        })
    }

    fn fetch_file(
        &self,
        filename: &BStr,
        cache_key: Option<&BStr>,
        sha256: Option<&BStr>,
        store_last_modified_time: bool,
    ) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        if filename.is_empty() {
            return Err(InvalidArgumentException::new(BString::from(
                "$filename should not be an empty string",
            ))
            .into());
        }

        let (mut filename, cache_key_owned): (BString, Option<BString>) = match cache_key {
            None => {
                let ck = BString::from(filename);
                let fn_full = bformat!("{}/{filename}", self.base_url.cloned());
                (fn_full, Some(ck))
            }
            Some(ck) => (BString::from(filename), Some(BString::from(ck))),
        };

        // url-encode $ signs in URLs as bad proxies choke on them
        if let Some(pos) = strpos(&filename, "$")
            && pos > 0
            && preg_is_match(php_regex!(r"{^https?://}i"), &filename)
        {
            filename = bformat!("{}%24{}", &filename[..pos], &filename[pos + 1..]);
        }

        let mut retries: i64 = 3;
        let mut data: Option<IndexMap<BString, PhpMixed>> = None;
        while {
            let cont = retries > 0;
            retries -= 1;
            cont
        } {
            let attempt: anyhow::Result<()> = (|| -> anyhow::Result<()> {
                let mut options = self.options.clone();
                if let Some(dispatcher) = self.event_dispatcher.as_ref() {
                    let pre_file_download_event = PreFileDownloadEvent::new(
                        PluginEvents::PRE_FILE_DOWNLOAD.to_php_string(),
                        self.http_downloader.clone(),
                        filename.clone(),
                        "metadata".into(),
                        Some(FileDownloadContext::Repository),
                    );
                    pre_file_download_event.set_transport_options(self.options.clone());
                    let pre_file_download_event_name =
                        pre_file_download_event.get_name().to_owned();
                    let pre_file_download_event = std::rc::Rc::new(pre_file_download_event);
                    dispatcher.dispatch(
                        Some(pre_file_download_event_name.as_ref()),
                        Some(pre_file_download_event.clone()),
                    )?;
                    filename = pre_file_download_event.get_processed_url();
                    options = pre_file_download_event.get_transport_options();
                }

                let mut response = self.http_downloader.get(&filename, options)?;
                let mut json = response.get_body().unwrap_or_default().to_vec();
                if let Some(sha256_val) = sha256
                    && sha256_val != hash("sha256", &json).as_bstr()
                {
                    // undo downgrade before trying again if http seems to be hijacked or modifying content somehow
                    if self.allow_ssl_downgrade.cloned() {
                        self.url
                            .set(str_replace("http://", "https://", self.url.cloned()));
                        self.base_url.set(str_replace(
                            "http://",
                            "https://",
                            self.base_url.cloned(),
                        ));
                        filename = str_replace("http://", "https://", &filename);
                    }

                    if retries > 0 {
                        std::thread::sleep(std::time::Duration::from_micros(100000));
                        return Err(RetryMarker.into());
                    }

                    // TODO use scarier wording once we know for sure it doesn't do false positives anymore
                    return Err(RepositorySecurityException::new(bformat!("The contents of {} do not match its signature. This could indicate a man-in-the-middle attack or e.g. antivirus software corrupting files. Try running composer again and report this if you think it is a mistake.", Url::sanitize(&filename))).into());
                }

                if let Some(dispatcher) = self.event_dispatcher.as_ref() {
                    let post_file_download_event = PostFileDownloadEvent::new(
                        PluginEvents::POST_FILE_DOWNLOAD.to_php_string(),
                        None,
                        sha256.map(BString::from),
                        filename.clone(),
                        "metadata".into(),
                        Some(FileDownloadContext::Repository),
                    );
                    let post_file_download_event_name =
                        post_file_download_event.get_name().to_owned();
                    dispatcher.dispatch(
                        Some(post_file_download_event_name.as_ref()),
                        Some(std::rc::Rc::new(post_file_download_event)),
                    )?;
                }

                let decoded = response.decode_json()?;
                let mut data_local: IndexMap<BString, PhpMixed> = decoded
                    .as_array()
                    .map(|a| a.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                    .unwrap_or_default();
                ResponseWarnings::output(self.io.clone(), self.url.cloned(), Some(&data_local))?;

                if let Some(ck) = cache_key_owned.as_ref()
                    && !ck.is_empty()
                    && !self.cache.update(|cache| cache.is_read_only())
                {
                    if store_last_modified_time
                        && let Some(last_modified_date) =
                            response.get_header(BStr::new("last-modified"))
                    {
                        data_local
                            .insert("last-modified".into(), PhpMixed::string(last_modified_date));
                        let as_mixed = PhpMixed::Array(
                            data_local
                                .iter()
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                        );
                        json = Vec::from(JsonFile::encode_with_options(
                            &as_mixed,
                            JsonEncodeOptions::none(),
                        )?);
                    }
                    self.cache.update(|cache| cache.write(ck, &json))?;
                }

                response.collect();

                data = Some(data_local);
                Ok(())
            })();

            match attempt {
                Ok(()) => break,
                Err(e) => {
                    if e.downcast_ref::<RetryMarker>().is_some() {
                        continue;
                    }
                    if e.is_instanceof::<LogicException>() {
                        return Err(e);
                    }
                    if let Some(te) = e.catch::<TransportException>()
                        && te.get_status_code() == Some(404)
                    {
                        return Err(e);
                    }
                    if e.is_instanceof::<RepositorySecurityException>()
                        || e.is_instanceof::<SecurityException>()
                    {
                        return Err(e);
                    }

                    if let Some(ck) = cache_key_owned.as_ref()
                        && !ck.is_empty()
                        && let Some(contents) = self.cache.update(|cache| cache.read(ck))
                    {
                        if !self.degraded_mode.cloned() {
                            self.io.write_error(bformat!("<warning>{} could not be fully loaded ({}), package information was loaded from the local cache and may be out of date</warning>", Url::sanitize(self.url.cloned()), error_message(&e)));
                        }
                        self.degraded_mode.set(true);
                        let parsed = JsonFile::parse_json(
                            Some(&contents),
                            Some(
                                bformat!(
                                    "{}{ck}",
                                    self.cache.update(|cache| cache.get_root().to_path_buf())
                                )
                                .as_ref(),
                            ),
                        )?;
                        let map: IndexMap<BString, PhpMixed> = parsed
                            .as_array()
                            .map(|a| a.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                            .unwrap_or_default();
                        data = Some(map);

                        break;
                    }

                    return Err(e);
                }
            }
        }

        match data {
            Some(d) => Ok(d),
            None => Err(LogicException::new(BString::from("ComposerRepository: Undefined $data. Please report at https://github.com/nsfisis/php-shirabe/issues/new.")).into()),
        }
    }

    fn fetch_file_if_last_modified(
        &self,
        filename: &BStr,
        cache_key: &BStr,
        last_modified_time: &BStr,
    ) -> anyhow::Result<FetchFileIfLastModifiedResult> {
        if filename.is_empty() {
            return Err(InvalidArgumentException::new(BString::from(
                "$filename should not be an empty string",
            ))
            .into());
        }

        let mut filename = BString::from(filename);
        let result: anyhow::Result<FetchFileIfLastModifiedResult> = (|| {
            let mut options = self.options.clone();
            if let Some(dispatcher) = self.event_dispatcher.as_ref() {
                let pre_file_download_event = PreFileDownloadEvent::new(
                    PluginEvents::PRE_FILE_DOWNLOAD.to_php_string(),
                    self.http_downloader.clone(),
                    filename.clone(),
                    "metadata".into(),
                    Some(FileDownloadContext::Repository),
                );
                pre_file_download_event.set_transport_options(self.options.clone());
                let pre_file_download_event_name = pre_file_download_event.get_name().to_owned();
                let pre_file_download_event = std::rc::Rc::new(pre_file_download_event);
                dispatcher.dispatch(
                    Some(pre_file_download_event_name.as_ref()),
                    Some(pre_file_download_event.clone()),
                )?;
                filename = pre_file_download_event.get_processed_url();
                options = pre_file_download_event.get_transport_options();
            }

            // cast http.header to array, then append
            let http = options.http_mut();
            http.cast_header_to_array();
            http.push_header(PhpMixed::string(bformat!(
                "If-Modified-Since: {last_modified_time}"
            )))?;

            let mut response = self.http_downloader.get(&filename, options.clone())?;
            let mut json = response.get_body().unwrap_or_default().to_vec();
            if json.is_empty() && response.get_status_code() == 304 {
                return Ok(FetchFileIfLastModifiedResult::NotModified);
            }

            if let Some(dispatcher) = self.event_dispatcher.as_ref() {
                let post_file_download_event = PostFileDownloadEvent::new(
                    PluginEvents::POST_FILE_DOWNLOAD.to_php_string(),
                    None,
                    None,
                    filename.clone(),
                    "metadata".into(),
                    Some(FileDownloadContext::Repository),
                );
                let post_file_download_event_name = post_file_download_event.get_name().to_owned();
                dispatcher.dispatch(
                    Some(post_file_download_event_name.as_ref()),
                    Some(std::rc::Rc::new(post_file_download_event)),
                )?;
            }

            let decoded = response.decode_json()?;
            let mut data: IndexMap<BString, PhpMixed> = decoded
                .as_array()
                .map(|a| a.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            ResponseWarnings::output(self.io.clone(), self.url.cloned(), Some(&data))?;

            let last_modified_date = response.get_header(BStr::new("last-modified"));
            response.collect();
            if let Some(ref lmd) = last_modified_date {
                data.insert("last-modified".into(), PhpMixed::string(lmd.clone()));
                let as_mixed =
                    PhpMixed::Array(data.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
                json = Vec::from(JsonFile::encode_with_options(
                    &as_mixed,
                    JsonEncodeOptions::none(),
                )?);
            }
            if !self.cache.update(|cache| cache.is_read_only()) {
                self.cache.update(|cache| cache.write(cache_key, &json))?;
            }

            Ok(FetchFileIfLastModifiedResult::Data(data))
        })();

        match result {
            Ok(v) => Ok(v),
            Err(e) => {
                if e.is_instanceof::<LogicException>() || e.is_instanceof::<SecurityException>() {
                    return Err(e);
                }
                if let Some(te) = e.catch::<TransportException>()
                    && te.get_status_code() == Some(404)
                {
                    return Err(e);
                }

                if !self.degraded_mode.cloned() {
                    self.io.write_error(bformat!("<warning>{} could not be fully loaded ({}), package information was loaded from the local cache and may be out of date</warning>", Url::sanitize(self.url.cloned()), error_message(&e)));
                }
                self.degraded_mode.set(true);

                Ok(FetchFileIfLastModifiedResult::NotModified)
            }
        }
    }

    async fn async_fetch_file(
        &self,
        filename: &BStr,
        cache_key: &BStr,
        last_modified_time: Option<&BStr>,
    ) -> anyhow::Result<PhpMixed> {
        if filename.is_empty() {
            return Err(InvalidArgumentException::new(BString::from(
                "$filename should not be an empty string",
            ))
            .into());
        }

        if self
            .packages_not_found_cache
            .cloned()
            .contains_key(filename)
        {
            let mut empty: IndexMap<BString, PhpMixed> = IndexMap::new();
            empty.insert("packages".into(), PhpMixed::Array(IndexMap::new()));
            return Ok(PhpMixed::Array(empty.into_iter().collect()));
        }

        if self.fresh_metadata_urls.cloned().contains_key(filename) && last_modified_time.is_some()
        {
            // make it look like we got a 304 response
            return Ok(PhpMixed::Bool(true));
        }

        let mut filename = BString::from(filename);
        let mut options = self.options.clone();
        if let Some(dispatcher) = self.event_dispatcher.as_ref() {
            let pre_file_download_event = PreFileDownloadEvent::new(
                PluginEvents::PRE_FILE_DOWNLOAD.to_php_string(),
                self.http_downloader.clone(),
                filename.clone(),
                "metadata".into(),
                Some(FileDownloadContext::Repository),
            );
            pre_file_download_event.set_transport_options(self.options.clone());
            let pre_file_download_event_name = pre_file_download_event.get_name().to_owned();
            let pre_file_download_event = std::rc::Rc::new(pre_file_download_event);
            dispatcher.dispatch(
                Some(pre_file_download_event_name.as_ref()),
                Some(pre_file_download_event.clone()),
            )?;
            filename = pre_file_download_event.get_processed_url();
            options = pre_file_download_event.get_transport_options();
        }

        if let Some(last_modified_time) = last_modified_time {
            let http = options.http_mut();
            http.cast_header_to_array();
            http.push_header(PhpMixed::string(bformat!(
                "If-Modified-Since: {last_modified_time}"
            )))?;
        }

        let response_result = self.http_downloader.add(&filename, options).await;
        match response_result {
            Ok(response) => self.async_fetch_file_accept(response, filename.as_bstr(), cache_key),
            Err(e) => {
                self.async_fetch_file_reject(e, filename.as_bstr(), cache_key, last_modified_time)
            }
        }
    }

    /// The onFulfilled handler of `asyncFetchFile`: turns the HTTP response into decoded metadata,
    /// caches it, and records the URL as fresh.
    fn async_fetch_file_accept(
        &self,
        mut response: Response,
        filename: &BStr,
        cache_key: &BStr,
    ) -> anyhow::Result<PhpMixed> {
        // package not found is acceptable for a v2 protocol repository
        if response.get_status_code() == 404 {
            self.packages_not_found_cache
                .update(|packages_not_found_cache| {
                    std::rc::Rc::make_mut(packages_not_found_cache)
                        .insert(BString::from(filename), true)
                });

            let mut empty: IndexMap<BString, PhpMixed> = IndexMap::new();
            empty.insert("packages".into(), PhpMixed::Array(IndexMap::new()));
            return Ok(PhpMixed::Array(empty.into_iter().collect()));
        }

        let mut json = response.get_body().unwrap_or_default().to_vec();
        if json.is_empty() && response.get_status_code() == 304 {
            self.fresh_metadata_urls.update(|fresh_metadata_urls| {
                std::rc::Rc::make_mut(fresh_metadata_urls).insert(BString::from(filename), true)
            });

            return Ok(PhpMixed::Bool(true));
        }

        if let Some(dispatcher) = self.event_dispatcher.as_ref() {
            let post_file_download_event = PostFileDownloadEvent::new(
                PluginEvents::POST_FILE_DOWNLOAD.to_php_string(),
                None,
                None,
                BString::from(filename),
                "metadata".into(),
                Some(FileDownloadContext::Repository),
            );
            let post_file_download_event_name = post_file_download_event.get_name().to_owned();
            dispatcher.dispatch(
                Some(post_file_download_event_name.as_ref()),
                Some(std::rc::Rc::new(post_file_download_event)),
            )?;
        }

        let decoded = response.decode_json()?;
        let mut data: IndexMap<BString, PhpMixed> = decoded
            .as_array()
            .map(|a| a.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        ResponseWarnings::output(self.io.clone(), self.url.cloned(), Some(&data))?;

        let last_modified_date = response.get_header(BStr::new("last-modified"));
        response.collect();
        if let Some(lmd) = last_modified_date {
            data.insert("last-modified".into(), PhpMixed::string(lmd));
            let as_mixed =
                PhpMixed::Array(data.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
            json = JsonFile::encode_with_options(
                &as_mixed,
                JsonEncodeOptions {
                    pretty_print: false,
                    ..Default::default()
                },
            )?
            .into();
        }
        if !self.cache.update(|cache| cache.is_read_only()) {
            self.cache.update(|cache| cache.write(cache_key, &json))?;
        }
        self.fresh_metadata_urls.update(|fresh_metadata_urls| {
            std::rc::Rc::make_mut(fresh_metadata_urls).insert(BString::from(filename), true)
        });

        Ok(PhpMixed::Array(data.into_iter().collect()))
    }

    /// The onRejected handler of `asyncFetchFile`: marks the package as not found / the repo as
    /// degraded, and fakes a 304/404 response from cache where appropriate.
    fn async_fetch_file_reject(
        &self,
        e: anyhow::Error,
        filename: &BStr,
        cache_key: &BStr,
        last_modified_time: Option<&BStr>,
    ) -> anyhow::Result<PhpMixed> {
        if let Some(te) = e.catch::<TransportException>()
            && te.get_status_code() == Some(404)
        {
            self.packages_not_found_cache
                .update(|packages_not_found_cache| {
                    std::rc::Rc::make_mut(packages_not_found_cache)
                        .insert(BString::from(filename), true)
                });

            return Ok(PhpMixed::Bool(false));
        }

        if !self.degraded_mode.cloned() {
            self.io.write_error(bformat!("<warning>{} could not be fully loaded ({}), package information was loaded from the local cache and may be out of date</warning>", Url::sanitize(self.url.cloned()), error_message(&e)));
        }
        self.degraded_mode.set(true);

        // if the file is in the cache, we fake a 304 Not Modified to allow the process to continue
        if last_modified_time.is_some() {
            let resp = Response::new(self.url.cloned(), Some(304), Vec::new(), Some(Vec::new()));
            return self.async_fetch_file_accept(resp, filename, cache_key);
        }

        // special error code returned when network is being artificially disabled
        if let Some(te) = e.catch::<TransportException>()
            && te.get_status_code() == Some(499)
        {
            let resp = Response::new(self.url.cloned(), Some(404), Vec::new(), Some(Vec::new()));
            return self.async_fetch_file_accept(resp, filename, cache_key);
        }

        Err(e)
    }

    /// This initializes the packages key of a partial packages.json that contain some packages inlined + a providers-lazy-url
    ///
    /// This should only be called once
    fn initialize_partial_packages(&self) -> anyhow::Result<()> {
        let root_data = self.load_root_server_file(None)?;
        let root_data = match root_data {
            RootData::True => return Ok(()),
            RootData::Data(d) => d,
        };

        self.partial_packages_by_name
            .set(Some(std::rc::Rc::new(IndexMap::new())));
        if let Some(packages) = root_data
            .get(B("packages"))
            .and_then(|v| v.as_array())
            .cloned()
        {
            for (package, versions_mixed) in packages.iter() {
                let versions = match versions_mixed.as_array() {
                    Some(a) => a.clone(),
                    None => continue,
                };
                for (_v_key, version_mixed) in versions.iter() {
                    let version = match version_mixed.as_array() {
                        Some(a) => a,
                        None => continue,
                    };
                    let name_str = BString::from(
                        version
                            .get(B("name"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                    );
                    let version_package_name = strtolower(&name_str);
                    let version_map: IndexMap<BString, PhpMixed> = version
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    self.partial_packages_by_name
                        .update(|partial_packages_by_name| {
                            std::rc::Rc::make_mut(
                                partial_packages_by_name
                                    .as_mut()
                                    .expect("initialized above"),
                            )
                            .entry(version_package_name.clone())
                            .or_default()
                            .push(version_map)
                        });
                    if !self
                        .displayed_warning_about_non_matching_package_index
                        .cloned()
                        && version_package_name != strtolower(package)
                    {
                        self.io.write_error(bformat!("<warning>Warning: the packages key '{package}' doesn't match the name defined in the package metadata '{name_str}' in repository {}</warning>", self.base_url.cloned()));
                        self.displayed_warning_about_non_matching_package_index
                            .set(true);
                    }
                }
            }
        }

        // wipe rootData as it is fully consumed at this point and this saves some memory
        self.root_data.set(Some(RootData::True));
        Ok(())
    }

    /// Checks if the package name is present in this lazy providers repo
    fn lazy_providers_repo_contains(&self, name: &BStr) -> anyhow::Result<bool> {
        if !self.has_available_package_list.cloned() {
            return Err(LogicException::new(BString::from("lazyProvidersRepoContains should not be called unless hasAvailablePackageList is true")).into());
        }

        if let Some(ref available) = self.available_packages.cloned()
            && available.contains_key(name)
        {
            return Ok(true);
        }

        if let Some(ref patterns) = self.available_package_patterns.cloned() {
            for provider_regex in patterns.iter() {
                if preg_is_match(provider_regex, name) {
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }
}

#[derive(Debug)]
enum FetchFileIfLastModifiedResult {
    NotModified,
    Data(IndexMap<BString, PhpMixed>),
}

#[derive(Debug)]
struct RetryMarker;

impl std::fmt::Display for RetryMarker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RetryMarker")
    }
}

impl std::error::Error for RetryMarker {}

impl_php_class!(
    ComposerRepository,
    r"Composer\Repository\ComposerRepository"
);

impl RepositoryInterface for ComposerRepository {
    // PHP's ArrayRepository::count()/hasPackage() call $this->initialize(), which
    // virtual-dispatches to ComposerRepository::initialize(); the guard restores that
    // (same guard as in get_packages()).
    fn count(&self) -> anyhow::Result<usize> {
        if !self.inner.is_initialized() {
            self.initialize()?;
        }
        self.inner.count()
    }

    // PHP's ArrayRepository::hasPackage() builds its packageMap from the late-bound
    // $this->getPackages(), which resolves to ComposerRepository::getPackages() — throwing a
    // LogicException on lazy/provider repos and loading everything on available-packages repos.
    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        let package_map = match self.inner.package_map.cloned() {
            Some(package_map) => package_map,
            None => {
                let mut map: IndexMap<BString, BasePackageHandle> = IndexMap::new();
                for repo_package in ComposerRepository::get_packages(self)? {
                    map.insert(repo_package.get_unique_name(), repo_package);
                }
                let map = std::rc::Rc::new(map);
                self.inner.package_map.set(Some(map.clone()));
                map
            }
        };

        Ok(package_map.contains_key(&package.get_unique_name()))
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        // this call initializes loadRootServerFile which is needed for the rest below to work
        let has_providers = self.has_providers()?;

        let name = strtolower(name);
        let constraint: AnyConstraint = match constraint {
            FindPackageConstraint::String(s) => self.version_parser.parse_constraints(&s)?,
            FindPackageConstraint::Constraint(c) => c,
        };

        if self.lazy_providers_url.cloned().is_some() {
            if self.has_partial_packages()?
                && self
                    .partial_packages_by_name
                    .cloned()
                    .as_ref()
                    .is_some_and(|m| m.contains_key(&name))
            {
                let packages = self.what_provides(name.as_bstr(), None, None, IndexMap::new())?;
                let packages_vec: Vec<BasePackageHandle> = packages.into_values().collect();
                return Ok(
                    match self.filter_packages(packages_vec, Some(&constraint), true) {
                        FindPackageReturn::Package(p) => Some(p),
                        _ => None,
                    },
                );
            }

            if self.has_available_package_list.cloned()
                && !self.lazy_providers_repo_contains(name.as_bstr())?
            {
                return Ok(None);
            }

            let mut map: IndexMap<BString, Option<AnyConstraint>> = IndexMap::new();
            map.insert(name.clone(), Some(constraint));
            let packages = self.load_async_packages(map, None, None, IndexMap::new())?;

            if !packages.packages.is_empty() {
                return Ok(packages.packages.into_iter().next().map(|(_, v)| v));
            }

            return Ok(None);
        }

        if has_providers {
            for provider_name in self.get_provider_names()? {
                if name == provider_name {
                    let packages =
                        self.what_provides(provider_name.as_bstr(), None, None, IndexMap::new())?;
                    let packages_vec: Vec<BasePackageHandle> = packages.into_values().collect();
                    return Ok(
                        match self.filter_packages(packages_vec, Some(&constraint), true) {
                            FindPackageReturn::Package(p) => Some(p),
                            _ => None,
                        },
                    );
                }
            }

            return Ok(None);
        }

        // PHP's ArrayRepository::findPackage() calls $this->getPackages(), which
        // virtual-dispatches to ComposerRepository::initialize(); the guard restores that
        // (same guard as in count()).
        if !self.inner.is_initialized() {
            self.initialize()?;
        }
        self.inner.find_package(
            name.as_bstr(),
            FindPackageConstraint::Constraint(constraint),
        )
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        // this call initializes loadRootServerFile which is needed for the rest below to work
        let has_providers = self.has_providers()?;

        let name = strtolower(name);
        let constraint: Option<AnyConstraint> = match constraint {
            None => None,
            Some(FindPackageConstraint::String(s)) => {
                Some(self.version_parser.parse_constraints(&s)?)
            }
            Some(FindPackageConstraint::Constraint(c)) => Some(c),
        };

        if self.lazy_providers_url.cloned().is_some() {
            if self.has_partial_packages()?
                && self
                    .partial_packages_by_name
                    .cloned()
                    .as_ref()
                    .is_some_and(|m| m.contains_key(&name))
            {
                let packages = self.what_provides(name.as_bstr(), None, None, IndexMap::new())?;
                let packages_vec: Vec<BasePackageHandle> = packages.into_values().collect();
                return Ok(
                    match self.filter_packages(packages_vec, constraint.as_ref(), false) {
                        FindPackageReturn::Packages(v) => v,
                        _ => vec![],
                    },
                );
            }

            if self.has_available_package_list.cloned()
                && !self.lazy_providers_repo_contains(name.as_bstr())?
            {
                return Ok(vec![]);
            }

            let mut map: IndexMap<BString, Option<AnyConstraint>> = IndexMap::new();
            map.insert(name.clone(), constraint);
            let result = self.load_async_packages(map, None, None, IndexMap::new())?;

            return Ok(result.packages.into_values().collect());
        }

        if has_providers {
            for provider_name in self.get_provider_names()? {
                if name == provider_name {
                    let packages =
                        self.what_provides(provider_name.as_bstr(), None, None, IndexMap::new())?;
                    let packages_vec: Vec<BasePackageHandle> = packages.into_values().collect();
                    return Ok(
                        match self.filter_packages(packages_vec, constraint.as_ref(), false) {
                            FindPackageReturn::Packages(v) => v,
                            _ => vec![],
                        },
                    );
                }
            }

            return Ok(vec![]);
        }

        // PHP's ArrayRepository::findPackages() calls $this->getPackages(), which
        // virtual-dispatches to ComposerRepository::initialize(); the guard restores that
        // (same guard as in count()).
        if !self.inner.is_initialized() {
            self.initialize()?;
        }
        self.inner.find_packages(
            name.as_bstr(),
            constraint.map(FindPackageConstraint::Constraint),
        )
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        ComposerRepository::get_packages(self)
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<shirabe_semver::constraint::AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        ComposerRepository::load_packages(
            self,
            package_name_map,
            acceptable_stabilities,
            stability_flags,
            already_loaded,
        )
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        let raw = ComposerRepository::search(self, query, mode, r#type)?;
        Ok(raw
            .into_iter()
            .map(|m| SearchResult {
                name: bstr::BString::from(
                    m.get(B("name"))
                        .and_then(|v| v.as_string())
                        .unwrap_or_default(),
                ),
                description: m
                    .get(B("description"))
                    .and_then(|v| v.as_string())
                    .map(bstr::BString::from),
                abandoned: m.get(B("abandoned")).filter(|v| v.to_bool()).map(|v| {
                    match v.as_string() {
                        Some(s) => AbandonedInfo::Replacement(bstr::BString::from(s)),
                        None => AbandonedInfo::Abandoned,
                    }
                }),
                url: m
                    .get(B("url"))
                    .and_then(|v| v.as_string())
                    .map(bstr::BString::from),
            })
            .collect())
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        let raw = ComposerRepository::get_providers(self, package_name.as_bstr())?;
        Ok(raw
            .into_iter()
            .map(|(k, m)| {
                (
                    k,
                    ProviderInfo {
                        name: bstr::BString::from(
                            m.get(B("name"))
                                .and_then(|v| v.as_string())
                                .unwrap_or_default(),
                        ),
                        description: m
                            .get(B("description"))
                            .and_then(|v| v.as_string())
                            .map(bstr::BString::from),
                        r#type: bstr::BString::from(
                            m.get(B("type"))
                                .and_then(|v| v.as_string())
                                .unwrap_or_default(),
                        ),
                    },
                )
            })
            .collect())
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        Ok(ComposerRepository::get_repo_name(self))
    }

    fn as_advisory_provider(&self) -> Option<&dyn AdvisoryProviderInterface> {
        Some(self)
    }

    fn as_filter_list_provider(&self) -> Option<&dyn FilterListProviderInterface> {
        Some(self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        ComposerRepository::set_self_handle(self, weak);
    }
}

impl FilterListProviderInterface for ComposerRepository {
    fn has_filter(&self) -> anyhow::Result<bool> {
        ComposerRepository::has_filter(self)
    }

    fn get_filter(
        &self,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        configured_lists: &[BString],
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        ComposerRepository::get_filter(self, package_constraint_map, configured_lists)
    }

    fn get_filter_lists(&self) -> anyhow::Result<Vec<BString>> {
        ComposerRepository::get_filter_lists(self)
    }
}

impl AdvisoryProviderInterface for ComposerRepository {
    fn has_security_advisories(&self) -> anyhow::Result<bool> {
        ComposerRepository::has_security_advisories(self)
    }

    fn get_security_advisories(
        &self,
        package_constraint_map: IndexMap<BString, shirabe_semver::constraint::AnyConstraint>,
        allow_partial_advisories: bool,
    ) -> anyhow::Result<SecurityAdvisoryResult> {
        ComposerRepository::get_security_advisories(
            self,
            package_constraint_map,
            allow_partial_advisories,
        )
    }
}
