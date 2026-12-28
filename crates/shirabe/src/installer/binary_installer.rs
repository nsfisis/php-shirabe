//! ref: composer/src/Composer/Installer/BinaryInstaller.php sha1:c7e832a9a09ba42e8556e3b6b4e0833e0e19f427

use crate::io::{IOInterface, IOInterfaceWrite};
use crate::package::PackageInterfaceHandle;
use crate::util::{Filesystem, Platform};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_shim::{
    basename, basename_with_suffix, bformat, bwrite, chmod, dirname, fclose, fgets, file_exists,
    file_get_contents_with_max_length, fopen, is_dir, is_executable, is_file, is_link,
    path_from_bytes, path_to_bytes, php_regex, preg_is_match, preg_match, preg_replace, realpath,
    rmdir, rtrim_chars, str_replace, substr, trim, umask,
};

/// Seam over the BinaryInstaller methods reached through LibraryInstaller, so tests can inject a
/// recording double. Composer has no PHP `BinaryInstallerInterface`; this exists only to allow the
/// `LibraryInstaller` collaborator to be mocked the way PHPUnit mocks the concrete class.
pub trait BinaryInstallerInterface: std::fmt::Debug {
    fn install_binaries(
        &mut self,
        package: PackageInterfaceHandle,
        install_path: &std::path::Path,
        warn_on_overwrite: bool,
    ) -> anyhow::Result<()>;
    fn remove_binaries(&mut self, package: PackageInterfaceHandle);
}

impl BinaryInstallerInterface for BinaryInstaller {
    fn install_binaries(
        &mut self,
        package: PackageInterfaceHandle,
        install_path: &std::path::Path,
        warn_on_overwrite: bool,
    ) -> anyhow::Result<()> {
        BinaryInstaller::install_binaries(self, package, install_path, warn_on_overwrite)
    }

    fn remove_binaries(&mut self, package: PackageInterfaceHandle) {
        BinaryInstaller::remove_binaries(self, package);
    }
}

/// characters that cannot be embedded safely in the generated proxies
fn contains_unsafe_proxy_chars(subject: impl AsRef<[u8]>) -> bool {
    preg_is_match(
        php_regex!(r#"{[*$`"&^|<>()%!;\x00-\x1f\x7f]}"#),
        subject.as_ref(),
    )
}

/// Utility to handle installation of package "bin"/binaries
#[derive(Debug)]
pub struct BinaryInstaller {
    bin_dir: std::path::PathBuf,
    bin_compat: BString,
    io: std::rc::Rc<dyn IOInterface>,
    filesystem: std::rc::Rc<Filesystem>,
    vendor_dir: Option<std::path::PathBuf>,
}

impl BinaryInstaller {
    pub fn new(
        io: std::rc::Rc<dyn IOInterface>,
        bin_dir: std::path::PathBuf,
        bin_compat: BString,
        filesystem: Option<std::rc::Rc<Filesystem>>,
        vendor_dir: Option<std::path::PathBuf>,
    ) -> Self {
        let filesystem = filesystem.unwrap_or_else(|| std::rc::Rc::new(Filesystem::new(None)));
        Self {
            bin_dir,
            bin_compat,
            io,
            filesystem,
            vendor_dir,
        }
    }

    pub fn install_binaries(
        &mut self,
        package: PackageInterfaceHandle,
        install_path: &std::path::Path,
        warn_on_overwrite: bool,
    ) -> anyhow::Result<()> {
        let binaries = self.get_binaries(package.clone());
        if binaries.is_empty() {
            return Ok(());
        }

        Platform::workaround_filesystem_issues();

        for bin in &binaries {
            // ValidatingArrayLoader rejects these at publish time, but bins reach here from sources
            // it never sees, e.g. path repositories, custom installers, or the ensureBinariesPresence()
            // loop which reads installed.json through the non-validating ArrayLoader.
            if !Self::is_safe_bin_path(bin) {
                self.io.write_error(bformat!("    <warning>Skipped installation of bin {bin} for package {}: the bin path contains invalid characters</warning>", package.get_name()));
                continue;
            }
            let mut bin_path =
                std::path::PathBuf::from(path_from_bytes(&bformat!("{install_path}/{bin}")));
            if !file_exists(&bin_path) {
                self.io.write_error(bformat!("    <warning>Skipped installation of bin {bin} for package {}: file not found in package</warning>", package.get_name()));
                continue;
            }
            if is_dir(&bin_path) {
                self.io.write_error(bformat!("    <warning>Skipped installation of bin {bin} for package {}: found a directory at that path</warning>", package.get_name()));
                continue;
            }
            // A malicious package can pass the ".." bin metadata check yet ship the bin as a symlink
            // pointing outside the package (e.g. to ../../../victim.sh), following it here would let
            // the package chmod/proxy an arbitrary host file (GHSA-96h3-5x6v-m776).
            if !Self::is_bin_path_inside_package(install_path, &bin_path) {
                self.io.write_error(bformat!("    <warning>Skipped installation of bin {bin} for package {}: the bin resolves to a path outside of the package directory</warning>", package.get_name()));
                continue;
            }
            if !self.filesystem.is_absolute_path(&bin_path) {
                // in case a custom installer returned a relative path for the
                // $package, we can now safely turn it into a absolute path (as we
                // already checked the binary's existence). The following helpers
                // will require absolute paths to work properly.
                match realpath(&bin_path) {
                    Some(real_bin_path) => bin_path = real_bin_path,
                    None => {
                        self.io.write_error(bformat!("    <warning>Skipped installation of bin {bin} for package {}: the bin path could not be resolved</warning>", package.get_name()));
                        continue;
                    }
                }
            }
            self.initialize_bin_dir();
            let link = std::path::PathBuf::from(path_from_bytes(&bformat!(
                "{}/{}",
                self.bin_dir,
                basename(bin)
            )));
            if file_exists(&link) {
                if !is_link(&link) {
                    if warn_on_overwrite {
                        self.io.write_error(bformat!("    Skipped installation of bin {bin} for package {}: name conflicts with an existing file", package.get_name()));
                    }
                    continue;
                }
                if realpath(&link) == realpath(&bin_path) {
                    // It is a linked binary from a previous installation, which can be replaced with a proxy file
                    self.filesystem.unlink(&link);
                }
            }

            let mut bin_compat = self.bin_compat.clone();
            if bin_compat == "auto"
                && (Platform::is_windows() || Platform::is_windows_subsystem_for_linux())
            {
                bin_compat = BString::from("full");
            }

            if bin_compat == "full" {
                if !Self::is_representable_in_batch_proxy(&bin_path)
                    || !Self::is_representable_in_batch_proxy(&self.bin_dir)
                {
                    self.io.write_error(bformat!("    <warning>Skipped installation of bin {bin} for package {}: the path contains a double quote or line break, which cannot be used in a Windows bin proxy</warning>", package.get_name()));
                    continue;
                }
                self.install_full_binaries(&bin_path, &link, bin.as_bstr(), package.clone())?;
            } else {
                self.install_unixy_proxy_binaries(&bin_path, &link)?;
            }
            // a symlinked install dir (path repositories) points at files Composer does not own, so leave their mode alone
            if is_link(path_from_bytes(&rtrim_chars(
                path_to_bytes(install_path),
                "/\\",
            ))) {
                // php bins are included by their proxy, so only other bins need to be executable
                if !is_executable(&bin_path)
                    && !preg_is_match(
                        php_regex!(r"{^(#!.*\r?\n)?[\r\n\t ]*<\?php}"),
                        file_get_contents_with_max_length(&bin_path, 500).unwrap_or_default(),
                    )
                {
                    self.io.write_error(bformat!("    <warning>Bin {bin} for package {} is not executable, and Composer does not change the permissions of a symlinked package's files. Make it executable in its source directory.</warning>", package.get_name()));
                }
                continue;
            }
            chmod(&bin_path, 0o777 & !umask());
        }

        Ok(())
    }

    pub fn remove_binaries(&mut self, package: PackageInterfaceHandle) {
        self.initialize_bin_dir();

        let binaries = self.get_binaries(package);
        if binaries.is_empty() {
            return;
        }
        for bin in &binaries {
            let link = std::path::PathBuf::from(path_from_bytes(&bformat!(
                "{}/{}",
                self.bin_dir,
                basename(bin)
            )));
            if is_link(&link) || file_exists(&link) {
                // still checking for symlinks here for legacy support
                self.filesystem.unlink(&link);
            }
            let bat = std::path::PathBuf::from(path_from_bytes(&bformat!("{link}.bat")));
            if is_file(&bat) {
                self.filesystem.unlink(&bat);
            }
        }

        // attempt removing the bin dir in case it is left empty
        if is_dir(&self.bin_dir) && self.filesystem.is_dir_empty(&self.bin_dir) {
            let _ = rmdir(&self.bin_dir);
        }
    }

    pub fn determine_binary_caller(bin: &std::path::Path) -> BString {
        let bin_bytes = path_to_bytes(bin);
        if ".bat" == substr(bin_bytes, -4, None) || ".exe" == substr(bin_bytes, -4, None) {
            return BString::from("call");
        }

        let line = match fopen(bin, "r") {
            Ok(handle) => {
                let line = fgets(&handle, None).unwrap_or_default();
                fclose(&handle);
                line
            }
            Err(_) => BString::default(),
        };
        // trailing whitespace covers the CR of a bin using CRLF line endings, leading whitespace is
        // left alone as the kernel only honors a "#!" at the very first byte of the file
        let shebang = rtrim_chars(&line, " \t\r\n");

        Self::shebang_caller(shebang.as_bstr()).unwrap_or_else(|| BString::from("php"))
    }

    /// Returns the command a shebang line invokes, incl. its arguments, or None if it cannot be used
    ///
    /// The shebang comes from the very bin the proxies run, so its arguments are carried along as is.
    /// Only characters which would break the command line of the .bat proxy are refused.
    fn shebang_caller(shebang: &BStr) -> Option<BString> {
        let m = preg_match(
            php_regex!(
                r"{^#!(?:/[a-zA-Z0-9_.+-]+)*/([a-zA-Z0-9_.+][a-zA-Z0-9_.+-]*(?:[ \t].*)?)$}"
            ),
            shebang,
        )?;
        let command = m.get(1).unwrap_or_default();
        if contains_unsafe_proxy_chars(command) {
            return None;
        }

        // "env" is transparent, the interpreter is then its first argument, or the first one after
        // the -S which makes env split a multi-word shebang
        let caller = preg_replace(php_regex!(r"{^env[ \t]+(?:-S[ \t]*)?}"), "", command);
        if caller.is_empty() || caller == "env" {
            return None;
        }

        // other env options, e.g. "env -i bash", need env itself to run
        Some(if caller.starts_with(b"-") {
            bformat!("env {caller}")
        } else {
            caller
        })
    }

    /// Checks whether a shebang caller runs a php binary, e.g. "php", "php8.2" or "php -d x=1"
    fn is_php_interpreter(caller: &BStr) -> bool {
        preg_is_match(php_regex!(r"{^php[0-9.]*(?:[ \t]|$)}"), caller)
    }

    /// Checks that a bin path from a package can be embedded in the generated proxies
    ///
    /// These characters cannot occur in a legitimate bin and only serve to make the proxies harder
    /// to generate safely. Spaces, backslashes and single quotes are deliberately accepted, as
    /// published packages do use them. Only ever pass the package-relative bin path: the absolute
    /// one carries the user's own project path, which may well contain e.g. parentheses.
    pub fn is_safe_bin_path(bin: impl AsRef<[u8]>) -> bool {
        !contains_unsafe_proxy_chars(bin)
    }

    /// Quotes a string so a POSIX shell reads it as a single literal word
    ///
    /// ProcessExecutor::escape() cannot be used here as it switches to cmd.exe rules when Composer
    /// itself runs on Windows, while this proxy is always read by sh, incl. on Windows for Cygwin.
    fn escape_shell_arg(arg: impl AsRef<[u8]>) -> BString {
        bformat!("'{}'", str_replace("'", r"'\''", arg))
    }

    /// Escapes a value for a `SET "VAR=<value>"` statement of a generated .bat proxy
    ///
    /// Quoting the assignment makes cmd.exe read & | < > ^ ( ) literally, and ! is inert thanks to
    /// the proxy's DISABLEDELAYEDEXPANSION. Percent expansion runs before quotes are applied though,
    /// so those must be doubled -- %% collapses back to one % in a batch file, which is what this
    /// generates, unlike on a command line.
    fn escape_batch_set_value(value: impl AsRef<[u8]>) -> BString {
        str_replace("%", "%%", value)
    }

    /// Checks that a path can be represented in a .bat proxy at all
    ///
    /// A double quote would end the SET "..." quoting, a line break would start a new batch line, and
    /// cmd.exe stops reading a batch file at a 0x1A. None can be escaped, and stripping them could
    /// point the proxy at a different existing file, so such bins are skipped instead.
    fn is_representable_in_batch_proxy(path: &std::path::Path) -> bool {
        !preg_is_match(php_regex!(r#"{["\r\n\x1a]}"#), path_to_bytes(path))
    }

    /// Checks that a bin file resolves to a path inside the package's own install directory
    ///
    /// A bin escaping the package, either via ".." metadata or by being a symlink pointing out of it,
    /// would let the package chmod/proxy an arbitrary host file, see GHSA-gjfg-22fp-rrxx and
    /// GHSA-96h3-5x6v-m776.
    pub fn is_bin_path_inside_package(
        install_path: &std::path::Path,
        bin_path: &std::path::Path,
    ) -> bool {
        // fail closed if either path cannot be resolved
        let (Some(real_bin_path), Some(real_install_path)) =
            (realpath(bin_path), realpath(install_path))
        else {
            return false;
        };

        path_to_bytes(&real_bin_path).starts_with(&bformat!(
            "{real_install_path}{}",
            std::path::MAIN_SEPARATOR_STR
        ))
    }

    fn get_binaries(&self, package: PackageInterfaceHandle) -> Vec<BString> {
        std::rc::Rc::unwrap_or_clone(package.get_binaries())
    }

    fn install_full_binaries(
        &mut self,
        bin_path: &std::path::Path,
        link: &std::path::Path,
        bin: &BStr,
        package: PackageInterfaceHandle,
    ) -> anyhow::Result<()> {
        let mut link = link.to_path_buf();
        // add unixy support for cygwin and similar environments
        if ".bat" != substr(path_to_bytes(bin_path), -4, None) {
            self.install_unixy_proxy_binaries(bin_path, &link)?;
            link = std::path::PathBuf::from(path_from_bytes(&bformat!("{link}.bat")));
            if file_exists(&link) {
                self.io.write_error(bformat!("    Skipped installation of bin {bin}.bat proxy for package {}: a .bat proxy was already installed", package.get_name()));
            }
        }
        if !file_exists(&link) {
            let code = self.generate_windows_proxy_code(bin_path, &link)?;
            Filesystem::safe_file_put_contents(&link, &code)?;
            chmod(&link, 0o777 & !umask());
        }

        Ok(())
    }

    fn install_unixy_proxy_binaries(
        &self,
        bin_path: &std::path::Path,
        link: &std::path::Path,
    ) -> anyhow::Result<()> {
        let code = self.generate_unixy_proxy_code(bin_path, link)?;
        Filesystem::safe_file_put_contents(link, &code)?;
        chmod(link, 0o777 & !umask());

        Ok(())
    }

    fn initialize_bin_dir(&mut self) {
        self.filesystem.ensure_directory_exists(&self.bin_dir);
        self.bin_dir = realpath(&self.bin_dir).unwrap_or_default();
    }

    fn generate_windows_proxy_code(
        &self,
        bin: &std::path::Path,
        link: &std::path::Path,
    ) -> anyhow::Result<BString> {
        let caller = Self::determine_binary_caller(bin);

        // if the target is a php file, we run the unixy proxy file
        // to ensure that _composer_autoload_path gets defined, instead
        // of running the binary directly
        let target = if Self::is_php_interpreter(caller.as_bstr()) {
            basename_with_suffix(path_to_bytes(link), ".bat")
        } else {
            path_to_bytes(
                &self
                    .filesystem
                    .find_shortest_path(link, bin, false, false)?,
            )
            .into()
        };

        // quoting the SET statements keeps cmd.exe from acting on & | < > ^ ( ) in either the
        // package's bin path or the user's own project path
        Ok(bformat!(
            "@ECHO OFF\r\nsetlocal DISABLEDELAYEDEXPANSION\r\nSET \"BIN_TARGET=%~dp0/{}\"\r\nSET \"COMPOSER_RUNTIME_BIN_DIR=%~dp0\"\r\n{caller} \"%BIN_TARGET%\" %*\r\n",
            Self::escape_batch_set_value(target)
        ))
    }

    /// For testing only: invoke the private `generate_windows_proxy_code`.
    pub fn __generate_windows_proxy_code(
        &self,
        bin: &std::path::Path,
        link: &std::path::Path,
    ) -> anyhow::Result<BString> {
        self.generate_windows_proxy_code(bin, link)
    }

    /// For testing only: invoke the private `generate_unixy_proxy_code`.
    pub fn __generate_unixy_proxy_code(
        &self,
        bin: &std::path::Path,
        link: &std::path::Path,
    ) -> anyhow::Result<BString> {
        self.generate_unixy_proxy_code(bin, link)
    }

    fn generate_unixy_proxy_code(
        &self,
        bin: &std::path::Path,
        link: &std::path::Path,
    ) -> anyhow::Result<BString> {
        let bin_path = self
            .filesystem
            .find_shortest_path(link, bin, false, false)?;

        let bin_dir = Self::escape_shell_arg(dirname(path_to_bytes(&bin_path)));
        let bin_file = Self::escape_shell_arg(basename(path_to_bytes(&bin_path)));

        let bin_contents = file_get_contents_with_max_length(bin, 500).unwrap_or_default();
        // For php files, we generate a PHP proxy instead of a shell one,
        // which allows calling the proxy with a custom php process
        if let Some(m) = preg_match(
            php_regex!(r"{^(#!.*\r?\n)?[\r\n\t ]*<\?php}"),
            &bin_contents,
        ) {
            // carry over the existing shebang if present and safe to embed, otherwise add our own.
            // Only a php one is kept as the proxy body below is PHP.
            let shebang = rtrim_chars(m.get(1).unwrap_or_default(), " \t\r\n");
            let proxy_code = match Self::shebang_caller(shebang.as_bstr()) {
                Some(caller) if Self::is_php_interpreter(caller.as_bstr()) => shebang,
                _ => BString::from("#!/usr/bin/env php"),
            };
            let bin_path_exported = self
                .filesystem
                .find_shortest_path_code(link, bin, false, true, false)?;
            // a package controls every segment of its bin paths, and a "*/" in the path below would
            // close the docblock it goes into and have the rest of it parsed as PHP code
            let bin_path_comment = str_replace(
                "*/",
                "* /",
                str_replace("\n", " ", str_replace("\r", " ", path_to_bytes(&bin_path))),
            );
            let mut stream_proxy_code = BString::default();
            let mut stream_hint = BString::default();
            let mut globals_code = BString::from("$GLOBALS['_composer_bin_dir'] = __DIR__;\n");
            let mut phpunit_hack1 = BString::default();
            let mut phpunit_hack2 = BString::default();
            // Don't expose autoload path when vendor dir was not set in custom installers
            if let Some(vendor_dir) = &self.vendor_dir {
                // ensure comparisons work accurately if the CWD is a symlink, as $link is realpath'd already
                let vendor_dir_real = realpath(vendor_dir).unwrap_or_else(|| vendor_dir.clone());
                bwrite!(
                    globals_code,
                    "$GLOBALS['_composer_autoload_path'] = {};\n",
                    self.filesystem.find_shortest_path_code(
                        link,
                        path_from_bytes(&bformat!("{vendor_dir_real}/autoload.php")),
                        false,
                        true,
                        false,
                    )?
                );
            }
            // Add workaround for PHPUnit process isolation
            if let Some(vendor_dir) = &self.vendor_dir
                && self.filesystem.normalize_path(bin).as_os_str()
                    == self
                        .filesystem
                        .normalize_path(path_from_bytes(&bformat!(
                            "{vendor_dir}/phpunit/phpunit/phpunit"
                        )))
                        .as_os_str()
            {
                // workaround issue on PHPUnit 6.5+ running on PHP 8+
                bwrite!(
                    globals_code,
                    "$GLOBALS['__PHPUNIT_ISOLATION_EXCLUDE_LIST'] = $GLOBALS['__PHPUNIT_ISOLATION_BLACKLIST'] = array(realpath({bin_path_exported}));\n"
                );
                // workaround issue on all PHPUnit versions running on PHP <8
                phpunit_hack1 = BString::from("'phpvfscomposer://'.");
                phpunit_hack2 = BString::from(
                    "
                $data = str_replace('__DIR__', var_export(dirname($this->realpath), true), $data);
                $data = str_replace('__FILE__', var_export($this->realpath, true), $data);",
                );
            }
            if trim(m.get(0).unwrap_or_default()) != "<?php" {
                stream_hint = BString::from(
                    " using a stream wrapper to prevent the shebang from being output on PHP<8\n *",
                );
                stream_proxy_code = bformat!(
                    "if (PHP_VERSION_ID < 80000) {{\n    if (!class_exists('Composer\\BinProxyWrapper')) {{\n        /**\n         * @internal\n         */\n        final class BinProxyWrapper\n        {{\n            private $handle;\n            private $position;\n            private $realpath;\n\n            public function stream_open($path, $mode, $options, &$opened_path)\n            {{\n                // get rid of phpvfscomposer:// prefix for __FILE__ & __DIR__ resolution\n                $opened_path = substr($path, 17);\n                $this->realpath = realpath($opened_path) ?: $opened_path;\n                $opened_path = {phpunit_hack1}$this->realpath;\n                $this->handle = fopen($this->realpath, $mode);\n                $this->position = 0;\n\n                return (bool) $this->handle;\n            }}\n\n            public function stream_read($count)\n            {{\n                $data = fread($this->handle, $count);\n\n                if ($this->position === 0) {{\n                    $data = preg_replace('{{^#!.*\\r?\\n}}', '', $data);\n                }}{phpunit_hack2}\n\n                $this->position += strlen($data);\n\n                return $data;\n            }}\n\n            public function stream_cast($castAs)\n            {{\n                return $this->handle;\n            }}\n\n            public function stream_close()\n            {{\n                fclose($this->handle);\n            }}\n\n            public function stream_lock($operation)\n            {{\n                return $operation ? flock($this->handle, $operation) : true;\n            }}\n\n            public function stream_seek($offset, $whence)\n            {{\n                if (0 === fseek($this->handle, $offset, $whence)) {{\n                    $this->position = ftell($this->handle);\n                    return true;\n                }}\n\n                return false;\n            }}\n\n            public function stream_tell()\n            {{\n                return $this->position;\n            }}\n\n            public function stream_eof()\n            {{\n                return feof($this->handle);\n            }}\n\n            public function stream_stat()\n            {{\n                return array();\n            }}\n\n            public function stream_set_option($option, $arg1, $arg2)\n            {{\n                return true;\n            }}\n\n            public function url_stat($path, $flags)\n            {{\n                $path = substr($path, 17);\n                if (file_exists($path)) {{\n                    return stat($path);\n                }}\n\n                return false;\n            }}\n        }}\n    }}\n\n    if (\n        (function_exists('stream_get_wrappers') && in_array('phpvfscomposer', stream_get_wrappers(), true))\n        || (function_exists('stream_wrapper_register') && stream_wrapper_register('phpvfscomposer', 'Composer\\BinProxyWrapper'))\n    ) {{\n        return include(\"phpvfscomposer://\" . {bin_path_exported});\n    }}\n}}\n"
                );
            }

            return Ok(bformat!(
                "{proxy_code}\n<?php\n\n/**\n * Proxy PHP file generated by Composer\n *\n * This file includes the referenced bin path ({bin_path_comment})\n *{stream_hint}\n * @generated\n */\n\nnamespace Composer;\n\n{globals_code}\n{stream_proxy_code}\nreturn include {bin_path_exported};\n"
            ));
        }

        Ok(bformat!(
            "#!/usr/bin/env sh\n\n# Support bash to support `source` with fallback on $0 if this does not run with bash\n# https://stackoverflow.com/a/35006505/6512\nselfArg=\"$BASH_SOURCE\"\nif [ -z \"$selfArg\" ]; then\n    selfArg=\"$0\"\nfi\n\nself=$(realpath \"$selfArg\" 2> /dev/null)\nif [ -z \"$self\" ]; then\n    self=\"$selfArg\"\nfi\n\ndir=$(cd \"${{self%[/\\\\]*}}\" > /dev/null; cd {bin_dir} && pwd)\n\nif [ -d /proc/cygdrive ]; then\n    case $(which php) in\n        $(readlink -n /proc/cygdrive)/*)\n            # We are in Cygwin using Windows php, so the path must be translated\n            dir=$(cygpath -m \"$dir\");\n            ;;\n    esac\nfi\n\nexport COMPOSER_RUNTIME_BIN_DIR=\"$(cd \"${{self%[/\\\\]*}}\" > /dev/null; pwd)\"\n\n# If bash is sourcing this file, we have to source the target as well\nbashSource=\"$BASH_SOURCE\"\nif [ -n \"$bashSource\" ]; then\n    if [ \"$bashSource\" != \"$0\" ]; then\n        source \"${{dir}}/\"{bin_file} \"$@\"\n        return\n    fi\nfi\n\nexec \"${{dir}}/\"{bin_file} \"$@\"\n"
        ))
    }
}
