//! ref: composer/src/Composer/Package/Locker.php sha1:29cfdb469a809d0573b21e8bb4f03f4861d784ec

use crate::installer::InstallationManager;
use crate::io::{IOInterface, IOInterfaceWrite as _};
use crate::json::{JsonEncodeOptions, JsonFile};
use crate::package::dumper::ArrayDumper;
use crate::package::loader::{ArrayLoader, LoaderInterface};
use crate::package::version::VersionParser;
use crate::package::{
    BasePackageHandle, CompleteAliasPackageHandle, Link, PackageInterfaceHandle,
    RootPackageInterfaceHandle,
};
use crate::plugin::plugin_interface;
use crate::repository::{
    FindPackageConstraint, InstalledRepository, LockArrayRepository, LockArrayRepositoryHandle,
    PlatformRepository, RepositoryInterfaceHandle, RepositoryManagerInterface,
    RootPackageRepository,
};
use crate::util::{Git as GitUtil, ProcessExecutor};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{
    Catch as _, DATE_RFC3339, LogicException, PhpMixed, PhpProp, RuntimeException, ToPhpString,
    array_map, array_merge, bformat, display_to_bytes, empty, file_get_contents, filemtime, hash,
    implode, in_array_loose, intval, ksort, php_regex, preg_is_match, preg_match, realpath, strcmp,
    strtolower, touch, trim, usort,
};
use shirabe_seld_json_lint::ParsingException;

/// Reads/writes project lockfile (composer.lock).
#[derive(Debug)]
pub struct Locker {
    io: std::rc::Rc<dyn IOInterface>,
    lock_file: JsonFile,
    installation_manager: std::rc::Rc<InstallationManager>,
    hash: BString,
    content_hash: BString,
    loader: ArrayLoader,
    dumper: ArrayDumper,
    process: std::rc::Rc<ProcessExecutor>,
    lock_data_cache: PhpProp<Option<std::rc::Rc<IndexMap<BString, PhpMixed>>>>,
    virtual_file_written: PhpProp<bool>,
    repository_manager: PhpProp<Option<std::rc::Rc<dyn RepositoryManagerInterface>>>,
}

#[php_binding(r"Composer\Package\Locker", members = static)]
impl Locker {
    /// Initializes packages locker.
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        lock_file: JsonFile,
        installation_manager: std::rc::Rc<InstallationManager>,
        composer_file_contents: impl AsRef<[u8]>,
        process: std::rc::Rc<ProcessExecutor>,
    ) -> Self {
        let composer_file_contents = composer_file_contents.as_ref();
        Self {
            io,
            lock_file,
            installation_manager,
            hash: bstr::BString::from(&hash("md5", composer_file_contents)[..]),
            content_hash: Self::get_content_hash(composer_file_contents).unwrap_or_default(),
            loader: ArrayLoader::new(None, true),
            dumper: ArrayDumper::new(),
            process,
            lock_data_cache: PhpProp::new(None),
            virtual_file_written: PhpProp::new(false),
            repository_manager: PhpProp::new(None),
        }
    }

    /// Enables keeping http headers out of the lock file, they are restored from the repository config when loading it
    #[php(skip)]
    pub fn set_repository_manager(
        &self,
        repository_manager: std::rc::Rc<dyn RepositoryManagerInterface>,
    ) {
        self.repository_manager.set(Some(repository_manager));
    }

    pub fn get_json_file(&self) -> &JsonFile {
        &self.lock_file
    }

    /// Returns the md5 hash of the sorted content of the composer file.
    pub fn get_content_hash(
        #[php(decode = BString)] composer_file_contents: impl AsRef<[u8]>,
    ) -> anyhow::Result<BString> {
        let content = JsonFile::parse_json(
            Some(composer_file_contents),
            Some(bstr::BStr::new("composer.json")),
        )?;
        let content_map: IndexMap<BString, PhpMixed> = match &content {
            PhpMixed::Array(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => IndexMap::new(),
        };

        let relevant_keys = [
            B("name"),
            B("version"),
            B("require"),
            B("require-dev"),
            B("conflict"),
            B("replace"),
            B("provide"),
            B("minimum-stability"),
            B("prefer-stable"),
            B("repositories"),
            B("extra"),
        ];

        let mut relevant_content: IndexMap<BString, PhpMixed> = content_map
            .iter()
            .filter(|(key, _)| relevant_keys.contains(&key.as_slice()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let mut relevant_config: IndexMap<BString, PhpMixed> = IndexMap::new();
        // policy changes which versions an update may pick, so changing it should flag the lock as outdated
        for key in ["platform", "policy"] {
            if let Some(value) = content_map
                .get(B("config"))
                .and_then(|config| config.as_array())
                .and_then(|config| config.get(B(key)))
                && !matches!(value, PhpMixed::Null)
            {
                relevant_config.insert(key.into(), value.clone());
            }
        }
        if !relevant_config.is_empty() {
            relevant_content.insert("config".into(), PhpMixed::Array(relevant_config));
        }

        ksort(&mut relevant_content);

        Ok(hash(
            "md5",
            &JsonFile::encode_with_options(
                &PhpMixed::Array(relevant_content.into_iter().collect()),
                JsonEncodeOptions::none(),
            )?,
        ))
    }

    /// Checks whether locker has been locked (lockfile found).
    pub fn is_locked(&self) -> bool {
        if !self.virtual_file_written.cloned() && !self.lock_file.exists() {
            return false;
        }

        let data_result = self.get_lock_data();
        if let Ok(data) = data_result {
            return data.contains_key(B("packages"));
        }
        false
    }

    /// Checks whether the lock file is still up to date with the current hash
    pub fn is_fresh(&self) -> anyhow::Result<bool> {
        let lock = self.lock_file.read()?;
        let lock_map: IndexMap<BString, PhpMixed> = match lock {
            PhpMixed::Array(m) => m.into_iter().collect(),
            _ => IndexMap::new(),
        };

        let content_hash = lock_map.get(B("content-hash"));
        if let Some(content_hash) = content_hash
            && !empty(content_hash)
        {
            // There is a content hash key, use that instead of the file hash
            return Ok(self.content_hash == content_hash.as_string().unwrap_or_default());
        }

        // BC support for old lock files without content-hash
        let lock_hash = lock_map.get(B("hash"));
        if let Some(lock_hash) = lock_hash
            && !empty(lock_hash)
        {
            return Ok(self.hash == lock_hash.as_string().unwrap_or_default());
        }

        // should not be reached unless the lock file is corrupted, so assume it's out of date
        Ok(false)
    }

    /// Searches and returns an array of locked packages, retrieved from registered repositories.
    pub fn get_locked_repository(
        &self,
        with_dev_reqs: bool,
    ) -> anyhow::Result<LockArrayRepositoryHandle> {
        let lock_data = self.get_lock_data()?;
        let packages: LockArrayRepositoryHandle =
            LockArrayRepositoryHandle::new(LockArrayRepository::new(vec![])?);

        let mut locked_packages = lock_data
            .get(B("packages"))
            .cloned()
            .unwrap_or(PhpMixed::List(vec![]));
        if with_dev_reqs {
            if let Some(packages_dev) = lock_data.get(B("packages-dev")).cloned() {
                locked_packages = array_merge(locked_packages, packages_dev);
            } else {
                return Err(RuntimeException::new(BString::from("The lock file does not contain require-dev information, run install with the --no-dev option or delete it and run shirabe update to generate a new lock file."))
                .into());
            }
        }

        if empty(&locked_packages) {
            return Ok(packages);
        }

        let has_name = if let PhpMixed::List(list) = &locked_packages {
            list.first()
                .map(|v| match v {
                    PhpMixed::Array(m) => m.contains_key(B("name")),
                    _ => false,
                })
                .unwrap_or(false)
        } else {
            false
        };
        if has_name {
            let mut package_by_name: IndexMap<BString, BasePackageHandle> = IndexMap::new();
            if let PhpMixed::List(list) = locked_packages {
                for info in list {
                    if let PhpMixed::Array(m) = info {
                        let info_map: IndexMap<BString, PhpMixed> =
                            m.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                        let package = self.loader.load(info_map, None)?;
                        if let Some(repository_manager) = self.repository_manager.cloned() {
                            repository_manager.restore_http_headers(package.clone())?;
                        }
                        packages.add_package(package.clone())?;
                        package_by_name.insert(package.get_name(), package.clone());

                        if let Some(alias) = package.as_alias() {
                            let alias_of: BasePackageHandle = alias.get_alias_of().into();
                            package_by_name.insert(alias_of.get_name(), alias_of);
                        }
                    }
                }
            }

            if let Some(aliases) = lock_data.get(B("aliases"))
                && let PhpMixed::List(alias_list) = aliases
            {
                for alias in alias_list {
                    if let PhpMixed::Array(m) = alias {
                        let alias_pkg_name = m
                            .get(B("package"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default();
                        if let Some(base_pkg) = package_by_name.get(alias_pkg_name) {
                            let alias_of = base_pkg.as_complete_package().expect(
                                    "CompleteAliasPackage requires aliasOf to be a real CompletePackage",
                                );
                            let alias_pkg = CompleteAliasPackageHandle::new(
                                alias_of,
                                BString::from(
                                    m.get(B("alias_normalized"))
                                        .and_then(|v| v.as_string())
                                        .unwrap_or_default(),
                                ),
                                BString::from(
                                    m.get(B("alias"))
                                        .and_then(|v| v.as_string())
                                        .unwrap_or_default(),
                                ),
                            )?;
                            alias_pkg.set_root_package_alias(true);
                            packages.add_package(alias_pkg.into())?;
                        }
                    }
                }
            }

            return Ok(packages);
        }

        Err(RuntimeException::new(BString::from(
            "Your composer.lock is invalid. Run \"shirabe update\" to generate a new one.",
        ))
        .into())
    }

    pub fn get_dev_package_names(&self) -> anyhow::Result<Vec<BString>> {
        let mut names: Vec<BString> = vec![];
        let lock_data = self.get_lock_data()?;
        if let Some(PhpMixed::List(list)) = lock_data.get(B("packages-dev")) {
            for package in list {
                if let PhpMixed::Array(m) = package {
                    names.push(strtolower(
                        m.get(B("name"))
                            .and_then(|v| v.as_string())
                            .unwrap_or_default(),
                    ));
                }
            }
        }

        Ok(names)
    }

    /// Returns the platform requirements stored in the lock file
    pub fn get_platform_requirements(
        &self,
        with_dev_reqs: bool,
    ) -> anyhow::Result<IndexMap<BString, Link>> {
        let lock_data = self.get_lock_data()?;
        let mut requirements: IndexMap<BString, Link> = IndexMap::new();

        let platform_value = lock_data.get(B("platform"));
        if let Some(platform_value) = platform_value
            && !empty(platform_value)
        {
            requirements = self.loader.parse_links(
                bstr::BStr::new("__root__"),
                bstr::BStr::new("1.0.0"),
                Link::TYPE_REQUIRE,
                match platform_value {
                    PhpMixed::Array(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                    _ => IndexMap::new(),
                },
            )?;
        }

        let platform_dev_value = lock_data.get(B("platform-dev"));
        if with_dev_reqs
            && let Some(platform_dev_value) = platform_dev_value
            && !empty(platform_dev_value)
        {
            let dev_requirements = self.loader.parse_links(
                bstr::BStr::new("__root__"),
                bstr::BStr::new("1.0.0"),
                Link::TYPE_REQUIRE,
                match platform_dev_value {
                    PhpMixed::Array(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                    _ => IndexMap::new(),
                },
            )?;

            for (k, v) in dev_requirements {
                requirements.insert(k, v);
            }
        }

        Ok(requirements)
    }

    pub fn get_minimum_stability(&self) -> anyhow::Result<BString> {
        let lock_data = self.get_lock_data()?;

        Ok(BString::from(
            lock_data
                .get(B("minimum-stability"))
                .and_then(|v| v.as_string())
                .unwrap_or("stable".into()),
        ))
    }

    /// The values are BasePackage::STABILITIES ints, written verbatim by set_lock_data,
    /// despite the upstream `@return array<string, string>` docblock.
    pub fn get_stability_flags(&self) -> anyhow::Result<IndexMap<BString, i64>> {
        let lock_data = self.get_lock_data()?;

        Ok(lock_data
            .get(B("stability-flags"))
            .and_then(|v| match v {
                PhpMixed::Array(m) => Some(
                    m.iter()
                        .map(|(k, v)| (k.clone(), v.as_int().unwrap_or(0)))
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default())
    }

    pub fn get_prefer_stable(&self) -> anyhow::Result<Option<bool>> {
        let lock_data = self.get_lock_data()?;

        // return null if not set to allow caller logic to choose the
        // right behavior since old lock files have no prefer-stable
        Ok(lock_data.get(B("prefer-stable")).and_then(|v| v.as_bool()))
    }

    pub fn get_prefer_lowest(&self) -> anyhow::Result<Option<bool>> {
        let lock_data = self.get_lock_data()?;

        Ok(lock_data.get(B("prefer-lowest")).and_then(|v| v.as_bool()))
    }

    pub fn get_platform_overrides(&self) -> anyhow::Result<IndexMap<BString, BString>> {
        let lock_data = self.get_lock_data()?;

        Ok(lock_data
            .get(B("platform-overrides"))
            .and_then(|v| match v {
                PhpMixed::Array(m) => Some(
                    m.iter()
                        .map(|(k, v)| (k.clone(), BString::from(v.as_string().unwrap_or_default())))
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default())
    }

    pub fn get_aliases(&self) -> anyhow::Result<Vec<IndexMap<BString, BString>>> {
        let lock_data = self.get_lock_data()?;

        Ok(lock_data
            .get(B("aliases"))
            .and_then(|v| match v {
                PhpMixed::List(list) => Some(
                    list.iter()
                        .filter_map(|v| match v {
                            PhpMixed::Array(m) => Some(
                                m.iter()
                                    .map(|(k, v)| {
                                        (
                                            k.clone(),
                                            BString::from(v.as_string().unwrap_or_default()),
                                        )
                                    })
                                    .collect(),
                            ),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default())
    }

    pub fn get_plugin_api(&self) -> anyhow::Result<BString> {
        let lock_data = self.get_lock_data()?;

        Ok(BString::from(
            lock_data
                .get(B("plugin-api-version"))
                .and_then(|v| v.as_string())
                .unwrap_or("1.1.0".into()),
        ))
    }

    pub fn get_lock_data(&self) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        if let Some(cache) = self.lock_data_cache.cloned() {
            return Ok(std::rc::Rc::unwrap_or_clone(cache));
        }

        if !self.lock_file.exists() {
            return Err(LogicException::new(BString::from(
                "No lockfile found. Unable to read locked packages",
            ))
            .into());
        }

        let data_php = self.lock_file.read()?;
        let data: IndexMap<BString, PhpMixed> = match data_php {
            PhpMixed::Array(m) => m.into_iter().collect(),
            _ => IndexMap::new(),
        };
        self.lock_data_cache
            .set(Some(std::rc::Rc::new(data.clone())));
        Ok(data)
    }

    /// Locks provided data into lockfile.
    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    #[tracing::instrument(skip_all)]
    pub fn set_lock_data(
        &self,
        packages: Vec<PackageInterfaceHandle>,
        dev_packages: Option<Vec<PackageInterfaceHandle>>,
        platform_reqs: IndexMap<BString, BString>,
        platform_dev_reqs: IndexMap<BString, BString>,
        aliases: Vec<IndexMap<BString, PhpMixed>>,
        minimum_stability: &BStr,
        stability_flags: IndexMap<BString, i64>,
        prefer_stable: bool,
        prefer_lowest: bool,
        platform_overrides: IndexMap<BString, PhpMixed>,
        write: bool,
    ) -> anyhow::Result<bool> {
        // keep old default branch names normalized to DEFAULT_BRANCH_ALIAS for BC as that is how Composer 1 outputs the lock file
        // when loading the lock file the version is anyway ignored in Composer 2, so it has no adverse effect
        let aliases: Vec<IndexMap<BString, PhpMixed>> = array_map(
            |alias: &IndexMap<BString, PhpMixed>| {
                let mut alias = alias.clone();
                if matches!(
                    alias
                        .get(B("version"))
                        .and_then(|v| v.as_string())
                        .unwrap_or_default()
                        .as_bytes(),
                    b"dev-master" | b"dev-trunk" | b"dev-default"
                ) {
                    alias.insert(
                        "version".into(),
                        PhpMixed::string(VersionParser::DEFAULT_BRANCH_ALIAS.to_php_string()),
                    );
                }
                alias
            },
            &aliases,
        );

        let mut lock: IndexMap<BString, PhpMixed> = IndexMap::new();
        lock.insert(
            "_readme".into(),
            PhpMixed::List(vec![
                PhpMixed::string(
                    BString::from("This file locks the dependencies of your project to a known state"),
                ),
                PhpMixed::string(
                    BString::from("Read more about it at https://getcomposer.org/doc/01-basic-usage.md#installing-dependencies"),
                ),
                PhpMixed::string(
                    bformat!("This file is @generated automatically"),
                ),
            ]),
        );
        lock.insert(
            "content-hash".into(),
            PhpMixed::string(self.content_hash.clone()),
        );
        lock.insert("packages".into(), self.lock_packages(&packages)?);
        lock.insert("packages-dev".into(), PhpMixed::Null);
        lock.insert(
            "aliases".into(),
            PhpMixed::List(
                aliases
                    .iter()
                    .map(|m| {
                        PhpMixed::Array(m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                    })
                    .collect(),
            ),
        );
        lock.insert(
            "minimum-stability".into(),
            PhpMixed::string(minimum_stability),
        );
        lock.insert(
            "stability-flags".into(),
            PhpMixed::Array(
                stability_flags
                    .iter()
                    .map(|(k, v)| (k.clone(), PhpMixed::Int(*v)))
                    .collect(),
            ),
        );
        lock.insert("prefer-stable".into(), PhpMixed::Bool(prefer_stable));
        lock.insert("prefer-lowest".into(), PhpMixed::Bool(prefer_lowest));

        if let Some(dev_packages) = dev_packages {
            lock.insert("packages-dev".into(), self.lock_packages(&dev_packages)?);
        }

        lock.insert(
            "platform".into(),
            PhpMixed::Array(
                platform_reqs
                    .iter()
                    .map(|(k, v)| (k.clone(), PhpMixed::string(v.clone())))
                    .collect(),
            ),
        );
        lock.insert(
            "platform-dev".into(),
            PhpMixed::Array(
                platform_dev_reqs
                    .iter()
                    .map(|(k, v)| (k.clone(), PhpMixed::string(v.clone())))
                    .collect(),
            ),
        );
        if !platform_overrides.is_empty() {
            lock.insert(
                "platform-overrides".into(),
                PhpMixed::Array(platform_overrides.into_iter().collect()),
            );
        }
        lock.insert(
            "plugin-api-version".into(),
            PhpMixed::string(plugin_interface::PLUGIN_API_VERSION.to_php_string()),
        );

        let lock = self.fixup_json_data_type(lock);

        let is_locked = match self.is_locked_result() {
            Ok(b) => b,
            Err(e) => {
                if e.is_instanceof::<ParsingException>() {
                    false
                } else {
                    return Err(e);
                }
            }
        };
        let current_data = if is_locked {
            self.get_lock_data().ok()
        } else {
            None
        };
        let differs = current_data
            .as_ref()
            .map(|c| !c.iter().eq(lock.iter()))
            .unwrap_or(true);
        if !is_locked || differs {
            if write {
                self.lock_file
                    .write(PhpMixed::Array(lock.into_iter().collect()))?;
                self.lock_data_cache.set(None);
                self.virtual_file_written.set(false);
            } else {
                self.virtual_file_written.set(true);
                let parsed = JsonFile::parse_json(
                    Some(&JsonFile::encode(&PhpMixed::Array(
                        lock.into_iter().collect(),
                    ))?),
                    None,
                )?;
                let parsed_map: IndexMap<BString, PhpMixed> = match parsed {
                    PhpMixed::Array(m) => m.into_iter().collect(),
                    _ => IndexMap::new(),
                };
                self.lock_data_cache.set(Some(std::rc::Rc::new(parsed_map)));
            }

            return Ok(true);
        }

        Ok(false)
    }

    fn is_locked_result(&self) -> anyhow::Result<bool> {
        Ok(self.is_locked())
    }

    /// Updates the lock file's hash in-place from a given composer.json's JsonFile
    ///
    /// This does not reload or require any packages. If `vendor_dir` was up to date with the lock file,
    /// it is touched afterwards so it does not look older than the rewritten lock file.
    pub fn update_hash(
        &self,
        composer_json: &JsonFile,
        data_processor: Option<
            Box<dyn FnOnce(IndexMap<BString, PhpMixed>) -> IndexMap<BString, PhpMixed>>,
        >,
        vendor_dir: Option<&std::path::Path>,
    ) -> anyhow::Result<()> {
        let contents = match file_get_contents(composer_json.get_path()) {
            Ok(s) => s,
            Err(_) => {
                return Err(RuntimeException::new(bformat!(
                    "Unable to read {} contents to update the lock file hash.",
                    composer_json.get_path()
                ))
                .into());
            }
        };

        // a vendor dir older than the lock still needs an install, so leave it looking outdated
        let vendor_mtime = vendor_dir.filter(|dir| dir.is_dir()).and_then(filemtime);
        let lock_mtime = filemtime(self.lock_file.get_path());
        let vendor_up_to_date = matches!((vendor_mtime, lock_mtime), (Some(vendor_mtime), Some(lock_mtime)) if vendor_mtime >= lock_mtime);

        let lock_data_php = self.lock_file.read()?;
        let mut lock_data: IndexMap<BString, PhpMixed> = match lock_data_php {
            PhpMixed::Array(m) => m.into_iter().collect(),
            _ => IndexMap::new(),
        };
        lock_data.insert(
            "content-hash".into(),
            PhpMixed::string(Self::get_content_hash(&contents)?),
        );
        if let Some(processor) = data_processor {
            lock_data = processor(lock_data);
        }

        self.lock_file.write(PhpMixed::Array(
            self.fixup_json_data_type(lock_data).into_iter().collect(),
        ))?;
        self.lock_data_cache.set(None);
        self.virtual_file_written.set(false);

        // keeps make-style "vendor: composer.lock" rules from reinstalling, see #11405
        if vendor_up_to_date && let Some(vendor_dir) = vendor_dir {
            touch(vendor_dir);
        }
        Ok(())
    }

    /// Ensures correct data types and ordering for the JSON lock format
    fn fixup_json_data_type(
        &self,
        mut lock_data: IndexMap<BString, PhpMixed>,
    ) -> IndexMap<BString, PhpMixed> {
        for key in ["stability-flags", "platform", "platform-dev"].iter() {
            let should_replace = lock_data
                .get(B(key))
                .map(|v| match v {
                    PhpMixed::Array(m) => m.is_empty(),
                    _ => false,
                })
                .unwrap_or(false);
            if should_replace {
                // PHP: new \stdClass() — empty JSON object
                lock_data.insert(key.to_php_string(), PhpMixed::Object(IndexMap::new()));
            }
        }

        if let Some(PhpMixed::Array(m)) = lock_data.get_mut(B("stability-flags")) {
            let mut as_map: IndexMap<BString, PhpMixed> =
                m.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            ksort(&mut as_map);
            *m = as_map.into_iter().collect();
        }

        lock_data
    }

    fn lock_packages(&self, packages: &[PackageInterfaceHandle]) -> anyhow::Result<PhpMixed> {
        let mut locked: Vec<IndexMap<BString, PhpMixed>> = vec![];
        let mut packages_with_headers: Vec<BString> = vec![];

        for package in packages {
            if package.as_alias().is_some() {
                continue;
            }

            let name = package.get_pretty_name();
            let version = package.get_pretty_version();

            if name.is_empty() || version.is_empty() {
                return Err(LogicException::new(bformat!(
                    "Package \"{}\" has no version or name and can not be locked",
                    package.to_php_string()
                ))
                .into());
            }

            let mut spec = self.dumper.dump(package.clone())?;
            spec.shift_remove(B("version_normalized"));

            // always move time and published-time to the end of the package definition
            let time = spec.get(B("time")).cloned();
            spec.shift_remove(B("time"));
            let published_time = spec.shift_remove(B("published-time"));
            let time = if package.is_dev()
                && package
                    .get_installation_source()
                    .is_some_and(|s| s == "source")
            {
                // use the exact commit time of the current reference if it's a dev package
                let pkg_time = self.get_package_time(package.clone())?;
                pkg_time.map(PhpMixed::string).or(time)
            } else {
                time
            };
            if let Some(t) = time {
                spec.insert("time".into(), t);
            }
            if let Some(published_time) = published_time {
                spec.insert("published-time".into(), published_time);
            }

            spec.shift_remove(B("installation-source"));

            if let Some(repository_manager) = self.repository_manager.cloned() {
                spec = repository_manager.remove_restorable_http_headers(package.clone(), spec)?;
            }
            if spec
                .get(B("transport-options"))
                .and_then(|options| options.as_array())
                .and_then(|options| options.get(B("http")))
                .and_then(|http| http.as_array())
                .and_then(|http| http.get(B("header")))
                .is_some_and(|header| !matches!(header, PhpMixed::Null))
            {
                packages_with_headers.push(name);
            }

            locked.push(spec);
        }

        if !packages_with_headers.is_empty() {
            self.io.write_error(bformat!("<warning>The transport options of {} contain http headers which will be stored in composer.lock. If they contain credentials, configure them in auth.json or on a composer repository's options instead.</warning>", implode(", ", &packages_with_headers)));
        }

        usort(&mut locked, |a, b| {
            let comparison = strcmp(
                a.get(B("name"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
                b.get(B("name"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
            );

            if 0 != comparison {
                return comparison;
            }

            // If it is the same package, compare the versions to make the order deterministic
            strcmp(
                a.get(B("version"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
                b.get(B("version"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
            )
        });

        Ok(PhpMixed::List(
            locked
                .into_iter()
                .map(|m| PhpMixed::Array(m.into_iter().collect()))
                .collect(),
        ))
    }

    /// Returns the packages's datetime for its source reference.
    fn get_package_time(&self, package: PackageInterfaceHandle) -> anyhow::Result<Option<BString>> {
        let path = self
            .installation_manager
            .get_install_path(package.clone())?;
        if path.is_none() {
            return Ok(None);
        }
        let path = realpath(path.unwrap());
        let source_type = package.get_source_type();
        let mut datetime: Option<chrono::DateTime<chrono::Utc>> = None;

        if path.is_some()
            && in_array_loose(
                source_type.clone().unwrap_or_default(),
                &[
                    PhpMixed::string(BString::from("git")),
                    PhpMixed::string(BString::from("hg")),
                ],
            )
        {
            let source_ref = package
                .get_source_reference()
                .filter(|reference| !reference.is_empty() && reference != "0")
                .or_else(|| package.get_dist_reference())
                .unwrap_or_default();
            // a reference starting with a dash could be parsed as an option by the commands below
            if source_ref.starts_with(b"-") {
                return Ok(None);
            }
            match source_type.unwrap_or_default().as_slice() {
                b"git" => {
                    GitUtil::clean_env(&self.process)?;

                    let no_show_signature_flags =
                        GitUtil::get_no_show_signature_flags(&self.process)?;
                    let mut args: Vec<BString> =
                        vec!["-n1".into(), "--format=%ct".into(), source_ref];
                    args.extend(no_show_signature_flags);
                    let command = GitUtil::build_rev_list_command(&self.process, args)?;
                    let mut output = PhpMixed::Null;
                    if 0 == self
                        .process
                        .execute(command, &mut output, path.as_deref())?
                    {
                        let output_str = trim(&GitUtil::parse_rev_list_output(
                            output.as_string().unwrap_or_default(),
                            &self.process,
                        )?);
                        if preg_is_match(php_regex!(r"{^\s*\d+\s*$}"), &output_str) {
                            let ts = intval(&PhpMixed::string(trim(&output_str)));
                            datetime = chrono::DateTime::from_timestamp(ts, 0);
                        }
                    }
                }
                b"hg" => {
                    let mut output = PhpMixed::Null;
                    if 0 == self.process.execute(
                        vec![
                            BString::from("hg"),
                            "log".into(),
                            "--template".into(),
                            "{date|hgdate}".into(),
                            "-r".into(),
                            source_ref,
                        ],
                        &mut output,
                        path.as_deref(),
                    )? && let Some(m) = preg_match(
                        php_regex!(r"{^\s*(\d+)\s*}"),
                        output.as_string().unwrap_or_default(),
                    ) {
                        let ts = intval(&PhpMixed::string(m.get(1).unwrap_or_default()));
                        datetime = chrono::DateTime::from_timestamp(ts, 0);
                    }
                }
                _ => {}
            }
        }

        Ok(datetime.map(|d| display_to_bytes(d.format(DATE_RFC3339))))
    }

    pub fn get_missing_requirement_info(
        &self,
        package: RootPackageInterfaceHandle,
        include_dev: bool,
    ) -> anyhow::Result<Vec<BString>> {
        let mut missing_requirement_info: Vec<BString> = vec![];
        let mut missing_requirements = false;
        let mut sets: Vec<SetEntry> = vec![SetEntry {
            repo: self.get_locked_repository(false)?,
            method: BStr::new("getRequires"),
            description: BStr::new("Required"),
        }];
        if include_dev {
            sets.push(SetEntry {
                repo: self.get_locked_repository(true)?,
                method: BStr::new("getDevRequires"),
                description: BStr::new("Required (in require-dev)"),
            });
        }
        let root_repo: RepositoryInterfaceHandle = RepositoryInterfaceHandle::new(
            RootPackageRepository::new(RootPackageInterfaceHandle::dup(&package)),
        );

        for set in &sets {
            let installed_repo =
                InstalledRepository::new(vec![set.repo.clone().into(), root_repo.clone()]);

            // PHP: call_user_func([$package, $set['method']])
            let links = match set.method.as_bytes() {
                b"getRequires" => package.get_requires(),
                b"getDevRequires" => package.get_dev_requires(),
                _ => unreachable!(),
            };
            for link in links.values() {
                if PlatformRepository::is_platform_package(link.get_target()) {
                    continue;
                }
                if link.get_pretty_constraint()? == "self.version" {
                    continue;
                }
                if installed_repo
                    .find_packages_with_replacers_and_providers(
                        link.get_target(),
                        Some(FindPackageConstraint::Constraint(
                            link.get_constraint().clone(),
                        )),
                    )?
                    .is_empty()
                {
                    let results = installed_repo
                        .find_packages_with_replacers_and_providers(link.get_target(), None)?;

                    if !results.is_empty() {
                        // PHP `reset($results)` returns the first shared package; clone the handle.
                        let provider: BasePackageHandle = results.first().unwrap().clone();
                        let _ = &results;
                        let mut description = provider.get_pretty_version().to_owned();
                        if provider.get_name() != link.get_target() {
                            'outer: for (method, verb) in
                                [("getReplaces", "replaced"), ("getProvides", "provided")].iter()
                            {
                                let provider_links = match *method {
                                    "getReplaces" => provider.get_replaces(),
                                    "getProvides" => provider.get_provides(),
                                    _ => unreachable!(),
                                };
                                for provider_link in provider_links.values() {
                                    if provider_link.get_target() == link.get_target() {
                                        description = bformat!(
                                            "{verb} as {} by {} {}",
                                            provider_link.get_pretty_constraint()?,
                                            provider.get_pretty_name(),
                                            provider.get_pretty_version()
                                        );
                                        break 'outer;
                                    }
                                }
                            }
                        }
                        missing_requirement_info.push(bformat!("- {} package \"{}\" is in the lock file as \"{description}\" but that does not satisfy your constraint \"{}\".", set.description, link.get_target(), link.get_pretty_constraint()?));
                    } else {
                        missing_requirement_info.push(bformat!(
                            "- {} package \"{}\" is not present in the lock file.",
                            set.description,
                            link.get_target()
                        ));
                    }
                    missing_requirements = true;
                }
            }
        }

        if missing_requirements {
            missing_requirement_info.push(BString::from("This usually happens when composer files are incorrectly merged or the composer.json file is manually edited."));
            missing_requirement_info.push(BString::from("Read more about correctly resolving merge conflicts https://getcomposer.org/doc/articles/resolving-merge-conflicts.md"));
            missing_requirement_info.push(BString::from("and prefer using the \"require\" command over editing the composer.json file directly https://getcomposer.org/doc/03-cli.md#require--r"));
        }

        Ok(missing_requirement_info)
    }
}

// Composer's Composer::setLocker() accepts any Locker subclass, so plugins may swap in a
// replacement. The interface captures the methods reached through Composer's accessor.
#[php_binding(r"Composer\Package\Locker")]
pub trait LockerInterface: std::fmt::Debug {
    #[php(skip)]
    fn get_json_file(&self) -> &JsonFile;
    fn is_locked(&self) -> bool;
    fn is_fresh(&self) -> anyhow::Result<bool>;
    fn get_locked_repository(
        &self,
        with_dev_reqs: bool,
    ) -> anyhow::Result<LockArrayRepositoryHandle>;
    fn get_dev_package_names(&self) -> anyhow::Result<Vec<BString>>;
    fn get_platform_requirements(
        &self,
        with_dev_reqs: bool,
    ) -> anyhow::Result<IndexMap<BString, Link>>;
    fn get_minimum_stability(&self) -> anyhow::Result<BString>;
    fn get_stability_flags(&self) -> anyhow::Result<IndexMap<BString, i64>>;
    fn get_prefer_stable(&self) -> anyhow::Result<Option<bool>>;
    fn get_prefer_lowest(&self) -> anyhow::Result<Option<bool>>;
    fn get_platform_overrides(&self) -> anyhow::Result<IndexMap<BString, BString>>;
    fn get_aliases(&self) -> anyhow::Result<Vec<IndexMap<BString, BString>>>;
    fn get_plugin_api(&self) -> anyhow::Result<BString>;
    fn get_lock_data(&self) -> anyhow::Result<IndexMap<BString, PhpMixed>>;
    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    fn set_lock_data(
        &self,
        packages: Vec<PackageInterfaceHandle>,
        dev_packages: Option<Vec<PackageInterfaceHandle>>,
        platform_reqs: IndexMap<BString, BString>,
        platform_dev_reqs: IndexMap<BString, BString>,
        aliases: Vec<IndexMap<BString, PhpMixed>>,
        minimum_stability: &BStr,
        stability_flags: IndexMap<BString, i64>,
        prefer_stable: bool,
        prefer_lowest: bool,
        platform_overrides: IndexMap<BString, PhpMixed>,
        write: bool,
    ) -> anyhow::Result<bool>;
    #[php(skip)]
    fn update_hash(
        &self,
        composer_json: &JsonFile,
        data_processor: Option<
            Box<dyn FnOnce(IndexMap<BString, PhpMixed>) -> IndexMap<BString, PhpMixed>>,
        >,
        vendor_dir: Option<&std::path::Path>,
    ) -> anyhow::Result<()>;
    fn get_missing_requirement_info(
        &self,
        package: RootPackageInterfaceHandle,
        include_dev: bool,
    ) -> anyhow::Result<Vec<BString>>;
}

impl LockerInterface for Locker {
    fn get_json_file(&self) -> &JsonFile {
        self.get_json_file()
    }

    fn is_locked(&self) -> bool {
        self.is_locked()
    }

    fn is_fresh(&self) -> anyhow::Result<bool> {
        self.is_fresh()
    }

    fn get_locked_repository(
        &self,
        with_dev_reqs: bool,
    ) -> anyhow::Result<LockArrayRepositoryHandle> {
        self.get_locked_repository(with_dev_reqs)
    }

    fn get_dev_package_names(&self) -> anyhow::Result<Vec<BString>> {
        self.get_dev_package_names()
    }

    fn get_platform_requirements(
        &self,
        with_dev_reqs: bool,
    ) -> anyhow::Result<IndexMap<BString, Link>> {
        self.get_platform_requirements(with_dev_reqs)
    }

    fn get_minimum_stability(&self) -> anyhow::Result<BString> {
        self.get_minimum_stability()
    }

    fn get_stability_flags(&self) -> anyhow::Result<IndexMap<BString, i64>> {
        self.get_stability_flags()
    }

    fn get_prefer_stable(&self) -> anyhow::Result<Option<bool>> {
        self.get_prefer_stable()
    }

    fn get_prefer_lowest(&self) -> anyhow::Result<Option<bool>> {
        self.get_prefer_lowest()
    }

    fn get_platform_overrides(&self) -> anyhow::Result<IndexMap<BString, BString>> {
        self.get_platform_overrides()
    }

    fn get_aliases(&self) -> anyhow::Result<Vec<IndexMap<BString, BString>>> {
        self.get_aliases()
    }

    fn get_plugin_api(&self) -> anyhow::Result<BString> {
        self.get_plugin_api()
    }

    fn get_lock_data(&self) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
        self.get_lock_data()
    }

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    fn set_lock_data(
        &self,
        packages: Vec<PackageInterfaceHandle>,
        dev_packages: Option<Vec<PackageInterfaceHandle>>,
        platform_reqs: IndexMap<BString, BString>,
        platform_dev_reqs: IndexMap<BString, BString>,
        aliases: Vec<IndexMap<BString, PhpMixed>>,
        minimum_stability: &BStr,
        stability_flags: IndexMap<BString, i64>,
        prefer_stable: bool,
        prefer_lowest: bool,
        platform_overrides: IndexMap<BString, PhpMixed>,
        write: bool,
    ) -> anyhow::Result<bool> {
        self.set_lock_data(
            packages,
            dev_packages,
            platform_reqs,
            platform_dev_reqs,
            aliases,
            minimum_stability,
            stability_flags,
            prefer_stable,
            prefer_lowest,
            platform_overrides,
            write,
        )
    }

    fn update_hash(
        &self,
        composer_json: &JsonFile,
        data_processor: Option<
            Box<dyn FnOnce(IndexMap<BString, PhpMixed>) -> IndexMap<BString, PhpMixed>>,
        >,
        vendor_dir: Option<&std::path::Path>,
    ) -> anyhow::Result<()> {
        self.update_hash(composer_json, data_processor, vendor_dir)
    }

    fn get_missing_requirement_info(
        &self,
        package: RootPackageInterfaceHandle,
        include_dev: bool,
    ) -> anyhow::Result<Vec<BString>> {
        self.get_missing_requirement_info(package, include_dev)
    }
}

struct SetEntry {
    repo: LockArrayRepositoryHandle,
    method: &'static BStr,
    description: &'static BStr,
}
