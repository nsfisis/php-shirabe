//! ref: composer/src/Composer/Downloader/DownloadManager.php sha1:13600ee30eb03a12f8830e12cb73d659adbd8507

use crate::downloader::DownloaderInterface;
use crate::exception::IrrecoverableDownloadException;
use crate::io::{IOInterface, IOInterfaceWrite};
use crate::package::PackageInterfaceHandle;
use crate::util::Filesystem;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, LogicException, PhpMixed, PhpProp, RuntimeException,
    ToPhpString, array_keys, array_reverse, array_shift, bformat, dirname, implode,
    in_array_strict, path_from_bytes, path_to_bytes, preg_is_match, preg_quote, rtrim_chars,
    str_replace, strtolower, usort,
};

/// Downloaders manager.
#[derive(Debug)]
pub struct DownloadManager {
    io: std::rc::Rc<dyn IOInterface>,
    prefer_dist: PhpProp<bool>,
    prefer_source: PhpProp<bool>,
    package_preferences: PhpProp<std::rc::Rc<IndexMap<BString, BString>>>,
    filesystem: std::rc::Rc<Filesystem>,
    downloaders: PhpProp<
        std::rc::Rc<IndexMap<BString, std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>>>,
    >,
    source_fallback: PhpProp<bool>,
    source_fallback_deprecation_warned: PhpProp<bool>,
}

impl DownloadManager {
    /// Initializes download manager.
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        prefer_source: bool,
        filesystem: Option<std::rc::Rc<Filesystem>>,
    ) -> Self {
        let filesystem = filesystem.unwrap_or_else(|| std::rc::Rc::new(Filesystem::new(None)));
        Self {
            io,
            prefer_source: PhpProp::new(prefer_source),
            prefer_dist: PhpProp::new(false),
            package_preferences: PhpProp::default(),
            filesystem,
            downloaders: PhpProp::default(),
            source_fallback: PhpProp::new(false),
            source_fallback_deprecation_warned: PhpProp::new(false),
        }
    }

    /// Makes downloader prefer source installation over the dist.
    pub fn set_prefer_source(&self, prefer_source: bool) {
        self.prefer_source.set(prefer_source);
    }

    /// Makes downloader prefer dist installation over the source.
    pub fn set_prefer_dist(&self, prefer_dist: bool) {
        self.prefer_dist.set(prefer_dist);
    }

    /// Sets fine tuned preference settings for package level source/dist selection.
    pub fn set_preferences(&self, preferences: IndexMap<BString, BString>) {
        self.package_preferences.set(std::rc::Rc::new(preferences));
    }

    /// Allow fallback to alternative sources when download fails.
    pub fn set_source_fallback(&self, source_fallback: bool) {
        if source_fallback && !self.source_fallback_deprecation_warned.cloned() {
            self.io.write_error("<warning>The source-fallback option is deprecated and will be removed in Composer 2.11 as automatic fallback between dist and source has security implications.</warning>");
            self.io.write_error("<warning>If you have a legitimate use case and do not want us to remove it in 2.11, please open an issue at https://github.com/composer/composer/issues to let us know.</warning>");
            self.source_fallback_deprecation_warned.set(true);
        }

        self.source_fallback.set(source_fallback);
    }

    /// Sets installer downloader for a specific installation type.
    pub fn set_downloader(
        &self,
        r#type: impl AsRef<[u8]>,
        downloader: std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>,
    ) {
        let r#type = strtolower(r#type);
        self.downloaders
            .update(|downloaders| std::rc::Rc::make_mut(downloaders).insert(r#type, downloader));
    }

    /// Returns downloader for a specific installation type.
    pub fn get_downloader(
        &self,
        r#type: impl AsRef<[u8]>,
    ) -> anyhow::Result<std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>> {
        let r#type = strtolower(r#type);
        let downloaders = self.downloaders.cloned();
        if !downloaders.contains_key(r#type.as_bstr()) {
            return Err(InvalidArgumentException::new(bformat!(
                "Unknown downloader type: {}. Available types: {}.",
                r#type,
                implode(", ", &array_keys(&downloaders))
            ))
            .into());
        }

        Ok(downloaders.get(r#type.as_bstr()).unwrap().clone())
    }

    /// Returns downloader for already installed package.
    pub fn get_downloader_for_package(
        &self,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>>> {
        let installation_source = package.get_installation_source();

        if "metapackage" == package.get_type() {
            return Ok(None);
        }

        let downloader = if installation_source.as_ref().is_some_and(|s| s == "dist") {
            self.get_downloader(package.get_dist_type().unwrap_or_default())?
        } else if installation_source.as_ref().is_some_and(|s| s == "source") {
            self.get_downloader(package.get_source_type().unwrap_or_default())?
        } else {
            return Err(InvalidArgumentException::new(bformat!(
                "Package {} does not have an installation source set",
                package.to_php_string()
            ))
            .into());
        };

        let downloader_installation_source = downloader.borrow().get_installation_source()?;
        if installation_source
            .as_ref()
            .is_none_or(|s| *s != downloader_installation_source)
        {
            return Err(LogicException::new(bformat!("Downloader \"{}\" is a {downloader_installation_source} type downloader and can not be used to download {} for package {}", downloader.borrow().php_class_name(), installation_source.unwrap_or_default(), package.to_php_string()))
            .into());
        }

        Ok(Some(downloader))
    }

    pub fn get_downloader_type(
        &self,
        downloader: &std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>,
    ) -> BString {
        // PHP: array_search($downloader, $this->downloaders)
        for (r#type, candidate) in self.downloaders.cloned().iter() {
            if std::rc::Rc::ptr_eq(candidate, downloader) {
                return r#type.clone();
            }
        }
        BString::default()
    }

    /// Downloads package into target dir.
    pub async fn download(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let target_dir = self.normalize_target_dir(target_dir);
        self.filesystem
            .ensure_directory_exists(path_from_bytes(&dirname(path_to_bytes(&target_dir))));

        let mut sources = self.get_available_sources(package.clone(), prev_package.clone())?;

        let mut retry = false;
        loop {
            let source = match array_shift(&mut sources) {
                Some(s) => s,
                None => {
                    return Ok(None);
                }
            };
            if retry {
                self.io.write_error(bformat!(
                    "    <warning>Now trying to download from {source}</warning>"
                ));
            }
            package.set_installation_source(Some(source.clone()));

            let Some(downloader) = self.get_downloader_for_package(package.clone())? else {
                return Ok(None);
            };

            let result = match downloader
                .borrow()
                .download(package.clone(), &target_dir, prev_package.clone())
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    if e.is_instanceof::<RuntimeException>()
                        && !e.is_instanceof::<IrrecoverableDownloadException>()
                    {
                        let next_source = sources.first();
                        // Only fallback from dist to source is gated by the sourceFallback flag, as it can
                        // silently switch to less-trusted code or cause other issues where people rely on dists.
                        // Falling back the other way around (source -> dist) is always allowed.
                        let blocked = next_source.is_some_and(|s| s == "source")
                            && !self.source_fallback.cloned();
                        if next_source.is_none() || blocked {
                            if blocked {
                                let message = e
                                    .catch::<RuntimeException>()
                                    .unwrap()
                                    .get_message()
                                    .to_owned();
                                self.io.write_error(bformat!(
                                    "    <warning>Failed to download {} from {source}: {message}</warning>",
                                    package.get_pretty_name()
                                ));
                                self.io.write_error("    <warning>Source fallback is disabled. Not trying alternative sources.</warning>");
                            }
                            return Err(e);
                        }

                        let message = e
                            .catch::<RuntimeException>()
                            .unwrap()
                            .get_message()
                            .to_owned();
                        self.io.write_error(bformat!(
                            "    <warning>Failed to download {} from {source}: {message}</warning>",
                            package.get_pretty_name()
                        ));

                        retry = true;
                        continue;
                    }

                    return Err(e);
                }
            };

            return Ok(result);
        }
    }

    /// Prepares an operation execution
    pub async fn prepare(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let target_dir = self.normalize_target_dir(target_dir);
        if let Some(downloader) = self.get_downloader_for_package(package.clone())? {
            return downloader
                .borrow()
                .prepare(r#type, package, &target_dir, prev_package)
                .await;
        }

        Ok(None)
    }

    /// Installs package into target dir.
    pub async fn install(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let target_dir = self.normalize_target_dir(target_dir);
        if let Some(downloader) = self.get_downloader_for_package(package.clone())? {
            return downloader.borrow().install(package, &target_dir).await;
        }

        Ok(None)
    }

    /// Updates package from initial to target version.
    pub async fn update(
        &self,
        initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let target_dir = self.normalize_target_dir(target_dir);
        let downloader = self.get_downloader_for_package(target.clone())?;
        let initial_downloader = self.get_downloader_for_package(initial.clone())?;

        let (initial_downloader, downloader) = match (initial_downloader, downloader) {
            // no downloaders present means update from metapackage to metapackage, nothing to do
            (None, None) => return Ok(None),
            // if we have a downloader present before, but not after, the package became a metapackage and its files should be removed
            (Some(initial_downloader), None) => {
                return initial_downloader
                    .borrow()
                    .remove(initial, &target_dir)
                    .await;
            }
            // we had no downloader but now have one, so a metapackage became a concrete package and we just install it
            (None, Some(downloader)) => {
                return downloader.borrow().install(target, &target_dir).await;
            }
            (Some(initial_downloader), Some(downloader)) => (initial_downloader, downloader),
        };

        let initial_type = self.get_downloader_type(&initial_downloader);
        let target_type = self.get_downloader_type(&downloader);
        if initial_type == target_type {
            match downloader
                .borrow()
                .update(initial.clone(), target.clone(), &target_dir)
                .await
            {
                Ok(p) => return Ok(p),
                Err(e) => {
                    // PHP catches only \RuntimeException; other exceptions propagate uncaught.
                    if !e.is_instanceof::<RuntimeException>() {
                        return Err(e);
                    }
                    if !self.io.is_interactive() {
                        return Err(e);
                    }
                    let message = e
                        .catch::<RuntimeException>()
                        .unwrap()
                        .get_message()
                        .to_owned();
                    self.io
                        .write_error(bformat!("<error>    Update failed ({message})</error>"));
                    if !self.io.ask_confirmation(
                        "    Would you like to try reinstalling the package instead [<comment>yes</comment>]? ",
                        true,
                    )? {
                        return Err(e);
                    }
                }
            }
        }

        // if downloader type changed, or update failed and user asks for reinstall,
        // we wipe the dir and do a new install instead of updating it
        if initial_type != target_type {
            // on a type change the existing source install is about to be wiped, so
            // run its uninstall guard first to avoid silently dropping local changes
            // in a modified VCS checkout
            initial_downloader
                .borrow()
                .prepare(BStr::new("uninstall"), initial.clone(), &target_dir, None)
                .await?;
        }

        // PHP: return $promise->then(fn () => $this->install($target, $targetDir));
        let _ = initial_downloader
            .borrow()
            .remove(initial, &target_dir)
            .await?;
        self.install(target, &target_dir).await
    }

    /// Removes package from target dir.
    pub async fn remove(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let target_dir = self.normalize_target_dir(target_dir);
        if let Some(downloader) = self.get_downloader_for_package(package.clone())? {
            return downloader.borrow().remove(package, &target_dir).await;
        }

        Ok(None)
    }

    /// Cleans up a failed operation
    pub async fn cleanup(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        let target_dir = self.normalize_target_dir(target_dir);
        if let Some(downloader) = self.get_downloader_for_package(package.clone())? {
            return downloader
                .borrow()
                .cleanup(r#type, package, &target_dir, prev_package)
                .await;
        }

        Ok(None)
    }

    /// Determines the install preference of a package
    fn resolve_package_install_preference(&self, package: PackageInterfaceHandle) -> &'static BStr {
        for (pattern, preference) in self.package_preferences.cloned().iter() {
            let pattern_regex = bformat!(
                "{{^{}$}}i",
                str_replace("\\*", ".*", preg_quote(pattern, None))
            );
            if preg_is_match(&pattern_regex, package.get_name()) {
                if "dist" == preference || (!package.is_dev() && "auto" == preference) {
                    return BStr::new("dist");
                }

                return BStr::new("source");
            }
        }

        if package.is_dev() {
            BStr::new("source")
        } else {
            BStr::new("dist")
        }
    }

    fn get_available_sources(
        &self,
        package: PackageInterfaceHandle,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Vec<BString>> {
        let source_type = package.get_source_type();
        let dist_type = package.get_dist_type();

        // add source before dist by default
        let mut sources: Vec<BString> = vec![];
        if source_type.is_some() && !source_type.unwrap().is_empty() {
            sources.push(BString::from("source"));
        }
        if dist_type.is_some() && !dist_type.unwrap().is_empty() {
            sources.push(BString::from("dist"));
        }

        if sources.is_empty() {
            return Err(InvalidArgumentException::new(bformat!(
                "Package {} must have a source or dist specified",
                package.to_php_string()
            ))
            .into());
        }

        if let Some(prev) = prev_package {
            // if we are updating, we want to keep the same source as the previously installed package (if available in the new one)
            let prev_source = prev.get_installation_source();
            if in_array_strict(
                prev_source.clone().unwrap_or_default(),
                &sources
                    .iter()
                    .map(|s| PhpMixed::string(s.clone()))
                    .collect::<Vec<_>>(),
            )
                // unless the previous package was stable dist (by default) and the new package is dev, then we allow the new default to take over
                && !(!prev.is_dev()
                    && prev.get_installation_source().is_some_and(|s| s == "dist")
                    && package.is_dev())
            {
                let prev_source_owned = prev_source.unwrap_or_default();
                usort(&mut sources, move |a: &BString, b: &BString| -> i64 {
                    if *a == prev_source_owned { -1 } else { 1 }
                });

                return Ok(sources);
            }
        }

        // reverse sources in case dist is the preferred source for this package
        if !self.prefer_source.cloned()
            && (self.prefer_dist.cloned()
                || "dist" == self.resolve_package_install_preference(package))
        {
            sources = array_reverse(&sources, false);
        }

        Ok(sources)
    }

    /// For testing only: exposes the private `getAvailableSources` for the
    /// DownloadManagerTest::testGetAvailableSourcesUpdateSticksToSameSource case,
    /// which reaches it through `ReflectionMethod` in PHP.
    pub fn __get_available_sources(
        &self,
        package: PackageInterfaceHandle,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Vec<BString>> {
        self.get_available_sources(package, prev_package)
    }

    /// Downloaders expect a /path/to/dir without trailing slash
    ///
    /// If any Installer provides a path with a trailing slash, this can cause bugs so make sure we remove them
    fn normalize_target_dir(&self, dir: &std::path::Path) -> std::path::PathBuf {
        let dir = path_to_bytes(dir);
        if dir == b"\\" || dir == b"/" {
            return path_from_bytes(dir).to_path_buf();
        }

        path_from_bytes(&rtrim_chars(dir, "\\/")).to_path_buf()
    }
}

// Composer's Composer::setDownloadManager() accepts any DownloadManager subclass, so plugins may
// swap in a replacement. The interface captures the methods reached through Composer's accessor and
// through the `Rc<RefCell<dyn DownloadManagerInterface>>` references fed from it.
#[php_binding(r"Composer\Downloader\DownloadManager")]
#[async_trait::async_trait(?Send)]
pub trait DownloadManagerInterface: std::fmt::Debug {
    fn set_prefer_source(&self, prefer_source: bool);
    fn set_prefer_dist(&self, prefer_dist: bool);
    fn set_source_fallback(&self, source_fallback: bool);
    #[php(skip)]
    fn get_downloader_for_package(
        &self,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>>>;
    async fn download(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>>;
    async fn prepare(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>>;
    async fn install(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>>;
    async fn update(
        &self,
        initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>>;
    async fn remove(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>>;
    async fn cleanup(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>>;
}

#[async_trait::async_trait(?Send)]
impl DownloadManagerInterface for DownloadManager {
    fn set_prefer_source(&self, prefer_source: bool) {
        self.set_prefer_source(prefer_source);
    }

    fn set_prefer_dist(&self, prefer_dist: bool) {
        self.set_prefer_dist(prefer_dist);
    }

    fn set_source_fallback(&self, source_fallback: bool) {
        self.set_source_fallback(source_fallback);
    }

    fn get_downloader_for_package(
        &self,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<std::rc::Rc<std::cell::RefCell<dyn DownloaderInterface>>>> {
        self.get_downloader_for_package(package)
    }

    async fn download(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.download(package, target_dir, prev_package).await
    }

    async fn prepare(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.prepare(r#type, package, target_dir, prev_package)
            .await
    }

    async fn install(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.install(package, target_dir).await
    }

    async fn update(
        &self,
        initial: PackageInterfaceHandle,
        target: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.update(initial, target, target_dir).await
    }

    async fn remove(
        &self,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.remove(package, target_dir).await
    }

    async fn cleanup(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        target_dir: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.cleanup(r#type, package, target_dir, prev_package)
            .await
    }
}
