//! ref: composer/src/Composer/Util/Platform.php sha1:5224b165405163bcf975c9efbc542bec583804a6

use crate::util::ProcessExecutor;
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_shim::{
    PHP_ENV, PHP_SERVER, PhpMixed, PhpResource, PregMatches, RuntimeException, STDOUT, bformat,
    boolval, defined, file_exists, file_get_contents, function_exists, getcwd, getenv, ini_get,
    is_readable, mb_strlen, os_str_from_bytes, path_to_bytes, php_os_family, php_regex,
    posix_geteuid, posix_getpwuid, posix_getuid, preg_is_match, preg_replace_callback, putenv,
    realpath, stream_isatty, stripos, strlen, strtoupper, substr, usleep,
};

/// Platform helper for uniform platform-specific tests.
pub struct Platform;

static IS_VIRTUAL_BOX_GUEST: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
static IS_WINDOWS_SUBSYSTEM_FOR_LINUX: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
static IS_DOCKER: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

impl Platform {
    /// getcwd() equivalent which always returns a string
    pub fn get_cwd(allow_empty: bool) -> anyhow::Result<std::path::PathBuf> {
        let mut cwd = getcwd();

        // fallback to realpath('') just in case this works but odds are it would break as well if we are in a case where getcwd fails
        if cwd.is_none() {
            cwd = realpath("");
        }

        // crappy state, assume '' and hopefully relative paths allow things to continue
        if cwd.is_none() {
            if allow_empty {
                return Ok(std::path::PathBuf::new());
            }

            return Err(RuntimeException::new(BString::from(
                "Could not determine the current working directory",
            ))
            .into());
        }

        Ok(cwd.unwrap())
    }

    /// Infallible realpath version that falls back on the given $path if realpath is not working
    pub fn realpath(path: impl AsRef<std::path::Path>) -> std::path::PathBuf {
        let path = path.as_ref();
        let real_path = realpath(path);
        if real_path.is_none() {
            return path.to_path_buf();
        }

        real_path.unwrap()
    }

    /// getenv() equivalent but reads from the runtime global variables first
    pub fn get_env(name: impl AsRef<[u8]>) -> Option<BString> {
        let name = os_str_from_bytes(&name);
        let value = PHP_SERVER.lock().unwrap().get(name);
        let value = value.or_else(|| PHP_ENV.lock().unwrap().get(name));
        let value = value.or_else(|| getenv(name))?;

        Some(BString::from(path_to_bytes(&value)))
    }

    /// Read a boolean-style env var. Accepts only the literal strings '0' or '1'.
    ///
    /// Returns true for '1', false for '0', and $default when the variable is unset.
    /// Throws \RuntimeException for any other value (including the empty string).
    pub fn get_bool_env(
        name: impl AsRef<[u8]>,
        default: Option<bool>,
    ) -> anyhow::Result<Option<bool>> {
        let name = name.as_ref();
        let value = match Self::get_env(name) {
            None => return Ok(default),
            Some(value) if value.is_empty() => return Ok(default),
            Some(value) => value,
        };

        if !["0", "1", "false", "true", "off", "on"]
            .iter()
            .any(|v| value == *v)
        {
            return Err(RuntimeException::new(bformat!(
                "Invalid value for {}: {}. Expected 0, 1, false, true, off, or on.",
                name,
                value
            ))
            .into());
        }

        Ok(Some(["1", "true", "on"].iter().any(|v| value == *v)))
    }

    /// Refuses to parse a tar/phar archive on PHP < 8.0, where the \Phar/\PharData
    /// constructor handles archive metadata in a way that is unsafe with untrusted
    /// input. PHP 8.0+ is not affected, so this is a no-op there.
    ///
    /// The archives are read by `Phar`/`PharData` of the shim, which leave the metadata alone, but
    /// the archives refused are the same as Composer's.
    pub fn assert_phar_metadata_safe() -> anyhow::Result<()> {
        if shirabe_php_rpc::get_php_version()?.version_id >= 80000 {
            return Ok(());
        }
        // TODO remove it from tests/bootstrap.php when removing this code
        if Self::get_bool_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA", Some(false))? == Some(true) {
            return Ok(());
        }
        Err(RuntimeException::new(
            "Refusing to parse a tar/phar archive on PHP < 8.0 because it is not safe to process untrusted archives on that PHP version. \
             Upgrade to PHP 8.0+ to remove this risk, or set COMPOSER_ALLOW_UNSAFE_PHAR_METADATA=1 to override (not recommended).",
        )
        .into())
    }

    /// putenv() equivalent but updates the runtime global variables too
    pub fn put_env(name: impl AsRef<[u8]>, value: impl AsRef<[u8]>) -> anyhow::Result<()> {
        unsafe {
            putenv(os_str_from_bytes(&bformat!(
                "{}={}",
                name.as_ref(),
                value.as_ref()
            )))
        }?;
        let name = os_str_from_bytes(&name);
        let value = os_str_from_bytes(&value);
        PHP_SERVER.lock().unwrap().put(name.into(), value.into());
        PHP_ENV.lock().unwrap().put(name.into(), value.into());
        Ok(())
    }

    /// putenv('X') equivalent but updates the runtime global variables too
    pub fn clear_env(name: impl AsRef<[u8]>) -> anyhow::Result<()> {
        let name = os_str_from_bytes(&name);
        unsafe { putenv(name) }?;
        PHP_SERVER.lock().unwrap().clear(name);
        PHP_ENV.lock().unwrap().clear(name);
        Ok(())
    }

    /// Parses tildes and environment variables in paths.
    pub fn expand_path(path: impl AsRef<[u8]>) -> BString {
        let path = path.as_ref();
        if preg_is_match(php_regex!(r"#^~[\\/]#"), path) {
            return bformat!(
                "{}{}",
                Self::get_user_directory().unwrap(),
                substr(path, 1, None)
            );
        }

        // Regex pattern compatibility:
        // The original pattern uses a conditional subpattern to make the trailing `%` required
        // only for the `%VAR%` form. The Rust regex crate does not support conditionals, so the
        // two forms are written as an explicit alternation: `$VAR` or `%VAR%`.
        preg_replace_callback(
            php_regex!(r"#^(?:\$(?P<dvar>\w+)|%(?P<pvar>\w+)%)(?P<path>.*)#"),
            |matches: &PregMatches| -> anyhow::Result<BString> {
                let var = matches
                    .name("dvar")
                    .or_else(|| matches.name("pvar"))
                    .unwrap_or_default();
                let path_part = matches.name("path").unwrap_or_default();
                // Treat HOME as an alias for USERPROFILE on Windows for legacy reasons
                if Platform::is_windows() && var == "HOME" {
                    let home = Platform::get_env("HOME").filter(boolval);
                    if let Some(home) = home {
                        return Ok(bformat!("{home}{path_part}"));
                    }

                    return Ok(bformat!(
                        "{}{path_part}",
                        Platform::get_env("USERPROFILE").unwrap_or_default()
                    ));
                }

                Ok(bformat!(
                    "{}{path_part}",
                    Platform::get_env(var).unwrap_or_default()
                ))
            },
            path,
        )
        .expect("the replacement callback cannot fail")
    }

    pub fn get_user_directory() -> anyhow::Result<BString> {
        if let Some(home) = Self::get_env("HOME") {
            return Ok(home);
        }

        if Self::is_windows()
            && let Some(home) = Self::get_env("USERPROFILE")
        {
            return Ok(home);
        }

        if function_exists("posix_getuid")
            && function_exists("posix_getpwuid")
            && let Some(info) = posix_getpwuid(posix_getuid())
        {
            return Ok(BString::from(path_to_bytes(&info.dir)));
        }

        Err(RuntimeException::new(BString::from("Could not determine user directory")).into())
    }

    pub fn is_windows_subsystem_for_linux() -> bool {
        let mut cached = IS_WINDOWS_SUBSYSTEM_FOR_LINUX.lock().unwrap();
        if cached.is_none() {
            *cached = Some(false);

            // while WSL will be hosted within windows, WSL itself cannot be windows based itself.
            if Self::is_windows() {
                *cached = Some(false);
                return false;
            }

            let file_contents = file_get_contents("/proc/version").unwrap_or_default();
            if !ini_get("open_basedir").is_some_and(|s| PhpMixed::string(s).to_bool())
                && is_readable("/proc/version")
                && stripos(&file_contents, "microsoft").is_some()
                && !Self::is_docker()
            // Docker and Podman running inside WSL should not be seen as WSL
            {
                *cached = Some(true);
                return true;
            }
        }

        cached.unwrap()
    }

    pub fn is_windows() -> bool {
        defined("PHP_WINDOWS_VERSION_BUILD")
    }

    pub fn is_docker() -> bool {
        let mut cached = IS_DOCKER.lock().unwrap();
        if let Some(v) = *cached {
            return v;
        }

        // cannot check so assume no
        if ini_get("open_basedir").is_some_and(|s| PhpMixed::string(s).to_bool()) {
            *cached = Some(false);
            return false;
        }

        // .dockerenv and .containerenv are present in some cases but not reliably
        if file_exists("/.dockerenv")
            || file_exists("/run/.containerenv")
            || file_exists("/var/run/.containerenv")
        {
            *cached = Some(true);
            return true;
        }

        // see https://www.baeldung.com/linux/is-process-running-inside-container
        let cgroups = vec![
            "/proc/self/mountinfo", // cgroup v2
            "/proc/1/cgroup",       // cgroup v1
        ];
        for cgroup in cgroups {
            if !is_readable(cgroup) {
                continue;
            }
            // suppress errors as some environments have these files as readable but system restrictions prevent the read from succeeding
            // see https://github.com/composer/composer/issues/12095
            let data = match file_get_contents(cgroup) {
                Ok(d) => d,
                Err(_) => continue,
            };
            // detect default mount points created by Docker/containerd
            if data.contains_str("/var/lib/docker/")
                || data.contains_str("/io.containerd.snapshotter")
            {
                *cached = Some(true);
                return true;
            }
        }

        *cached = Some(false);
        false
    }

    pub fn strlen(str: impl AsRef<[u8]>) -> i64 {
        let str = str.as_ref();
        static USE_MB_STRING: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
        let mut use_mb_string = USE_MB_STRING.lock().unwrap();
        if use_mb_string.is_none() {
            *use_mb_string = Some(
                ini_get("mbstring.func_overload").is_some_and(|s| PhpMixed::string(s).to_bool()),
            );
        }

        if use_mb_string.unwrap() {
            return mb_strlen(str, "8bit");
        }

        strlen(str)
    }

    pub fn is_tty(fd: Option<PhpResource>) -> bool {
        let fd = fd.unwrap_or(STDOUT);

        // detect msysgit/mingw and assume this is a tty because detection
        // does not work correctly, see https://github.com/composer/composer/issues/9690
        if matches!(
            strtoupper(Self::get_env("MSYSTEM").unwrap_or_default()).as_slice(),
            b"MINGW32" | b"MINGW64"
        ) {
            return true;
        }

        stream_isatty(&fd)
    }

    /// Whether the current command is for bash completion
    pub fn is_input_completion_process() -> bool {
        std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "_complete")
    }

    pub fn workaround_filesystem_issues() {
        if Self::is_virtual_box_guest() {
            usleep(200_000);
        }
    }

    /// Attempts detection of VirtualBox guest VMs
    ///
    /// This works based on the process' user being "vagrant", the COMPOSER_RUNTIME_ENV env var being set to "virtualbox", or lsmod showing the virtualbox guest additions are loaded
    fn is_virtual_box_guest() -> bool {
        let mut cached = IS_VIRTUAL_BOX_GUEST.lock().unwrap();
        if cached.is_none() {
            *cached = Some(false);
            if Self::is_windows() {
                return cached.unwrap();
            }

            if function_exists("posix_getpwuid") && function_exists("posix_geteuid") {
                let process_user = posix_getpwuid(posix_geteuid());
                if process_user.is_some_and(|process_user| process_user.name == "vagrant") {
                    *cached = Some(true);
                    return true;
                }
            }

            if Self::get_env("COMPOSER_RUNTIME_ENV").is_some_and(|v| v == "virtualbox") {
                *cached = Some(true);
                return true;
            }

            if php_os_family() == "Linux" {
                let process = ProcessExecutor::new(None);
                let mut output = BString::default();
                let result: anyhow::Result<()> = (|| {
                    if process.execute(&[BString::from("lsmod")], &mut output, None)? == 0
                        && output.contains_str("vboxguest")
                    {
                        *cached = Some(true);
                        return Ok(());
                    }
                    Ok(())
                })();
                if result.is_ok() && cached.unwrap_or(false) {
                    return true;
                }
                // noop on error
            }
        }

        cached.unwrap_or(false)
    }

    pub fn get_dev_null() -> &'static BStr {
        if Self::is_windows() {
            return BStr::new("NUL");
        }

        BStr::new("/dev/null")
    }
}
