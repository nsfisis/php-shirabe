//! `composerRequire()` is ported to `__shirabe_composer_require()` in shirabe-php-rpc, not here.
//!
//! ref: composer/src/Composer/Autoload/AutoloadGenerator.php sha1:aff1fe7e837c9ba34b4d06d815453e2d1e9cd0b6

use crate::autoload::ClassLoader;
use crate::config::{Config, PlatformCheck};
use crate::event_dispatcher::{EventDispatcher, EventFlags};
use crate::filter::platform_requirement_filter::{
    IgnoreAllPlatformRequirementFilter, PlatformRequirementFilterFactory,
    PlatformRequirementFilterInterface,
};
use crate::installer::InstallationManagerInterface;
use crate::io::{IOInterface, IOInterfaceWrite, NullIO};
use crate::json::JsonFile;
use crate::package::{LockerInterface, PackageInterfaceHandle, RootPackageInterfaceHandle};
use crate::repository::RepositoryInterfaceHandle;
use crate::script::ScriptEvents;
use crate::util::{Filesystem, PackageSorter, Platform};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_class_map_generator::class_map::ClassMap;
use shirabe_class_map_generator::class_map_generator::ClassMapGenerator;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PHP_SERVER, PhpMixed, PhpProp, PregMatches,
    RuntimeException, ToPhpString, array_keys, array_map, array_merge_map, array_merge_recursive,
    array_shift, array_slice_strs, array_unique, bformat, bin2hex, bwrite, count, empty, explode,
    file_exists, file_get_contents, hash, implode, intval, is_array, is_dir, ksort, ltrim,
    ltrim_chars, path_from_bytes, path_to_bytes, php_regex, preg_is_match, preg_match, preg_quote,
    preg_replace, preg_replace_callback, random_bytes, realpath, str_replace, strlen, strpos,
    strtr, strtr_array, substr, substr_count, trim_chars, unlink, utf8_text, var_export,
};
use shirabe_semver::constraint::Bound;
use shirabe_symfony_console::formatter::OutputFormatter;

#[derive(Debug)]
pub struct AutoloadGenerator {
    event_dispatcher: std::rc::Rc<EventDispatcher>,
    io: std::rc::Rc<dyn IOInterface>,
    dev_mode: PhpProp<Option<bool>>,
    class_map_authoritative: PhpProp<bool>,
    apcu: PhpProp<bool>,
    apcu_prefix: PhpProp<Option<BString>>,
    dry_run: PhpProp<bool>,
    run_scripts: PhpProp<bool>,
    platform_requirement_filter: PhpProp<std::rc::Rc<dyn PlatformRequirementFilterInterface>>,
}

impl AutoloadGenerator {
    pub fn new(
        event_dispatcher: std::rc::Rc<EventDispatcher>,
        io: Option<std::rc::Rc<dyn IOInterface>>,
    ) -> Self {
        let io: std::rc::Rc<dyn IOInterface> =
            io.unwrap_or_else(|| std::rc::Rc::new(NullIO::new()));

        Self {
            event_dispatcher,
            io,
            dev_mode: PhpProp::new(None),
            class_map_authoritative: PhpProp::new(false),
            apcu: PhpProp::new(false),
            apcu_prefix: PhpProp::new(None),
            dry_run: PhpProp::new(false),
            run_scripts: PhpProp::new(false),
            platform_requirement_filter: PhpProp::new(
                PlatformRequirementFilterFactory::ignore_nothing(),
            ),
        }
    }

    pub fn set_dev_mode(&self, dev_mode: bool) {
        self.dev_mode.set(Some(dev_mode));
    }

    /// Whether generated autoloader considers the class map authoritative.
    pub fn set_class_map_authoritative(&self, class_map_authoritative: bool) {
        self.class_map_authoritative.set(class_map_authoritative);
    }

    /// Whether generated autoloader considers APCu caching.
    pub fn set_apcu(&self, apcu: bool, apcu_prefix: Option<BString>) {
        self.apcu.set(apcu);
        self.apcu_prefix.set(apcu_prefix);
    }

    /// Whether to run scripts or not
    pub fn set_run_scripts(&self, run_scripts: bool) {
        self.run_scripts.set(run_scripts);
    }

    /// Whether to run in drymode or not
    pub fn set_dry_run(&self, dry_run: bool) {
        self.dry_run.set(dry_run);
    }

    pub fn set_platform_requirement_filter(
        &self,
        platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface>,
    ) {
        self.platform_requirement_filter
            .set(platform_requirement_filter);
    }

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    #[tracing::instrument(skip_all)]
    pub fn dump(
        &self,
        config: &Config,
        local_repo: RepositoryInterfaceHandle,
        root_package: RootPackageInterfaceHandle,
        installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
        target_dir: &BStr,
        scan_psr_packages: bool,
        suffix: Option<BString>,
        locker: Option<std::rc::Rc<dyn LockerInterface>>,
        strict_ambiguous: bool,
    ) -> anyhow::Result<ClassMap> {
        let mut scan_psr_packages = scan_psr_packages;
        if self.class_map_authoritative.cloned() {
            // Force scanPsrPackages when classmap is authoritative
            scan_psr_packages = true;
        }

        // auto-set devMode based on whether dev dependencies are installed or not
        if self.dev_mode.cloned().is_none() {
            // we assume no-dev mode if no vendor dir is present or it is too old to contain dev information
            self.dev_mode.set(Some(false));

            let installed_json = JsonFile::new(
                path_from_bytes(&bformat!(
                    "{}/composer/installed.json",
                    config.get_path("vendor-dir")?.as_bstr()
                )),
                None,
                None,
            )?;
            if installed_json.exists() {
                let installed_json_data = installed_json.read()?;
                if let Some(arr) = installed_json_data.as_array()
                    && let Some(dev) = arr.get(B("dev"))
                {
                    self.dev_mode.set(dev.as_bool());
                }
            }
        }

        if self.run_scripts.cloned() {
            // set COMPOSER_DEV_MODE in case not set yet so it is available in the dump-autoload event listeners
            if PHP_SERVER
                .lock()
                .unwrap()
                .get("COMPOSER_DEV_MODE")
                .is_none()
            {
                Platform::put_env(
                    "COMPOSER_DEV_MODE",
                    if self.dev_mode.cloned().unwrap_or(false) {
                        "1"
                    } else {
                        "0"
                    },
                )?;
            }

            self.event_dispatcher.dispatch_script(
                ScriptEvents::PRE_AUTOLOAD_DUMP,
                self.dev_mode.cloned().unwrap_or(false),
                vec![],
                EventFlags {
                    optimize: Some(scan_psr_packages),
                    ..Default::default()
                },
            )?;
        }

        let mut class_map_generator = ClassMapGenerator::new(vec![
            BString::from("php"),
            BString::from("inc"),
            BString::from("hh"),
        ]);
        class_map_generator.avoid_duplicate_scans(None);

        let filesystem = Filesystem::new(None);
        let vendor_dir = config.get_path("vendor-dir")?;
        filesystem.ensure_directory_exists(path_from_bytes(&vendor_dir))?;
        // Do not remove double realpath() calls.
        // Fixes failing Windows realpath() implementation.
        // See https://bugs.php.net/bug.php?id=72738
        let base_path = filesystem.normalize_path(
            realpath(realpath(Platform::get_cwd(false).unwrap_or_default()).unwrap_or_default())
                .unwrap_or_default(),
        );
        let vendor_path = filesystem.normalize_path(
            realpath(realpath(path_from_bytes(&vendor_dir)).unwrap_or_default())
                .unwrap_or_default(),
        );
        // PHP raises the TypeError for a non-boolean value only where getAutoloadRealFile()
        // receives it.
        let use_global_include_path = config.get_strict_bool("use-include-path");
        let prepend_autoloader = if config.get_prepend_autoloader()? {
            BStr::new("true")
        } else {
            BStr::new("false")
        };
        let target_dir =
            std::path::PathBuf::from(path_from_bytes(&bformat!("{vendor_path}/{target_dir}")));
        filesystem.ensure_directory_exists(&target_dir)?;

        let vendor_path_code = filesystem.find_shortest_path_code(
            realpath(&target_dir).unwrap_or_default(),
            &vendor_path,
            true,
            false,
            false,
        )?;
        let vendor_path_to_target_dir_code = filesystem.find_shortest_path_code(
            &vendor_path,
            realpath(&target_dir).unwrap_or_default(),
            true,
            false,
            false,
        )?;

        let app_base_dir_code =
            filesystem.find_shortest_path_code(&vendor_path, &base_path, true, false, false)?;
        let app_base_dir_code = str_replace("__DIR__", "$vendorDir", &app_base_dir_code);

        let mut namespaces_file = bformat!(
            "<?php\n\n// autoload_namespaces.php @generated by Composer\n\n$vendorDir = {vendor_path_code};\n$baseDir = {app_base_dir_code};\n\nreturn array(\n"
        );

        let mut psr4_file = bformat!(
            "<?php\n\n// autoload_psr4.php @generated by Composer\n\n$vendorDir = {vendor_path_code};\n$baseDir = {app_base_dir_code};\n\nreturn array(\n"
        );

        // Collect information from all packages.
        let package_map = self.build_package_map(
            installation_manager,
            root_package.clone(),
            local_repo.get_canonical_packages()?,
        )?;
        let dev_package_names = local_repo.get_dev_package_names()?;
        let filtered_dev_packages: PhpMixed = if self.dev_mode.cloned().unwrap_or(false) {
            // if dev mode is enabled, then we do not filter any dev packages out so disable this entirely
            PhpMixed::Bool(false)
        } else {
            // if the list of dev package names is available we use that straight, otherwise pass true which means use legacy algo to figure them out
            if !dev_package_names.is_empty() {
                PhpMixed::List(
                    dev_package_names
                        .iter()
                        .map(|s| PhpMixed::string(s.clone()))
                        .collect(),
                )
            } else {
                PhpMixed::Bool(true)
            }
        };
        let autoloads = self.parse_autoloads(
            package_map
                .iter()
                .map(|(p, s)| (p.clone(), s.clone()))
                .collect(),
            root_package.clone(),
            filtered_dev_packages,
        );

        // Process the 'psr-0' base directories.
        let psr0_map = autoloads
            .get(B("psr-0"))
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut namespaces_values: IndexMap<BString, Vec<BString>> = IndexMap::new();
        for (namespace, paths) in &psr0_map {
            let mut exported_paths: Vec<BString> = vec![];
            let mut path_values: Vec<BString> = vec![];
            if let Some(p_list) = paths.as_list() {
                for path in p_list {
                    let (code, value) = self.get_path_code_and_value(
                        &filesystem,
                        &base_path,
                        &vendor_path,
                        path.as_string().unwrap_or_default(),
                    )?;
                    exported_paths.push(code);
                    path_values.push(value);
                }
            }
            namespaces_values.insert(namespace.clone(), path_values);
            let exported_prefix = var_export(&PhpMixed::String(namespace.clone()), true);
            bwrite!(namespaces_file, "    {exported_prefix} => ");
            bwrite!(
                namespaces_file,
                "array({}),\n",
                implode(", ", &exported_paths)
            );
        }
        namespaces_file.extend_from_slice(b");\n");

        // Process the 'psr-4' base directories.
        let psr4_map = autoloads
            .get(B("psr-4"))
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut psr4_values: IndexMap<BString, Vec<BString>> = IndexMap::new();
        for (namespace, paths) in &psr4_map {
            let mut exported_paths: Vec<BString> = vec![];
            let mut path_values: Vec<BString> = vec![];
            if let Some(p_list) = paths.as_list() {
                for path in p_list {
                    let (code, value) = self.get_path_code_and_value(
                        &filesystem,
                        &base_path,
                        &vendor_path,
                        path.as_string().unwrap_or_default(),
                    )?;
                    exported_paths.push(code);
                    path_values.push(value);
                }
            }
            psr4_values.insert(namespace.clone(), path_values);
            let exported_prefix = var_export(&PhpMixed::String(namespace.clone()), true);
            bwrite!(psr4_file, "    {exported_prefix} => ");
            bwrite!(psr4_file, "array({}),\n", implode(", ", &exported_paths));
        }
        psr4_file.extend_from_slice(b");\n");

        // add custom psr-0 autoloading if the root package has a target dir
        let mut target_dir_loader: Option<BString> = None;
        let main_autoload = root_package.get_autoload();
        if root_package.get_target_dir().is_some()
            && main_autoload
                .get(B("psr-0"))
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty())
        {
            let levels = substr_count(
                path_to_bytes(&filesystem.normalize_path(path_from_bytes(
                    &root_package.get_target_dir().unwrap_or_default(),
                ))),
                "/",
            ) + 1;
            let psr0_keys = main_autoload
                .get(B("psr-0"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let prefixes = implode(
                ", ",
                &array_map(
                    |prefix: &BString| var_export(&PhpMixed::String(prefix.clone()), true),
                    &array_keys(&psr0_keys),
                ),
            );
            let base_dir_from_target_dir_code =
                filesystem.find_shortest_path_code(&target_dir, &base_path, true, false, false)?;

            target_dir_loader = Some(bformat!(
                "\n    public static function autoload($class)\n    {{\n        $dir = {base_dir_from_target_dir_code} . '/';\n        $prefixes = array({prefixes});\n        foreach ($prefixes as $prefix) {{\n            if (0 !== strpos($class, $prefix)) {{\n                continue;\n            }}\n            $path = $dir . implode('/', array_slice(explode('\\\\', $class), {levels})).'.php';\n            if (!$path = stream_resolve_include_path($path)) {{\n                return false;\n            }}\n            require $path;\n\n            return true;\n        }}\n    }}\n"
            ));
        }

        let mut excluded: Vec<BString> = vec![];
        if let Some(ex) = autoloads
            .get(B("exclude-from-classmap"))
            .and_then(|v| v.as_array())
            && !ex.is_empty()
        {
            excluded = ex
                .values()
                .filter_map(|v| v.as_string().map(BStr::to_owned))
                .collect();
        }

        let classmap_list: Vec<PhpMixed> = autoloads
            .get(B("classmap"))
            .and_then(|v| v.as_array())
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        for dir in &classmap_list {
            let dir_str = dir.as_string().unwrap_or_default();
            class_map_generator.scan_paths(
                dir_str,
                self.build_exclusion_regex_with_vendor_dir(
                    dir_str,
                    excluded.clone(),
                    Some(&vendor_path),
                ),
                BStr::new("classmap"),
                None,
                vec![],
            )?;
        }

        if scan_psr_packages {
            let mut namespaces_to_scan: IndexMap<BString, Vec<IndexMap<BString, PhpMixed>>> =
                IndexMap::new();

            // Scan the PSR-0/4 directories for class files, and add them to the class map
            for psr_type in &["psr-4", "psr-0"] {
                let map = autoloads
                    .get(B(psr_type))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                for (namespace, paths) in &map {
                    let mut entry: IndexMap<BString, PhpMixed> = IndexMap::new();
                    entry.insert("paths".into(), paths.clone());
                    entry.insert("type".into(), PhpMixed::string(psr_type.to_php_string()));
                    namespaces_to_scan
                        .entry(namespace.clone())
                        .or_default()
                        .push(entry);
                }
            }

            namespaces_to_scan.sort_by(|k1, _, k2, _| k2.cmp(k1));

            for (namespace, groups) in &namespaces_to_scan {
                for group in groups {
                    let paths = group
                        .get(B("paths"))
                        .and_then(|v| v.as_list())
                        .cloned()
                        .unwrap_or_default();
                    let group_type = group
                        .get(B("type"))
                        .and_then(|v| v.as_string())
                        .and_then(utf8_text)
                        .expect("the group type is one of the PSR names set above");
                    for dir in &paths {
                        let dir_str = dir.as_string().unwrap_or_default();
                        let joined = bformat!("{base_path}/{dir_str}");
                        let dir_str = filesystem.normalize_path(path_from_bytes(
                            if filesystem.is_absolute_path(path_from_bytes(dir_str)) {
                                dir_str
                            } else {
                                joined.as_bstr()
                            },
                        ));
                        if !is_dir(&dir_str) {
                            continue;
                        }

                        let exclusion_regex = self.build_exclusion_regex_with_vendor_dir(
                            path_to_bytes(&dir_str).as_bstr(),
                            excluded.clone(),
                            Some(&vendor_path),
                        );

                        class_map_generator.scan_paths(
                            path_to_bytes(&dir_str),
                            exclusion_regex,
                            BStr::new(group_type),
                            Some(namespace.clone()),
                            vec![],
                        )?;
                    }
                }
            }
        }

        let mut class_map = class_map_generator.take_class_map();
        // added before the ambiguity checks so that the cached result is reused by dump-autoload --strict-ambiguous
        class_map.add_class(
            "Composer\\InstalledVersions",
            bformat!("{vendor_path}/composer/InstalledVersions.php"),
        );
        let duplicates_filter = (!strict_ambiguous).then_some(ClassMap::DEFAULT_DUPLICATES_FILTER);
        let ambiguous_classes = class_map.get_ambiguous_classes(duplicates_filter)?;
        let ambiguous_folders = class_map.get_ambiguous_folders(duplicates_filter);
        for (class_name, ambiguous_paths) in &ambiguous_classes {
            if ambiguous_paths.len() > 1 {
                self.io.write_error(bformat!("<warning>Warning: Ambiguous class resolution, \"{class_name}\" was found {}x: in \"{}\" and \"{}\", the first will be used.</warning>", ambiguous_paths.len() + 1, class_map.get_class_path(class_name)?, implode("\", \"", ambiguous_paths)));
            } else {
                self.io.write_error(bformat!("<warning>Warning: Ambiguous class resolution, \"{class_name}\" was found in both \"{}\" and \"{}\", the first will be used.</warning>", class_map.get_class_path(class_name)?, implode("\", \"", ambiguous_paths)));
            }
        }
        for ambiguous_paths in &ambiguous_folders {
            self.io.write_error(bformat!("<warning>Warning: Ambiguous path casing, \"{}\" only differ in casing and merge into one on case-insensitive filesystems (e.g. Windows and macOS), which breaks autoloading there.</warning>", implode("\", \"", ambiguous_paths)));
        }
        if !ambiguous_classes.is_empty() || !ambiguous_folders.is_empty() {
            self.io.write_error(bformat!("<info>To resolve ambiguity in classes not under your control you can ignore them by path using <href={}>exclude-from-classmap</>", OutputFormatter::escape("https://getcomposer.org/doc/04-schema.md#exclude-files-from-classmaps")?));
        }

        // output PSR violations which are not coming from the vendor dir
        class_map.clear_psr_violations_by_path(path_to_bytes(&vendor_path));
        for msg in class_map.get_psr_violations() {
            self.io.write_error(bformat!("<warning>{msg}</warning>"));
        }

        class_map.sort();

        let mut classmap_file = bformat!(
            "<?php\n\n// autoload_classmap.php @generated by Composer\n\n$vendorDir = {vendor_path_code};\n$baseDir = {app_base_dir_code};\n\nreturn array(\n"
        );
        let mut classmap_values: IndexMap<BString, BString> = IndexMap::new();
        for (class_name, path) in class_map.get_map() {
            let (code, value) = self.get_path_code_and_value(
                &filesystem,
                &base_path,
                &vendor_path,
                path.as_bstr(),
            )?;
            classmap_values.insert(class_name.clone(), value);
            let path_code = bformat!("{code},\n");
            bwrite!(
                classmap_file,
                "    {} => {path_code}",
                var_export(&PhpMixed::string(class_name.clone()), true)
            );
        }
        classmap_file.extend_from_slice(b");\n");

        let mut suffix: Option<BString> = suffix;
        if suffix.as_ref().is_some_and(|s| s.is_empty()) {
            suffix = None;
        }
        if suffix.is_none() {
            suffix = config.get_autoloader_suffix()?;

            // carry over existing autoload.php's suffix if possible and none is configured
            let autoload_file =
                std::path::PathBuf::from(path_from_bytes(&bformat!("{vendor_path}/autoload.php")));
            if suffix.is_none() && Filesystem::is_readable(&autoload_file) {
                let content = file_get_contents(&autoload_file).unwrap_or_default();
                if let Some(matches) =
                    preg_match(php_regex!("{ComposerAutoloaderInit([^:\\s]+)::}"), &content)
                {
                    suffix = matches.get(1).map(BStr::to_owned);
                }
            }

            if suffix.is_none() {
                // a lock file with an unresolved merge conflict has its content-hash replaced by a
                // human readable message, which would end up inside the autoloader class names
                let content_hash = match locker {
                    Some(locker) if locker.is_locked() => locker
                        .get_lock_data()?
                        .get(B("content-hash"))
                        .and_then(|v| v.as_string())
                        .map(ToOwned::to_owned),
                    _ => None,
                };
                suffix = Some(
                    content_hash
                        .filter(|hash| preg_is_match(php_regex!("{^[a-f0-9]+$}"), hash))
                        .unwrap_or_else(|| bin2hex(random_bytes(16))),
                );
            }
        }
        let suffix = suffix.unwrap_or_default();

        if self.dry_run.cloned() {
            return Ok(class_map);
        }

        let target_file = |name: &BStr| {
            std::path::PathBuf::from(path_from_bytes(&bformat!("{target_dir}/{name}")))
        };
        filesystem.file_put_contents_if_modified(
            target_file(BStr::new("autoload_namespaces.php")),
            &namespaces_file,
        )?;
        filesystem.file_put_contents_if_modified(
            target_file(BStr::new("autoload_psr4.php")),
            &psr4_file,
        )?;
        filesystem.file_put_contents_if_modified(
            target_file(BStr::new("autoload_classmap.php")),
            &classmap_file,
        )?;
        let include_path_file_path = target_file(BStr::new("include_paths.php"));
        let include_path_file_contents = self.get_include_paths_file(
            &package_map,
            &filesystem,
            &base_path,
            &vendor_path,
            vendor_path_code.as_bstr(),
            app_base_dir_code.as_bstr(),
        )?;
        if let Some(ref c) = include_path_file_contents {
            filesystem.file_put_contents_if_modified(&include_path_file_path, c)?;
        } else if file_exists(&include_path_file_path) {
            unlink(&include_path_file_path)?;
        }
        let include_files_file_path = target_file(BStr::new("autoload_files.php"));
        let files_map = autoloads
            .get(B("files"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let files_map: IndexMap<BString, BString> = files_map
            .iter()
            .map(|(k, v)| (k.clone(), v.as_string().unwrap_or_default().to_owned()))
            .collect();
        let include_files_file_contents = self.get_include_files_file(
            &files_map,
            &filesystem,
            &base_path,
            &vendor_path,
            vendor_path_code.as_bstr(),
            app_base_dir_code.as_bstr(),
        )?;
        let mut files_values: Option<IndexMap<BString, BString>> = None;
        if let Some(ref c) = include_files_file_contents {
            filesystem.file_put_contents_if_modified(&include_files_file_path, c)?;
            files_values = Some(
                files_map
                    .iter()
                    .map(|(identifier, path)| {
                        let (_, value) = self.get_path_code_and_value(
                            &filesystem,
                            &base_path,
                            &vendor_path,
                            path.as_bstr(),
                        )?;
                        Ok((identifier.clone(), value))
                    })
                    .collect::<anyhow::Result<_>>()?,
            );
        } else if file_exists(&include_files_file_path) {
            unlink(&include_files_file_path)?;
        }
        filesystem.file_put_contents_if_modified(
            target_file(BStr::new("autoload_static.php")),
            self.get_static_file(
                suffix.as_bstr(),
                &target_dir,
                &vendor_path,
                &base_path,
                namespaces_values,
                psr4_values,
                classmap_values,
                files_values,
            )?,
        )?;
        let platform_check = config.get_platform_check()?;
        let mut check_platform = platform_check != PlatformCheck::Disabled
            && self
                .platform_requirement_filter
                .cloned()
                .as_any()
                .downcast_ref::<IgnoreAllPlatformRequirementFilter>()
                .is_none();
        let mut platform_check_content: Option<BString> = None;
        if check_platform {
            platform_check_content =
                self.get_platform_check(&package_map, platform_check, &dev_package_names)?;
            if platform_check_content.is_none() {
                check_platform = false;
            }
        }
        if check_platform {
            filesystem.file_put_contents_if_modified(
                target_file(BStr::new("platform_check.php")),
                platform_check_content.as_ref().unwrap(),
            )?;
        } else if file_exists(target_file(BStr::new("platform_check.php"))) {
            unlink(target_file(BStr::new("platform_check.php")))?;
        }
        filesystem.file_put_contents_if_modified(
            path_from_bytes(&bformat!("{vendor_path}/autoload.php")),
            self.get_autoload_file(vendor_path_to_target_dir_code.as_bstr(), suffix.as_bstr()),
        )?;
        filesystem.file_put_contents_if_modified(
            target_file(BStr::new("autoload_real.php")),
            self.get_autoload_real_file(
                true,
                include_path_file_contents.is_some(),
                target_dir_loader,
                include_files_file_contents.is_some(),
                vendor_path_code.as_bstr(),
                app_base_dir_code.as_bstr(),
                suffix.as_bstr(),
                use_global_include_path?,
                prepend_autoloader,
                check_platform,
            ),
        )?;

        // PHP copies these out of the Composer source tree at __DIR__. The binary has no such
        // tree at run time, so they are embedded at build time, as InstalledVersions.php is in
        // FilesystemRepository.
        // ref: composer/src/Composer/Autoload/ClassLoader.php sha1:7f146de662b0599355b3b049a161e23cbdbbdaeb
        filesystem.file_put_contents_if_modified(
            target_file(BStr::new("ClassLoader.php")),
            include_str!("../../../../composer/src/Composer/Autoload/ClassLoader.php"),
        )?;
        // ref: composer/LICENSE sha1:8bff0b392ab60b65a95ecc07e1029d6d0d48261e
        filesystem.file_put_contents_if_modified(
            target_file(BStr::new("LICENSE")),
            include_str!("../../../../composer/LICENSE"),
        )?;

        if self.run_scripts.cloned() {
            self.event_dispatcher.dispatch_script(
                ScriptEvents::POST_AUTOLOAD_DUMP,
                self.dev_mode.cloned().unwrap_or(false),
                vec![],
                EventFlags {
                    optimize: Some(scan_psr_packages),
                    ..Default::default()
                },
            )?;
        }

        Ok(class_map)
    }

    /// Same as build_exclusion_regex, but also excludes the vendor dir if `dir` contains it
    fn build_exclusion_regex_with_vendor_dir(
        &self,
        dir: &BStr,
        excluded: Vec<BString>,
        vendor_path: Option<&std::path::Path>,
    ) -> Option<BString> {
        let mut excluded = excluded;
        if let Some(vendor_path) = vendor_path {
            let fs = Filesystem::new(None);
            let abs_dir = if fs.is_absolute_path(path_from_bytes(dir)) {
                dir.to_owned()
            } else {
                bformat!(
                    "{}/{dir}",
                    realpath(Platform::get_cwd(false).unwrap_or_default()).unwrap_or_default()
                )
            };
            let resolved_dir = fs.normalize_path(path_from_bytes(&abs_dir));
            if path_to_bytes(vendor_path).starts_with(&bformat!("{resolved_dir}/")) {
                excluded.push(preg_quote(bformat!("{vendor_path}/"), None));
            }
        }

        self.build_exclusion_regex(dir, excluded)
    }

    fn build_exclusion_regex(&self, dir: &BStr, excluded: Vec<BString>) -> Option<BString> {
        let mut excluded = excluded;
        if excluded.is_empty() {
            return None;
        }

        // filter excluded patterns here to only use those matching $dir
        // exclude-from-classmap patterns are all realpath'd so we can only filter them if $dir exists so that realpath($dir) will work
        // if $dir does not exist, it should anyway not find anything there so no trouble
        if file_exists(path_from_bytes(dir)) {
            // transform $dir in the same way that exclude-from-classmap patterns are transformed so we can match them against each other
            let dir_match = preg_quote(
                strtr(
                    path_to_bytes(&realpath(path_from_bytes(dir)).unwrap_or_default()),
                    "\\",
                    "/",
                ),
                None,
            );
            // also match against the non-realpath version for symlinks
            let fs = Filesystem::new(None);
            let abs_dir = if fs.is_absolute_path(path_from_bytes(dir)) {
                dir.to_owned()
            } else {
                bformat!(
                    "{}/{dir}",
                    realpath(Platform::get_cwd(false).unwrap_or_default()).unwrap_or_default()
                )
            };
            let dir_match_normalized = preg_quote(
                strtr(
                    path_to_bytes(&fs.normalize_path(path_from_bytes(&abs_dir))),
                    "\\",
                    "/",
                ),
                None,
            );
            let is_symlink = dir_match != dir_match_normalized;

            let mut new_excluded: Vec<BString> = vec![];
            for pattern in &excluded {
                // extract the constant string prefix of the pattern here, until we reach a non-escaped regex special character
                let pattern_processed = preg_replace(
                    php_regex!(
                        "{^(([^.+*?\\[^\\]$(){}=!<>|:\\\\#-]+|\\\\[.+*?\\[^\\]$(){}=!<>|:#-])*).*}"
                    ),
                    "$1",
                    pattern,
                );
                // if the pattern is not a subset or superset of $dir, it is unrelated and we skip it
                let unrelated = (!pattern_processed.starts_with(dir_match.as_bytes())
                    && !dir_match.as_bytes().starts_with(&pattern_processed))
                    && (!is_symlink
                        || (!pattern_processed.starts_with(dir_match_normalized.as_bytes())
                            && !dir_match_normalized
                                .as_bytes()
                                .starts_with(&pattern_processed)));
                if !unrelated {
                    new_excluded.push(pattern.clone());
                }
            }
            excluded = new_excluded;
        }

        if !excluded.is_empty() {
            Some(bformat!("{{({})}}", implode("|", &excluded)))
        } else {
            None
        }
    }

    pub fn build_package_map(
        &self,
        installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
        root_package: RootPackageInterfaceHandle,
        packages: Vec<PackageInterfaceHandle>,
    ) -> anyhow::Result<Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>> {
        // build package => install path map
        let root_package_handle: PackageInterfaceHandle = root_package.into();
        let mut package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)> =
            vec![(root_package_handle, Some(std::path::PathBuf::new()))];

        for package in packages {
            if package.as_alias().is_some() {
                continue;
            }
            self.validate_package(package.clone())?;
            let install_path = installation_manager.get_install_path(package.clone())?;
            package_map.push((package, install_path));
        }

        Ok(package_map)
    }

    /// Throws InvalidArgumentException if the package has illegal settings.
    fn validate_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<()> {
        let autoload = package.get_autoload();
        if autoload
            .get(B("psr-4"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
            && package.get_target_dir().is_some()
        {
            let name = package.get_name();
            let _ = package.get_target_dir();
            return Err(InvalidArgumentException::new(bformat!("PSR-4 autoloading is incompatible with the target-dir property, remove the target-dir in package '{name}'."))
            .into());
        }
        if let Some(psr4) = autoload.get(B("psr-4")).and_then(|v| v.as_array()) {
            for (namespace, _dirs) in psr4 {
                if !namespace.is_empty() && !namespace.ends_with(b"\\") {
                    return Err(InvalidArgumentException::new(bformat!("psr-4 namespaces must end with a namespace separator, '{namespace}' does not, use '{namespace}\\'."))
                    .into());
                }
            }
        }
        Ok(())
    }

    /// Compiles an ordered list of namespace => path mappings
    pub fn parse_autoloads(
        &self,
        package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        root_package: RootPackageInterfaceHandle,
        filtered_dev_packages: PhpMixed,
    ) -> IndexMap<BString, PhpMixed> {
        let mut package_map = package_map;
        let root_package_map = if package_map
            .first()
            .is_some_and(|(package, _)| package.as_root().is_some())
        {
            array_shift(&mut package_map)
        } else {
            None
        };
        let package_map = if is_array(&filtered_dev_packages) {
            let dev_list: Vec<BString> = filtered_dev_packages
                .as_list()
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_string().map(BStr::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            package_map
                .into_iter()
                .filter(|item| !dev_list.contains(&item.0.get_name()))
                .collect()
        } else if filtered_dev_packages.as_bool() == Some(true) {
            self.filter_package_map(package_map, root_package.clone())
        } else {
            package_map
        };
        let mut sorted_package_map = self.sort_package_map(package_map);
        if let Some(root_package_map) = root_package_map {
            sorted_package_map.push(root_package_map);
        }
        let reverse_sorted_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)> =
            sorted_package_map.iter().rev().cloned().collect();

        // reverse-sorted means root first, then dependents, then their dependents, etc.
        // which makes sense to allow root to override classmap or psr-0/4 entries with higher precedence rules
        let mut psr0 = self.parse_autoloads_type(
            &reverse_sorted_map,
            BStr::new("psr-0"),
            root_package.clone(),
        );
        let mut psr4 = self.parse_autoloads_type(
            &reverse_sorted_map,
            BStr::new("psr-4"),
            root_package.clone(),
        );
        let classmap = self.parse_autoloads_type(
            &reverse_sorted_map,
            BStr::new("classmap"),
            root_package.clone(),
        );

        // sorted (i.e. dependents first) for files to ensure that dependencies are loaded/available once a file is included
        let files = self.parse_autoloads_type(
            &sorted_package_map,
            BStr::new("files"),
            root_package.clone(),
        );
        // using sorted here but it does not really matter as all are excluded equally
        let exclude = self.parse_autoloads_type(
            &sorted_package_map,
            BStr::new("exclude-from-classmap"),
            root_package,
        );

        psr0.sort_by(|k1, _, k2, _| k2.cmp(k1));
        psr4.sort_by(|k1, _, k2, _| k2.cmp(k1));

        let mut result: IndexMap<BString, PhpMixed> = IndexMap::new();
        result.insert("psr-0".into(), PhpMixed::Array(psr0));
        result.insert("psr-4".into(), PhpMixed::Array(psr4));
        result.insert("classmap".into(), PhpMixed::Array(classmap));
        result.insert("files".into(), PhpMixed::Array(files));
        result.insert("exclude-from-classmap".into(), PhpMixed::Array(exclude));
        result
    }

    /// Registers an autoloader based on an autoload-map returned by parseAutoloads
    pub fn create_loader(
        &self,
        autoloads: &IndexMap<BString, PhpMixed>,
        vendor_dir: Option<BString>,
    ) -> anyhow::Result<std::rc::Rc<ClassLoader>> {
        let loader = ClassLoader::new(vendor_dir.clone());

        let path_list = |path: &PhpMixed| -> Vec<BString> {
            path.as_list()
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_string().map(BStr::to_owned))
                        .collect()
                })
                .or_else(|| path.as_string().map(|s| vec![s.to_owned()]))
                .unwrap_or_default()
        };

        if let Some(psr0) = autoloads.get(B("psr-0")).and_then(|v| v.as_array()) {
            for (namespace, path) in psr0 {
                loader.add(namespace, path_list(path), false);
            }
        }

        if let Some(psr4) = autoloads.get(B("psr-4")).and_then(|v| v.as_array()) {
            for (namespace, path) in psr4 {
                loader.add_psr4(namespace, path_list(path), false)?;
            }
        }

        if let Some(classmap) = autoloads.get(B("classmap")).filter(|v| !v.is_null()) {
            let mut excluded: Vec<BString> = vec![];
            if let Some(ex) = autoloads.get(B("exclude-from-classmap"))
                && !empty(ex)
            {
                excluded = ex
                    .values()
                    .into_iter()
                    .filter_map(|v| v.as_string().map(BStr::to_owned))
                    .collect();
            }

            let vendor_path = vendor_dir
                .and_then(|vendor_dir| realpath(path_from_bytes(&vendor_dir)))
                .map(|real_vendor_dir| Filesystem::new(None).normalize_path(&real_vendor_dir));

            let mut class_map_generator = ClassMapGenerator::new(vec![
                BString::from("php"),
                BString::from("inc"),
                BString::from("hh"),
            ]);
            class_map_generator.avoid_duplicate_scans(None);

            for dir in classmap.values() {
                let dir = dir.as_string().unwrap_or_default();
                if let Err(e) = class_map_generator.scan_paths(
                    dir,
                    self.build_exclusion_regex_with_vendor_dir(
                        dir,
                        excluded.clone(),
                        vendor_path.as_deref(),
                    ),
                    BStr::new("classmap"),
                    None,
                    vec![],
                ) {
                    let Some(runtime_exception) = e.catch::<RuntimeException>() else {
                        return Err(e);
                    };
                    self.io.write_error(bformat!(
                        "<warning>{}</warning>",
                        runtime_exception.get_message()
                    ));
                }
            }

            loader.add_class_map(class_map_generator.get_class_map().get_map().clone());
        }

        Ok(std::rc::Rc::new(loader))
    }

    fn get_include_paths_file(
        &self,
        package_map: &Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        filesystem: &Filesystem,
        base_path: &std::path::Path,
        vendor_path: &std::path::Path,
        vendor_path_code: &BStr,
        app_base_dir_code: &BStr,
    ) -> anyhow::Result<Option<BString>> {
        let mut include_paths: Vec<BString> = vec![];

        for item in package_map {
            let (package, install_path) = item;

            // packages that are not installed cannot autoload anything
            let Some(install_path) = install_path else {
                continue;
            };

            let mut install_path = BString::from(path_to_bytes(install_path));
            if let Some(target_dir) = package.get_target_dir()
                && !target_dir.is_empty()
            {
                install_path = substr(&install_path, 0, Some(-strlen(bformat!("/{target_dir}"))));
            }

            for include_path in package.get_include_paths().iter() {
                let include_path = trim_chars(include_path, "/");
                include_paths.push(if install_path.is_empty() {
                    include_path
                } else {
                    bformat!("{install_path}/{include_path}")
                });
            }
        }

        if include_paths.is_empty() {
            return Ok(None);
        }

        let mut include_paths_code = BString::default();
        for path in &include_paths {
            bwrite!(
                include_paths_code,
                "    {},\n",
                self.get_path_code(filesystem, base_path, vendor_path, path.as_bstr())?
            );
        }

        Ok(Some(bformat!(
            "<?php\n\n// include_paths.php @generated by Composer\n\n$vendorDir = {vendor_path_code};\n$baseDir = {app_base_dir_code};\n\nreturn array(\n{include_paths_code});\n"
        )))
    }

    fn get_include_files_file(
        &self,
        files: &IndexMap<BString, BString>,
        filesystem: &Filesystem,
        base_path: &std::path::Path,
        vendor_path: &std::path::Path,
        vendor_path_code: &BStr,
        app_base_dir_code: &BStr,
    ) -> anyhow::Result<Option<BString>> {
        // Get the path to each file, and make sure these paths are unique.
        let files: IndexMap<BString, BString> = files
            .iter()
            .map(|(k, function_file)| {
                Ok((
                    k.clone(),
                    self.get_path_code(
                        filesystem,
                        base_path,
                        vendor_path,
                        function_file.as_bstr(),
                    )?,
                ))
            })
            .collect::<anyhow::Result<_>>()?;
        let all_values: Vec<BString> = files.values().cloned().collect();
        let unique_files: Vec<BString> = array_unique(&all_values);
        if unique_files.len() < files.len() {
            self.io.write_error("<warning>The following \"files\" autoload rules are included multiple times, this may cause issues and should be resolved:</warning>");
            // duplicates: array_diff_assoc(files, unique_files)
            let mut seen: indexmap::IndexSet<BString> = indexmap::IndexSet::new();
            let mut duplicates: Vec<BString> = vec![];
            for v in files.values() {
                if !seen.insert(v.clone()) {
                    duplicates.push(v.clone());
                }
            }
            for duplicate_file in array_unique(&duplicates) {
                self.io
                    .write_error(bformat!("<warning> - {duplicate_file}</warning>"));
            }
        }

        let mut files_code = BString::default();

        for (file_identifier, function_file) in &files {
            bwrite!(
                files_code,
                "    {} => {function_file},\n",
                var_export(&PhpMixed::string(file_identifier.clone()), true)
            );
        }

        if files_code.is_empty() {
            return Ok(None);
        }

        Ok(Some(bformat!(
            "<?php\n\n// autoload_files.php @generated by Composer\n\n$vendorDir = {vendor_path_code};\n$baseDir = {app_base_dir_code};\n\nreturn array(\n{files_code});\n"
        )))
    }

    fn get_path_code(
        &self,
        filesystem: &Filesystem,
        base_path: &std::path::Path,
        vendor_path: &std::path::Path,
        path: &BStr,
    ) -> anyhow::Result<BString> {
        Ok(self
            .get_path_code_and_value(filesystem, base_path, vendor_path, path)?
            .0)
    }

    /// Returns the code `getPathCode()` generates for `path`, paired with the string that code
    /// evaluates to inside the generated `autoload_*.php` files, where `$vendorDir` and `$baseDir`
    /// hold `vendor_path` and `base_path`.
    fn get_path_code_and_value(
        &self,
        filesystem: &Filesystem,
        base_path: &std::path::Path,
        vendor_path: &std::path::Path,
        path: &BStr,
    ) -> anyhow::Result<(BString, BString)> {
        let mut path = if !filesystem.is_absolute_path(path_from_bytes(path)) {
            bformat!("{base_path}/{path}")
        } else {
            path.to_owned()
        };
        path = BString::from(path_to_bytes(
            &filesystem.normalize_path(path_from_bytes(&path)),
        ));

        let mut base_dir = BString::default();
        let mut base_dir_value = BString::default();
        if strpos(bformat!("{path}/"), bformat!("{vendor_path}/")) == Some(0) {
            path = substr(&path, strlen(path_to_bytes(vendor_path)), None);
            base_dir = BString::from("$vendorDir . ");
            base_dir_value = BString::from(path_to_bytes(vendor_path));
        } else {
            path = BString::from(path_to_bytes(&filesystem.normalize_path(
                filesystem.find_shortest_path(base_path, path_from_bytes(&path), true, false)?,
            )));
            if !filesystem.is_absolute_path(path_from_bytes(&path)) {
                base_dir = BString::from("$baseDir . ");
                base_dir_value = BString::from(path_to_bytes(base_path));
                path = bformat!("/{path}");
            }
        }

        if preg_is_match(php_regex!("{\\.phar([\\\\/]|$)}"), &path) {
            base_dir = bformat!("'phar://' . {base_dir}");
            base_dir_value = bformat!("phar://{base_dir_value}");
        }

        let value = bformat!("{base_dir_value}{path}");
        Ok((
            bformat!("{base_dir}{}", var_export(&PhpMixed::string(path), true)),
            value,
        ))
    }

    fn get_platform_check(
        &self,
        package_map: &Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        check_platform: PlatformCheck,
        dev_package_names: &[BString],
    ) -> anyhow::Result<Option<BString>> {
        let mut lowest_php_version = Bound::zero();
        let mut required_php_64bit = false;
        let mut required_extensions: IndexMap<BString, BString> = IndexMap::new();
        let mut extension_providers: IndexMap<
            BString,
            Vec<shirabe_semver::constraint::AnyConstraint>,
        > = IndexMap::new();

        for item in package_map {
            let package = &item.0;
            let links = array_merge_map(
                (*package.get_replaces()).clone(),
                (*package.get_provides()).clone(),
            );
            for (_k, link) in links.iter() {
                if let Some(matches) = preg_match(php_regex!("{^ext-(.+)$}iD"), link.get_target())
                    && let Some(ext) = matches.get(1)
                {
                    extension_providers
                        .entry(ext.to_owned())
                        .or_default()
                        .push(link.get_constraint().clone());
                }
            }
        }

        'outer: for item in package_map {
            let package = &item.0;
            // skip dev dependencies platform requirements as platform-check really should only be a production safeguard
            if dev_package_names.contains(&package.get_name()) {
                continue;
            }

            for (_k, link) in package.get_requires().iter() {
                if self
                    .platform_requirement_filter
                    .cloned()
                    .is_ignored(link.get_target().as_bstr())?
                {
                    continue;
                }

                if ["php", "php-64bit"].iter().any(|n| link.get_target() == *n) {
                    let constraint = link.get_constraint();
                    if constraint
                        .get_lower_bound()
                        .compare_to(&lowest_php_version, ">")
                        .unwrap_or(false)
                    {
                        lowest_php_version = constraint.get_lower_bound();
                    }
                }

                if "php-64bit" == link.get_target() {
                    required_php_64bit = true;
                }

                if check_platform == PlatformCheck::Full
                    && let Some(matches) =
                        preg_match(php_regex!("{^ext-(.+)$}iD"), link.get_target())
                {
                    let ext_key = matches.get(1).unwrap_or_default();
                    // skip extension checks if they have a valid provider/replacer
                    if let Some(provided_list) = extension_providers.get(ext_key) {
                        for provided in provided_list {
                            if provided.matches(link.get_constraint()) {
                                continue 'outer;
                            }
                        }
                    }

                    let ext_name = if ext_key == "zend-opcache" {
                        BString::from("zend opcache")
                    } else {
                        ext_key.to_owned()
                    };

                    let extension = var_export(&PhpMixed::string(ext_name.clone()), true);
                    if ext_name == "pcntl" || ext_name == "readline" {
                        required_extensions.insert(
                            extension.clone(),
                            bformat!("PHP_SAPI !== 'cli' || extension_loaded({extension}) || $missingExtensions[] = {extension};\n"),
                        );
                    } else {
                        required_extensions.insert(
                            extension.clone(),
                            bformat!("extension_loaded({extension}) || $missingExtensions[] = {extension};\n"),
                        );
                    }
                }
            }
        }

        ksort(&mut required_extensions);

        let format_to_php_version_id = |bound: &Bound| -> i64 {
            if bound.is_zero() {
                return 0;
            }

            if bound.is_positive_infinity() {
                return 99999;
            }

            let version = str_replace("-", ".", bound.get_version());
            let chunks: Vec<i64> = explode(".", &version)
                .into_iter()
                .map(|s| intval(&PhpMixed::string(s)))
                .collect();

            chunks[0] * 10000 + chunks[1] * 100 + chunks[2]
        };

        let format_to_human_readable = |bound: &Bound| -> BString {
            if bound.is_zero() {
                return BString::from("0");
            }

            if bound.is_positive_infinity() {
                return BString::from("99999");
            }

            let version = str_replace("-", ".", bound.get_version());
            let chunks = explode(".", &version);
            let chunks = array_slice_strs(&chunks, 0, Some(3));

            implode(".", &chunks)
        };

        let mut required_php = BString::default();
        let mut required_php_error = BString::default();
        if !lowest_php_version.is_zero() {
            let operator = if lowest_php_version.is_inclusive() {
                ">="
            } else {
                ">"
            };
            required_php = bformat!(
                "PHP_VERSION_ID {operator} {}",
                format_to_php_version_id(&lowest_php_version)
            );
            required_php_error = bformat!(
                "\"{operator} {}\"",
                format_to_human_readable(&lowest_php_version)
            );
        }

        if !required_php.is_empty() {
            required_php = bformat!(
                "\nif (!({required_php})) {{\n    $issues[] = 'Your Composer dependencies require a PHP version {required_php_error}. You are running ' . PHP_VERSION . '.';\n}}\n"
            );
        }

        if required_php_64bit {
            required_php.extend_from_slice(
                br#"
if (PHP_INT_SIZE !== 8) {
    $issues[] = 'Your Composer dependencies require a 64-bit build of PHP.';
}
"#,
            );
        }

        let required_extensions_str = implode(
            "",
            &required_extensions.values().cloned().collect::<Vec<_>>(),
        );
        let required_extensions_block = if !required_extensions_str.is_empty() {
            bformat!(
                "\n$missingExtensions = array();\n{required_extensions_str}\nif ($missingExtensions) {{\n    $issues[] = 'Your Composer dependencies require the following PHP extensions to be installed: ' . implode(', ', $missingExtensions) . '.';\n}}\n"
            )
        } else {
            BString::default()
        };

        if required_php.is_empty() && required_extensions_block.is_empty() {
            return Ok(None);
        }

        Ok(Some(bformat!(
            "<?php\n\n// platform_check.php @generated by Composer\n\n$issues = array();\n{required_php}{required_extensions_block}\nif ($issues) {{\n    if (!headers_sent()) {{\n        header('HTTP/1.1 500 Internal Server Error');\n    }}\n    if (!ini_get('display_errors')) {{\n        if (PHP_SAPI === 'cli' || PHP_SAPI === 'phpdbg') {{\n            fwrite(STDERR, 'Composer detected issues in your platform:' . PHP_EOL.PHP_EOL . implode(PHP_EOL, $issues) . PHP_EOL.PHP_EOL);\n        }} elseif (!headers_sent()) {{\n            echo 'Composer detected issues in your platform:' . PHP_EOL.PHP_EOL . str_replace('You are running '.PHP_VERSION.'.', '', implode(PHP_EOL, $issues)) . PHP_EOL.PHP_EOL;\n        }}\n    }}\n    throw new \\RuntimeException(\n        'Composer detected issues in your platform: ' . implode(' ', $issues)\n    );\n}}\n"
        )))
    }

    fn get_autoload_file(&self, vendor_path_to_target_dir_code: &BStr, suffix: &BStr) -> BString {
        let last_char = substr(vendor_path_to_target_dir_code, -1, None);
        let vendor_path_to_target_dir_code = if last_char == "'" || last_char == "\"" {
            bformat!(
                "{}/autoload_real.php{last_char}",
                substr(vendor_path_to_target_dir_code, 0, Some(-1))
            )
        } else {
            bformat!("{vendor_path_to_target_dir_code} . '/autoload_real.php'")
        };

        bformat!(
            "<?php\n\n// autoload.php @generated by Composer\n\nif (PHP_VERSION_ID < 50600) {{\n    if (!headers_sent()) {{\n        header('HTTP/1.1 500 Internal Server Error');\n    }}\n    $err = 'Composer 2.3.0 dropped support for autoloading on PHP <5.6 and you are running '.PHP_VERSION.', please upgrade PHP or use Composer 2.2 LTS via \"composer self-update --2.2\". Aborting.'.PHP_EOL;\n    if (!ini_get('display_errors')) {{\n        if (PHP_SAPI === 'cli' || PHP_SAPI === 'phpdbg') {{\n            fwrite(STDERR, $err);\n        }} elseif (!headers_sent()) {{\n            echo $err;\n        }}\n    }}\n    throw new RuntimeException($err);\n}}\n\nrequire_once {vendor_path_to_target_dir_code};\n\nreturn ComposerAutoloaderInit{suffix}::getLoader();\n"
        )
    }

    /// Note: vendor_path_code and app_base_dir_code are unused in this method
    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    fn get_autoload_real_file(
        &self,
        _use_class_map: bool,
        use_include_path: bool,
        target_dir_loader: Option<BString>,
        use_include_files: bool,
        _vendor_path_code: &BStr,
        _app_base_dir_code: &BStr,
        suffix: &BStr,
        use_global_include_path: bool,
        prepend_autoloader: &BStr,
        check_platform: bool,
    ) -> BString {
        let mut file = bformat!(
            "<?php\n\n// autoload_real.php @generated by Composer\n\nclass ComposerAutoloaderInit{suffix}\n{{\n    private static $loader;\n\n    public static function loadClassLoader($class)\n    {{\n        if ('Composer\\Autoload\\ClassLoader' === $class) {{\n            require __DIR__ . '/ClassLoader.php';\n        }}\n    }}\n\n    /**\n     * @return \\Composer\\Autoload\\ClassLoader\n     */\n    public static function getLoader()\n    {{\n        if (null !== self::$loader) {{\n            return self::$loader;\n        }}\n\n"
        );

        if check_platform {
            file.extend_from_slice(
                br#"        require __DIR__ . '/platform_check.php';

"#,
            );
        }

        bwrite!(
            file,
            "        spl_autoload_register(array('ComposerAutoloaderInit{suffix}', 'loadClassLoader'), true, {prepend_autoloader});\n        self::$loader = $loader = new \\Composer\\Autoload\\ClassLoader(\\dirname(__DIR__));\n        spl_autoload_unregister(array('ComposerAutoloaderInit{suffix}', 'loadClassLoader'));\n\n"
        );

        if use_include_path {
            file.extend_from_slice(
                br#"        $includePaths = require __DIR__ . '/include_paths.php';
        $includePaths[] = get_include_path();
        set_include_path(implode(PATH_SEPARATOR, $includePaths));

"#,
            );
        }

        // keeping PHP 5.6+ compatibility for the autoloader here by using call_user_func vs getInitializer()()
        bwrite!(
            file,
            "        require __DIR__ . '/autoload_static.php';\n        call_user_func(\\Composer\\Autoload\\ComposerStaticInit{suffix}::getInitializer($loader));\n\n"
        );

        if self.class_map_authoritative.cloned() {
            file.extend_from_slice(b"        $loader->setClassMapAuthoritative(true);\n");
        }

        if self.apcu.cloned() {
            let apcu_prefix = var_export(
                &PhpMixed::string(if let Some(prefix) = self.apcu_prefix.cloned() {
                    prefix.clone()
                } else {
                    bin2hex(random_bytes(10))
                }),
                true,
            );
            bwrite!(file, "        $loader->setApcuPrefix({apcu_prefix});\n");
        }

        if use_global_include_path {
            file.extend_from_slice(b"        $loader->setUseIncludePath(true);\n");
        }

        if target_dir_loader.is_some() {
            bwrite!(
                file,
                "        spl_autoload_register(array('ComposerAutoloaderInit{suffix}', 'autoload'), true, true);\n\n"
            );
        }

        bwrite!(file, "        $loader->register({prepend_autoloader});\n\n");

        if use_include_files {
            bwrite!(
                file,
                "        $filesToLoad = \\Composer\\Autoload\\ComposerStaticInit{suffix}::$files;\n        $requireFile = \\Closure::bind(static function ($fileIdentifier, $file) {{\n            if (empty($GLOBALS['__composer_autoload_files'][$fileIdentifier])) {{\n                $GLOBALS['__composer_autoload_files'][$fileIdentifier] = true;\n\n                require $file;\n            }}\n        }}, null, null);\n        foreach ($filesToLoad as $fileIdentifier => $file) {{\n            $requireFile($fileIdentifier, $file);\n        }}\n\n"
            );
        }

        file.extend_from_slice(
            br#"        return $loader;
    }
"#,
        );

        if let Some(target_dir_loader_str) = target_dir_loader {
            file.extend_from_slice(&target_dir_loader_str);
        }

        bformat!("{file}}}\n")
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "PHP reads the last four values back from the generated files"
    )]
    fn get_static_file(
        &self,
        suffix: &BStr,
        target_dir: &std::path::Path,
        vendor_path: &std::path::Path,
        base_path: &std::path::Path,
        // PHP obtains these by requiring the autoload_namespaces.php, autoload_psr4.php,
        // autoload_classmap.php and autoload_files.php files that dump() has just written. Lacking
        // an interpreter, dump() passes the values those files evaluate to instead.
        namespaces: IndexMap<BString, Vec<BString>>,
        psr4: IndexMap<BString, Vec<BString>>,
        class_map: IndexMap<BString, BString>,
        files: Option<IndexMap<BString, BString>>,
    ) -> anyhow::Result<BString> {
        let mut file = bformat!(
            "<?php\n\n// autoload_static.php @generated by Composer\n\nnamespace Composer\\Autoload;\n\nclass ComposerStaticInit{suffix}\n{{\n"
        );

        let loader = ClassLoader::new(None);

        for (namespace, path) in namespaces {
            loader.set(namespace, path);
        }

        for (namespace, path) in psr4 {
            loader.set_psr4(namespace, path)?;
        }

        if !class_map.is_empty() {
            loader.add_class_map(class_map);
        }

        let filesystem = Filesystem::new(None);

        let real_target_dir = realpath(target_dir).unwrap_or_default();
        let vendor_dir_code = bformat!(
            " => {}",
            filesystem.find_shortest_path_code(&real_target_dir, vendor_path, true, true, false)?
        );
        let vendor_path_code = bformat!("{vendor_dir_code} . '/");
        let vendor_phar_path_code = bformat!(
            " => 'phar://' . {} . '/",
            filesystem.find_shortest_path_code(&real_target_dir, vendor_path, true, true, false)?
        );
        let app_base_dir_code = bformat!(
            " => {} . '/",
            filesystem.find_shortest_path_code(&real_target_dir, base_path, true, true, false)?
        );
        let app_base_dir_phar_code = bformat!(
            " => 'phar://' . {} . '/",
            filesystem.find_shortest_path_code(&real_target_dir, base_path, true, true, false)?
        );

        // paths are built as $vendorDir . '/path' (or $vendorDir . '' for the vendor dir itself), so match them as such,
        // without trimming: $vendorDir and $baseDir end with a separator when they are a filesystem root like W:\\
        // PHP: ' => ' . substr(var_export($vendorDir . '/', true), 0, -1)
        let export_dir_prefix = |dir: BString| {
            bformat!(
                " => {}",
                substr(
                    var_export(&PhpMixed::string(bformat!("{dir}/")), true),
                    0,
                    Some(-1),
                )
            )
        };
        let absolute_vendor_dir_code = bformat!(
            " => {}",
            var_export(&PhpMixed::string(path_to_bytes(vendor_path)), true)
        );
        let absolute_vendor_path_code =
            export_dir_prefix(BString::from(path_to_bytes(vendor_path)));
        let absolute_vendor_phar_path_code = export_dir_prefix(bformat!("phar://{vendor_path}"));
        let absolute_app_base_dir_code = export_dir_prefix(BString::from(path_to_bytes(base_path)));
        let absolute_app_base_dir_phar_code = export_dir_prefix(bformat!("phar://{base_path}"));

        let mut initializer = BString::default();
        let prefix = "\0Composer\\Autoload\\ClassLoader\0";
        let prefix_len = strlen(prefix);
        let mut maps: IndexMap<BString, PhpMixed> = IndexMap::new();
        if let Some(files) = files {
            maps.insert(
                "files".into(),
                PhpMixed::Array(
                    files
                        .into_iter()
                        .map(|(identifier, path)| (identifier, PhpMixed::string(path)))
                        .collect(),
                ),
            );
        }

        // PHP: foreach ((array) $loader as $prop => $value) — iterate over the loader's properties
        for (prop, value) in loader.as_array_iter() {
            if !is_array(&value) || count(&value) == 0 || !prop.starts_with(prefix.as_bytes()) {
                continue;
            }
            maps.insert(substr(&prop, prefix_len, None), value);
        }

        let replacements: IndexMap<BString, BString> = [
            (absolute_vendor_dir_code, vendor_dir_code),
            (absolute_vendor_path_code, vendor_path_code),
            (absolute_vendor_phar_path_code, vendor_phar_path_code),
            (absolute_app_base_dir_code, app_base_dir_code),
            (absolute_app_base_dir_phar_code, app_base_dir_phar_code),
        ]
        .into_iter()
        .collect();
        for (prop, value) in &maps {
            let value = strtr_array(var_export(value, true), &replacements);
            let value = ltrim(preg_replace(php_regex!("/^ */m"), "    $0$0", &value));
            let value = preg_replace(php_regex!("/ +$/m"), "", &value);

            bwrite!(file, "    public static ${prop} = {value};\n\n");
            if *prop != "files" {
                bwrite!(
                    initializer,
                    "            $loader->{prop} = ComposerStaticInit{suffix}::${prop};\n"
                );
            }
        }

        Ok(bformat!(
            "{file}    public static function getInitializer(ClassLoader $loader)\n    {{\n        return \\Closure::bind(function () use ($loader) {{\n{initializer}\n        }}, null, ClassLoader::class);\n    }}\n}}\n"
        ))
    }

    fn parse_autoloads_type(
        &self,
        package_map: &Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        r#type: &BStr,
        root_package: RootPackageInterfaceHandle,
    ) -> IndexMap<BString, PhpMixed> {
        let mut autoloads: IndexMap<BString, PhpMixed> = IndexMap::new();
        let mut numeric_index: i64 = 0;

        for item in package_map {
            let (package, install_path) = item;

            // packages that are not installed cannot autoload anything
            let Some(install_path) = install_path else {
                continue;
            };

            let mut autoload = package.get_autoload();
            let is_root = package.ptr_eq(&root_package.clone().into());
            if self.dev_mode.cloned().unwrap_or(false) && is_root {
                let merged = array_merge_recursive(vec![
                    PhpMixed::Array((*autoload).clone()),
                    PhpMixed::Array((*root_package.get_dev_autoload()).clone()),
                ]);
                autoload = std::rc::Rc::new(match merged {
                    PhpMixed::Array(m) => m,
                    _ => IndexMap::new(),
                });
            }

            // skip misconfigured packages
            let type_value = match autoload.get(B(r#type)) {
                Some(v) => v,
                None => continue,
            };
            if !is_array(type_value) {
                continue;
            }
            let mut install_path = BString::from(path_to_bytes(install_path));
            if package.get_target_dir().is_some() && !is_root {
                install_path = substr(
                    &install_path,
                    0,
                    Some(-strlen(bformat!(
                        "/{}",
                        package.get_target_dir().unwrap_or_default()
                    ))),
                );
            }

            // PHP iterates `$autoload[$type]` as a PHP array regardless of whether it is a
            // string-keyed map (psr-0/psr-4) or a numerically-indexed list (classmap/files/
            // exclude-from-classmap, which JSON decodes to `PhpMixed::List`). Normalize both into
            // `(key, value)` pairs so list-form types are not silently skipped.
            let type_arr: IndexMap<BString, PhpMixed> = match type_value {
                PhpMixed::Array(a) => a.clone(),
                PhpMixed::List(l) => l
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (i.to_php_string(), v.clone()))
                    .collect(),
                _ => IndexMap::new(),
            };
            for (namespace, paths) in type_arr {
                let namespace = if [B("psr-4"), B("psr-0")].contains(&r#type.as_bytes()) {
                    // normalize namespaces to ensure "\" becomes "" and others do not have leading separators as they are not needed
                    ltrim_chars(&namespace, "\\")
                } else {
                    namespace
                };
                // PHP: foreach ((array) $paths as $path) — handles scalar by wrapping in an array
                let path_list: Vec<PhpMixed> = match &paths {
                    PhpMixed::List(l) => l.to_vec(),
                    PhpMixed::Array(a) => a.values().cloned().collect(),
                    other => vec![other.clone()],
                };
                for path in path_list {
                    let mut path_str = path.as_string().unwrap_or_default().to_owned();
                    if (r#type == "files"
                        || r#type == "classmap"
                        || r#type == "exclude-from-classmap")
                        && package.get_target_dir().is_some()
                        && !Filesystem::is_readable(path_from_bytes(&bformat!(
                            "{install_path}/{path_str}"
                        )))
                    {
                        // remove target-dir from file paths of the root package
                        if is_root {
                            // Regex pattern compatibility:
                            // PHP swaps every path separator for a `<dirsep>` marker, runs
                            // `preg_quote` over the whole target dir and rewrites the quoted
                            // `\<dirsep\>` into `[\\/]`. `preg_quote` emits `<` and `>`
                            // unescaped here, because the `regex` crate reads `\<`/`\>` as word
                            // boundaries, so the marker is not recoverable from the quoted
                            // string. Quote each separator-delimited segment on its own and join
                            // the segments with the same character class.
                            let target_dir = implode(
                                "[\\\\/]",
                                &package
                                    .get_target_dir()
                                    .unwrap_or_default()
                                    .split(|b| *b == b'/' || *b == b'\\')
                                    .map(|segment| preg_quote(segment, None))
                                    .collect::<Vec<BString>>(),
                            );
                            path_str = ltrim_chars(
                                preg_replace(
                                    bformat!("{{^{target_dir}}}"),
                                    "",
                                    ltrim_chars(&path_str, "\\/"),
                                ),
                                "\\/",
                            );
                        } else {
                            // add target-dir from file paths that don't have it
                            path_str = bformat!(
                                "{}/{path_str}",
                                package.get_target_dir().unwrap_or_default()
                            );
                        }
                    }

                    if r#type == "exclude-from-classmap" {
                        // first escape user input
                        let p = preg_replace(
                            php_regex!("{/+}"),
                            "/",
                            preg_quote(trim_chars(strtr(&path_str, "\\", "/"), "/"), None),
                        );

                        // add support for wildcards * and **
                        let p = strtr_array(&p, &{
                            let mut m: IndexMap<&BStr, &BStr> = IndexMap::new();
                            m.insert(BStr::new("\\*\\*"), BStr::new(".+?"));
                            m.insert(BStr::new("\\*"), BStr::new("[^/]+?"));
                            m
                        });

                        // add support for up-level relative paths
                        let updir_cell: std::cell::RefCell<Option<BString>> =
                            std::cell::RefCell::new(None);
                        let p = preg_replace_callback(
                            php_regex!("{^((?:(?:\\\\\\.){1,2}+/)+)}"),
                            |matches: &PregMatches| -> anyhow::Result<BString> {
                                // undo preg_quote for the matched string
                                *updir_cell.borrow_mut() = Some(str_replace(
                                    "\\.",
                                    ".",
                                    matches.get(1).unwrap_or_default(),
                                ));

                                Ok(BString::default())
                            },
                            &p,
                        )
                        .expect("the replacement callback cannot fail");
                        let updir: Option<BString> = updir_cell.into_inner();
                        let install_path_for_resolve = if install_path.is_empty() {
                            strtr(
                                path_to_bytes(&Platform::get_cwd(false).unwrap_or_default()),
                                "\\",
                                "/",
                            )
                        } else {
                            install_path.clone()
                        };

                        let resolved_path = realpath(path_from_bytes(&bformat!(
                            "{install_path_for_resolve}/{}",
                            updir.clone().unwrap_or_default()
                        )));
                        let Some(resolved_path) = resolved_path else {
                            continue;
                        };
                        let entry = bformat!(
                            "{}/{p}($|/)",
                            preg_quote(strtr(path_to_bytes(&resolved_path), "\\", "/"), None)
                        );
                        autoloads.insert(numeric_index.to_php_string(), PhpMixed::string(entry));
                        numeric_index += 1;
                        continue;
                    }

                    let relative_path = if install_path.is_empty() {
                        if path_str.is_empty() {
                            BString::from(".")
                        } else {
                            path_str.clone()
                        }
                    } else {
                        bformat!("{install_path}/{path_str}")
                    };

                    if r#type == "files" {
                        autoloads.insert(
                            self.get_file_identifier(package.clone(), path_str.as_bstr()),
                            PhpMixed::string(relative_path),
                        );
                        continue;
                    }
                    if r#type == "classmap" {
                        autoloads.insert(
                            numeric_index.to_php_string(),
                            PhpMixed::string(relative_path),
                        );
                        numeric_index += 1;
                        continue;
                    }

                    // psr-0/psr-4: append to namespace's list
                    let entry = autoloads
                        .entry(namespace.clone())
                        .or_insert_with(|| PhpMixed::List(vec![]));
                    if let PhpMixed::List(l) = entry {
                        l.push(PhpMixed::string(relative_path));
                    }
                }
            }
        }

        autoloads
    }

    fn get_file_identifier(&self, package: PackageInterfaceHandle, path: &BStr) -> BString {
        // TODO composer v3 change this to sha1 or xxh3? Possibly not worth the potential breakage though
        hash("md5", bformat!("{}:{path}", package.get_name()))
    }

    /// Filters out dev-dependencies
    fn filter_package_map(
        &self,
        package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        root_package: RootPackageInterfaceHandle,
    ) -> Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)> {
        let mut packages: IndexMap<BString, PackageInterfaceHandle> = IndexMap::new();
        let mut include: IndexMap<BString, bool> = IndexMap::new();
        let mut replaced_by: IndexMap<BString, BString> = IndexMap::new();

        for item in &package_map {
            let package = &item.0;
            let name = package.get_name();
            packages.insert(name.clone(), package.clone());
            for (_k, replace) in package.get_replaces().iter() {
                replaced_by.insert(replace.get_target().to_owned(), name.clone());
            }
        }

        // Recursive walk emulating PHP's by-reference closure capture.
        fn add(
            package: PackageInterfaceHandle,
            packages: &IndexMap<BString, PackageInterfaceHandle>,
            include: &mut IndexMap<BString, bool>,
            replaced_by: &IndexMap<BString, BString>,
        ) {
            for (_k, link) in package.get_requires().iter() {
                let mut target = link.get_target().to_owned();
                if let Some(rep) = replaced_by.get(&target) {
                    target = rep.clone();
                }
                if !include.contains_key(&target) {
                    include.insert(target.clone(), true);
                    if let Some(p) = packages.get(&target) {
                        add(p.clone(), packages, include, replaced_by);
                    }
                }
            }
        }
        add(root_package.into(), &packages, &mut include, &replaced_by);

        package_map
            .into_iter()
            .filter(|item| {
                let package = &item.0;
                for name in package.get_names(true) {
                    if include.contains_key(&name) {
                        return true;
                    }
                }
                false
            })
            .collect()
    }

    /// Sorts packages by dependency weight
    ///
    /// Packages of equal weight are sorted alphabetically
    fn sort_package_map(
        &self,
        package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
    ) -> Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)> {
        let mut packages: IndexMap<BString, PackageInterfaceHandle> = IndexMap::new();
        let mut paths: IndexMap<BString, Option<std::path::PathBuf>> = IndexMap::new();

        for item in &package_map {
            let (package, path) = item;
            let name = package.get_name();
            packages.insert(name.clone(), package.clone());
            paths.insert(name, path.clone());
        }

        let sorted_packages =
            PackageSorter::sort_packages(packages.values().cloned().collect(), IndexMap::new());

        let mut sorted_package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)> =
            vec![];

        for package in sorted_packages {
            let name = package.get_name();
            sorted_package_map.push((
                packages.get(&name).unwrap().clone(),
                paths.get(&name).cloned().flatten(),
            ));
        }

        sorted_package_map
    }
}

// Composer's Composer::setAutoloadGenerator() accepts any AutoloadGenerator subclass, so plugins
// may swap in a replacement. The interface captures the methods reached through Composer's accessor
// and through the `Rc<dyn AutoloadGeneratorInterface>` references fed from it.
#[php_binding(r"Composer\Autoload\AutoloadGenerator")]
pub trait AutoloadGeneratorInterface: std::fmt::Debug {
    fn set_dev_mode(&self, dev_mode: bool);
    fn set_class_map_authoritative(&self, class_map_authoritative: bool);
    fn set_apcu(&self, apcu: bool, apcu_prefix: Option<BString>);
    fn set_run_scripts(&self, run_scripts: bool);
    fn set_dry_run(&self, dry_run: bool);
    #[php(skip)]
    fn set_platform_requirement_filter(
        &self,
        platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface>,
    );
    #[php(skip)]
    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    fn dump(
        &self,
        config: &Config,
        local_repo: RepositoryInterfaceHandle,
        root_package: RootPackageInterfaceHandle,
        installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
        target_dir: &BStr,
        scan_psr_packages: bool,
        suffix: Option<BString>,
        locker: Option<std::rc::Rc<dyn LockerInterface>>,
        strict_ambiguous: bool,
    ) -> anyhow::Result<ClassMap>;
    #[php(skip)]
    fn build_package_map(
        &self,
        installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
        root_package: RootPackageInterfaceHandle,
        packages: Vec<PackageInterfaceHandle>,
    ) -> anyhow::Result<Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>>;
    #[php(skip)]
    fn parse_autoloads(
        &self,
        package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        root_package: RootPackageInterfaceHandle,
        filtered_dev_packages: PhpMixed,
    ) -> IndexMap<BString, PhpMixed>;
    #[php(skip)]
    fn create_loader(
        &self,
        autoloads: &IndexMap<BString, PhpMixed>,
        vendor_dir: Option<BString>,
    ) -> anyhow::Result<std::rc::Rc<ClassLoader>>;
}

impl AutoloadGeneratorInterface for AutoloadGenerator {
    fn set_dev_mode(&self, dev_mode: bool) {
        self.set_dev_mode(dev_mode);
    }

    fn set_class_map_authoritative(&self, class_map_authoritative: bool) {
        self.set_class_map_authoritative(class_map_authoritative);
    }

    fn set_apcu(&self, apcu: bool, apcu_prefix: Option<BString>) {
        self.set_apcu(apcu, apcu_prefix);
    }

    fn set_run_scripts(&self, run_scripts: bool) {
        self.set_run_scripts(run_scripts);
    }

    fn set_dry_run(&self, dry_run: bool) {
        self.set_dry_run(dry_run);
    }

    fn set_platform_requirement_filter(
        &self,
        platform_requirement_filter: std::rc::Rc<dyn PlatformRequirementFilterInterface>,
    ) {
        self.set_platform_requirement_filter(platform_requirement_filter);
    }

    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    fn dump(
        &self,
        config: &Config,
        local_repo: RepositoryInterfaceHandle,
        root_package: RootPackageInterfaceHandle,
        installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
        target_dir: &BStr,
        scan_psr_packages: bool,
        suffix: Option<BString>,
        locker: Option<std::rc::Rc<dyn LockerInterface>>,
        strict_ambiguous: bool,
    ) -> anyhow::Result<ClassMap> {
        self.dump(
            config,
            local_repo,
            root_package,
            installation_manager,
            target_dir,
            scan_psr_packages,
            suffix,
            locker,
            strict_ambiguous,
        )
    }

    fn build_package_map(
        &self,
        installation_manager: std::rc::Rc<dyn InstallationManagerInterface>,
        root_package: RootPackageInterfaceHandle,
        packages: Vec<PackageInterfaceHandle>,
    ) -> anyhow::Result<Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>> {
        self.build_package_map(installation_manager, root_package, packages)
    }

    fn parse_autoloads(
        &self,
        package_map: Vec<(PackageInterfaceHandle, Option<std::path::PathBuf>)>,
        root_package: RootPackageInterfaceHandle,
        filtered_dev_packages: PhpMixed,
    ) -> IndexMap<BString, PhpMixed> {
        self.parse_autoloads(package_map, root_package, filtered_dev_packages)
    }

    fn create_loader(
        &self,
        autoloads: &IndexMap<BString, PhpMixed>,
        vendor_dir: Option<BString>,
    ) -> anyhow::Result<std::rc::Rc<ClassLoader>> {
        self.create_loader(autoloads, vendor_dir)
    }
}
