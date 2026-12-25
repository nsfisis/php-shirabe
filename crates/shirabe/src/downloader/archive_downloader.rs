//! ref: composer/src/Composer/Downloader/ArchiveDownloader.php sha1:53395af954218755644bf6a0a2c7ce13eff7c2ad

use crate::dependency_resolver::operation::InstallOperation;
use crate::downloader::{DownloaderInterface, FileDownloader};
use crate::io::IOInterfaceWrite;
use crate::package::PackageInterfaceHandle;
use crate::util::{Filesystem, Platform};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, ToPhpString, bformat, bin2hex, file_exists, is_dir,
    is_link, path_from_bytes, path_to_bytes, random_bytes, realpath,
};
use shirabe_symfony_finder::Finder;

pub trait ArchiveDownloader {
    fn inner(&self) -> &FileDownloader;
    fn cleanup_executed(&self) -> &std::cell::RefCell<IndexMap<BString, bool>>;

    async fn extract(
        &self,
        package: PackageInterfaceHandle,
        file: &std::path::Path,
        path: &std::path::Path,
    ) -> anyhow::Result<Option<PhpMixed>>;

    async fn prepare(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.cleanup_executed()
            .borrow_mut()
            .shift_remove(package.get_name().as_bstr());
        self.inner()
            .prepare(r#type, package, path, prev_package)
            .await
    }

    async fn cleanup(
        &self,
        r#type: &BStr,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        self.cleanup_executed()
            .borrow_mut()
            .insert(package.get_name(), true);
        self.inner()
            .cleanup(r#type, package, path, prev_package)
            .await
    }

    async fn install(
        &self,
        package: PackageInterfaceHandle,
        path: &std::path::Path,
        output: bool,
    ) -> anyhow::Result<Option<PhpMixed>> {
        if output {
            self.inner().io.borrow().write_error(bformat!(
                "  - {}{}",
                InstallOperation::format(package.clone(), false),
                self.get_install_operation_appendix(package.clone(), path)
            ));
        }

        let vendor_dir = self.inner().config.get_path("vendor-dir")?;

        // clean up the target directory, unless it contains the vendor dir, as the vendor dir contains
        // the archive to be extracted. This is the case when installing with create-project in the current directory
        // but in that case we ensure the directory is empty already in ProjectInstaller so no need to empty it here.
        if !path_to_bytes(
            &self
                .inner()
                .filesystem
                .normalize_path(path_from_bytes(&vendor_dir)),
        )
        .contains_str(path_to_bytes(&self.inner().filesystem.normalize_path(
            path_from_bytes(&bformat!("{path}{}", std::path::MAIN_SEPARATOR_STR)),
        ))) {
            self.inner().filesystem.empty_directory(path, true);
        }

        let temporary_dir = loop {
            let candidate = std::path::PathBuf::from(path_from_bytes(&bformat!(
                "{vendor_dir}/composer/{}",
                bin2hex(random_bytes(4))
            )));
            if !is_dir(&candidate) {
                break candidate;
            }
        };

        self.inner()
            .add_cleanup_path(package.clone(), &temporary_dir);
        // avoid cleaning up $path if installing in "." for eg create-project as we can not
        // delete the directory we are currently in on windows
        if !is_dir(path)
            || realpath(path).as_deref().map(std::path::Path::as_os_str)
                != Some(Platform::get_cwd(false).unwrap_or_default().as_os_str())
        {
            self.inner().add_cleanup_path(package.clone(), path);
        }

        self.inner()
            .filesystem
            .ensure_directory_exists(&temporary_dir);
        let file_name = self.inner().get_file_name(package.clone(), path)?;

        match self
            .extract(package.clone(), &file_name, &temporary_dir)
            .await
        {
            Err(e) => {
                install_cleanup(self.inner(), package.clone(), path, &temporary_dir)?;
                Err(e)
            }
            Ok(_) => {
                if file_exists(&file_name) {
                    self.inner().filesystem.unlink(&file_name)?;
                }

                let mut rename_as_one = false;
                if !file_exists(path) {
                    rename_as_one = true;
                } else if self.inner().filesystem.is_dir_empty(path) {
                    let removed = self.inner().filesystem.remove_directory_php(path);
                    match removed {
                        Ok(true) => {
                            rename_as_one = true;
                        }
                        Ok(false) => {}
                        Err(e) => {
                            // ignore error, and simply do not renameAsOne
                            if !e.is_instanceof::<RuntimeException>() {
                                return Err(e);
                            }
                        }
                    }
                }

                // metadata siblings must not prevent unwrapping a single top-level dir
                let content_dir = get_folder_content(&temporary_dir, true);
                let single_dir_at_top_level =
                    content_dir.len() == 1 && content_dir.first().map(is_dir).unwrap_or(false);
                // unwrapping a symlink would make the package dir point anywhere on the filesystem
                if single_dir_at_top_level && content_dir.first().is_some_and(is_link) {
                    return Err(RuntimeException::new(bformat!("Installing {} failed as its archive contains a single top-level symlink instead of a directory, invalid package.", package.to_php_string()))
                    .into());
                }

                if rename_as_one {
                    // if the target $path is clear, we can rename the whole package in one go instead of looping over the contents
                    let extracted_dir: std::path::PathBuf = if single_dir_at_top_level {
                        content_dir.first().unwrap().clone()
                    } else {
                        temporary_dir.clone()
                    };
                    self.inner().filesystem.rename(&extracted_dir, path)?;
                } else {
                    // only one dir in the archive, extract its contents out of it
                    let mut from = temporary_dir.clone();
                    if single_dir_at_top_level {
                        from = content_dir.first().unwrap().clone();
                    }

                    rename_recursively(&self.inner().filesystem, package.clone(), &from, path)?;
                }

                Filesystem::remove_directory_async_via(&self.inner().filesystem, &temporary_dir)
                    .await?;
                self.inner()
                    .remove_cleanup_path(package.clone(), &temporary_dir);
                self.inner().remove_cleanup_path(package, path);

                Ok(None)
            }
        }
    }

    fn get_install_operation_appendix(
        &self,
        _package: PackageInterfaceHandle,
        _path: &std::path::Path,
    ) -> &BStr {
        BStr::new(": Extracting archive")
    }
}

fn install_cleanup(
    inner: &FileDownloader,
    package: PackageInterfaceHandle,
    path: &std::path::Path,
    temporary_dir: &std::path::Path,
) -> anyhow::Result<()> {
    // remove cache if the file was corrupted
    inner.clear_last_cache_write(package.clone());

    // clean up
    inner.filesystem.remove_directory(temporary_dir)?;
    if is_dir(path)
        && realpath(path).as_deref().map(std::path::Path::as_os_str)
            != Some(Platform::get_cwd(false).unwrap_or_default().as_os_str())
    {
        inner.filesystem.remove_directory(path)?;
    }
    inner.remove_cleanup_path(package.clone(), temporary_dir);
    let realpath = realpath(path);
    if let Some(realpath) = realpath {
        inner.remove_cleanup_path(package, &realpath);
    }

    Ok(())
}

/// Returns the folder content, optionally excluding OS metadata entries
fn get_folder_content(
    dir: impl AsRef<std::path::Path>,
    skip_metadata: bool,
) -> Vec<std::path::PathBuf> {
    let mut finder = Finder::create();
    finder
        .ignore_vcs(false)
        .ignore_dot_files(false)
        .depth(0)
        .r#in(dir.as_ref());

    if skip_metadata {
        finder.not_name(Platform::METADATA_NAME_REGEX);
    }

    finder.iter().collect()
}

/// Renames (and recursively merges if needed) a folder into another one
///
/// For custom installers, where packages may share paths, and given Composer 2's parallelism, we need to make sure
/// that the source directory gets merged into the target one if the target exists. Otherwise rename() by default would
/// put the source into the target e.g. src/ => target/src/ (assuming target exists) instead of src/ => target/
fn rename_recursively(
    filesystem: &std::rc::Rc<Filesystem>,
    package: PackageInterfaceHandle,
    from: &std::path::Path,
    to: &std::path::Path,
) -> anyhow::Result<()> {
    let content_dir = get_folder_content(from, false);

    // move files back out of the temp dir
    for file in &content_dir {
        let target = to.join(
            file.file_name()
                .expect("Finder always yields entries with a file name"),
        );
        if is_dir(&target) {
            if !is_dir(file) || is_link(file) {
                return Err(RuntimeException::new(bformat!("Installing {} would lead to overwriting the {target} directory with a file from the package, invalid operation.", package.to_php_string()))
                .into());
            }
            rename_recursively(filesystem, package.clone(), file, &target)?;
        } else {
            filesystem.rename(file, &target)?;
        }
    }

    Ok(())
}
