//! ref: composer/src/Composer/Util/Filesystem.php sha1:a29e344d3702a749e26f20bc5cc5671c5502bc9d

use crate::util::{Platform, ProcessExecutor};
use bstr::{BString, ByteSlice as _, ByteVec as _};
use shirabe_php_binding_macros::php_binding;
use shirabe_php_shim::{
    CHILD_FIRST, InvalidArgumentException, LogicException, PhpMixed, PhpProp, PhpResource,
    PregMatches, RuntimeException, SELF_FIRST, SKIP_DOTS, basename, bformat, bin2hex, chdir, chgrp,
    chmod, chown, clearstatcache, clearstatcache_with_realpath_cache,
    clearstatcache_with_realpath_cache_and_filename, copy, dirname, display_to_bytes, fclose, feof,
    file_exists, file_get_contents, file_put_contents, fileatime, filemtime, filesize, fopen,
    fread, fstat, fwrite, is_dir, is_file, is_link, is_readable, is_writable, lstat, mkdir,
    os_str_from_bytes, path_from_bytes, path_to_bytes, php_regex, preg_is_match, preg_match,
    preg_replace, preg_replace_callback, random_bytes, realpath, recursive_directory_iterator,
    recursive_iterator_iterator, rename, rewind, rmdir, rtrim_chars, stat, str_repeat, str_replace,
    stream_copy_to_stream, strlen, strncasecmp, strpos, strtoupper, strtr, substr, substr_count,
    symlink, touch_with_mtime_and_atime, umask, unlink, usleep, var_export,
};
use shirabe_symfony_filesystem::exception::IOException;
use shirabe_symfony_finder::Finder;

#[derive(Debug)]
pub struct Filesystem {
    process_executor: PhpProp<Option<std::rc::Rc<ProcessExecutor>>>,
    /// Test-only seam. Always `None` in production; configured via [`Filesystem::__set_mock`].
    mock: PhpProp<Option<FilesystemMock>>,
}

/// Test-only seam mirroring the PHP FileDownloaderTest mock of `Filesystem`.
#[derive(Debug, Default)]
pub struct FilesystemMock {
    /// When `Some`, `remove_directory_async` returns it without touching disk and records the call.
    pub remove_directory_async_result: Option<bool>,
    pub remove_directory_async_paths: Vec<std::path::PathBuf>,
    /// When true, `normalize_path` returns its argument unchanged.
    pub normalize_path_identity: bool,
}

#[php_binding(r"Composer\Util\Filesystem", members = (instance, constructor))]
impl Filesystem {
    #[php(name = "__construct")]
    pub fn new(executor: Option<std::rc::Rc<ProcessExecutor>>) -> Self {
        Self {
            process_executor: PhpProp::new(executor),
            mock: PhpProp::new(None),
        }
    }

    /// For testing only: install the [`FilesystemMock`] seam used by FileDownloaderTest.
    pub fn __set_mock(&self, mock: FilesystemMock) {
        self.mock.set(Some(mock));
    }

    /// For testing only: number of `remove_directory_async` calls intercepted by the seam.
    pub fn __remove_directory_async_calls(&self) -> usize {
        self.__remove_directory_async_paths().len()
    }

    /// For testing only: the directories passed to `remove_directory_async` calls intercepted by
    /// the seam, in call order (ref PHPUnit's `->with($this->equalTo($this->workingDir))`).
    pub fn __remove_directory_async_paths(&self) -> Vec<std::path::PathBuf> {
        self.mock.update(|mock| {
            mock.as_ref()
                .map(|m| m.remove_directory_async_paths.clone())
                .unwrap_or_default()
        })
    }

    pub fn remove(
        &self,
        #[php(decode = std::path::PathBuf)] file: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let file = file.as_ref();
        if is_dir(file) {
            return self.remove_directory(file);
        }

        if file_exists(file) {
            return self.unlink(file);
        }

        Ok(false)
    }

    /// Checks if a directory is empty
    pub fn is_dir_empty(
        &self,
        #[php(decode = std::path::PathBuf)] dir: impl AsRef<std::path::Path>,
    ) -> bool {
        let mut finder = Finder::create();
        finder
            .ignore_vcs(false)
            .ignore_dot_files(false)
            .depth(0)
            .r#in(dir);

        finder.is_empty()
    }

    pub fn empty_directory(
        &self,
        #[php(decode = std::path::PathBuf)] dir: impl AsRef<std::path::Path>,
        ensure_directory_exists: bool,
    ) -> anyhow::Result<()> {
        let dir = dir.as_ref();
        if is_link(dir) && file_exists(dir) {
            self.unlink(dir)?;
        }

        if ensure_directory_exists {
            self.ensure_directory_exists(dir)?;
        }

        if is_dir(dir) {
            let mut finder = Finder::create();
            finder
                .ignore_vcs(false)
                .ignore_dot_files(false)
                .depth(0)
                .r#in(dir);

            for path in finder.iter() {
                self.remove(path)?;
            }
        }
        Ok(())
    }

    /// Recursively remove a directory
    pub fn remove_directory(
        &self,
        #[php(decode = std::path::PathBuf)] directory: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let directory = directory.as_ref();
        let edge_case_result = self.remove_edge_cases(directory)?;
        if let Some(r) = edge_case_result {
            return Ok(r);
        }

        let result = if Platform::is_windows() {
            // TODO(perf,windows): `std::fs::remove_dir_all` is expected to be faster here too,
            // but how it differs from the `rmdir` command has to be investigated first.
            let cmd: Vec<BString> = vec![
                "rmdir".into(),
                "/S".into(),
                "/Q".into(),
                path_to_bytes(&Platform::realpath(directory)).into(),
            ];

            let mut output = PhpMixed::Null;
            self.get_process()
                .execute(&cmd, &mut output, None)
                .map(|n| n == 0)
                .unwrap_or(false)
        } else {
            remove_directory_recursively(directory).is_ok()
        };

        // clear stat cache because external processes aren't tracked by the php stat cache
        clearstatcache();

        if result && !is_dir(directory) {
            return Ok(true);
        }

        self.remove_directory_php(directory)
    }

    /// Recursively remove a directory asynchronously
    pub async fn remove_directory_async_via(
        this: &std::rc::Rc<Filesystem>,
        directory: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let directory = directory.as_ref();
        let mocked = this.mock.update(|mock| {
            let mock = mock.as_mut()?;
            let result = mock.remove_directory_async_result?;
            mock.remove_directory_async_paths
                .push(directory.to_path_buf());
            Some(result)
        });
        if let Some(result) = mocked {
            return Ok(result);
        }

        let edge_case_result = this.remove_edge_cases(directory)?;
        if let Some(r) = edge_case_result {
            return Ok(r);
        }

        let result = if Platform::is_windows() {
            // TODO(perf,windows): `std::fs::remove_dir_all` is expected to be faster here too,
            // but how it differs from the `rmdir` command has to be investigated first.
            let cmd: Vec<BString> = vec![
                "rmdir".into(),
                "/S".into(),
                "/Q".into(),
                path_to_bytes(&Platform::realpath(directory)).into(),
            ];

            let process_executor = this.get_process_handle();
            let process_future = process_executor.execute_async(&cmd, None);
            let mut process = process_future.await?;

            process.is_successful()
        } else {
            remove_directory_recursively_async(directory).await.is_ok()
        };

        // clear stat cache because external processes aren't tracked by the php stat cache
        clearstatcache();

        if result && !is_dir(directory) {
            return Ok(true);
        }

        this.remove_directory_php(directory)
    }

    /// Returns null when no edge case was hit. Otherwise a bool whether removal was successful
    fn remove_edge_cases(&self, directory: &std::path::Path) -> anyhow::Result<Option<bool>> {
        if self.is_symlinked_directory(directory) {
            return Ok(Some(self.unlink_symlinked_directory(directory)?));
        }

        if self.is_junction(directory) {
            return Ok(Some(self.remove_junction(directory)?));
        }

        if is_link(directory) {
            unlink(directory)?;

            return Ok(Some(true));
        }

        if !is_dir(directory) || !file_exists(directory) {
            return Ok(Some(true));
        }

        if preg_is_match(
            php_regex!("{^(?:[a-z]:)?[/\\\\]+$}i"),
            path_to_bytes(directory),
        ) {
            return Err(RuntimeException::new(bformat!("Aborting an attempted deletion of {directory}, this was probably not intended, if it is a real use case please report it."))
            .into());
        }

        Ok(None)
    }

    /// Recursively delete directory using PHP iterators.
    ///
    /// Uses a CHILD_FIRST RecursiveIteratorIterator to sort files
    /// before directories, creating a single non-recursive loop
    /// to delete files/directories in the correct order.
    pub fn remove_directory_php(
        &self,
        #[php(decode = std::path::PathBuf)] directory: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let directory = directory.as_ref();
        let edge_case_result = self.remove_edge_cases(directory)?;
        if let Some(r) = edge_case_result {
            return Ok(r);
        }

        let it = match recursive_directory_iterator(directory, SKIP_DOTS) {
            Ok(it) => it,
            Err(_e) => {
                // re-try once after clearing the stat cache if it failed as it
                // sometimes fails without apparent reason, see https://github.com/composer/composer/issues/4009
                clearstatcache();
                usleep(100000);
                if !is_dir(directory) {
                    return Ok(true);
                }
                recursive_directory_iterator(directory, SKIP_DOTS)?
            }
        };
        let ri = recursive_iterator_iterator(it, CHILD_FIRST);

        for file in &ri {
            if file.is_dir() {
                self.rmdir(file.get_pathname())?;
            } else {
                self.unlink(file.get_pathname())?;
            }
        }

        // release locks on the directory, see https://github.com/composer/composer/issues/9945
        drop(ri);

        self.rmdir(directory)
    }

    pub fn ensure_directory_exists(
        &self,
        #[php(decode = std::path::PathBuf)] directory: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<()> {
        let directory = directory.as_ref();
        if !is_dir(directory) {
            if file_exists(directory) {
                return Err(RuntimeException::new(bformat!(
                    "{directory} exists and is not a directory."
                ))
                .into());
            }

            if is_link(directory)
                && let Err(last_error) = self.unlink_implementation(directory)
            {
                return Err(RuntimeException::new(bformat!(
                    "Could not delete symbolic link {directory}: {}",
                    display_to_bytes(&last_error)
                ))
                .into());
            }

            if let Err(last_error) = mkdir(directory, 0o777, true) {
                // maybe another process created it since we checked above?
                clearstatcache();
                if is_dir(directory) {
                    return Ok(());
                }

                let e = RuntimeException::new(bformat!(
                    "{directory} does not exist and could not be created: {}",
                    display_to_bytes(&last_error)
                ));

                // in pathological cases with paths like path/to/broken-symlink/../foo is_dir will fail to detect path/to/foo
                // but normalizing the ../ away first makes it work so we attempt this just in case, and if it still fails we
                // report the initial error we had with the original path, and ignore the normalized path exception
                // see https://github.com/composer/composer/issues/11864
                let normalized = self.normalize_path(directory);
                if normalized.as_os_str() != directory.as_os_str() {
                    let _ = self.ensure_directory_exists(&normalized);
                    if is_dir(&normalized) {
                        return Ok(());
                    }
                }

                return Err(e.into());
            }
        }
        Ok(())
    }

    /// Attempts to unlink a file and in case of failure retries after 350ms on windows
    pub fn unlink(
        &self,
        #[php(decode = std::path::PathBuf)] path: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let path = path.as_ref();
        let mut unlinked = self.unlink_implementation(path);
        if unlinked.is_err() {
            // retry after a bit on windows since it tends to be touchy with mass removals
            if Platform::is_windows() {
                usleep(350000);
                unlinked = self.unlink_implementation(path);
            }

            if let Err(last_error) = unlinked {
                let mut message =
                    bformat!("Could not delete {path}: {}", display_to_bytes(&last_error));
                if Platform::is_windows() {
                    message.push_str("\nThis can be due to an antivirus or the Windows Search Indexer locking the file while they are analyzed");
                }

                return Err(RuntimeException::new(message).into());
            }
        }

        Ok(true)
    }

    /// Attempts to rmdir a file and in case of failure retries after 350ms on windows
    pub fn rmdir(
        &self,
        #[php(decode = std::path::PathBuf)] path: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let path = path.as_ref();
        let mut deleted = rmdir(path);
        if deleted.is_err() {
            // retry after a bit on windows since it tends to be touchy with mass removals
            if Platform::is_windows() {
                usleep(350000);
                deleted = rmdir(path);
            }

            if let Err(last_error) = deleted {
                let mut message =
                    bformat!("Could not delete {path}: {}", display_to_bytes(&last_error));
                if Platform::is_windows() {
                    message.push_str("\nThis can be due to an antivirus or the Windows Search Indexer locking the file while they are analyzed");
                }

                return Err(RuntimeException::new(message).into());
            }
        }

        Ok(true)
    }

    /// Copy then delete is a non-atomic version of rename.
    ///
    /// Some systems can't rename and also don't have proc_open,
    /// which requires this solution.
    pub fn copy_then_remove(
        &self,
        #[php(decode = std::path::PathBuf)] source: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] target: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<()> {
        let source = source.as_ref();
        self.copy(source, target)?;
        if !is_dir(source) {
            self.unlink(source)?;

            return Ok(());
        }

        self.remove_directory_php(source)?;
        Ok(())
    }

    /// Copies a file or directory from $source to $target.
    pub fn copy(
        &self,
        #[php(decode = std::path::PathBuf)] source: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] target: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let source = source.as_ref();
        // refs https://github.com/composer/composer/issues/11864
        let target = self.normalize_path(target);

        if !is_dir(source) {
            match copy(source, &target) {
                Ok(()) => return Ok(true),
                Err(e) => {
                    // if copy fails we attempt to copy it manually as this can help bypass issues with VirtualBox shared folders
                    // see https://github.com/composer/composer/issues/12057
                    // PHP matches the strerror() text "Bad address", i.e. EFAULT (14 on Linux and macOS).
                    // TODO(windows): raw_os_error() is a Win32 error code there, so 14 does not mean EFAULT.
                    if cfg!(unix) && e.raw_os_error() == Some(14) {
                        let (source_handle, target_handle) =
                            match (fopen(source, "r"), fopen(&target, "w")) {
                                (Ok(source_handle), Ok(target_handle)) => {
                                    (source_handle, target_handle)
                                }
                                _ => return Err(e.into()),
                            };
                        while !feof(&source_handle) {
                            let chunk = fread(&source_handle, 1024 * 1024).unwrap_or_default();
                            if fwrite(&target_handle, &chunk, None).is_none() {
                                return Err(e.into());
                            }
                        }
                        fclose(&source_handle);
                        fclose(&target_handle);

                        return Ok(true);
                    }
                    return Err(e.into());
                }
            }
        }

        let it = recursive_directory_iterator(source, SKIP_DOTS)?;
        let ri = recursive_iterator_iterator(it, SELF_FIRST);
        self.ensure_directory_exists(&target)?;

        let mut result = true;
        for file in &ri {
            let target_path = target.join(ri.get_sub_pathname());
            if file.is_dir() {
                self.ensure_directory_exists(&target_path)?;
            } else {
                result = result && {
                    copy(file.get_pathname(), &target_path)?;
                    true
                };
            }
        }

        Ok(result)
    }

    pub fn rename(
        &self,
        #[php(decode = std::path::PathBuf)] source: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] target: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<()> {
        let source = source.as_ref();
        let target = target.as_ref();
        if rename(source, target).is_ok() {
            return Ok(());
        }

        let source_arg = BString::from(path_to_bytes(source));
        let target_arg = BString::from(path_to_bytes(target));

        if Platform::is_windows() {
            // Try to copy & delete - this is a workaround for random "Access denied" errors.
            let mut output = BString::default();
            let result = self.get_process().execute(
                &[
                    "xcopy".into(),
                    source_arg,
                    target_arg,
                    "/E".into(),
                    "/I".into(),
                    "/Q".into(),
                    "/Y".into(),
                ],
                &mut output,
                None,
            )?;

            // clear stat cache because external processes aren't tracked by the php stat cache
            clearstatcache();

            if 0 == result {
                self.remove(source)?;

                return Ok(());
            }
        } else {
            // We do not use PHP's "rename" function here since it does not support
            // the case where $source, and $target are located on different partitions.
            let mut output = BString::default();
            let result = self.get_process().execute(
                &["mv".into(), source_arg, target_arg],
                &mut output,
                None,
            )?;

            // clear stat cache because external processes aren't tracked by the php stat cache
            clearstatcache();

            if 0 == result {
                return Ok(());
            }
        }

        self.copy_then_remove(source, target)
    }

    /// Returns the shortest path from $from to $to
    pub fn find_shortest_path(
        &self,
        #[php(decode = std::path::PathBuf)] from: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] to: impl AsRef<std::path::Path>,
        directories: bool,
        prefer_relative: bool,
    ) -> anyhow::Result<std::path::PathBuf> {
        let (from, to) = (from.as_ref(), to.as_ref());
        if !self.is_absolute_path(from) || !self.is_absolute_path(to) {
            return Err(InvalidArgumentException::new(bformat!(
                "$from ({from}) and $to ({to}) must be absolute paths."
            ))
            .into());
        }

        let mut from = BString::from(path_to_bytes(&self.normalize_path(from)));
        let to = BString::from(path_to_bytes(&self.normalize_path(to)));

        if directories {
            from = bformat!("{}/dummy_file", rtrim_chars(&from, "/"));
        }

        if dirname(&from) == dirname(&to) {
            return Ok(path_from_bytes(&bformat!("./{}", basename(&to))).to_path_buf());
        }

        let mut common_path = to.clone();
        // PHP: strpos($from.'/', $commonPath.'/') !== 0
        while !from
            .strip_prefix(common_path.as_slice())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
            && "/" != common_path
            && !(common_path.contains(&b':')
                && preg_is_match(php_regex!("{^[A-Z]:/?$}i"), &common_path))
        {
            common_path = strtr(dirname(&common_path), "\\", "/");
        }

        // no commonality at all
        if Some(0) != strpos(&from, &common_path) {
            return Ok(path_from_bytes(&to).to_path_buf());
        }

        common_path = bformat!("{}/", rtrim_chars(&common_path, "/"));
        let source_path_depth = substr_count(substr(&from, strlen(&common_path), None), "/");
        let common_path_code = str_repeat("../", source_path_depth as usize);

        // allow top level /foo & /bar dirs to be addressed relatively as this is common in Docker setups
        if !prefer_relative && "/" == common_path && source_path_depth > 1 {
            return Ok(path_from_bytes(&to).to_path_buf());
        }

        let result = bformat!(
            "{common_path_code}{}",
            substr(&to, strlen(&common_path), None)
        );
        if strlen(&result) == 0 {
            return Ok(std::path::PathBuf::from("./"));
        }

        Ok(path_from_bytes(&result).to_path_buf())
    }

    /// Returns PHP code that, when executed in $from, will return the path to $to
    pub fn find_shortest_path_code(
        &self,
        #[php(decode = std::path::PathBuf)] from: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] to: impl AsRef<std::path::Path>,
        directories: bool,
        static_code: bool,
        prefer_relative: bool,
    ) -> anyhow::Result<BString> {
        let (from, to) = (from.as_ref(), to.as_ref());
        if !self.is_absolute_path(from) || !self.is_absolute_path(to) {
            return Err(InvalidArgumentException::new(bformat!(
                "$from ({from}) and $to ({to}) must be absolute paths."
            ))
            .into());
        }

        let from = BString::from(path_to_bytes(&self.normalize_path(from)));
        let to = BString::from(path_to_bytes(&self.normalize_path(to)));

        if from == to {
            return Ok((if directories { "__DIR__" } else { "__FILE__" }).into());
        }

        let mut common_path = to.clone();
        while strpos(bformat!("{from}/"), bformat!("{common_path}/")) != Some(0)
            && "/" != common_path
            && !preg_is_match(php_regex!("{^[A-Z]:/?$}i"), &common_path)
            && "." != common_path
        {
            common_path = strtr(dirname(&common_path), "\\", "/");
        }

        // no commonality at all
        if Some(0) != strpos(&from, &common_path) || "." == common_path {
            return Ok(var_export(&PhpMixed::string(to), true));
        }

        common_path = bformat!("{}/", rtrim_chars(&common_path, "/"));
        if to.starts_with(&bformat!("{from}/")) {
            return Ok(bformat!(
                "__DIR__ . {}",
                var_export(&PhpMixed::string(substr(&to, strlen(&from), None)), true)
            ));
        }
        let source_path_depth = (substr_count(substr(&from, strlen(&common_path), None), "/")
            as i64)
            + (if directories { 1 } else { 0 });

        // allow top level /foo & /bar dirs to be addressed relatively as this is common in Docker setups
        if !prefer_relative && "/" == common_path && source_path_depth > 1 {
            return Ok(var_export(&PhpMixed::string(to), true));
        }

        let common_path_code = if static_code {
            bformat!(
                "__DIR__ . '{}'",
                str_repeat("/..", source_path_depth as usize)
            )
        } else {
            bformat!(
                "{}__DIR__{}",
                str_repeat("dirname(", source_path_depth as usize),
                str_repeat(")", source_path_depth as usize)
            )
        };
        let rel_target = substr(&to, strlen(&common_path), None);

        Ok(bformat!(
            "{common_path_code}{}",
            if strlen(&rel_target) > 0 {
                bformat!(
                    ".{}",
                    var_export(&PhpMixed::string(bformat!("/{rel_target}")), true)
                )
            } else {
                BString::default()
            }
        ))
    }

    /// Checks if the given path is absolute
    pub fn is_absolute_path(
        &self,
        #[php(decode = std::path::PathBuf)] path: impl AsRef<std::path::Path>,
    ) -> bool {
        // std::path::Path::is_absolute() is environment-dependent, while PHP's
        // Filesystem::isAbsolutePath() returns the same result in any platforms.
        let path = path.as_ref().as_os_str().as_encoded_bytes();
        path.starts_with(b"/") || path.get(1) == Some(&b':') || path.starts_with(b"\\\\")
    }

    /// Returns size of a file or directory specified by path. If a directory is
    /// given, its size will be computed recursively.
    pub fn size(
        &self,
        #[php(decode = std::path::PathBuf)] path: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<i64> {
        let path = path.as_ref();
        if !file_exists(path) {
            return Err(RuntimeException::new(bformat!("{path} does not exist.")).into());
        }
        if is_dir(path) {
            return self.directory_size(path);
        }

        Ok(filesize(path).unwrap_or(0))
    }

    /// Normalize a path. This replaces backslashes with slashes, removes ending
    /// slash and collapses redundant separators and up-level references.
    pub fn normalize_path(
        &self,
        #[php(decode = std::path::PathBuf)] path: impl AsRef<std::path::Path>,
    ) -> std::path::PathBuf {
        let path = path.as_ref();
        if self
            .mock
            .update(|mock| mock.as_ref().is_some_and(|m| m.normalize_path_identity))
        {
            return path.to_path_buf();
        }

        let path = path_to_bytes(path);
        let slashed: std::borrow::Cow<'_, [u8]> = if path.contains(&b'\\') {
            Vec::from(strtr(path, "\\", "/")).into()
        } else {
            path.into()
        };
        let mut parts: Vec<&[u8]> = vec![];
        let mut path: &[u8] = &slashed;
        let mut prefix = BString::default();
        let mut absolute = "";

        // extract windows UNC paths e.g. \\foo\bar
        if path.starts_with(b"//") && path.len() > 2 {
            absolute = "//";
            path = &path[2..];
        }

        // extract a prefix being a protocol://, protocol:, protocol://drive: or simply drive:
        if path.contains(&b':')
            && let Some(prefix_match) = preg_match(
                php_regex!("{^( [0-9a-z]{2,}+: (?: // (?: [a-z]: )? )? | [a-z]: )}ix"),
                path,
            )
        {
            prefix = BString::from(prefix_match.get(1).unwrap_or_default());
            path = &path[prefix.len()..];
        }

        if path.starts_with(b"/") {
            absolute = "/";
            path = &path[1..];
        }

        let mut up = false;
        for chunk in path.split(|&b| b == b'/') {
            if chunk == b".." && (!absolute.is_empty() || up) {
                parts.pop();
                up = !(parts.is_empty() || parts.last().is_some_and(|part| *part == b".."));
            } else if chunk != b"." && !chunk.is_empty() {
                up = chunk != b"..";
                parts.push(chunk);
            }
        }

        // ensure c: is normalized to C:
        if !prefix.is_empty() {
            prefix = preg_replace_callback(
                php_regex!("{(^|://)[a-z]:$}i"),
                |m: &PregMatches| -> anyhow::Result<BString> {
                    Ok(strtoupper(m.get(0).unwrap_or_default()))
                },
                &prefix,
            )
            .expect("the replacement callback cannot fail");
        }

        path_from_bytes(&bformat!("{prefix}{absolute}{}", bstr::join("/", &parts))).to_path_buf()
    }

    /// Remove trailing slashes if present to avoid issues with symlinks
    ///
    /// And other possible unforeseen disasters, see https://github.com/composer/composer/pull/9422
    pub fn trim_trailing_slash(path: impl AsRef<std::path::Path>) -> std::path::PathBuf {
        let path = path.as_ref();
        let trimmed = rtrim_chars(path_to_bytes(path), "/\\");

        if trimmed.is_empty() {
            path.to_path_buf()
        } else {
            path_from_bytes(&trimmed).to_path_buf()
        }
    }

    /// Return if the given path is local
    pub fn is_local_path(path: impl AsRef<[u8]>) -> bool {
        let path = path.as_ref();
        // on windows, \\foo indicates network paths so we exclude those from local paths, however it is unsafe
        // on linux as file:////foo (which would be a network path \\foo on windows) will resolve to /foo which could be a local path
        if Platform::is_windows() {
            return preg_is_match(
                php_regex!(
                    "{^(file://(?!//)|/(?!/)|/?[a-z]:[\\\\/]|\\.\\.[\\\\/]|[a-z0-9_.-]+[\\\\/])}i"
                ),
                path,
            );
        }

        preg_is_match(
            php_regex!("{^(file://|/|/?[a-z]:[\\\\/]|\\.\\.[\\\\/]|[a-z0-9_.-]+[\\\\/])}i"),
            path,
        )
    }

    pub fn get_platform_path(path: impl AsRef<[u8]>) -> std::path::PathBuf {
        let mut path = BString::from(path.as_ref());
        if Platform::is_windows() {
            path = preg_replace(
                php_regex!("{^(?:file:///([a-z]):?/)}i"),
                "file://$1:/",
                &path,
            );
        }

        if strncasecmp(&path, "file://", 7) == 0 {
            path = substr(&path, 7, None);
        }

        path_from_bytes(&path).to_path_buf()
    }

    /// Cross-platform safe version of is_readable()
    ///
    /// This will also check for readability by reading the file as is_readable can not be trusted on network-mounts
    /// and \\\\wsl$ paths. See https://github.com/composer/composer/issues/8231 and https://bugs.php.net/bug.php?id=68926
    pub fn is_readable(path: impl AsRef<std::path::Path>) -> bool {
        let path = path.as_ref();
        if is_readable(path) {
            return true;
        }

        if is_file(path) {
            return file_get_contents(path).is_ok();
        }

        if is_dir(path) {
            return std::fs::read_dir(path).is_ok();
        }

        // assume false otherwise
        false
    }

    fn directory_size(&self, directory: &std::path::Path) -> anyhow::Result<i64> {
        let it = recursive_directory_iterator(directory, SKIP_DOTS)?;
        let ri = recursive_iterator_iterator(it, CHILD_FIRST);

        let mut size: i64 = 0;
        for file in &ri {
            if file.is_file() {
                size += file.get_size()?;
            }
        }

        Ok(size)
    }

    fn get_process(&self) -> std::rc::Rc<ProcessExecutor> {
        self.get_process_handle()
    }

    pub(crate) fn get_process_handle(&self) -> std::rc::Rc<ProcessExecutor> {
        if self.process_executor.cloned().is_none() {
            self.process_executor
                .set(Some(std::rc::Rc::new(ProcessExecutor::new(None))));
        }

        self.process_executor
            .cloned()
            .expect("the process executor was set above")
    }

    /// delete symbolic link implementation (commonly known as "unlink()")
    ///
    /// symbolic links on windows which link to directories need rmdir instead of unlink
    fn unlink_implementation(&self, path: &std::path::Path) -> Result<(), std::io::Error> {
        if Platform::is_windows() && is_dir(path) && is_link(path) {
            return rmdir(path);
        }

        unlink(path)
    }

    /// Creates a relative symlink from $link to $target
    pub fn relative_symlink(
        &self,
        #[php(decode = std::path::PathBuf)] target: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] link: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        let (target, link) = (target.as_ref(), link.as_ref());
        let cwd = Platform::get_cwd(false).unwrap_or_default();

        let relative_path = self.find_shortest_path(link, target, false, false)?;
        chdir(path_from_bytes(&dirname(path_to_bytes(link))));
        let result = symlink(&relative_path, link).is_ok();

        chdir(&cwd);

        Ok(result)
    }

    /// return true if that directory is a symlink.
    pub fn is_symlinked_directory(
        &self,
        #[php(decode = std::path::PathBuf)] directory: impl AsRef<std::path::Path>,
    ) -> bool {
        let directory = directory.as_ref();
        if !is_dir(directory) {
            return false;
        }

        let resolved = self.resolve_symlinked_directory_symlink(directory);

        is_link(&resolved)
    }

    fn unlink_symlinked_directory(&self, directory: &std::path::Path) -> anyhow::Result<bool> {
        let resolved = self.resolve_symlinked_directory_symlink(directory);

        self.unlink(&resolved)
    }

    /// resolve pathname to symbolic link of a directory
    fn resolve_symlinked_directory_symlink(
        &self,
        pathname: &std::path::Path,
    ) -> std::path::PathBuf {
        if !is_dir(pathname) {
            return pathname.to_path_buf();
        }

        let resolved = rtrim_chars(path_to_bytes(pathname), "/");

        if 0 == strlen(&resolved) {
            return pathname.to_path_buf();
        }

        path_from_bytes(&resolved).to_path_buf()
    }

    /// Creates an NTFS junction.
    pub fn junction(
        &self,
        #[php(decode = std::path::PathBuf)] target: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] junction: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<()> {
        let (target, junction) = (target.as_ref(), junction.as_ref());
        if !Platform::is_windows() {
            return Err(LogicException::new(bformat!(
                "Function Composer\\Util\\Filesystem is not available on non-Windows platform"
            ))
            .into());
        }
        if !is_dir(target) {
            return Err(IOException::new(
                bformat!("Cannot junction to \"{target}\" as it is not a directory."),
                0,
                None,
                Some(target.to_path_buf()),
            )
            .into());
        }

        // Removing any previously junction to ensure clean execution.
        if !is_dir(junction) || self.is_junction(junction) {
            let _ = rmdir(junction);
        }

        let cmd: Vec<BString> = vec![
            "mklink".into(),
            "/J".into(),
            str_replace("/", std::path::MAIN_SEPARATOR_STR, path_to_bytes(junction)),
            path_to_bytes(&Platform::realpath(target)).into(),
        ];
        let mut output = BString::default();
        if self.get_process().execute(&cmd, &mut output, None)? != 0 {
            return Err(IOException::new(
                bformat!("Failed to create junction to \"{target}\" at \"{junction}\"."),
                0,
                None,
                Some(target.to_path_buf()),
            )
            .into());
        }
        clearstatcache_with_realpath_cache_and_filename(true, junction);
        Ok(())
    }

    /// Returns whether the target directory is a Windows NTFS Junction.
    ///
    /// We test if the path is a directory and not an ordinary link, then check
    /// that the mode value returned from lstat (which gives the status of the
    /// link itself) is not a directory, by replicating the POSIX S_ISDIR test.
    ///
    /// This logic works because PHP does not set the mode value for a junction,
    /// since there is no universal file type flag for it. Unfortunately an
    /// uninitialized variable in PHP prior to 7.2.16 and 7.3.3 may cause a
    /// random value to be returned. See https://bugs.php.net/bug.php?id=77552
    ///
    /// If this random value passes the S_ISDIR test, then a junction will not be
    /// detected and a recursive delete operation could lead to loss of data in
    /// the target directory. Note that Windows rmdir can handle this situation
    /// and will only delete the junction (from Windows 7 onwards).
    pub fn is_junction(
        &self,
        #[php(decode = std::path::PathBuf)] junction: impl AsRef<std::path::Path>,
    ) -> bool {
        let junction = junction.as_ref();
        if !Platform::is_windows() {
            return false;
        }

        // Important to clear all caches first
        clearstatcache_with_realpath_cache_and_filename(true, junction);

        if !is_dir(junction) || is_link(junction) {
            return false;
        }

        let stat = lstat(junction);

        // S_ISDIR test (S_IFDIR is 0x4000, S_IFMT is 0xF000 bitmask)
        match stat {
            Some(stat) => 0x4000 != (stat.mode & 0xF000),
            None => false,
        }
    }

    /// Removes a Windows NTFS junction.
    pub fn remove_junction(
        &self,
        #[php(decode = std::path::PathBuf)] junction: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<bool> {
        if !Platform::is_windows() {
            return Ok(false);
        }
        let junction = path_from_bytes(&rtrim_chars(
            str_replace(
                "/",
                std::path::MAIN_SEPARATOR_STR,
                path_to_bytes(junction.as_ref()),
            ),
            std::path::MAIN_SEPARATOR_STR,
        ))
        .to_path_buf();
        if !self.is_junction(&junction) {
            return Err(IOException::new(
                bformat!("{junction} is not a junction and thus cannot be removed as one"),
                0,
                None,
                None,
            )
            .into());
        }

        self.rmdir(&junction)
    }

    pub fn file_put_contents_if_modified(
        &self,
        #[php(decode = std::path::PathBuf)] path: impl AsRef<std::path::Path>,
        #[php(decode = BString)] content: impl AsRef<[u8]>,
    ) -> anyhow::Result<i64> {
        let (path, content) = (path.as_ref(), content.as_ref());
        let current_content = file_get_contents(path).unwrap_or_default();
        if current_content.is_empty() || current_content != content {
            return Ok(Self::safe_file_put_contents(path, content).unwrap_or(0));
        }

        Ok(0)
    }

    /// Writes a file by renaming a temp file onto it, instead of rewriting it in place
    ///
    /// This way readers never see a half-written file, and paths hardlinked to the previous inode
    /// (e.g. a vendor dir copied with `cp -al`) keep their content. Falls back to a direct write
    /// when the file cannot be replaced.
    pub fn safe_file_put_contents(
        path: impl AsRef<std::path::Path>,
        content: impl AsRef<[u8]>,
    ) -> Option<i64> {
        let (path, content) = (path.as_ref(), content.as_ref());
        let replaced = Self::replace_file(path, |handle| {
            fwrite(handle, content, None) == Some(content.len() as i64)
        });

        if replaced {
            Some(content.len() as i64)
        } else {
            file_put_contents(path, content)
        }
    }

    /// Copy file using stream_copy_to_stream to work around https://bugs.php.net/bug.php?id=6463
    pub fn safe_copy(
        &self,
        #[php(decode = std::path::PathBuf)] source: impl AsRef<std::path::Path>,
        #[php(decode = std::path::PathBuf)] target: impl AsRef<std::path::Path>,
    ) -> anyhow::Result<()> {
        let (source, target) = (source.as_ref(), target.as_ref());
        if file_exists(target) && file_exists(source) && self.files_are_equal(source, target) {
            return Ok(());
        }

        let Ok(source_handle) = fopen(source, "r") else {
            return Err(RuntimeException::new(bformat!(
                "Could not open \"{source}\" for reading."
            ))
            .into());
        };

        let replaced = Self::replace_file(target, |target_handle| {
            stream_copy_to_stream(&source_handle, target_handle).is_some()
        });

        if !replaced {
            rewind(&source_handle);
            let Ok(target_handle) = fopen(target, "w+") else {
                return Err(RuntimeException::new(bformat!(
                    "Could not open \"{target}\" for writing."
                ))
                .into());
            };
            stream_copy_to_stream(&source_handle, &target_handle);
            fclose(&target_handle);
        }
        fclose(&source_handle);

        touch_with_mtime_and_atime(
            target,
            filemtime(source).unwrap_or(0),
            fileatime(source).unwrap_or(0),
        );

        Ok(())
    }

    /// Fills a temp file using `write` and renames it onto `path`, or returns false if `path`
    /// should be written directly
    fn replace_file(path: &std::path::Path, write: impl FnOnce(&PhpResource) -> bool) -> bool {
        // stream wrappers (php://memory, ...) do not support renaming
        if path_to_bytes(path).contains_str("://") {
            return false;
        }

        // write through symlinks instead of replacing them
        let real_path;
        let path = if is_link(path) {
            match realpath(path) {
                Some(resolved) => {
                    real_path = resolved;
                    real_path.as_path()
                }
                None => return false,
            }
        } else {
            path
        };

        // rename() only needs the dir to be writable, so read-only files are left to the direct write which fails as before,
        // and so are is_writable false negatives, see https://github.com/composer/composer/issues/8231
        if file_exists(path) && !is_writable(path) {
            return false;
        }

        let mut temp_path = path.as_os_str().to_owned();
        temp_path.push("~");
        temp_path.push(os_str_from_bytes(&bin2hex(random_bytes(5))));
        temp_path.push(".tmp");
        let temp_path = std::path::PathBuf::from(temp_path);
        let Ok(handle) = fopen(&temp_path, "x") else {
            return false;
        };

        // restrict permissions before writing as the content may be sensitive, e.g. auth.json
        let mut written = chmod(&temp_path, 0o600);

        let stat = stat(path);
        if written && let Some(stat) = &stat {
            // the renamed file would be ours, so only replace it if its owner and group can be kept
            written = fstat(&handle).is_some_and(|temp_stat| {
                (stat.uid == temp_stat.uid || chown(&temp_path, stat.uid))
                    && (stat.gid == temp_stat.gid || chgrp(&temp_path, stat.gid))
            });
        }

        written = written && write(&handle);
        written = fclose(&handle) && written;

        if written {
            chmod(
                &temp_path,
                match &stat {
                    Some(stat) => stat.mode as u32 & 0o777,
                    None => 0o666 & !umask(),
                },
            );

            // not using Filesystem::rename() as its fallbacks copy onto the target, rewriting it in place
            if rename(&temp_path, path).is_ok() {
                return true;
            }
        }

        let _ = unlink(&temp_path);

        false
    }

    /// compare 2 files
    /// https://stackoverflow.com/questions/3060125/can-i-use-file-get-contents-to-compare-two-files
    fn files_are_equal(&self, a: &std::path::Path, b: &std::path::Path) -> bool {
        // Check if filesize is different
        if filesize(a) != filesize(b) {
            return false;
        }

        // Check if content is different
        let a_handle = match fopen(a, "rb") {
            Ok(a_handle) => a_handle,
            Err(_) => return false,
        };
        let b_handle = match fopen(b, "rb") {
            Ok(b_handle) => b_handle,
            Err(_) => return false,
        };

        let mut result = true;
        while !feof(&a_handle) {
            if fread(&a_handle, 8192) != fread(&b_handle, 8192) {
                result = false;
                break;
            }
        }

        fclose(&a_handle);
        fclose(&b_handle);

        result
    }
}

/// Removes `path` and everything below it, standing in for the `rm -rf` that Composer shells out
/// to on non-Windows platforms. Symbolic links below `path` are unlinked rather than followed, and
/// a `path` that is already gone counts as removed.
///
/// Unlike `rm -rf`, this stops at the first entry it cannot remove instead of removing the rest of
/// the tree first. Callers fall back to `Filesystem::remove_directory_php` on failure, which walks
/// the remainder and surfaces the error.
fn remove_directory_recursively(path: &std::path::Path) -> std::io::Result<()> {
    let result = std::fs::remove_dir_all(path);
    clearstatcache_with_realpath_cache(true);
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

async fn remove_directory_recursively_async(path: &std::path::Path) -> std::io::Result<()> {
    let result = tokio::fs::remove_dir_all(path).await;
    clearstatcache_with_realpath_cache(true);
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
