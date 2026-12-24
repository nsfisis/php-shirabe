//! ref: composer/src/Composer/Package/Loader/ArrayLoader.php sha1:bb4f25e74f9560f8c2d9bd8fce52a03e20982f6c

use crate::package::loader::LoaderInterface;
use crate::package::version::VersionParser;
use crate::package::{
    CompleteAliasPackageHandle, CompletePackage, CompletePackageHandle, CompletePackageInterface,
    Link, Mirror, Package, PackageInterface, PackageInterfaceHandle, RootAliasPackageHandle,
    RootPackage, RootPackageHandle, SUPPORTED_LINK_TYPES,
};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    AnyThrowable, E_USER_DEPRECATED, PhpMixed, TypeError, UnexpectedValueException, bformat, empty,
    error_message, get_debug_type, is_scalar, is_string, json_encode, ltrim_chars, php_regex,
    preg_replace, stripos, strpos, strtolower, strval, substr, to_array, trigger_error, trim,
};

/// The fields of one package version, read without regard for how they are stored. A version
/// array decoded from a repository response implements this, and so does one still held as a view
/// into minified metadata.
pub trait VersionFields {
    fn get(&self, key: &BStr) -> Option<&PhpMixed>;

    fn contains_key(&self, key: &BStr) -> bool {
        self.get(key).is_some()
    }
}

impl VersionFields for IndexMap<BString, PhpMixed> {
    fn get(&self, key: &BStr) -> Option<&PhpMixed> {
        IndexMap::get(self, B(key))
    }

    fn contains_key(&self, key: &BStr) -> bool {
        IndexMap::contains_key(self, B(key))
    }
}

#[derive(Debug)]
pub struct ArrayLoader {
    pub(crate) version_parser: VersionParser,
    load_options: bool,
}

impl ArrayLoader {
    pub fn new(parser: Option<VersionParser>, load_options: bool) -> Self {
        let parser = parser.unwrap_or_default();
        Self {
            version_parser: parser,
            load_options,
        }
    }

    #[tracing::instrument(skip_all)]
    pub fn load_packages(
        &self,
        versions: Vec<IndexMap<BString, PhpMixed>>,
    ) -> anyhow::Result<Vec<PackageInterfaceHandle>> {
        let mut packages: Vec<PackageInterfaceHandle> = vec![];
        let mut link_cache: IndexMap<
            BString,
            IndexMap<BString, IndexMap<BString, IndexMap<BString, (BString, Link)>>>,
        > = IndexMap::new();

        for mut version in versions {
            let mut package =
                self.create_object(&version, BStr::new("Composer\\Package\\CompletePackage"))?;

            self.configure_cached_links(&mut link_cache, &mut package, &version)?;
            let package = self.configure_object(package, &mut version)?;

            packages.push(package);
        }

        Ok(packages)
    }

    fn create_object(
        &self,
        config: &IndexMap<BString, PhpMixed>,
        class: &BStr,
    ) -> anyhow::Result<CompleteOrRootPackage> {
        if !config.contains_key(B("name")) {
            return Err(UnexpectedValueException::new(bformat!(
                "Unknown package has no name defined ({}).",
                json_encode(&PhpMixed::Array(config.clone())).unwrap_or_default()
            ))
            .into());
        }
        if !config.contains_key(B("version")) || !is_scalar(config.get(B("version")).unwrap()) {
            return Err(UnexpectedValueException::new(bformat!(
                "Package {} has no version defined.",
                config
                    .get(B("name"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default()
            ))
            .into());
        }
        let mut config_version = config.get(B("version")).cloned().unwrap_or(PhpMixed::Null);
        if !is_string(&config_version) {
            config_version = PhpMixed::string(strval(&config_version));
        }

        // handle already normalized versions
        let version: BString;
        if config.contains_key(B("version_normalized"))
            && is_string(config.get(B("version_normalized")).unwrap())
        {
            let mut v = BString::from(
                config
                    .get(B("version_normalized"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
            );

            // handling of existing repos which need to remain composer v1 compatible, in case the version_normalized contained VersionParser::DEFAULT_BRANCH_ALIAS, we renormalize it
            if v == VersionParser::DEFAULT_BRANCH_ALIAS {
                v = self
                    .version_parser
                    .normalize(config_version.as_string().unwrap_or_default(), None)?;
            }
            version = v;
        } else {
            match self
                .version_parser
                .normalize(config_version.as_string().unwrap_or_default(), None)
            {
                Ok(v) => version = v,
                Err(e) => {
                    let message = bformat!(
                        "Failed to normalize version for package \"{}\": {}",
                        config
                            .get(B("name"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                        error_message(&e)
                    );
                    let code = AnyThrowable::of(&e).map_or(0, AnyThrowable::get_code);
                    return Err(UnexpectedValueException::with_code_and_previous(
                        message,
                        code,
                        Some(std::sync::Arc::new(e)),
                    )
                    .into());
                }
            }
        }

        let name = BString::from(
            config
                .get(B("name"))
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
        );
        let pretty_version = BString::from(config_version.as_string().unwrap_or_default());

        if class == "Composer\\Package\\RootPackage" {
            Ok(CompleteOrRootPackage::Root(RootPackage::new(
                name,
                version,
                pretty_version,
            )))
        } else {
            Ok(CompleteOrRootPackage::Complete(CompletePackage::new(
                name,
                version,
                pretty_version,
            )))
        }
    }

    fn configure_object(
        &self,
        mut package: CompleteOrRootPackage,
        config: &mut IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<PackageInterfaceHandle> {
        package
            .package_mut()
            .set_type(if let Some(t) = config.get(B("type")) {
                strtolower(t.as_string().unwrap_or_default())
            } else {
                BString::from("library")
            });

        if let Some(target_dir) = config.get(B("target-dir")) {
            package
                .package_mut()
                .set_target_dir(target_dir.as_string().map(bstr::BString::from));
        }

        if let Some(extra) = config.get(B("extra"))
            && matches!(extra, PhpMixed::Array(_) | PhpMixed::List(_))
        {
            package.package_mut().set_extra(to_array(extra.clone()));
        }

        if let Some(bin) = config.get(B("bin")).cloned() {
            let mut bin_list = match bin {
                PhpMixed::Array(_) | PhpMixed::List(_) => bin,
                other => PhpMixed::List(vec![other]),
            };
            if let PhpMixed::List(ref mut list) = bin_list {
                for item in list.iter_mut() {
                    if let Some(s) = item.as_string() {
                        *item = PhpMixed::string(ltrim_chars(s, "/"));
                    }
                }
            } else if let PhpMixed::Array(ref mut map) = bin_list {
                for (_k, v) in map.iter_mut() {
                    if let Some(s) = v.as_string() {
                        *v = PhpMixed::string(ltrim_chars(s, "/"));
                    }
                }
            }
            let binaries = bin_list.values().into_iter().map(strval).collect();
            config.insert("bin".into(), bin_list);
            package.package_mut().set_binaries(binaries);
        }

        if let Some(installation_source) = config.get(B("installation-source")) {
            package
                .package_mut()
                .set_installation_source(installation_source.as_string().map(bstr::BString::from));
        }

        if let Some(default_branch) = config.get(B("default-branch"))
            && default_branch.as_bool() == Some(true)
        {
            package.package_mut().set_is_default_branch(true);
        }

        if let Some(source) = config.get(B("source")).filter(|v| !v.is_null()).cloned() {
            let source_map = match &source {
                PhpMixed::Array(m) => Some(m.clone()),
                _ => None,
            };
            let has_required = source_map
                .as_ref()
                .map(|m| {
                    m.contains_key(B("type"))
                        && m.contains_key(B("url"))
                        && m.contains_key(B("reference"))
                })
                .unwrap_or(false);
            if !has_required {
                return Err(UnexpectedValueException::new(bformat!("Package {}'s source key should be specified as {{\"type\": ..., \"url\": ..., \"reference\": ...}},\n{} given.", config
                        .get(B("name"))
                        .and_then(|v| v.as_string())
                        .unwrap_or_default(), json_encode(&source).unwrap_or_default()))
                .into());
            }
            let source_map = source_map.unwrap();
            package
                .package_mut()
                .set_source_type(source_map.get(B("type")).map(strval));
            package
                .package_mut()
                .set_source_url(source_map.get(B("url")).map(strval));
            package.package_mut().set_source_reference(
                source_map
                    .get(B("reference"))
                    .filter(|v| !v.is_null())
                    .map(strval),
            );
            if let Some(mirrors) = source_map.get(B("mirrors")).filter(|v| !v.is_null()) {
                package
                    .package_mut()
                    .set_source_mirrors(Some(php_to_mirrors(
                        mirrors,
                        "Composer\\Package\\Package::setSourceMirrors",
                    )?));
            }
        }

        if let Some(dist) = config.get(B("dist")).filter(|v| !v.is_null()).cloned() {
            let dist_map = match &dist {
                PhpMixed::Array(m) => Some(m.clone()),
                _ => None,
            };
            let has_required = dist_map
                .as_ref()
                .map(|m| m.contains_key(B("type")) && m.contains_key(B("url")))
                .unwrap_or(false);
            if !has_required {
                return Err(UnexpectedValueException::new(bformat!("Package {}'s dist key should be specified as {{\"type\": ..., \"url\": ..., \"reference\": ..., \"shasum\": ...}},\n{} given.", config
                        .get(B("name"))
                        .and_then(|v| v.as_string())
                        .unwrap_or_default(), json_encode(&dist).unwrap_or_default()))
                .into());
            }
            let dist_map = dist_map.unwrap();
            package
                .package_mut()
                .set_dist_type(dist_map.get(B("type")).map(strval));
            package
                .package_mut()
                .set_dist_url(dist_map.get(B("url")).map(strval));
            package.package_mut().set_dist_reference(
                dist_map
                    .get(B("reference"))
                    .filter(|v| !v.is_null())
                    .map(strval),
            );
            package
                .package_mut()
                .set_dist_sha1_checksum(dist_map.get(B("shasum")).map(strval));
            if let Some(mirrors) = dist_map.get(B("mirrors")).filter(|v| !v.is_null()) {
                package.package_mut().set_dist_mirrors(Some(php_to_mirrors(
                    mirrors,
                    "Composer\\Package\\Package::setDistMirrors",
                )?));
            }
        }

        if let Some(suggest) = config.get(B("suggest")).cloned()
            && let PhpMixed::Array(mut suggest_map) = suggest
        {
            for (target, reason) in suggest_map.iter_mut() {
                if let Some(r) = reason.as_string()
                    && trim(r) == "self.version"
                {
                    *reason = PhpMixed::string(package.package().get_pretty_version());
                    let _ = target;
                }
            }
            let suggests: IndexMap<BString, BString> = suggest_map
                .iter()
                .map(|(k, v)| (k.clone(), strval(v)))
                .collect();
            config.insert("suggest".into(), PhpMixed::Array(suggest_map));
            package.package_mut().set_suggests(suggests);
        }

        if let Some(autoload) = config.get(B("autoload")).filter(|v| !v.is_null()) {
            package.package_mut().set_autoload(array_argument(
                autoload,
                "Composer\\Package\\Package::setAutoload",
                "autoload",
            )?);
        }

        if let Some(autoload_dev) = config.get(B("autoload-dev")).filter(|v| !v.is_null()) {
            package.package_mut().set_dev_autoload(array_argument(
                autoload_dev,
                "Composer\\Package\\Package::setDevAutoload",
                "devAutoload",
            )?);
        }

        if let Some(include_path) = config.get(B("include-path")).filter(|v| !v.is_null()) {
            package.package_mut().set_include_paths(
                array_argument(
                    include_path,
                    "Composer\\Package\\Package::setIncludePaths",
                    "includePaths",
                )?
                .values()
                .map(strval)
                .collect(),
            );
        }

        if let Some(php_ext) = config.get(B("php-ext")).filter(|v| !v.is_null()) {
            package.package_mut().set_php_ext(Some(array_argument(
                php_ext,
                "Composer\\Package\\Package::setPhpExt",
                "phpExt",
            )?));
        }

        // repositories may send timestamps as JSON numbers, which must not crash the loader
        if let Some(time @ (PhpMixed::Int(_) | PhpMixed::String(_))) = config.get(B("time"))
            && !empty(time)
        {
            package.package_mut().set_release_date_string(strval(time));
        }

        // Server-set publication timestamp, owned by the repository and not
        // overridable by the package author (unlike `time`). Preferred by the
        // cooldown policy when present
        if let Some(published_time @ (PhpMixed::Int(_) | PhpMixed::String(_))) =
            config.get(B("published-time"))
            && published_time
                .as_string()
                .is_none_or(|time| !time.is_empty())
        {
            package
                .package_mut()
                .set_published_date_string(strval(published_time));
        }

        if let Some(notification_url) = config.get(B("notification-url"))
            && !empty(notification_url)
        {
            package
                .package_mut()
                .set_notification_url(strval(notification_url));
        }

        if let Some(archive) = config.get(B("archive")).cloned()
            && let PhpMixed::Array(archive_map) = archive
        {
            if let Some(name) = archive_map.get(B("name"))
                && !empty(name)
            {
                package.complete_mut().set_archive_name(strval(name));
            }
            if let Some(exclude) = archive_map.get(B("exclude"))
                && !empty(exclude)
            {
                package.complete_mut().set_archive_excludes(
                    array_argument(
                        exclude,
                        "Composer\\Package\\CompletePackage::setArchiveExcludes",
                        "excludes",
                    )?
                    .values()
                    .map(strval)
                    .collect(),
                );
            }
        }

        if let Some(scripts) = config.get(B("scripts")).cloned()
            && let PhpMixed::Array(mut scripts_map) = scripts
        {
            for (event, listeners) in scripts_map.iter_mut() {
                let listeners_array = match &*listeners {
                    PhpMixed::Array(_) | PhpMixed::List(_) => listeners.clone(),
                    other => PhpMixed::List(vec![other.clone()]),
                };
                *listeners = listeners_array;
                let _ = event;
            }
            for reserved in ["composer", "php", "putenv"].iter() {
                if scripts_map.contains_key(B(reserved)) {
                    trigger_error(
                        bformat!(
                            "The `{reserved}` script name is reserved for internal use, please avoid defining it"
                        ),
                        E_USER_DEPRECATED,
                    );
                }
            }
            let scripts: IndexMap<BString, Vec<BString>> = scripts_map
                .iter()
                .map(|(k, v)| (k.clone(), v.values().into_iter().map(strval).collect()))
                .collect();
            config.insert("scripts".into(), PhpMixed::Array(scripts_map));
            package.complete_mut().set_scripts(scripts);
        }

        if let Some(description) = config.get(B("description"))
            && !empty(description)
            && is_string(description)
        {
            package.complete_mut().set_description(bstr::BString::from(
                description.as_string().unwrap_or_default(),
            ));
        }

        if let Some(homepage) = config.get(B("homepage"))
            && !empty(homepage)
            && is_string(homepage)
        {
            package.complete_mut().set_homepage(bstr::BString::from(
                homepage.as_string().unwrap_or_default(),
            ));
        }

        if let Some(keywords) = config.get(B("keywords"))
            && !empty(keywords)
            && matches!(keywords, PhpMixed::Array(_) | PhpMixed::List(_))
        {
            let keywords_vec: Vec<BString> = match keywords {
                PhpMixed::List(list) => list.iter().map(strval).collect(),
                PhpMixed::Array(map) => map.values().map(strval).collect(),
                _ => vec![],
            };
            package.complete_mut().set_keywords(keywords_vec);
        }

        if let Some(license) = config.get(B("license"))
            && !empty(license)
        {
            let license_vec: Vec<BString> = match license {
                PhpMixed::Array(map) => map
                    .values()
                    .map(|v| BString::from(v.as_string().unwrap_or_default()))
                    .collect(),
                PhpMixed::List(list) => list
                    .iter()
                    .map(|v| BString::from(v.as_string().unwrap_or_default()))
                    .collect(),
                other => vec![BString::from(other.as_string().unwrap_or_default())],
            };
            package.complete_mut().set_license(license_vec);
        }

        if let Some(authors) = config.get(B("authors"))
            && !empty(authors)
            && let PhpMixed::List(list) = authors
        {
            let authors_vec: Vec<IndexMap<BString, BString>> = list
                .iter()
                .filter_map(|v| match v {
                    PhpMixed::Array(m) => Some(
                        m.iter()
                            .map(|(k, v)| {
                                (k.clone(), BString::from(v.as_string().unwrap_or_default()))
                            })
                            .collect(),
                    ),
                    _ => None,
                })
                .collect();
            package.complete_mut().set_authors(authors_vec);
        }

        if let Some(support) = config.get(B("support"))
            && let PhpMixed::Array(map) = support
        {
            let support_map: IndexMap<BString, BString> = map
                .iter()
                .map(|(k, v)| (k.clone(), BString::from(v.as_string().unwrap_or_default())))
                .collect();
            package.complete_mut().set_support(support_map);
        }

        if let Some(funding) = config.get(B("funding"))
            && !empty(funding)
            && let PhpMixed::List(list) = funding
        {
            let funding_vec: Vec<IndexMap<BString, PhpMixed>> = list
                .iter()
                .filter_map(|v| match v {
                    PhpMixed::Array(m) => Some(m.clone()),
                    _ => None,
                })
                .collect();
            package.complete_mut().set_funding(funding_vec);
        }

        if let Some(abandoned) = config.get(B("abandoned")) {
            package.complete_mut().set_abandoned(abandoned.clone());
        }

        if self.load_options
            && let Some(transport_options @ (PhpMixed::Array(_) | PhpMixed::List(_))) =
                config.get(B("transport-options"))
        {
            let mut transport_options = to_array(transport_options.clone());
            // these options are invoked as callables while downloading, so they must never be
            // taken from externally provided package data such as the lock or installed.json
            transport_options.shift_remove(B("prevent_url_access_callable"));
            transport_options.shift_remove(B("prevent_ip_access_callable"));
            package
                .package_mut()
                .set_transport_options(transport_options);
        }

        let alias_normalized = self.get_branch_alias(config)?;
        if let Some(alias_normalized) = alias_normalized
            && !alias_normalized.is_empty()
        {
            let pretty_alias = preg_replace(php_regex!(r"{(\.9{7})+}"), ".x", &alias_normalized);

            return Ok(match package {
                CompleteOrRootPackage::Root(root) => RootAliasPackageHandle::new(
                    RootPackageHandle::from_root_package(root),
                    alias_normalized,
                    pretty_alias,
                )?
                .into(),
                CompleteOrRootPackage::Complete(complete) => CompleteAliasPackageHandle::new(
                    CompletePackageHandle::from_complete_package(complete),
                    alias_normalized,
                    pretty_alias,
                )?
                .into(),
            });
        }

        Ok(package.into_handle())
    }

    fn configure_cached_links(
        &self,
        link_cache: &mut IndexMap<
            BString,
            IndexMap<BString, IndexMap<BString, IndexMap<BString, (BString, Link)>>>,
        >,
        package: &mut CompleteOrRootPackage,
        config: &IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<()> {
        let name = BString::from(package.package().get_name());
        let pretty_version = package.package().get_pretty_version();

        for (r#type, opts) in SUPPORTED_LINK_TYPES.iter() {
            if let Some(entry) = config.get(B(r#type)) {
                let mut links: IndexMap<BString, Link> = IndexMap::new();
                let entries: IndexMap<BString, PhpMixed> = match entry {
                    PhpMixed::Array(m) => m.clone(),
                    _ => continue,
                };
                for (pretty_target, constraint) in entries {
                    let target = strtolower(&pretty_target);

                    // recursive links are not supported
                    if target == name {
                        continue;
                    }

                    let constraint_str = BString::from(constraint.as_string().unwrap_or_default());
                    if constraint_str == "self.version" {
                        let link = self.create_link(
                            name.as_bstr(),
                            pretty_version.as_bstr(),
                            opts.method,
                            target.as_bstr(),
                            constraint_str.as_bstr(),
                        )?;
                        links.insert(target, link);
                    } else {
                        let cached = link_cache
                            .get(&name)
                            .and_then(|m| m.get(r#type.as_bytes()))
                            .and_then(|m| m.get(&target))
                            .and_then(|m| m.get(&constraint_str))
                            .cloned();
                        let (target, link) = if let Some(cached) = cached {
                            cached
                        } else {
                            let link = self.create_link(
                                name.as_bstr(),
                                pretty_version.as_bstr(),
                                opts.method,
                                target.as_bstr(),
                                constraint_str.as_bstr(),
                            )?;
                            let entry = (target.clone(), link);
                            link_cache
                                .entry(name.clone())
                                .or_default()
                                .entry(BString::from(*r#type))
                                .or_default()
                                .entry(target.clone())
                                .or_default()
                                .insert(constraint_str.clone(), entry.clone());
                            entry
                        };
                        links.insert(target, link);
                    }
                }

                apply_link_setter(package.package_mut(), opts.method, links);
            }
        }

        Ok(())
    }

    pub fn parse_links(
        &self,
        source: &BStr,
        source_version: &BStr,
        description: &BStr,
        links: IndexMap<BString, PhpMixed>,
    ) -> anyhow::Result<IndexMap<BString, Link>> {
        let mut res: IndexMap<BString, Link> = IndexMap::new();
        for (target, constraint) in links {
            if !is_string(&constraint) {
                continue;
            }
            let target = strtolower(&target);
            let link = self.create_link(
                source,
                source_version,
                description,
                target.as_bstr(),
                constraint.as_string().unwrap_or_default(),
            )?;
            res.insert(target, link);
        }

        Ok(res)
    }

    fn create_link(
        &self,
        source: &BStr,
        source_version: &BStr,
        description: &BStr,
        target: &BStr,
        pretty_constraint: &BStr,
    ) -> anyhow::Result<Link> {
        // PHP: if (!\is_string($prettyConstraint)) — always true in Rust signature, kept for parity
        let _ = pretty_constraint;

        let constraint = if pretty_constraint == "self.version" {
            source_version
        } else {
            pretty_constraint
        };

        let parsed_constraint = match self.version_parser.parse_constraints(constraint) {
            Ok(c) => c,
            Err(e) => {
                let message = bformat!(
                    "Link constraint in {source} {description} > {target} should be a valid version constraint, got \"{constraint}\""
                );
                let code = AnyThrowable::of(&e).map_or(0, AnyThrowable::get_code);
                return Err(UnexpectedValueException::with_code_and_previous(
                    message,
                    code,
                    Some(std::sync::Arc::new(e)),
                )
                .into());
            }
        };

        Ok(Link::new(
            BString::from(source),
            BString::from(target),
            parsed_constraint,
            Some(BString::from(description)),
            Some(BString::from(pretty_constraint)),
        ))
    }

    /// Retrieves a branch alias (dev-master => 1.0.x-dev for example) if it exists
    pub fn get_branch_alias(&self, config: &impl VersionFields) -> anyhow::Result<Option<BString>> {
        if !config.contains_key(BStr::new("version"))
            || !is_scalar(config.get(BStr::new("version")).unwrap())
        {
            return Err(
                UnexpectedValueException::new(BString::from("no/invalid version defined")).into(),
            );
        }
        let mut config_version = config
            .get(BStr::new("version"))
            .cloned()
            .unwrap_or(PhpMixed::Null);
        if !is_string(&config_version) {
            config_version = PhpMixed::string(strval(&config_version));
        }

        let version_str = BString::from(config_version.as_string().unwrap_or_default());
        if strpos(&version_str, "dev-") != Some(0) && "-dev" != substr(&version_str, -4, None) {
            return Ok(None);
        }

        let extra_branch_alias = config
            .get(BStr::new("extra"))
            .and_then(|v| match v {
                PhpMixed::Array(m) => m.get(B("branch-alias")).cloned(),
                _ => None,
            })
            .and_then(|v| match v {
                PhpMixed::Array(m) => Some(m),
                _ => None,
            });

        if let Some(branch_alias_map) = extra_branch_alias {
            for (source_branch, target_branch_value) in branch_alias_map {
                let source_branch = strval(&PhpMixed::String(source_branch));
                let target_branch =
                    BString::from(target_branch_value.as_string().unwrap_or_default());

                // ensure it is an alias to a -dev package
                if "-dev" != substr(&target_branch, -4, None) {
                    continue;
                }

                // normalize without -dev and ensure it's a numeric branch that is parseable
                let validated_target_branch =
                    if target_branch == VersionParser::DEFAULT_BRANCH_ALIAS {
                        BString::from(VersionParser::DEFAULT_BRANCH_ALIAS)
                    } else {
                        self.version_parser
                            .normalize_branch(substr(&target_branch, 0, Some(-4)))?
                    };
                if "-dev" != substr(&validated_target_branch, -4, None) {
                    continue;
                }

                // ensure that it is the current branch aliasing itself
                if strtolower(&version_str) != strtolower(&source_branch) {
                    continue;
                }

                // If using numeric aliases ensure the alias is a valid subversion
                let source_prefix = self
                    .version_parser
                    .parse_numeric_alias_prefix(&source_branch);
                let target_prefix = self
                    .version_parser
                    .parse_numeric_alias_prefix(&target_branch);
                if let (Some(sp), Some(tp)) = (source_prefix.as_ref(), target_prefix.as_ref())
                    && stripos(tp, sp) != Some(0)
                {
                    continue;
                }

                return Ok(Some(validated_target_branch));
            }
        }

        let default_branch_is_true = config
            .get(BStr::new("default-branch"))
            .and_then(|v| v.as_bool())
            == Some(true);
        if config.contains_key(BStr::new("default-branch"))
            && default_branch_is_true
            && self
                .version_parser
                .parse_numeric_alias_prefix(preg_replace(php_regex!(r"{^v}"), "", &version_str))
                .is_none()
        {
            return Ok(Some(VersionParser::DEFAULT_BRANCH_ALIAS.into()));
        }

        Ok(None)
    }
}

enum CompleteOrRootPackage {
    Complete(CompletePackage),
    Root(RootPackage),
}

impl CompleteOrRootPackage {
    fn package(&self) -> &Package {
        match self {
            Self::Complete(p) => &p.inner,
            Self::Root(p) => &p.inner.inner,
        }
    }

    fn package_mut(&mut self) -> &mut Package {
        match self {
            Self::Complete(p) => &mut p.inner,
            Self::Root(p) => &mut p.inner.inner,
        }
    }

    fn complete_mut(&mut self) -> &mut dyn CompletePackageInterface {
        match self {
            Self::Complete(p) => p,
            Self::Root(p) => p,
        }
    }

    fn is_root(&self) -> bool {
        matches!(self, Self::Root(_))
    }

    fn into_handle(self) -> PackageInterfaceHandle {
        match self {
            Self::Complete(p) => CompletePackageHandle::from_complete_package(p).into(),
            Self::Root(p) => RootPackageHandle::from_root_package(p).into(),
        }
    }
}

/// `value` passed as the `array $param` argument of the setter `method`, which raises a TypeError
/// for anything but an array.
fn array_argument(
    value: &PhpMixed,
    method: impl AsRef<[u8]>,
    param: impl AsRef<[u8]>,
) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
    match value {
        PhpMixed::Array(_) | PhpMixed::List(_) => Ok(to_array(value.clone())),
        other => Err(TypeError::new(bformat!(
            "{}(): Argument #1 (${}) must be of type array, {} given",
            method.as_ref(),
            param.as_ref(),
            get_debug_type(other)
        ))
        .into()),
    }
}

fn apply_link_setter(package: &mut Package, method: &BStr, links: IndexMap<BString, Link>) {
    if method == Link::TYPE_REQUIRE {
        package.set_requires(links);
    } else if method == Link::TYPE_DEV_REQUIRE {
        package.set_dev_requires(links);
    } else if method == Link::TYPE_CONFLICT {
        package.set_conflicts(links);
    } else if method == Link::TYPE_PROVIDE {
        package.set_provides(links);
    } else if method == Link::TYPE_REPLACE {
        package.set_replaces(links);
    }
}

fn php_to_mirrors(value: &PhpMixed, method: impl AsRef<[u8]>) -> anyhow::Result<Vec<Mirror>> {
    array_argument(value, method, "mirrors")?
        .values()
        .map(|entry| {
            let url = entry.as_array().and_then(|m| m.get(B("url")));
            match (entry, url) {
                (PhpMixed::Array(m), Some(PhpMixed::String(url))) => Ok(Mirror {
                    url: url.clone(),
                    preferred: m.get(B("preferred")).is_some_and(|v| v.to_bool()),
                }),
                _ => Err(TypeError::new(bformat!(
                    "A mirror must be an array with a string \"url\", {} given",
                    json_encode(entry).unwrap_or_default()
                ))
                .into()),
            }
        })
        .collect()
}

impl LoaderInterface for ArrayLoader {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn load(
        &self,
        mut config: IndexMap<BString, PhpMixed>,
        class: Option<BString>,
    ) -> anyhow::Result<PackageInterfaceHandle> {
        let class = class.unwrap_or_else(|| BString::from("Composer\\Package\\CompletePackage"));

        if class != "Composer\\Package\\CompletePackage"
            && class != "Composer\\Package\\RootPackage"
        {
            trigger_error(
                "The $class arg is deprecated, please reach out to Composer maintainers ASAP if you still need this.",
                E_USER_DEPRECATED,
            );
        }

        let mut package = self.create_object(&config, class.as_bstr())?;

        for (r#type, opts) in SUPPORTED_LINK_TYPES.iter() {
            let entry = config.get(B(r#type));
            let entry_is_array = entry
                .map(|v| matches!(v, PhpMixed::Array(_)))
                .unwrap_or(false);
            if entry.is_none() || !entry_is_array {
                continue;
            }
            let links = self.parse_links(
                package.package().get_name(),
                package.package().get_pretty_version().as_bstr(),
                opts.method,
                match entry.unwrap() {
                    PhpMixed::Array(arr) => arr.clone(),
                    _ => IndexMap::new(),
                },
            )?;
            apply_link_setter(package.package_mut(), opts.method, links);
        }

        let package = self.configure_object(package, &mut config)?;

        Ok(package)
    }
}
