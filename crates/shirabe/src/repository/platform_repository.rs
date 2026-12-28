//! ref: composer/src/Composer/Repository/PlatformRepository.php sha1:45d4ce4176086248a40df9d54ed6a399bf7807fe

use crate::composer;
use crate::package::version::VersionParser;
use crate::package::{
    AnyPackage, BasePackageHandle, CompletePackage, CompletePackageHandle,
    CompletePackageInterface, CompletePackageInterfaceHandle, Link, PackageInterface,
    PackageInterfaceHandle,
};
use crate::php_worker::platform_info::{PlatformInfo, get_platform_info};
use crate::platform::{HhvmDetector, HhvmDetectorInterface, Version};
use crate::plugin::plugin_interface;
use crate::repository::{
    ArrayRepository, FindPackageConstraint, LoadPackagesResult, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceWeakHandle, SEARCH_VENDOR, SearchResult,
};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    InvalidArgumentException, PhpClass as _, PhpMixed, PhpProp, ToPhpString,
    UnexpectedValueException, array_slice_strs, bformat, explode, get_debug_type, impl_php_class,
    implode, intval, is_string, php_regex, php_str, preg_is_match, preg_match, preg_replace,
    str_replace, strpos, strtolower, var_export,
};
use shirabe_semver::constraint::SimpleConstraint;

static LAST_SEEN_PLATFORM_PHP: std::sync::LazyLock<std::sync::Mutex<Option<BString>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

static IS_PLATFORM_PACKAGE_CACHE: std::sync::LazyLock<std::sync::Mutex<IndexMap<BString, bool>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(IndexMap::new()));

#[derive(Debug)]
pub struct PlatformOverride {
    pub name: BString,
    /// `PhpMixed::String(_)` or `PhpMixed::Bool(false)`.
    pub version: PhpMixed,
}

#[derive(Debug)]
pub struct PlatformRepository {
    inner: ArrayRepository,
    version_parser: PhpProp<Option<VersionParser>>,
    overrides: IndexMap<BString, PlatformOverride>,
    disabled_packages: PhpProp<std::rc::Rc<IndexMap<BString, CompletePackageInterfaceHandle>>>,
    platform_info: PhpProp<Option<PlatformInfo>>,
    hhvm_detector: PhpProp<Box<dyn HhvmDetectorInterface>>,
}

impl PlatformRepository {
    const PLATFORM_PACKAGE_REGEX: &'static BStr = php_str(b"{^(?:php(?:-64bit|-ipv6|-zts|-debug)?|hhvm|(?:ext|lib)-[a-z0-9](?:[_.-]?[a-z0-9]+)*|composer(?:-(?:plugin|runtime)-api)?)$}iD");

    /// A `None` `platform_info` is resolved from the PHP worker on the first `initialize()`, so
    /// constructing the repository on its own never starts the worker.
    pub fn new(
        packages: Vec<PackageInterfaceHandle>,
        overrides: IndexMap<BString, PhpMixed>,
        platform_info: Option<PlatformInfo>,
        hhvm_detector: Option<Box<dyn HhvmDetectorInterface>>,
    ) -> anyhow::Result<Self> {
        let hhvm_detector: Box<dyn HhvmDetectorInterface> =
            hhvm_detector.unwrap_or_else(|| Box::new(HhvmDetector::new(None, None)));
        let mut overrides_map: IndexMap<BString, PlatformOverride> = IndexMap::new();
        for (name, version) in overrides {
            if !is_string(&version) && !matches!(version, PhpMixed::Bool(false)) {
                return Err(UnexpectedValueException::new(bformat!(
                    "config.platform.{name} should be a string or false, but got {} {}",
                    get_debug_type(&version),
                    var_export(&version, true)
                ))
                .into());
            }
            if name == "php" && matches!(version, PhpMixed::Bool(false)) {
                return Err(UnexpectedValueException::new(bformat!("config.platform.{name} cannot be set to false as you cannot disable php entirely."))
                .into());
            }
            overrides_map.insert(
                BString::from(&strtolower(&name)[..]),
                PlatformOverride {
                    name: name.clone(),
                    version,
                },
            );
        }
        // PHP: parent::__construct($packages) runs after the overrides are set, and the parent
        // ctor's $this->addPackage() calls late-bind to PlatformRepository::addPackage.
        let this = Self {
            inner: ArrayRepository::new(vec![])?,
            version_parser: PhpProp::new(None),
            overrides: overrides_map,
            disabled_packages: PhpProp::new(std::rc::Rc::new(IndexMap::new())),
            platform_info: PhpProp::new(platform_info),
            hhvm_detector: PhpProp::new(hhvm_detector),
        };
        for package in packages {
            this.add_package(package)?;
        }
        Ok(this)
    }

    pub fn get_repo_name(&self) -> BString {
        BString::from("platform repo")
    }

    pub fn is_platform_package_disabled(&self, name: &BStr) -> bool {
        self.disabled_packages.cloned().contains_key(name)
    }

    pub fn get_disabled_packages(
        &self,
    ) -> std::rc::Rc<IndexMap<BString, CompletePackageInterfaceHandle>> {
        self.disabled_packages.cloned()
    }

    fn ensure_initialized(&self) -> anyhow::Result<()> {
        if !self.inner.is_initialized() {
            self.initialize()?;
        }
        Ok(())
    }

    #[tracing::instrument(skip_all)]
    fn initialize(&self) -> anyhow::Result<()> {
        self.inner.initialize();

        let platform_info = match self.platform_info.cloned() {
            Some(platform_info) => platform_info,
            None => {
                let platform_info = get_platform_info()?.clone();
                self.platform_info.set(Some(platform_info.clone()));
                platform_info
            }
        };

        let mut libraries: IndexMap<BString, bool> = IndexMap::new();

        self.version_parser.set(Some(VersionParser::new()));

        // Add each of the override versions as options.
        // Later we might even replace the extensions instead.
        let overrides: Vec<PlatformOverride> = self
            .overrides
            .values()
            .map(|o| PlatformOverride {
                name: o.name.clone(),
                version: o.version.clone(),
            })
            .collect();
        for r#override in &overrides {
            // Check that it's a platform package.
            if !Self::is_platform_package(&r#override.name) {
                return Err(InvalidArgumentException::new(bformat!(
                    "Invalid platform package name in config.platform: {}",
                    r#override.name
                ))
                .into());
            }

            if !matches!(r#override.version, PhpMixed::Bool(false)) {
                self.add_overridden_package(r#override, None)?;
            }
        }

        let mut pretty_version = composer::get_version();
        let mut version = BString::from(
            &self
                .version_parser
                .cloned()
                .expect("initialize sets the version parser")
                .normalize(&pretty_version, None)?[..],
        );
        let composer = CompletePackage::new(
            BString::from("composer"),
            version.clone(),
            pretty_version.clone(),
        );
        composer.set_description(BString::from("Composer package"));
        self.add_package(CompletePackageHandle::from_complete_package(composer).into())?;

        pretty_version = plugin_interface::PLUGIN_API_VERSION.into();
        version = BString::from(
            &self
                .version_parser
                .cloned()
                .expect("initialize sets the version parser")
                .normalize(&pretty_version, None)?[..],
        );
        let composer_plugin_api = CompletePackage::new(
            BString::from("composer-plugin-api"),
            version.clone(),
            pretty_version.clone(),
        );
        composer_plugin_api.set_description(BString::from("The Composer Plugin API"));
        self.add_package(CompletePackageHandle::from_complete_package(composer_plugin_api).into())?;

        pretty_version = composer::RUNTIME_API_VERSION.into();
        version = BString::from(
            &self
                .version_parser
                .cloned()
                .expect("initialize sets the version parser")
                .normalize(&pretty_version, None)?[..],
        );
        let composer_runtime_api = CompletePackage::new(
            BString::from("composer-runtime-api"),
            version.clone(),
            pretty_version.clone(),
        );
        composer_runtime_api.set_description(BString::from("The Composer Runtime API"));
        self.add_package(
            CompletePackageHandle::from_complete_package(composer_runtime_api).into(),
        )?;

        let php_version_const = platform_info.get_constant("PHP_VERSION", None);
        let php_version_str = match &php_version_const {
            PhpMixed::String(s) => s.clone(),
            _ => BString::default(),
        };
        match self
            .version_parser
            .cloned()
            .expect("initialize sets the version parser")
            .normalize(&php_version_str, None)
        {
            Ok(v) => {
                pretty_version = php_version_str.clone();
                version = BString::from(&v[..]);
            }
            Err(_) => {
                pretty_version =
                    preg_replace(php_regex!("#^([^~+-]+).*$#"), "$1", &php_version_str);
                version = BString::from(
                    &self
                        .version_parser
                        .cloned()
                        .expect("initialize sets the version parser")
                        .normalize(&pretty_version, None)?[..],
                );
            }
        }

        let php = CompletePackage::new(
            BString::from("php"),
            version.clone(),
            pretty_version.clone(),
        );
        php.set_description(BString::from("The PHP interpreter"));
        self.add_package(CompletePackageHandle::from_complete_package(php).into())?;

        if platform_info
            .get_constant("PHP_DEBUG", None)
            .as_bool()
            .unwrap_or(false)
        {
            let phpdebug = CompletePackage::new(
                BString::from("php-debug"),
                version.clone(),
                pretty_version.clone(),
            );
            phpdebug.set_description(BString::from("The PHP interpreter, with debugging symbols"));
            self.add_package(CompletePackageHandle::from_complete_package(phpdebug).into())?;
        }

        if platform_info.has_constant("PHP_ZTS", None)
            && platform_info
                .get_constant("PHP_ZTS", None)
                .as_bool()
                .unwrap_or(false)
        {
            let phpzts = CompletePackage::new(
                BString::from("php-zts"),
                version.clone(),
                pretty_version.clone(),
            );
            phpzts.set_description(BString::from(
                "The PHP interpreter, with Zend Thread Safety",
            ));
            self.add_package(CompletePackageHandle::from_complete_package(phpzts).into())?;
        }

        if platform_info
            .get_constant("PHP_INT_SIZE", None)
            .as_int()
            .map(|v| v == 8)
            .unwrap_or(false)
        {
            let php64 = CompletePackage::new(
                BString::from("php-64bit"),
                version.clone(),
                pretty_version.clone(),
            );
            php64.set_description(BString::from("The PHP interpreter, 64bit"));
            self.add_package(CompletePackageHandle::from_complete_package(php64).into())?;
        }

        // The AF_INET6 constant is only defined if ext-sockets is available but
        // IPv6 support might still be available.
        let has_inet6 = platform_info.has_constant("AF_INET6", None);
        if has_inet6 || platform_info.inet_pton_ipv6.is_some() {
            let php_ipv6 = CompletePackage::new(BString::from("php-ipv6"), version, pretty_version);
            php_ipv6.set_description(BString::from("The PHP interpreter, with IPv6 support"));
            self.add_package(CompletePackageHandle::from_complete_package(php_ipv6).into())?;
        }

        let loaded_extensions = platform_info.get_extensions().to_vec();

        // Extensions scanning
        for name in &loaded_extensions {
            if [b"standard".as_slice(), b"Core"].contains(&name.as_slice()) {
                continue;
            }

            self.add_extension(name.as_bstr(), platform_info.get_extension_version(name))?;
        }

        // Check for Xdebug in a restarted process
        // PHP re-adds the extension `XdebugHandler::getSkippedVersion()` names, since its restart
        // runs on an ini file with Xdebug commented out. The worker is instead started with
        // `xdebug.mode=off` (see docs/dev/xdebug.md), which leaves the extension loaded, so it is
        // already among $loadedExtensions.

        // Another quick loop, just for possible libraries
        // Doing it this way to know that functions or constants exist before
        // relying on them.
        for name in &loaded_extensions {
            match name.as_slice() {
                b"amqp" => {
                    let info = platform_info.get_extension_info(name);

                    // librabbitmq version => 0.9.0
                    if let Some(librabbitmq_matches) = preg_match(
                        php_regex!("/^librabbitmq version => (?<version>.+)$/im"),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-librabbitmq")),
                            librabbitmq_matches.name("version"),
                            Some("AMQP librabbitmq version"),
                            &[],
                            &[],
                        )?;
                    }

                    // AMQP protocol version => 0-9-1
                    if let Some(protocol_matches) = preg_match(
                        php_regex!("/^AMQP protocol version => (?<version>.+)$/im"),
                        info,
                    ) {
                        let version_str =
                            BString::from(protocol_matches.name("version").unwrap_or_default());
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-protocol")),
                            Some(str_replace("-", ".", &version_str)),
                            Some("AMQP protocol version"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"bz2" => {
                    let info = platform_info.get_extension_info(name);

                    // BZip2 Version => 1.0.6, 6-Sept-2010
                    if let Some(matches) =
                        preg_match(php_regex!("/^BZip2 Version => (?<version>.*),/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            name.as_bstr(),
                            matches.name("version"),
                            None::<&BStr>,
                            &[],
                            &[],
                        )?;
                    }
                }

                b"curl" => {
                    self.add_library(
                        &mut libraries,
                        name.as_bstr(),
                        platform_info.curl_version.as_ref(),
                        None::<&BStr>,
                        &[],
                        &[],
                    )?;

                    let info = platform_info.get_extension_info(name);

                    // SSL Version => OpenSSL/1.0.1t
                    // unversioned backends (=> Schannel) are not reported, the library must not span lines (#12615)
                    if let Some(ssl_matches) = preg_match(
                        php_regex!(
                            r"{^SSL Version => (?<library>[^\r\n/]+)/(?<version>[^\r\n]+?)\r?$}im"
                        ),
                        info,
                    ) {
                        let ssl_library_raw =
                            BString::from(ssl_matches.name("library").unwrap_or_default());
                        let ssl_version =
                            BString::from(ssl_matches.name("version").unwrap_or_default());
                        let library =
                            BString::from(&BString::from(&strtolower(&ssl_library_raw)[..])[..]);
                        if library == "openssl" {
                            let mut is_fips = false;
                            let parsed_version = Version::parse_openssl(&ssl_version, &mut is_fips)
                                .unwrap_or_default();
                            let fips_provides: Vec<BString> = if is_fips {
                                vec![BString::from("curl-openssl")]
                            } else {
                                Vec::new()
                            };
                            self.add_library(
                                &mut libraries,
                                bformat!("{name}-openssl{}", if is_fips { "-fips" } else { "" })
                                    .as_bstr(),
                                Some(&parsed_version),
                                Some(&bformat!("curl OpenSSL version ({parsed_version})")),
                                &[],
                                &fips_provides,
                            )?;
                        } else {
                            let (shortlib, ssl_lib);
                            if library.starts_with(b"(securetransport)") {
                                if let Some(securetransport_matches) = preg_match(
                                    php_regex!("{^\\(securetransport\\) ([a-z0-9]+)}"),
                                    &library,
                                ) {
                                    shortlib = BString::from("securetransport");
                                    let m1 = BString::from(
                                        securetransport_matches.get(1).unwrap_or_default(),
                                    );
                                    ssl_lib = bformat!("curl-{m1}");
                                } else {
                                    shortlib = library.clone();
                                    ssl_lib = "curl-openssl".into();
                                }
                            } else {
                                shortlib = library.clone();
                                ssl_lib = "curl-openssl".into();
                            }
                            self.add_library(
                                &mut libraries,
                                bformat!("{name}-{shortlib}").as_bstr(),
                                Some(&ssl_version),
                                Some(&bformat!("curl {library} version ({ssl_version})")),
                                &[ssl_lib],
                                &[],
                            )?;
                        }
                    }

                    // libSSH Version => libssh2/1.4.3
                    if let Some(ssh_matches) = preg_match(
                        php_regex!(
                            r"{^libSSH Version => (?<library>[^\r\n/]+)/(?<version>.+?)(?:/.*)?$}im"
                        ),
                        info,
                    ) {
                        let ssh_library =
                            BString::from(ssh_matches.name("library").unwrap_or_default());
                        let ssh_version =
                            BString::from(ssh_matches.name("version").unwrap_or_default());
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-{}", strtolower(&ssh_library))),
                            Some(&ssh_version),
                            Some(&*bformat!("curl {ssh_library} version")),
                            &[],
                            &[],
                        )?;
                    }

                    // ZLib Version => 1.2.8
                    if let Some(zlib_matches) =
                        preg_match(php_regex!("{^ZLib Version => (?<version>.+)$}im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-zlib")),
                            zlib_matches.name("version"),
                            Some("curl zlib version"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"date" => {
                    let info = platform_info.get_extension_info(name);

                    // timelib version => 2018.03
                    if let Some(timelib_matches) =
                        preg_match(php_regex!("/^timelib version => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-timelib")),
                            timelib_matches.name("version"),
                            Some("date timelib version"),
                            &[],
                            &[],
                        )?;
                    }

                    // Timezone Database => internal
                    if let Some(zoneinfo_source_matches) = preg_match(
                        php_regex!("/^Timezone Database => (?<source>internal|external)$/im"),
                        info,
                    ) {
                        let external = zoneinfo_source_matches
                            .name("source")
                            .map(|s| s == "external")
                            .unwrap_or(false);
                        if let Some(zoneinfo_matches) = preg_match(
                            php_regex!(
                                "/^\"Olson\" Timezone Database Version => (?<version>.+?)(?:\\.system)?$/im"
                            ),
                            info,
                        ) {
                            let zoneinfo_version =
                                BString::from(zoneinfo_matches.name("version").unwrap_or_default());
                            // If the timezonedb is provided by ext/timezonedb, register that version as a replacement
                            if external && loaded_extensions.iter().any(|n| n == "timezonedb") {
                                self.add_library(
                                &mut libraries,
                                bstr::BStr::new("timezonedb-zoneinfo"),
                                Some(&zoneinfo_version),
                                Some(
                                    "zoneinfo (\"Olson\") database for date (replaced by timezonedb)",
                                ),
                                &[bformat!("{name}-zoneinfo")],
                                &[],
                            )?;
                            } else {
                                self.add_library(
                                    &mut libraries,
                                    bstr::BStr::new(&bformat!("{name}-zoneinfo")),
                                    Some(&zoneinfo_version),
                                    Some("zoneinfo (\"Olson\") database for date"),
                                    &[],
                                    &[],
                                )?;
                            }
                        }
                    }
                }

                b"fileinfo" => {
                    let info = platform_info.get_extension_info(name);

                    // libmagic => 537
                    if let Some(magic_matches) =
                        preg_match(php_regex!("/^libmagic => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libmagic")),
                            magic_matches.name("version"),
                            Some("fileinfo libmagic version"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"gd" => {
                    let gd_version = platform_info.get_constant("GD_VERSION", None);
                    let gd_version_str = match &gd_version {
                        PhpMixed::String(s) => Some(s.clone()),
                        _ => None,
                    };
                    self.add_library(
                        &mut libraries,
                        name.as_bstr(),
                        gd_version_str.as_deref(),
                        None::<&BStr>,
                        &[],
                        &[],
                    )?;

                    let info = platform_info.get_extension_info(name);

                    if let Some(libjpeg_matches) = preg_match(
                        php_regex!("/^libJPEG Version => (?<version>.+?)(?: compatible)?$/im"),
                        info,
                    ) {
                        let libjpeg_version =
                            BString::from(libjpeg_matches.name("version").unwrap_or_default());
                        let parsed = Version::parse_libjpeg(&libjpeg_version).unwrap_or_default();
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libjpeg")),
                            Some(&parsed),
                            Some("libjpeg version for gd"),
                            &[],
                            &[],
                        )?;
                    }

                    if let Some(libpng_matches) =
                        preg_match(php_regex!("/^libPNG Version => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libpng")),
                            libpng_matches.name("version"),
                            Some("libpng version for gd"),
                            &[],
                            &[],
                        )?;
                    }

                    if let Some(freetype_matches) =
                        preg_match(php_regex!("/^FreeType Version => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-freetype")),
                            freetype_matches.name("version"),
                            Some("freetype version for gd"),
                            &[],
                            &[],
                        )?;
                    }

                    if let Some(libxpm_matches) = preg_match(
                        php_regex!("/^libXpm Version => (?<versionId>\\d+)$/im"),
                        info,
                    ) {
                        let version_id = intval(&PhpMixed::string(
                            libxpm_matches.name("versionId").unwrap_or_default(),
                        ));
                        let converted = Version::convert_libxpm_version_id(version_id);
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libxpm")),
                            Some(&converted),
                            Some("libxpm version for gd"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"gmp" => {
                    let gmp_version = platform_info.get_constant("GMP_VERSION", None);
                    let gmp_version_str = match &gmp_version {
                        PhpMixed::String(s) => Some(s.clone()),
                        _ => None,
                    };
                    self.add_library(
                        &mut libraries,
                        name.as_bstr(),
                        gmp_version_str.as_deref(),
                        None::<&BStr>,
                        &[],
                        &[],
                    )?;
                }

                b"iconv" => {
                    let iconv_version = platform_info.get_constant("ICONV_VERSION", None);
                    let iconv_version_str = match &iconv_version {
                        PhpMixed::String(s) => Some(s.clone()),
                        _ => None,
                    };
                    self.add_library(
                        &mut libraries,
                        name.as_bstr(),
                        iconv_version_str.as_deref(),
                        None::<&BStr>,
                        &[],
                        &[],
                    )?;
                }

                b"intl" => {
                    let info = platform_info.get_extension_info(name);

                    let description = "The ICU unicode and globalization support library";
                    // Truthy check is for testing only so we can make the condition fail
                    if platform_info.has_constant("INTL_ICU_VERSION", None) {
                        let intl_icu_version = platform_info.get_constant("INTL_ICU_VERSION", None);
                        let intl_icu_str = match &intl_icu_version {
                            PhpMixed::String(s) => Some(s.clone()),
                            _ => None,
                        };
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new("icu"),
                            intl_icu_str.as_deref(),
                            Some(description),
                            &[],
                            &[],
                        )?;
                    } else {
                        if let Some(matches) =
                            preg_match(php_regex!("/^ICU version => (?<version>.+)$/im"), info)
                        {
                            self.add_library(
                                &mut libraries,
                                bstr::BStr::new("icu"),
                                matches.name("version"),
                                Some(description),
                                &[],
                                &[],
                            )?;
                        }
                    }

                    // ICU TZData version => 2019c
                    if let Some(zoneinfo_matches) = preg_match(
                        php_regex!("/^ICU TZData version => (?<version>.*)$/im"),
                        info,
                    ) {
                        let zi_version =
                            BString::from(zoneinfo_matches.name("version").unwrap_or_default());
                        if let Some(parsed) = Version::parse_zoneinfo_version(&zi_version) {
                            self.add_library(
                                &mut libraries,
                                bstr::BStr::new("icu-zoneinfo"),
                                Some(&parsed),
                                Some("zoneinfo (\"Olson\") database for icu"),
                                &[],
                                &[],
                            )?;
                        }
                    }

                    // Add a separate version for the CLDR library version
                    if platform_info.has_class("ResourceBundle")
                        && let Some(version) = &platform_info.resource_bundle_version
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new("icu-cldr"),
                            Some(version),
                            Some("ICU CLDR project version"),
                            &[],
                            &[],
                        )?;
                    }

                    if platform_info.has_class("IntlChar") {
                        let intl_char_versions =
                            platform_info.intl_char_unicode_version.as_ref().expect(
                                "the platform payload reports the version whenever IntlChar exists",
                            );
                        let joined = BString::from(
                            &implode(
                                ".",
                                &intl_char_versions
                                    .iter()
                                    .take(3)
                                    .map(|part| part.to_php_string())
                                    .collect::<Vec<BString>>(),
                            )[..],
                        );
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new("icu-unicode"),
                            Some(&joined),
                            Some("ICU unicode version"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"imagick" => {
                    let image_magick_version_str =
                        platform_info.imagick_version_string.as_ref().expect(
                            "the platform payload reports the version whenever imagick is loaded",
                        );
                    // 6.x: ImageMagick 6.2.9 08/24/06 Q16 http://www.imagemagick.org
                    // 7.x: ImageMagick 7.0.8-34 Q16 x86_64 2019-03-23 https://imagemagick.org
                    if let Some(matches) = preg_match(
                        php_regex!("/^ImageMagick (?<version>[\\d.]+)(?:-(?<patch>\\d+))?/"),
                        image_magick_version_str,
                    ) {
                        let mut version_built =
                            BString::from(matches.name("version").unwrap_or_default());
                        if let Some(patch) = matches.name("patch") {
                            version_built = bformat!("{version_built}.{patch}");
                        }

                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-imagemagick")),
                            Some(&version_built),
                            None::<&BStr>,
                            &[BString::from("imagick")],
                            &[],
                        )?;
                    }
                }

                b"ldap" => {
                    let info = platform_info.get_extension_info(name);

                    if let Some(matches) = preg_match(
                        php_regex!("/^Vendor Version => (?<versionId>\\d+)$/im"),
                        info,
                    ) && let Some(vendor_matches) =
                        preg_match(php_regex!("/^Vendor Name => (?<vendor>.+)$/im"), info)
                    {
                        let version_id = intval(&PhpMixed::string(
                            matches.name("versionId").unwrap_or_default(),
                        ));
                        let converted = Version::convert_openldap_version_id(version_id);
                        let vendor =
                            BString::from(vendor_matches.name("vendor").unwrap_or_default());
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-{}", strtolower(&vendor))),
                            Some(&converted),
                            Some(&*bformat!("{vendor} version of ldap")),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"libxml" => {
                    // ext/dom, ext/simplexml, ext/xmlreader and ext/xmlwriter use the same libxml as the ext/libxml
                    let target_exts = ["dom", "simplexml", "xml", "xmlreader", "xmlwriter"];
                    let intersected: Vec<BString> = loaded_extensions
                        .iter()
                        .filter(|e| target_exts.iter().any(|t| e == t))
                        .cloned()
                        .collect();
                    let libxml_provides: Vec<BString> = intersected
                        .iter()
                        .map(|extension| bformat!("{extension}-libxml"))
                        .collect();
                    let libxml_dotted = platform_info.get_constant("LIBXML_DOTTED_VERSION", None);
                    let libxml_dotted_str = match &libxml_dotted {
                        PhpMixed::String(s) => Some(s.clone()),
                        _ => None,
                    };
                    self.add_library(
                        &mut libraries,
                        name.as_bstr(),
                        libxml_dotted_str.as_deref(),
                        Some("libxml library version"),
                        &[],
                        &libxml_provides,
                    )?;
                }

                b"mbstring" => {
                    let info = platform_info.get_extension_info(name);

                    // libmbfl version => 1.3.2
                    if let Some(libmbfl_matches) =
                        preg_match(php_regex!("/^libmbfl version => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libmbfl")),
                            libmbfl_matches.name("version"),
                            Some("mbstring libmbfl version"),
                            &[],
                            &[],
                        )?;
                    }

                    // MB_ONIGURUMA_VERSION is deprecated as of PHP 8.6, reading it would emit a notice
                    if shirabe_php_rpc::get_php_version()?.version_id < 80600
                        && platform_info.has_constant("MB_ONIGURUMA_VERSION", None)
                    {
                        let oniguruma = platform_info.get_constant("MB_ONIGURUMA_VERSION", None);
                        let oniguruma_str = match &oniguruma {
                            PhpMixed::String(s) => Some(s.clone()),
                            _ => None,
                        };
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-oniguruma")),
                            oniguruma_str.as_deref(),
                            Some("mbstring oniguruma version"),
                            &[],
                            &[],
                        )?;

                    // Multibyte regex (oniguruma) version => 5.9.5
                    // oniguruma version => 6.9.0
                    } else {
                        if let Some(oniguruma_matches) = preg_match(
                            php_regex!(
                                "/^(?:oniguruma|Multibyte regex \\(oniguruma\\)) version => (?<version>.+)$/im"
                            ),
                            info,
                        ) {
                            self.add_library(
                                &mut libraries,
                                bstr::BStr::new(&bformat!("{name}-oniguruma")),
                                oniguruma_matches.name("version"),
                                Some("mbstring oniguruma version"),
                                &[],
                                &[],
                            )?;
                        }
                    }
                }

                b"memcached" => {
                    let info = platform_info.get_extension_info(name);

                    // libmemcached version => 1.0.18
                    if let Some(matches) = preg_match(
                        php_regex!("/^libmemcached version => (?<version>.+)$/im"),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libmemcached")),
                            matches.name("version"),
                            Some("libmemcached version"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"openssl" => {
                    let openssl_text = platform_info.get_constant("OPENSSL_VERSION_TEXT", None);
                    let openssl_text_str = match &openssl_text {
                        PhpMixed::String(s) => s.clone(),
                        _ => BString::default(),
                    };
                    // OpenSSL 1.1.1g  21 Apr 2020
                    if let Some(matches) = preg_match(
                        php_regex!("{^(?:OpenSSL|LibreSSL)?\\s*(?<version>\\S+)}i"),
                        &openssl_text_str,
                    ) {
                        let version = BString::from(matches.name("version").unwrap_or_default());
                        let mut is_fips = false;
                        let parsed_version =
                            Version::parse_openssl(&version, &mut is_fips).unwrap_or_default();
                        let mut provides_list: Vec<BString> = Vec::new();
                        if is_fips {
                            provides_list.push(name.clone());
                        }
                        self.add_library(
                            &mut libraries,
                            bformat!("{name}{}", if is_fips { "-fips" } else { "" }).as_bstr(),
                            Some(&parsed_version),
                            Some(&openssl_text_str),
                            &[],
                            &provides_list,
                        )?;
                    }
                }

                b"pcre" => {
                    let pcre_version = platform_info.get_constant("PCRE_VERSION", None);
                    let pcre_version_str = match &pcre_version {
                        PhpMixed::String(s) => s.clone(),
                        _ => BString::from(""),
                    };
                    let stripped = BString::from(
                        &preg_replace(php_regex!("{^(\\S+).*}"), "$1", &pcre_version_str)[..],
                    );
                    self.add_library(
                        &mut libraries,
                        name.as_bstr(),
                        Some(&stripped),
                        None::<&BStr>,
                        &[],
                        &[],
                    )?;

                    let info = platform_info.get_extension_info(name);

                    // PCRE Unicode Version => 12.1.0
                    if let Some(pcre_unicode_matches) = preg_match(
                        php_regex!("/^PCRE Unicode Version => (?<version>.+)$/im"),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-unicode")),
                            pcre_unicode_matches.name("version"),
                            Some("PCRE Unicode version support"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"mysqlnd" | b"pdo_mysql" => {
                    let info = platform_info.get_extension_info(name);

                    if let Some(matches) = preg_match(
                        php_regex!(
                            "/^(?:Client API version|Version) => mysqlnd (?<version>.+?) /mi"
                        ),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-mysqlnd")),
                            matches.name("version"),
                            Some(&*bformat!("mysqlnd library version for {name}")),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"mongodb" => {
                    let info = platform_info.get_extension_info(name);

                    if let Some(libmongoc_matches) = preg_match(
                        php_regex!("/^libmongoc bundled version => (?<version>.+)$/im"),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libmongoc")),
                            libmongoc_matches.name("version"),
                            Some("libmongoc version of mongodb"),
                            &[],
                            &[],
                        )?;
                    }

                    if let Some(libbson_matches) = preg_match(
                        php_regex!("/^libbson bundled version => (?<version>.+)$/im"),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libbson")),
                            libbson_matches.name("version"),
                            Some("libbson version of mongodb"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"pgsql" => {
                    if platform_info.has_constant("PGSQL_LIBPQ_VERSION", None) {
                        let pq_version = platform_info.get_constant("PGSQL_LIBPQ_VERSION", None);
                        let pq_version_str = match &pq_version {
                            PhpMixed::String(s) => Some(s.clone()),
                            _ => None,
                        };
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new("pgsql-libpq"),
                            pq_version_str.as_deref(),
                            Some("libpq for pgsql"),
                            &[],
                            &[],
                        )?;
                    } else {
                        // intentional fall-through to next case...
                        let info = platform_info.get_extension_info(name);

                        if let Some(matches) = preg_match(
                            php_regex!("/^PostgreSQL\\(libpq\\) Version => (?<version>.*)$/im"),
                            info,
                        ) {
                            self.add_library(
                                &mut libraries,
                                bstr::BStr::new(&bformat!("{name}-libpq")),
                                matches.name("version"),
                                Some(&*bformat!("libpq for {name}")),
                                &[],
                                &[],
                            )?;
                        }
                    }
                }

                b"pdo_pgsql" => {
                    let info = platform_info.get_extension_info(name);

                    if let Some(matches) = preg_match(
                        php_regex!("/^PostgreSQL\\(libpq\\) Version => (?<version>.*)$/im"),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libpq")),
                            matches.name("version"),
                            Some(&*bformat!("libpq for {name}")),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"pq" => {
                    let info = platform_info.get_extension_info(name);

                    // Used Library => Compiled => Linked
                    // libpq => 14.3 (Ubuntu 14.3-1.pgdg22.04+1) => 15.0.2
                    if let Some(matches) = preg_match(
                        php_regex!("/^libpq => (?<compiled>.+) => (?<linked>.+)$/im"),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libpq")),
                            matches.name("linked"),
                            Some(&*bformat!("libpq for {name}")),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"rdkafka" => {
                    if platform_info.has_constant("RD_KAFKA_VERSION", None) {
                        // Interpreted as hex MM.mm.rr.xx:
                        //  - MM = Major
                        //  - mm = minor
                        //  - rr = revision
                        //  - xx = pre-release id (0xff is the final release)
                        //
                        // pre-release ID in practice is always 0xff even for RCs etc, so we ignore it
                        let lib_rd_kafka_version_int = platform_info
                            .get_constant("RD_KAFKA_VERSION", None)
                            .as_int()
                            .unwrap_or(0);
                        let version_built = bformat!(
                            "{}.{}.{}",
                            (lib_rd_kafka_version_int & 0x7F000000) >> 24,
                            (lib_rd_kafka_version_int & 0x00FF0000) >> 16,
                            (lib_rd_kafka_version_int & 0x0000FF00) >> 8
                        );
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-librdkafka")),
                            Some(&version_built),
                            Some(&*bformat!("librdkafka for {name}")),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"libsodium" | b"sodium" => {
                    if platform_info.has_constant("SODIUM_LIBRARY_VERSION", None) {
                        let sodium = platform_info.get_constant("SODIUM_LIBRARY_VERSION", None);
                        let sodium_str = match &sodium {
                            PhpMixed::String(s) => Some(s.clone()),
                            _ => None,
                        };
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new("libsodium"),
                            sodium_str.as_deref(),
                            None::<&BStr>,
                            &[],
                            &[],
                        )?;
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new("libsodium"),
                            sodium_str.as_deref(),
                            None::<&BStr>,
                            &[],
                            &[],
                        )?;
                    }
                }

                b"sqlite3" | b"pdo_sqlite" => {
                    let info = platform_info.get_extension_info(name);

                    if let Some(matches) =
                        preg_match(php_regex!("/^SQLite Library => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-sqlite")),
                            matches.name("version"),
                            None::<&BStr>,
                            &[],
                            &[],
                        )?;
                    }
                }

                b"ssh2" => {
                    let info = platform_info.get_extension_info(name);

                    if let Some(matches) =
                        preg_match(php_regex!("/^libssh2 version => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libssh2")),
                            matches.name("version"),
                            None::<&BStr>,
                            &[],
                            &[],
                        )?;
                    }
                }

                b"xsl" => {
                    let libxslt_version =
                        platform_info.get_constant("LIBXSLT_DOTTED_VERSION", None);
                    let libxslt_str = match &libxslt_version {
                        PhpMixed::String(s) => Some(s.clone()),
                        _ => None,
                    };
                    self.add_library(
                        &mut libraries,
                        bstr::BStr::new("libxslt"),
                        libxslt_str.as_deref(),
                        None::<&BStr>,
                        &[BString::from("xsl")],
                        &[],
                    )?;

                    let info = platform_info.get_extension_info("xsl");
                    if let Some(matches) = preg_match(
                        php_regex!(
                            "/^libxslt compiled against libxml Version => (?<version>.+)$/im"
                        ),
                        info,
                    ) {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new("libxslt-libxml"),
                            matches.name("version"),
                            Some("libxml version libxslt is compiled against"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"yaml" => {
                    let info = platform_info.get_extension_info("yaml");

                    if let Some(matches) =
                        preg_match(php_regex!("/^LibYAML Version => (?<version>.+)$/im"), info)
                    {
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libyaml")),
                            matches.name("version"),
                            Some("libyaml version of yaml"),
                            &[],
                            &[],
                        )?;
                    }
                }

                b"zip" => {
                    if platform_info.has_constant("LIBZIP_VERSION", Some(BStr::new("ZipArchive"))) {
                        let libzip = platform_info
                            .get_constant("LIBZIP_VERSION", Some(BStr::new("ZipArchive")));
                        let libzip_str = match &libzip {
                            PhpMixed::String(s) => Some(s.clone()),
                            _ => None,
                        };
                        self.add_library(
                            &mut libraries,
                            bstr::BStr::new(&bformat!("{name}-libzip")),
                            libzip_str.as_deref(),
                            None::<&BStr>,
                            &[BString::from("zip")],
                            &[],
                        )?;
                    }
                }

                b"zlib" => {
                    if platform_info.has_constant("ZLIB_VERSION", None) {
                        let zlib = platform_info.get_constant("ZLIB_VERSION", None);
                        let zlib_str = match &zlib {
                            PhpMixed::String(s) => Some(s.clone()),
                            _ => None,
                        };
                        self.add_library(
                            &mut libraries,
                            name.as_bstr(),
                            zlib_str.as_deref(),
                            None::<&BStr>,
                            &[],
                            &[],
                        )?;

                    // Linked Version => 1.2.8
                    } else {
                        let info = platform_info.get_extension_info(name);
                        if let Some(matches) =
                            preg_match(php_regex!("/^Linked Version => (?<version>.+)$/im"), info)
                        {
                            self.add_library(
                                &mut libraries,
                                name.as_bstr(),
                                matches.name("version"),
                                None::<&BStr>,
                                &[],
                                &[],
                            )?;
                        }
                    }
                }

                _ => {}
            }
        }

        let hhvm_version = self
            .hhvm_detector
            .update(|hhvm_detector| hhvm_detector.get_version());
        if let Some(hhvm_version) = hhvm_version {
            let (pretty_version, version);
            match self
                .version_parser
                .cloned()
                .expect("initialize sets the version parser")
                .normalize(&hhvm_version, None)
            {
                Ok(v) => {
                    pretty_version = hhvm_version.clone();
                    version = v;
                }
                Err(_) => {
                    pretty_version =
                        preg_replace(php_regex!("#^([^~+-]+).*$#"), "$1", &hhvm_version);
                    version = self
                        .version_parser
                        .cloned()
                        .expect("initialize sets the version parser")
                        .normalize(&pretty_version, None)?;
                }
            }

            let hhvm = CompletePackage::new(BString::from("hhvm"), version, pretty_version);
            hhvm.set_description("The HHVM Runtime (64bit)".into());
            self.add_package(CompletePackageHandle::from_complete_package(hhvm).into())?;
        }
        Ok(())
    }

    pub fn add_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        if package.as_complete_package().is_none() {
            return Err(UnexpectedValueException::new(bformat!(
                "Expected CompletePackage but got {}",
                package.php_class_name()
            ))
            .into());
        }

        let name = package.get_name();

        // Skip if overridden
        if self.overrides.contains_key(&name) {
            if matches!(self.overrides[&name].version, PhpMixed::Bool(false)) {
                self.add_disabled_package_from_pkg(package);
                return Ok(());
            }

            // PHP: $this->findPackage() reaches ArrayRepository::findPackage, whose
            // getPackages() call late-binds to PlatformRepository::initialize.
            self.ensure_initialized()?;
            let overrider = self
                .inner
                .find_package(name.as_bstr(), FindPackageConstraint::String("*".into()))?;
            let actual_text = if let Some(ref ov) = overrider {
                if package.get_version() == ov.get_version() {
                    BString::from("same as actual")
                } else {
                    bformat!("actual: {}", package.get_pretty_version())
                }
            } else {
                bformat!("actual: {}", package.get_pretty_version())
            };
            if let Some(overrider) = overrider
                && let Some(overrider) = overrider.as_complete()
            {
                let description = overrider.get_description().unwrap_or_default();
                overrider.set_description(bformat!("{description}, {actual_text}"));
            }

            return Ok(());
        }

        // Skip if PHP is overridden and we are adding a php-* package
        if self.overrides.contains_key(b"php".as_slice()) && strpos(&name, "php-") == Some(0) {
            let php_override = PlatformOverride {
                name: self.overrides[b"php".as_slice()].name.clone(),
                version: self.overrides[b"php".as_slice()].version.clone(),
            };
            let overrider =
                self.add_overridden_package(&php_override, Some(package.get_pretty_name()))?;
            let actual_text = if package.get_version() == overrider.get_version() {
                BString::from("same as actual")
            } else {
                bformat!("actual: {}", package.get_pretty_version())
            };
            let current_description = overrider.get_description().unwrap_or_default();
            overrider.set_description(bformat!("{current_description}, {actual_text}"));

            return Ok(());
        }

        // PHP: parent::addPackage() calls the late-bound $this->initialize() before pushing.
        self.ensure_initialized()?;
        self.inner.add_package(package)?;
        Ok(())
    }

    fn add_overridden_package(
        &self,
        r#override: &PlatformOverride,
        name: Option<BString>,
    ) -> anyhow::Result<CompletePackageHandle> {
        let version_str = match &r#override.version {
            PhpMixed::String(s) => s.clone(),
            _ => BString::from(""),
        };
        let version = self
            .version_parser
            .cloned()
            .expect("initialize sets the version parser")
            .normalize(&version_str, None)?;
        let package = CompletePackage::new(
            name.unwrap_or_else(|| r#override.name.clone()),
            version,
            version_str,
        );
        package.set_description(BString::from("Package overridden via config.platform"));
        let mut extra: IndexMap<BString, PhpMixed> = IndexMap::new();
        extra.insert("config.platform".into(), PhpMixed::Bool(true));
        package.inner.set_extra(extra);
        let package = CompletePackageHandle::from_complete_package(package);
        // PHP: parent::addPackage() calls the late-bound $this->initialize() before pushing.
        self.ensure_initialized()?;
        self.inner.add_package(package.clone().into())?;

        if package.get_name() == "php" {
            let parts = explode(".", package.get_version());
            let head = array_slice_strs(&parts.to_vec(), 0, Some(3));
            *LAST_SEEN_PLATFORM_PHP.lock().unwrap() = Some(BString::from(&implode(".", &head)[..]));
        }

        Ok(package)
    }

    fn add_disabled_package_from_pkg(&self, package: PackageInterfaceHandle) {
        // PHP type-hints CompletePackage here; the handle is guaranteed complete by add_package.
        let complete = package
            .as_complete()
            .expect("addDisabledPackage expects a CompletePackage");
        self.add_disabled_package(complete);
    }

    fn add_disabled_package(&self, package: CompletePackageInterfaceHandle) {
        let current_description = package.get_description().unwrap_or_default();
        package.set_description(bformat!(
            "{current_description}. <warning>Package disabled via config.platform</warning>"
        ));
        let mut extra: IndexMap<BString, PhpMixed> = IndexMap::new();
        extra.insert("config.platform".into(), PhpMixed::Bool(true));
        // TODO(type-model): neither PackageInterface nor CompletePackageInterface exposes
        // setExtra (PHP defines it on BasePackage), and the handle API does not surface
        // it. Disabled packages are always plain CompletePackage objects, so reach the
        // concrete Package through the shared Rc.
        match &**package.as_rc() {
            AnyPackage::CompletePackage(p) => p.inner.set_extra(extra),
            _ => unreachable!("disabled platform package must be a concrete CompletePackage"),
        }

        self.disabled_packages.update(|disabled_packages| {
            std::rc::Rc::make_mut(disabled_packages).insert(package.get_name(), package)
        });
    }

    /// Parses the version and adds a new package to the repository
    fn add_extension(&self, name: &BStr, pretty_version: &BStr) -> anyhow::Result<()> {
        let mut extra_description: Option<BString> = None;
        let mut pretty_version = BString::from(pretty_version);

        let version = match self
            .version_parser
            .cloned()
            .expect("initialize sets the version parser")
            .normalize(&pretty_version, None)
        {
            Ok(v) => v,
            Err(_) => {
                extra_description = Some(bformat!(" (actual version: {pretty_version})"));
                if let Some(m) = preg_match(
                    php_regex!("{^(\\d+\\.\\d+\\.\\d+(?:\\.\\d+)?)}"),
                    &pretty_version,
                ) {
                    pretty_version = BString::from(m.get(1).unwrap_or_default());
                } else {
                    pretty_version = "0".into();
                }
                self.version_parser
                    .cloned()
                    .expect("initialize sets the version parser")
                    .normalize(&pretty_version, None)?
            }
        };

        let package_name = self.build_package_name(name);
        let ext = CompletePackage::new(package_name, version.clone(), pretty_version);
        ext.set_description(bformat!(
            "The {name} PHP extension{}",
            extra_description.unwrap_or_default()
        ));
        ext.inner.set_type("php-ext".into());

        if name == "uuid" {
            let mut replaces: IndexMap<BString, Link> = IndexMap::new();
            replaces.insert(
                "lib-uuid".into(),
                Link::new(
                    "ext-uuid".into(),
                    "lib-uuid".into(),
                    SimpleConstraint::new("=", version, None).into(),
                    Some(Link::TYPE_REPLACE.into()),
                    Some(ext.get_pretty_version()),
                ),
            );
            ext.inner.set_replaces(replaces);
        }

        self.add_package(CompletePackageHandle::from_complete_package(ext).into())?;
        Ok(())
    }

    fn build_package_name(&self, name: &BStr) -> BString {
        bformat!("ext-{}", str_replace(" ", "-", strtolower(name)))
    }

    fn add_library(
        &self,
        libraries: &mut IndexMap<BString, bool>,
        name: &BStr,
        pretty_version: Option<impl AsRef<[u8]>>,
        description: Option<&(impl AsRef<[u8]> + ?Sized)>,
        replaces: &[BString],
        provides: &[BString],
    ) -> anyhow::Result<()> {
        let pretty_version = match &pretty_version {
            Some(v) => v.as_ref().as_bstr(),
            None => return Ok(()),
        };
        let version = match self
            .version_parser
            .cloned()
            .expect("initialize sets the version parser")
            .normalize(pretty_version, None)
        {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };

        // a parsing glitch in one of the extension info parsers above must not result in a bogus
        // package name, as that would then be looked up as if it was a real package, see #12615
        if !Self::is_platform_package(bformat!("lib-{name}")) {
            return Ok(());
        }

        // avoid adding the same lib twice even if two conflicting extensions provide the same lib
        // see https://github.com/composer/composer/issues/12082
        if libraries.contains_key(&bformat!("lib-{name}")) {
            return Ok(());
        }
        libraries.insert(bformat!("lib-{name}"), true);

        let description = description
            .map(|d| BString::from(d.as_ref()))
            .unwrap_or_else(|| bformat!("The {name} library"));

        let lib = CompletePackage::new(
            bformat!("lib-{name}"),
            version.clone(),
            bstr::BString::from(pretty_version),
        );
        lib.set_description(description);

        let mut replace_links: IndexMap<BString, Link> = IndexMap::new();
        for replace in replaces {
            let replace_lower = BString::from(&strtolower(replace)[..]);
            replace_links.insert(
                replace_lower.clone(),
                Link::new(
                    bformat!("lib-{name}"),
                    bformat!("lib-{replace_lower}"),
                    SimpleConstraint::new("=", BString::from(&version[..]), None).into(),
                    Some(Link::TYPE_REPLACE.to_owned()),
                    Some(lib.get_pretty_version()),
                ),
            );
        }
        let mut provide_links: IndexMap<BString, Link> = IndexMap::new();
        for provide in provides {
            let provide_lower = BString::from(&strtolower(provide)[..]);
            provide_links.insert(
                provide_lower.clone(),
                Link::new(
                    bformat!("lib-{name}"),
                    bformat!("lib-{provide_lower}"),
                    SimpleConstraint::new("=", BString::from(&version[..]), None).into(),
                    Some(Link::TYPE_PROVIDE.to_owned()),
                    Some(lib.get_pretty_version()),
                ),
            );
        }
        lib.inner.set_replaces(replace_links);
        lib.inner.set_provides(provide_links);

        self.add_package(CompletePackageHandle::from_complete_package(lib).into())?;
        Ok(())
    }

    /// Check if a package name is a platform package.
    pub fn is_platform_package(name: impl AsRef<[u8]>) -> bool {
        let name = name.as_ref();
        let mut cache = IS_PLATFORM_PACKAGE_CACHE.lock().unwrap();

        if let Some(&cached) = cache.get(name.as_bstr()) {
            return cached;
        }

        let result = preg_is_match(Self::PLATFORM_PACKAGE_REGEX, name);
        cache.insert(BString::from(name), result);
        result
    }

    /// Returns the last seen config.platform.php version if defined
    ///
    /// This is a best effort attempt for internal purposes, retrieve the real
    /// packages from a PlatformRepository instance if you need a version guaranteed to
    /// be correct.
    pub fn get_platform_php_version() -> Option<BString> {
        LAST_SEEN_PLATFORM_PHP.lock().unwrap().clone()
    }

    pub fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        // suppress vendor search as there are no vendors to match in platform packages
        if mode == SEARCH_VENDOR {
            return Ok(Vec::new());
        }

        self.ensure_initialized()?;
        self.inner.search(query, mode, r#type)
    }

    fn is_complete_package(package: PackageInterfaceHandle) -> bool {
        package.as_complete().is_some()
    }
}

impl_php_class!(
    PlatformRepository,
    r"Composer\Repository\PlatformRepository"
);

impl RepositoryInterface for PlatformRepository {
    // PHP's ArrayRepository::count()/hasPackage() call $this->initialize(), which
    // virtual-dispatches to PlatformRepository::initialize(); the guard restores that.
    fn count(&self) -> anyhow::Result<usize> {
        self.ensure_initialized()?;
        self.inner.count()
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        self.ensure_initialized()?;
        self.inner.has_package(package)
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        self.ensure_initialized()?;
        self.inner.find_package(name, constraint)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.ensure_initialized()?;
        self.inner.find_packages(name, constraint)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.ensure_initialized()?;
        self.inner.get_packages()
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<shirabe_semver::constraint::AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        self.ensure_initialized()?;
        self.inner.load_packages(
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
        PlatformRepository::search(self, query, mode, r#type)
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        self.ensure_initialized()?;
        self.inner.get_providers(package_name)
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        Ok(PlatformRepository::get_repo_name(self))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        self.inner.set_self_handle(weak);
    }
}
