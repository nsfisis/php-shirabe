//! ref: composer/src/Composer/Plugin/PluginManager.php sha1:c9a5c9f61864f01d35326249d4286567f3e86d00

use crate::autoload::ClassLoader;
use crate::composer::{ComposerHandle, ComposerWeakHandle, PartialComposerHandle};
use crate::config::{AllowPlugins, Config};
use crate::factory::DisablePlugins;
use crate::installer::InstallerInterface;
use crate::io::{DEBUG, IOInterface, IOInterfaceWrite};
use crate::package::version::VersionParser;
use crate::package::{
    BasePackageHandle, LockerInterface, PackageInterfaceHandle, RootPackageInterfaceHandle,
    base_package,
};
use crate::php_worker::proxy::{
    PhpCapabilityProxy, PhpCommandProviderProxy, PhpPluginProxy, new_capability_object,
    php_installer_proxy,
};
use crate::php_worker::rpc::entity::entity_value;
use crate::php_worker::runtime::PhpRuntime;
use crate::php_worker::throwable::throw_into_error;
use crate::plugin::capability::Capability;
use crate::plugin::{PluginBlockedException, PluginInterface, plugin_interface};
use crate::repository::{
    FilesystemRepository, InstalledRepository, InstalledRepositoryInterfaceHandle,
    RepositoryInterfaceHandle, RepositoryUtils, RootPackageRepository,
};
use crate::util::PackageSorter;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    Catch as _, CmpOp, E_USER_DEPRECATED, E_WARNING, Error, ErrorException, PHP_EOL, PhpMixed,
    RuntimeException, TypeError, UnexpectedValueException, bformat, boolval, dirname,
    display_to_bytes, empty, file_get_contents, get_debug_type, implode, ksort, path_from_bytes,
    path_to_bytes, php_regex, preg_is_match, preg_quote, preg_replace_with_limit_and_count,
    strrpos, strtr_array, substr, trigger_error, trim_chars, var_export, var_export_str,
    version_compare,
};
use shirabe_semver::constraint::SimpleConstraint;
use shirabe_symfony_console::input::InputValue;

/// A value of the `$ctorArgs` array `getPluginCapability()` hands to a capability's constructor.
/// Composer passes its `Composer` and `IOInterface` instances; any other value is plain data.
#[derive(Debug, Clone)]
pub enum CapabilityArgument {
    Composer(ComposerHandle),
    IO(std::rc::Rc<dyn IOInterface>),
    Value(PhpMixed),
}

#[derive(Debug)]
pub struct PluginManager {
    composer: ComposerWeakHandle,
    io: std::rc::Rc<dyn IOInterface>,
    global_composer: Option<PartialComposerHandle>,
    version_parser: VersionParser,
    disable_plugins: DisablePlugins,
    plugins: Vec<std::rc::Rc<dyn PluginInterface>>,
    registered_plugins: IndexMap<BString, Vec<PluginOrInstaller>>,
    allow_plugin_rules: Option<IndexMap<BString, bool>>,
    allow_global_plugin_rules: Option<IndexMap<BString, bool>>,
    running_in_global_dir: bool,
    autoloaded_packages: IndexMap<BString, bool>,
    /// packages not seen as installed yet, with whether they are global
    missing_autoload_packages: IndexMap<BString, (PackageInterfaceHandle, bool)>,
    plugin_api_version_override: Option<BString>,
}

#[derive(Debug)]
pub enum PluginOrInstaller {
    Plugin(std::rc::Rc<dyn PluginInterface>),
    Installer(std::rc::Rc<dyn InstallerInterface>),
}

/// PHP `private static $classCounter = 0;`.
static CLASS_COUNTER: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

impl PluginManager {
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        composer: ComposerWeakHandle,
        global_composer: Option<PartialComposerHandle>,
        disable_plugins: DisablePlugins,
    ) -> anyhow::Result<Self> {
        let composer_rc = composer
            .upgrade()
            .expect("PluginManager must not outlive Composer");
        let allow_plugins_config = composer_rc.get_config().get_allow_plugins()?;
        let locker = composer_rc.get_locker();
        let allow_plugin_rules = Self::parse_allowed_plugins(allow_plugins_config, Some(&*locker));
        let allow_global_plugin_rules = Self::parse_allowed_plugins(
            match &global_composer {
                Some(gc) => gc.get_config().get_allow_plugins()?,
                None => AllowPlugins::Bool(false),
            },
            None,
        );
        Ok(Self {
            io,
            composer,
            global_composer,
            version_parser: VersionParser::new(),
            disable_plugins,
            plugins: vec![],
            registered_plugins: IndexMap::new(),
            allow_plugin_rules,
            allow_global_plugin_rules,
            running_in_global_dir: false,
            autoloaded_packages: IndexMap::new(),
            missing_autoload_packages: IndexMap::new(),
            plugin_api_version_override: None,
        })
    }

    /// For testing only: makes `get_plugin_api_version` report `version` instead of the
    /// compiled-in constant, the seam PHPUnit obtains from
    /// `getMockBuilder(PluginManager::class)->onlyMethods(['getPluginApiVersion'])`.
    pub fn __set_plugin_api_version(&mut self, version: &BStr) {
        self.plugin_api_version_override = Some(version.to_owned());
    }

    pub fn set_running_in_global_dir(&mut self, running_in_global_dir: bool) {
        self.running_in_global_dir = running_in_global_dir;
    }

    /// Upgrades the weak Composer back-reference to a full handle. PHP holds a strong
    /// `Composer`; the Rust port keeps it weak to break the Composer/PluginManager cycle.
    fn composer_full(&self) -> ComposerHandle {
        self.composer
            .upgrade()
            .expect("PluginManager must not outlive Composer")
    }

    /// Loads all plugins from currently installed plugin packages
    pub fn load_installed_plugins(&mut self) -> anyhow::Result<()> {
        // TODO(plugin): plugin loading is part of the plugin API
        if !self.are_plugins_disabled(BStr::new("local")) {
            let repo = self
                .composer_full()
                .get_repository_manager()
                .get_local_repository();
            self.load_repository(
                &repo,
                false,
                Some(self.composer_full().get_package().clone()),
            )?;
        }

        if self.global_composer.is_some() && !self.are_plugins_disabled(BStr::new("global")) {
            let repo = self
                .global_composer
                .as_ref()
                .unwrap()
                .get_repository_manager()
                .get_local_repository();
            self.load_repository(&repo, true, None)?;
        }
        Ok(())
    }

    /// Deactivate all plugins from currently installed plugin packages
    pub fn deactivate_installed_plugins(&mut self) -> anyhow::Result<()> {
        // TODO(plugin): deactivation is part of the plugin API
        if !self.are_plugins_disabled(BStr::new("local")) {
            let repo = self
                .composer_full()
                .get_repository_manager()
                .get_local_repository();
            self.deactivate_repository(&repo, false)?;
        }

        if self.global_composer.is_some() && !self.are_plugins_disabled(BStr::new("global")) {
            let repo = self
                .global_composer
                .as_ref()
                .unwrap()
                .get_repository_manager()
                .get_local_repository();
            self.deactivate_repository(&repo, true)?;
        }

        Ok(())
    }

    /// Gets all currently active plugin instances
    pub fn get_plugins(&self) -> &[std::rc::Rc<dyn PluginInterface>] {
        &self.plugins
    }

    /// Gets all currently active plugin instances
    ///
    /// internal — Plugin package names which are currently active
    pub fn get_registered_plugins(&self) -> Vec<BString> {
        self.registered_plugins.keys().cloned().collect()
    }

    /// Gets global composer or null when main composer is not fully loaded
    pub fn get_global_composer(&self) -> Option<&PartialComposerHandle> {
        self.global_composer.as_ref()
    }

    /// Register a plugin package, activate it etc.
    fn should_autoload_package(&mut self, package: &PackageInterfaceHandle, path: &BStr) -> bool {
        let key = bformat!("{}:{}:{}", package.get_name(), package.get_version(), path);
        if self.autoloaded_packages.contains_key(&key) {
            return false;
        }

        self.autoloaded_packages.insert(key, true);

        true
    }

    pub fn register_package(
        &mut self,
        package: PackageInterfaceHandle,
        fail_on_missing_classes: bool,
        is_global_plugin: bool,
    ) -> anyhow::Result<()> {
        // TODO(plugin): registerPackage drives the actual plugin loading via eval()
        if self.are_plugins_disabled(if is_global_plugin {
            BStr::new("global")
        } else {
            BStr::new("local")
        }) {
            self.io.write_error(bformat!(
                "<warning>The \"{}\" plugin was not loaded as plugins are disabled.</warning>",
                package.get_name()
            ));

            return Ok(());
        }

        if package.get_type() == "composer-plugin" {
            let requires_map = package.get_requires();
            let mut requires_composer: Option<&shirabe_semver::constraint::AnyConstraint> = None;
            for (_k, link) in requires_map.iter() {
                if "composer-plugin-api" == link.get_target() {
                    requires_composer = Some(link.get_constraint());
                    break;
                }
            }

            let requires_composer = match requires_composer {
                Some(r) => r,
                None => {
                    return Err(RuntimeException::new(bformat!("Plugin {} is missing a require statement for a version of the composer-plugin-api package.", package.get_name())).into());
                }
            };

            let current_plugin_api_version = self.get_plugin_api_version();
            let current_plugin_api_constraint = SimpleConstraint::new(
                "==",
                self.version_parser
                    .normalize(&current_plugin_api_version, None)?,
                None,
            );

            if requires_composer.get_pretty_string() == self.get_plugin_api_version() {
                self.io.write_error(bformat!("<warning>The \"{}\" plugin requires composer-plugin-api {}, this *WILL* break in the future and it should be fixed ASAP (require ^{} instead for example).</warning>", package.get_name(), self.get_plugin_api_version(), self.get_plugin_api_version()));
            } else if !requires_composer.matches(&current_plugin_api_constraint.into()) {
                self.io.write_error(bformat!("<warning>The \"{}\" plugin {}was skipped because it requires a Plugin API version (\"{}\") that does not match your Shirabe installation (\"{current_plugin_api_version}\"). You may need to run shirabe update with the \"--no-plugins\" option.</warning>", package.get_name(), if is_global_plugin || self.running_in_global_dir { "(installed globally) " } else { "" }, requires_composer.get_pretty_string()));
                return Ok(());
            }

            if package.get_name() == "symfony/flex"
                && preg_is_match(php_regex!("{^[0-9.]+$}"), package.get_version())
                && version_compare(package.get_version(), "1.9.8", CmpOp::Lt)
            {
                self.io.write_error(bformat!("<warning>The \"{}\" plugin {}was skipped because it is not compatible with Composer 2+. Make sure to update it to version 1.9.8 or greater.</warning>", package.get_name(), if is_global_plugin || self.running_in_global_dir { "(installed globally) " } else { "" }));
                return Ok(());
            }
        }

        let plugin_optional = package
            .get_extra()
            .get(B("plugin-optional"))
            .map(|v| v.as_bool() == Some(true))
            .unwrap_or(false);
        if !self.is_plugin_allowed(package.get_name(), is_global_plugin, plugin_optional, true)? {
            self.io.write_error_with_verbosity(
                bformat!(
                    "Skipped loading \"{}\" {}as it is not in config.allow-plugins",
                    package.get_name(),
                    if is_global_plugin || self.running_in_global_dir {
                        "(installed globally) "
                    } else {
                        ""
                    }
                ),
                DEBUG,
            );
            return Ok(());
        }

        let old_installer_plugin = package.get_type() == "composer-installer";

        if self.registered_plugins.contains_key(&package.get_name()) {
            return Ok(());
        }

        let extra = package.get_extra();
        let class_value = extra.get(B("class"));
        let class_is_empty = empty(&class_value);
        if class_is_empty {
            return Err(UnexpectedValueException::new(bformat!("Error while installing {}, composer-plugin packages should have a class defined in their extra key to be usable.", package.get_pretty_name())).into());
        }
        // PHP: is_array($extra['class']) ? $extra['class'] : [$extra['class']] — an associative
        // array iterates its values too.
        let classes: Vec<PhpMixed> = match class_value {
            Some(PhpMixed::List(items)) => items.clone(),
            Some(PhpMixed::Array(map)) => map.values().cloned().collect(),
            Some(other) => vec![other.clone()],
            None => unreachable!("empty() above rejected a missing extra.class"),
        };

        let composer = self.composer_full();
        let local_repo = composer.get_repository_manager().get_local_repository();
        let global_repo = self
            .global_composer
            .as_ref()
            .map(|gc| gc.get_repository_manager().get_local_repository());

        let root_package = RootPackageInterfaceHandle::dup(&composer.get_package());

        // clear files autoload rules from the root package as the root dependencies are not
        // necessarily all present yet when booting this runtime autoloader
        let mut root_package_autoloads = std::rc::Rc::unwrap_or_clone(root_package.get_autoload());
        root_package_autoloads.insert("files".into(), PhpMixed::List(vec![]));
        root_package.set_autoload(root_package_autoloads);
        let mut root_package_autoloads =
            std::rc::Rc::unwrap_or_clone(root_package.get_dev_autoload());
        root_package_autoloads.insert("files".into(), PhpMixed::List(vec![]));
        root_package.set_dev_autoload(root_package_autoloads);

        let root_package_repo =
            RepositoryInterfaceHandle::new(RootPackageRepository::new(root_package.clone()));
        let installed_repo = InstalledRepository::new(vec![local_repo.clone(), root_package_repo]);
        if let Some(global_repo) = &global_repo {
            installed_repo.add_repository(global_repo.clone());
        }

        let mut autoload_packages: IndexMap<BString, PackageInterfaceHandle> = IndexMap::new();
        autoload_packages.insert(package.get_name(), package.clone());
        let autoload_packages =
            self.collect_dependencies(&installed_repo, autoload_packages, package.clone())?;

        let root_package_as_package: PackageInterfaceHandle = root_package.clone().into();
        let mut autoloads: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)> = vec![];
        if self.should_autoload_package(&root_package_as_package, BStr::new("")) {
            autoloads.push((
                root_package_as_package.clone(),
                Some(std::path::PathBuf::new()),
            ));
        }
        for (_name, autoload_package) in &autoload_packages {
            if autoload_package.ptr_eq(&root_package_as_package) {
                continue;
            }

            let is_global_package = match &global_repo {
                Some(gr) => gr.has_package(autoload_package.clone())?,
                None => false,
            };
            // the installer deciding where a dependency lives may not be registered yet (it can even be
            // provided by the plugin being loaded here), so skip what it does not see as installed
            if !autoload_package.ptr_eq(&package)
                && !self.is_package_installed(autoload_package.clone(), is_global_package)?
            {
                self.missing_autoload_packages.insert(
                    autoload_package.get_name(),
                    (autoload_package.clone(), is_global_package),
                );
                continue;
            }
            let install_path =
                self.get_install_path(autoload_package.clone(), is_global_package)?;
            let install_path = match install_path {
                Some(p) => p,
                None => continue,
            };
            // call shouldAutoloadPackage first here to ensure the plugin package gets marked in the autoloadedPackages array
            if self
                .should_autoload_package(autoload_package, path_to_bytes(&install_path).as_bstr())
                || autoload_package.ptr_eq(&package)
            {
                autoloads.push((autoload_package.clone(), Some(install_path)));
            }
        }

        assert!(
            !autoloads.is_empty(),
            "At least the plugin package should always be autoloaded for the code below to work"
        );

        if let Err(e) = self.load_plugin_classes(
            autoloads,
            root_package.clone(),
            &package,
            classes,
            old_installer_plugin,
            fail_on_missing_classes,
            is_global_plugin,
        ) {
            let Some(error) = e.catch::<Error>() else {
                return Err(e);
            };
            // name the culprit as a raw ParseError/TypeError does not say a plugin is involved
            let message = bformat!(
                "The \"{}\" plugin {}failed to load: {} in {}:{}{PHP_EOL}You can run Composer with the \"--no-plugins\" option to bypass it, for example to update or remove it.",
                package.get_name(),
                if is_global_plugin || self.running_in_global_dir {
                    "(installed globally) "
                } else {
                    ""
                },
                error.get_message(),
                error.get_file(),
                error.get_line(),
            );
            return Err(RuntimeException::with_code_and_previous(
                message,
                0,
                Some(std::sync::Arc::new(e)),
            )
            .into());
        }

        // retry the packages missing so far (for any plugin) as the plugin may have registered the installer which knows where they are
        let mut autoloads: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)> = vec![];
        for (name, (missing_package, is_global_package)) in self.missing_autoload_packages.clone() {
            if !self.is_package_installed(missing_package.clone(), is_global_package)? {
                continue;
            }
            self.missing_autoload_packages.shift_remove(&name);
            let install_path = self.get_install_path(missing_package.clone(), is_global_package)?;
            if let Some(install_path) = install_path
                && self.should_autoload_package(
                    &missing_package,
                    path_to_bytes(&install_path).as_bstr(),
                )
            {
                autoloads.push((missing_package, Some(install_path)));
            }
        }
        if !autoloads.is_empty() {
            self.register_autoloads(autoloads, root_package)?;
        }

        Ok(())
    }

    /// The body of the `try` block of PHP's `registerPackage()`.
    #[allow(clippy::too_many_arguments)]
    fn load_plugin_classes(
        &mut self,
        autoloads: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        root_package: RootPackageInterfaceHandle,
        package: &PackageInterfaceHandle,
        classes: Vec<PhpMixed>,
        old_installer_plugin: bool,
        fail_on_missing_classes: bool,
        is_global_plugin: bool,
    ) -> anyhow::Result<()> {
        let composer = self.composer_full();
        let class_loader = self.register_autoloads(autoloads, root_package)?;

        // The plugin code runs in the PHP worker, on the Composer PHP runtime (contracts like
        // PluginInterface).
        let php = PhpRuntime::new(composer.get_config());

        for class in classes {
            // PHP: class_exists() under strict_types rejects a non-string entry with a TypeError.
            let Some(class) = class.as_string() else {
                return Err(TypeError::new(bformat!(
                    "class_exists(): Argument #1 ($class) must be of type string, {} given",
                    get_debug_type(&class)
                ))
                .into());
            };
            let mut class = BString::from(class);
            if php.class_exists(class.as_bstr(), false)? {
                class = trim_chars(&class, "\\");
                // PHP: findFile() answers false, which file_get_contents() under strict_types
                // rejects with a TypeError.
                let Some(path) = class_loader.find_file(&class)? else {
                    return Err(TypeError::new(
                        "file_get_contents(): Argument #1 ($filename) must be of type string, bool given",
                    )
                    .into());
                };
                // PHP: the warning of a failed read becomes an ErrorException through Composer's
                // error handler.
                // TODO(php-semantics): the reason is the text of Rust's io::Error rather than
                // PHP's stream error message.
                let code = match file_get_contents(path_from_bytes(&path)) {
                    Ok(code) => code,
                    Err(error) => {
                        return Err(ErrorException::new(
                            bformat!(
                                "file_get_contents({path}): Failed to open stream: {}",
                                display_to_bytes(error)
                            ),
                            0,
                            E_WARNING,
                            BString::default(),
                            0,
                            None,
                        )
                        .into());
                    }
                };
                let class_counter = CLASS_COUNTER.load(std::sync::atomic::Ordering::Relaxed);
                let separator_pos = strrpos(&class, "\\");
                let mut class_name = class.clone();
                // PHP: `if ($separatorPos)` — position 0 is falsy and keeps the full name.
                if let Some(separator_pos) = separator_pos
                    && separator_pos != 0
                {
                    class_name = substr(&class, (separator_pos + 1) as i64, None);
                }
                let code = preg_replace_with_limit_and_count(
                    bformat!(
                        "{{^((?:(?:final|readonly)\\s+)*(?:\\s*))class\\s+({})}}mi",
                        preg_quote(&class_name, None)
                    ),
                    bformat!("$1class $2_composer_tmp{class_counter}"),
                    &code,
                    1,
                    None,
                );
                let mut replacements: IndexMap<BString, BString> = IndexMap::new();
                replacements.insert(BString::from("__FILE__"), var_export_str(&path, true));
                replacements.insert(
                    BString::from("__DIR__"),
                    var_export_str(dirname(&path), true),
                );
                replacements.insert(BString::from("__CLASS__"), var_export_str(&class, true));
                let code = strtr_array(&code, &replacements);
                let code =
                    preg_replace_with_limit_and_count(r"/^\s*<\?(php)?/i", "", &code, 1, None);
                php.eval(code)?;
                class = bformat!("{class}_composer_tmp{class_counter}");
                CLASS_COUNTER.store(class_counter + 1, std::sync::atomic::Ordering::Relaxed);
            }

            if old_installer_plugin {
                if !php.is_a_class(
                    class.as_bstr(),
                    BStr::new("Composer\\Installer\\InstallerInterface"),
                )? {
                    return Err(RuntimeException::new(bformat!("Could not activate plugin \"{}\" as \"{class}\" does not implement Composer\\Installer\\InstallerInterface", package.get_name()))
                    .into());
                }
                self.io.write_error(bformat!("<warning>Loading \"{}\" {}which is a legacy composer-installer built for Composer 1.x, it is likely to cause issues as you are running Composer 2.x.</warning>", package.get_name(), if is_global_plugin || self.running_in_global_dir {
                        "(installed globally) "
                    } else {
                        ""
                    }));
                let composer = self.composer_full();
                let handle = php.new_object(
                    class.as_bstr(),
                    vec![
                        entity_value(&self.io).map_err(throw_into_error)?,
                        entity_value(&composer).map_err(throw_into_error)?,
                    ],
                )?;
                let installer = php_installer_proxy(handle);
                composer
                    .get_installation_manager()
                    .add_installer(installer.clone());
                self.registered_plugins
                    .entry(package.get_name())
                    .or_default()
                    .push(PluginOrInstaller::Installer(installer));
            } else if php.class_exists(class.as_bstr(), true)? {
                if !php.is_a_class(
                    class.as_bstr(),
                    BStr::new("Composer\\Plugin\\PluginInterface"),
                )? {
                    return Err(RuntimeException::new(bformat!("Could not activate plugin \"{}\" as \"{class}\" does not implement Composer\\Plugin\\PluginInterface", package.get_name()))
                    .into());
                }
                let handle = php.new_object(class.as_bstr(), vec![])?;
                let plugin: std::rc::Rc<dyn PluginInterface> =
                    std::rc::Rc::new(PhpPluginProxy::new(handle));
                self.add_plugin(plugin.clone(), is_global_plugin, Some(package.clone()))?;
                self.registered_plugins
                    .entry(package.get_name())
                    .or_default()
                    .push(PluginOrInstaller::Plugin(plugin));
            } else if fail_on_missing_classes {
                return Err(UnexpectedValueException::new(bformat!(
                    "Plugin {} could not be initialized, class not found: {class}",
                    package.get_name()
                ))
                .into());
            }
        }

        Ok(())
    }

    fn register_autoloads(
        &self,
        autoloads: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        root_package: RootPackageInterfaceHandle,
    ) -> anyhow::Result<std::rc::Rc<ClassLoader>> {
        let composer = self.composer_full();
        let generator = composer.get_autoload_generator();
        let map = generator.parse_autoloads(autoloads, root_package, PhpMixed::Bool(false));
        let vendor_dir = composer.get_config().get_path("vendor-dir")?;
        let php = PhpRuntime::new(composer.get_config());
        FilesystemRepository::prime_installed_versions_for_vendor_dir(&php, vendor_dir.as_bstr())?;
        let class_loader = generator.create_loader(&map, Some(vendor_dir))?;
        ClassLoader::register(&class_loader, false);

        if let Some(files) = map.get(B("files")).and_then(|v| v.as_array()) {
            for (file_identifier, file) in files {
                // exclude laminas/laminas-zendframework-bridge:src/autoload.php as it breaks Composer in some conditions
                // see https://github.com/composer/composer/issues/10349 and https://github.com/composer/composer/issues/10401
                // this hack can be removed once this deprecated package stop being installed
                if file_identifier == "7e9bd612cc444b3eed788ebbe46263a0" {
                    continue;
                }
                let file = file.as_string().unwrap_or_else(|| {
                    panic!("autoload files entry {file_identifier:?} is not a string path")
                });
                php.composer_require(file_identifier.as_bstr(), file)?;
            }
        }

        Ok(class_loader)
    }

    /// Deactivates a plugin package
    pub fn deactivate_package(&mut self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        if !self.registered_plugins.contains_key(&package.get_name()) {
            return Ok(());
        }

        // PHP unsets registeredPlugins only after the loop; a deactivate() throw must leave the
        // entry observable, so removal happens last here too.
        let name = package.get_name();
        let count = self
            .registered_plugins
            .get(&name)
            .map(|entries| entries.len())
            .unwrap_or(0);
        for index in 0..count {
            let plugin = match &self.registered_plugins.get(&name).unwrap()[index] {
                PluginOrInstaller::Plugin(p) => Some(p.clone()),
                PluginOrInstaller::Installer(_) => None,
            };
            match plugin {
                Some(p) => self.remove_plugin(&p)?,
                None => {
                    let composer = self.composer_full();
                    let installation_manager = composer.get_installation_manager();
                    if let PluginOrInstaller::Installer(inst) =
                        &self.registered_plugins.get(&name).unwrap()[index]
                    {
                        installation_manager.remove_installer(&**inst);
                    }
                }
            }
        }
        self.registered_plugins.shift_remove(&name);
        Ok(())
    }

    /// Uninstall a plugin package
    pub fn uninstall_package(&mut self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        if !self.registered_plugins.contains_key(&package.get_name()) {
            return Ok(());
        }

        // PHP unsets registeredPlugins only after the loop, as in deactivate_package.
        let name = package.get_name();
        let count = self
            .registered_plugins
            .get(&name)
            .map(|entries| entries.len())
            .unwrap_or(0);
        for index in 0..count {
            let plugin = match &self.registered_plugins.get(&name).unwrap()[index] {
                PluginOrInstaller::Plugin(p) => Some(p.clone()),
                PluginOrInstaller::Installer(_) => None,
            };
            match plugin {
                Some(p) => {
                    self.remove_plugin(&p)?;
                    self.uninstall_plugin(&p)?;
                }
                None => {
                    let composer = self.composer_full();
                    let installation_manager = composer.get_installation_manager();
                    if let PluginOrInstaller::Installer(inst) =
                        &self.registered_plugins.get(&name).unwrap()[index]
                    {
                        installation_manager.remove_installer(&**inst);
                    }
                }
            }
        }
        self.registered_plugins.shift_remove(&name);
        Ok(())
    }

    /// Returns the version of the internal composer-plugin-api package.
    fn get_plugin_api_version(&self) -> BString {
        match &self.plugin_api_version_override {
            Some(version) => version.clone(),
            None => plugin_interface::PLUGIN_API_VERSION.to_owned(),
        }
    }

    /// Adds a plugin, activates it and registers it with the event dispatcher
    pub fn add_plugin(
        &mut self,
        plugin: std::rc::Rc<dyn PluginInterface>,
        is_global_plugin: bool,
        source_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<()> {
        if self.are_plugins_disabled(if is_global_plugin {
            BStr::new("global")
        } else {
            BStr::new("local")
        }) {
            return Ok(());
        }

        match &source_package {
            None => {
                trigger_error(
                    "Calling PluginManager::addPlugin without $sourcePackage is deprecated, if you are using this please get in touch with us to explain the use case",
                    E_USER_DEPRECATED,
                );
            }
            Some(sp) => {
                let plugin_optional = sp
                    .get_extra()
                    .get(B("plugin-optional"))
                    .map(|v| v.as_bool() == Some(true))
                    .unwrap_or(false);
                if !self.is_plugin_allowed(
                    sp.get_name(),
                    is_global_plugin,
                    plugin_optional,
                    true,
                )? {
                    self.io.write_error_with_verbosity(
                        bformat!("Skipped loading \"{} from {}\" {} as it is not in config.allow-plugins", plugin.get_class_name(), sp.get_name(), if is_global_plugin || self.running_in_global_dir {
                                "(installed globally) "
                            } else {
                                ""
                            }),
                        DEBUG,
                    );
                    return Ok(());
                }
            }
        }

        let mut details: Vec<BString> = vec![];
        if let Some(sp) = source_package.as_ref() {
            details.push(bformat!("from {}", sp.get_name()));
        }
        if is_global_plugin || self.running_in_global_dir {
            details.push("installed globally".into());
        }
        self.io.write_error_with_verbosity(
            bformat!(
                "Loading plugin {}{}",
                plugin.get_class_name(),
                if !details.is_empty() {
                    bformat!(" ({})", implode(", ", &details))
                } else {
                    BString::default()
                }
            ),
            DEBUG,
        );
        self.plugins.push(plugin.clone());
        plugin.activate(self.composer_full(), self.io.clone())?;

        if let Some(subscriber) = plugin.as_event_subscriber() {
            let event_dispatcher = self.composer_full().get_event_dispatcher();
            let result = event_dispatcher.add_subscriber(subscriber);
            result?;
        }
        Ok(())
    }

    /// Removes a plugin, deactivates it and removes any listener the plugin has set on the plugin instance
    pub fn remove_plugin(
        &mut self,
        plugin: &std::rc::Rc<dyn PluginInterface>,
    ) -> anyhow::Result<()> {
        // PHP uses identity (`===`) comparison via array_search($plugin, $this->plugins, true).
        let index = self
            .plugins
            .iter()
            .position(|p| std::rc::Rc::ptr_eq(p, plugin));
        let index = match index {
            Some(i) => i,
            None => return Ok(()),
        };

        self.io.write_error_with_verbosity(
            bformat!("Unloading plugin {}", plugin.get_class_name()),
            DEBUG,
        );
        let removed = self.plugins.remove(index);
        removed.deactivate(self.composer_full(), self.io.clone())?;

        // PHP passes the plugin object itself, which the subscriber accessor stands for:
        // `addSubscriber` is the only source of listeners capturing a plugin object today.
        // TODO(plugin): a plugin registering `[$this, 'method']` listeners directly through an
        // EventDispatcher proxy would have no removal path here; no such RPC surface exists yet.
        let subscriber = removed
            .as_event_subscriber()
            .map(|s| s.as_callable_object());
        if let Some(subscriber) = subscriber {
            let event_dispatcher = self.composer_full().get_event_dispatcher();
            event_dispatcher.remove_listener(&*subscriber);
        }
        Ok(())
    }

    /// Notifies a plugin it is being uninstalled and should clean up
    pub fn uninstall_plugin(
        &self,
        plugin: &std::rc::Rc<dyn PluginInterface>,
    ) -> anyhow::Result<()> {
        self.io.write_error_with_verbosity(
            bformat!("Uninstalling plugin {}", plugin.get_class_name()),
            DEBUG,
        );
        plugin.uninstall(self.composer_full(), self.io.clone())?;
        Ok(())
    }

    fn load_repository(
        &mut self,
        repo: &RepositoryInterfaceHandle,
        is_global_repo: bool,
        root_package: Option<RootPackageInterfaceHandle>,
    ) -> anyhow::Result<()> {
        let packages = repo.get_packages()?;

        let mut weights: IndexMap<BString, i64> = IndexMap::new();
        for package in &packages {
            if package.get_type() == "composer-plugin" {
                let extra = package.get_extra();
                if package.get_name() == "composer/installers"
                    || extra
                        .get(B("plugin-modifies-install-path"))
                        .map(|v| v.as_bool() == Some(true))
                        .unwrap_or(false)
                {
                    weights.insert(package.get_name(), -10000);
                }
            }
        }

        let sorted_packages = PackageSorter::sort_packages(packages.to_vec(), weights);
        let required_packages: Vec<BasePackageHandle> = if !is_global_repo {
            // PHP: $requiredPackages = RepositoryUtils::filterRequiredPackages($packages, $rootPackage, true);
            let bucket: Vec<BasePackageHandle> = vec![];
            RepositoryUtils::filter_required_packages(
                packages.as_slice(),
                root_package.unwrap().into(),
                true,
                bucket,
            )
        } else {
            vec![]
        };

        for package in &sorted_packages {
            let cp = match package.as_complete_package() {
                Some(cp) => cp,
                None => continue,
            };

            let pkg_type = package.get_type();
            if pkg_type != "composer-plugin" && pkg_type != "composer-installer" {
                continue;
            }

            // PHP: !in_array($package, $requiredPackages, true) — identity-based comparison.
            // Both `sorted_packages` and `required_packages` are package handles, so compare
            // by shared-Rc pointer identity.
            let package_addr = package.ptr_id();
            let in_required = required_packages
                .iter()
                .any(|rp| rp.ptr_id() == package_addr);
            if !is_global_repo
                && !in_required
                && !self.is_plugin_allowed(package.get_name(), false, true, false)?
            {
                self.io.write_error(bformat!("<warning>The \"{}\" plugin was not loaded as it is not listed in allow-plugins and is not required by the root package anymore.</warning>", package.get_name()));
                continue;
            }

            if "composer-plugin" == package.get_type() {
                self.register_package(package.clone(), false, is_global_repo)?;
            // Backward compatibility
            } else if "composer-installer" == package.get_type() {
                self.register_package(package.clone(), false, is_global_repo)?;
            }
            let _ = cp;
        }
        Ok(())
    }

    fn deactivate_repository(
        &mut self,
        repo: &RepositoryInterfaceHandle,
        _is_global_repo: bool,
    ) -> anyhow::Result<()> {
        let packages = repo.get_packages()?;
        // PHP: $sortedPackages = array_reverse(PackageSorter::sortPackages($packages));
        let mut sorted_packages = PackageSorter::sort_packages(packages.to_vec(), IndexMap::new());
        sorted_packages.reverse();

        for package in &sorted_packages {
            if package.as_complete_package().is_none() {
                continue;
            }
            if "composer-plugin" == package.get_type() {
                self.deactivate_package(package.clone())?;
            // Backward compatibility
            } else if "composer-installer" == package.get_type() {
                self.deactivate_package(package.clone())?;
            }
        }

        Ok(())
    }

    fn collect_dependencies(
        &self,
        installed_repo: &InstalledRepository,
        mut collected: IndexMap<BString, PackageInterfaceHandle>,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<IndexMap<BString, PackageInterfaceHandle>> {
        // TODO(plugin): used by registerPackage to assemble plugin dependency autoload map
        for (_k, require_link) in package.get_requires().iter() {
            for required_package in installed_repo.find_packages_with_replacers_and_providers(
                bstr::BStr::new(require_link.get_target()),
                None,
            )? {
                if !collected.contains_key(&required_package.get_name()) {
                    collected.insert(required_package.get_name(), required_package.clone());
                    collected = self.collect_dependencies(
                        installed_repo,
                        collected,
                        required_package.clone(),
                    )?;
                }
            }
        }

        Ok(collected)
    }

    /// Checked before get_install_path as some installers only know install paths once is_installed was called
    fn is_package_installed(
        &self,
        package: PackageInterfaceHandle,
        global: bool,
    ) -> anyhow::Result<bool> {
        let composer = if global {
            self.global_composer
                .clone()
                .expect("a global package comes from the global composer")
        } else {
            self.composer_full().upcast()
        };
        let repo = InstalledRepositoryInterfaceHandle::from_repository_handle(
            &composer.get_repository_manager().get_local_repository(),
        );

        composer
            .get_installation_manager()
            .is_package_installed(&repo, package)
    }

    /// Retrieves the path a package is installed to.
    fn get_install_path(
        &mut self,
        package: PackageInterfaceHandle,
        global: bool,
    ) -> anyhow::Result<Option<std::path::PathBuf>> {
        if !global {
            return self
                .composer_full()
                .get_installation_manager()
                .get_install_path(package);
        }

        // PHP: assert(null !== $this->globalComposer);
        self.global_composer
            .as_ref()
            .unwrap()
            .get_installation_manager()
            .get_install_path(package)
    }

    fn get_capability_implementation_class_name(
        &self,
        plugin: &dyn PluginInterface,
        capability: &BStr,
    ) -> anyhow::Result<Option<BString>> {
        let capable = match plugin.as_capable() {
            Some(c) => c,
            None => return Ok(None),
        };

        let capabilities = capable.get_capabilities()?;

        // PHP: !empty($capabilities[$capability]) && is_string($capabilities[$capability]) && trim($capabilities[$capability])
        if let Some(value) = capabilities.get(B(capability))
            && !empty(value)
            && let PhpMixed::String(s) = value
        {
            let trimmed = trim_chars(s, " \t\n\r\0\u{0B}");
            if boolval(&trimmed) {
                return Ok(Some(trimmed));
            }
        }

        // PHP: array_key_exists($capability, $capabilities) && (empty(...) || !is_string(...)
        // || !trim(...)). Once the first branch has declined, a present key always fails one
        // of the three disjuncts, so a present key unconditionally throws here.
        if let Some(value) = capabilities.get(B(capability)) {
            return Err(UnexpectedValueException::new(bformat!(
                "Plugin {} provided invalid capability class name(s), got {}",
                plugin.get_class_name(),
                var_export(value, true)
            ))
            .into());
        }

        Ok(None)
    }

    pub fn get_plugin_capability(
        &self,
        plugin: &std::rc::Rc<dyn PluginInterface>,
        capability_class_name: &BStr,
        ctor_args: IndexMap<BString, CapabilityArgument>,
    ) -> anyhow::Result<Option<Box<dyn Capability>>> {
        let capability_class = match self
            .get_capability_implementation_class_name(&**plugin, capability_class_name)?
        {
            Some(c) => c,
            None => return Ok(None),
        };

        // PHP: if (!class_exists($capabilityClass))
        let php = PhpRuntime::new(self.composer_full().get_config());
        if !php.class_exists(capability_class.as_bstr(), true)? {
            return Err(RuntimeException::new(bformat!("Cannot instantiate Capability, as class {capability_class} from plugin {} does not exist.", plugin.get_class_name()))
            .into());
        }

        if !php.is_a_class(
            capability_class.as_bstr(),
            BStr::new("Composer\\Plugin\\Capability\\Capability"),
        )? || !php.is_a_class(capability_class.as_bstr(), capability_class_name)?
        {
            return Err(RuntimeException::new(bformat!("Class {capability_class} must implement both Composer\\Plugin\\Capability\\Capability and {capability_class_name}."))
            .into());
        }

        // PHP: $ctorArgs['plugin'] = $plugin;
        // PHP: return new $capabilityClass($ctorArgs);
        let handle = new_capability_object(&php, capability_class.as_bstr(), ctor_args, plugin)?;

        match capability_class_name.as_bytes() {
            b"Composer\\Plugin\\Capability\\CommandProvider" => {
                Ok(Some(Box::new(PhpCommandProviderProxy::new(handle))))
            }
            b"Composer\\Plugin\\Capability\\Capability" => {
                Ok(Some(Box::new(PhpCapabilityProxy::new(handle))))
            }
            // A capability interface outside composer-plugin-api that the instanceof checks
            // accepted (the plugin ships its own): no Rust adapter exists for its methods.
            other => Err(RuntimeException::new(bformat!(
                "capability {other} is recognized but not yet adapted"
            ))
            .into()),
        }
    }

    pub fn get_plugin_capabilities(
        &self,
        capability_class_name: &BStr,
        ctor_args: IndexMap<BString, CapabilityArgument>,
    ) -> anyhow::Result<Vec<Box<dyn Capability>>> {
        let mut capabilities: Vec<Box<dyn Capability>> = vec![];
        for plugin in self.get_plugins() {
            if let Some(capability) =
                self.get_plugin_capability(plugin, capability_class_name, ctor_args.clone())?
            {
                capabilities.push(capability);
            }
        }

        Ok(capabilities)
    }

    fn parse_allowed_plugins(
        allow_plugins_config: AllowPlugins,
        locker: Option<&dyn LockerInterface>,
    ) -> Option<IndexMap<BString, bool>> {
        // PHP: [] === $allowPluginsConfig && $locker !== null && $locker->isLocked() && version_compare($locker->getPluginApi(), '2.2.0', '<')
        let is_empty_array =
            matches!(&allow_plugins_config, AllowPlugins::Rules(rules) if rules.is_empty());
        let plugin_api_under_2_2_0 = if is_empty_array {
            match locker {
                Some(l) => {
                    if l.is_locked() {
                        let api = l.get_plugin_api().unwrap_or_default();
                        version_compare(&api, "2.2.0", CmpOp::Lt)
                    } else {
                        false
                    }
                }
                None => false,
            }
        } else {
            false
        };
        if is_empty_array && locker.is_some() && plugin_api_under_2_2_0 {
            return None;
        }

        if allow_plugins_config == AllowPlugins::Bool(true) {
            let mut m: IndexMap<BString, bool> = IndexMap::new();
            m.insert(BString::from("{}"), true);
            return Some(m);
        }

        if allow_plugins_config == AllowPlugins::Bool(false) {
            let mut m: IndexMap<BString, bool> = IndexMap::new();
            m.insert(BString::from("{}"), false);
            return Some(m);
        }

        let mut rules: IndexMap<BString, bool> = IndexMap::new();
        if let AllowPlugins::Rules(arr) = &allow_plugins_config {
            for (pattern, allow) in arr {
                rules.insert(
                    base_package::package_name_to_regexp(pattern),
                    allow.as_bool().unwrap_or(false),
                );
            }
        }

        Some(rules)
    }

    pub fn are_plugins_disabled(&self, r#type: &BStr) -> bool {
        matches!(
            (&self.disable_plugins, r#type.as_bytes()),
            (DisablePlugins::All, _)
                | (DisablePlugins::Local, b"local")
                | (DisablePlugins::Global, b"global")
        )
    }

    pub fn disable_plugins(&mut self) {
        self.disable_plugins = DisablePlugins::All;
    }

    pub fn is_plugin_allowed(
        &mut self,
        package: impl AsRef<[u8]>,
        is_global_plugin: bool,
        optional: bool,
        prompt: bool,
    ) -> anyhow::Result<bool> {
        let package = BStr::new(package.as_ref());
        // TODO(plugin): allow-plugins authorization flow with interactive prompt
        let rules: &mut Option<IndexMap<BString, bool>> = if is_global_plugin {
            &mut self.allow_global_plugin_rules
        } else {
            &mut self.allow_plugin_rules
        };

        // This is a BC mode for lock files created pre-Composer-2.2 where the expectation of
        // an allow-plugins config being present cannot be made.
        if rules.is_none() {
            if !self.io.is_interactive() {
                return Err(RuntimeException::new(BString::from(
                    "Your composer.lock was generated before the allow-plugins security feature was introduced and your composer.json does not define allow-plugins. Run \"shirabe update --lock\" locally and commit the updated composer.lock, then add an explicit allow-plugins section to composer.json. See https://getcomposer.org/allow-plugins",
                ))
                .into());
            }

            // keep going and prompt the user
            *rules = Some(IndexMap::new());
        }

        let rules_snapshot: Vec<(BString, bool)> = rules
            .as_ref()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        for (pattern, allow) in &rules_snapshot {
            if preg_is_match(pattern, package) {
                return Ok(*allow);
            }
        }

        if package == "composer/package-versions-deprecated" {
            return Ok(false);
        }

        if self.io.is_interactive() && prompt {
            // TODO(plugin): interactive consent flow — preserved as a stub. PHP picks
            // $this->globalComposer's config when is_global_plugin; the stub uses the
            // local composer's config in both cases.
            let config = self
                .composer
                .upgrade()
                .expect("PluginManager must not outlive Composer")
                .get_config();

            self.io.write_error(bformat!("<warning>{package}{} contains a Composer plugin which is currently not in your allow-plugins config. See https://getcomposer.org/allow-plugins</warning>", if is_global_plugin || self.running_in_global_dir { " (installed globally)" } else { "" }));
            let mut attempts = 0;
            loop {
                // do not allow more than 5 prints of the help message, at some point assume the
                // input is not interactive and bail defaulting to a disabled plugin
                let default = "?";
                if attempts > 5 {
                    self.io.write_error("Too many failed prompts, aborting.");
                    break;
                }

                let answer = self.io.ask(
                    bformat!("Do you trust \"<fg=green;options=bold>{package}</>\" to execute code and wish to enable it now? (writes \"allow-plugins\" to composer.json) [<comment>y,n,d,?</comment>] "),
                    InputValue::from(default),
                )?;
                let answer_str: &[u8] = answer.as_string().unwrap_or_default();
                match answer_str {
                    b"y" | b"n" | b"d" => {
                        let allow = answer_str == b"y";

                        // persist answer in current rules to avoid prompting again if the package gets reloaded
                        rules
                            .as_mut()
                            .unwrap()
                            .insert(base_package::package_name_to_regexp(package), allow);

                        // persist answer in composer.json if it wasn't simply discarded
                        if answer_str == b"y" || answer_str == b"n" {
                            let allow_plugins_value = config.get("allow-plugins")?;
                            if let Some(arr) = allow_plugins_value.as_array() {
                                let mut allow_plugins = arr.clone();
                                allow_plugins.insert(BString::from(package), PhpMixed::Bool(allow));
                                if config.get_truthy("sort-packages")? {
                                    ksort(&mut allow_plugins);
                                }
                                config.get_config_source().add_config_setting(
                                    bstr::BStr::new("allow-plugins"),
                                    PhpMixed::Array(allow_plugins.clone()),
                                )?;
                                let mut inner = IndexMap::new();
                                inner
                                    .insert("allow-plugins".into(), PhpMixed::Array(allow_plugins));
                                let mut config_section = IndexMap::new();
                                config_section.insert("config".into(), PhpMixed::Array(inner));
                                config.merge(&config_section, Config::SOURCE_UNKNOWN);
                            }
                        }

                        return Ok(allow);
                    }
                    _ => {
                        attempts += 1;
                        let messages = vec![
                            BString::from(
                                "y - add package to allow-plugins in composer.json and let it run immediately",
                            ),
                            BString::from(
                                "n - add package (as disallowed) to allow-plugins in composer.json to suppress further prompts",
                            ),
                            BString::from(
                                "d - discard this, do not change composer.json and do not allow the plugin to run",
                            ),
                            BString::from("? - print help"),
                        ];
                        for m in &messages {
                            self.io.write_error(m);
                        }
                    }
                }
            }
        } else if optional {
            return Ok(false);
        }

        Err(PluginBlockedException::new(bformat!("{package}{} contains a Composer plugin which is blocked by your allow-plugins config. You may add it to the list if you consider it safe.\nYou can run \"shirabe {}config --no-plugins allow-plugins.{package} [true|false]\" to enable it (true) or disable it explicitly and suppress this exception (false)\nSee https://getcomposer.org/allow-plugins", if is_global_plugin || self.running_in_global_dir { " (installed globally)" } else { "" }, if is_global_plugin || self.running_in_global_dir { "global " } else { "" })).into())
    }
}
