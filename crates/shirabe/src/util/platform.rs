//! ref: composer/src/Composer/Util/Platform.php sha1:05c63cffdde259496e18999ad0ea8f4de48ea376

use crate::util::ProcessExecutor;
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_shim::{
    PHP_ENV, PHP_SERVER, PhpMixed, PhpResource, PregMatches, RuntimeException, STDOUT, bformat,
    boolval, defined, dirname, explode, file_exists, file_get_contents, function_exists, getcwd,
    getenv, ini_get, is_readable, ltrim_chars, mb_strlen, os_str_from_bytes, path_from_bytes,
    path_to_bytes, php_os_family, php_regex, php_str, posix_geteuid, posix_getpwuid, posix_getuid,
    preg_is_match, preg_replace, preg_replace_callback, putenv, realpath, rtrim_chars, str_replace,
    stream_isatty, stripcslashes, stripos, strlen, strtolower, strtoupper, strtr, substr, trim,
    trim_chars, usleep,
};

/// Platform helper for uniform platform-specific tests.
pub struct Platform;

static IS_VIRTUAL_BOX_GUEST: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
static IS_WINDOWS_SUBSYSTEM_FOR_LINUX: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
static IS_DOCKER: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Test-only seam. See [`Platform::__set_input_completion_process`].
static INPUT_COMPLETION_PROCESS_MOCK: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
static AI_AGENT: std::sync::Mutex<Option<Option<BString>>> = std::sync::Mutex::new(None);

/// Looks up `key` in one of the name tables of `Platform`.
fn find_by_key(
    table: &[(&'static BStr, &'static BStr)],
    key: impl AsRef<[u8]>,
) -> Option<&'static BStr> {
    table
        .iter()
        .find(|(k, _)| k.as_bytes() == key.as_ref())
        .map(|(_, v)| *v)
}

impl Platform {
    /// Matches OS metadata file names, Windows ones case-insensitively
    pub const METADATA_NAME_REGEX: &'static BStr = php_str(
        br"{^(?:\._.*|\.DS_Store|__MACOSX|\.AppleDouble|\.fseventsd|\.Spotlight-V100|\.Trashes|(?i:thumbs\.db|desktop\.ini))$}",
    );

    /// Env vars which indicate that Composer is being run by an AI coding agent, mapped to the agent name
    ///
    /// Order matters as the first match wins. AI_AGENT is handled separately, see get_ai_agent()
    ///
    /// Initially copied from https://github.com/laravel/agent-detector. Thanks!
    pub const CODING_AGENT_ENV_VARS: &'static [(&'static BStr, &'static BStr)] = &[
        // Amp, CodeBuddy and Cowork set/mirror Claude Code vars, so they must precede them
        (php_str(b"AMP_CURRENT_THREAD_ID"), php_str(b"amp")),
        (php_str(b"CODEBUDDY"), php_str(b"codebuddy")),
        (php_str(b"CLAUDE_CODE_IS_COWORK"), php_str(b"cowork")),
        (php_str(b"CLAUDECODE"), php_str(b"claude-code")),
        (php_str(b"CLAUDE_CODE"), php_str(b"claude-code")),
        (php_str(b"CURSOR_AGENT"), php_str(b"cursor")),
        (php_str(b"CURSOR_SANDBOX"), php_str(b"cursor-cli")),
        // Gemini CLI forks, must precede GEMINI_CLI
        (php_str(b"QWEN_CODE"), php_str(b"qwen-code")),
        (php_str(b"VECLI_DIR"), php_str(b"vecli")),
        (php_str(b"GEMINI_CLI"), php_str(b"gemini-cli")),
        (php_str(b"CODEX_SANDBOX"), php_str(b"codex")),
        (php_str(b"CODEX_CI"), php_str(b"codex")),
        (php_str(b"CODEX_THREAD_ID"), php_str(b"codex")),
        (php_str(b"AUGMENT_AGENT"), php_str(b"augment")),
        // must precede OPENCODE* as Kilo inherits them
        (php_str(b"KILO"), php_str(b"kilo-code")),
        (php_str(b"OPENCODE_CLIENT"), php_str(b"opencode")),
        (php_str(b"OPENCODE"), php_str(b"opencode")),
        (php_str(b"CLINE_ACTIVE"), php_str(b"cline")),
        (php_str(b"CLINE_TASK_ID"), php_str(b"cline")),
        (php_str(b"ROO_CODE_TASK_ID"), php_str(b"roo-code")),
        (php_str(b"CRUSH"), php_str(b"crush")),
        (php_str(b"IFLOW_CLI"), php_str(b"iflow-cli")),
        (php_str(b"TRAE_AI_SHELL_ID"), php_str(b"trae")),
        (php_str(b"GOOSE_TERMINAL"), php_str(b"goose")),
        (php_str(b"OZ_RUN_ID"), php_str(b"warp")),
        (php_str(b"FIREBENDER_TERMINAL"), php_str(b"firebender")),
        (php_str(b"GROK_SESSION_ID"), php_str(b"grok-build")),
        (php_str(b"JUNIE_SHIM_PATH"), php_str(b"junie")),
        (php_str(b"REPL_ID"), php_str(b"replit")),
        (php_str(b"COPILOT_MODEL"), php_str(b"github-copilot")),
        (php_str(b"COPILOT_ALLOW_ALL"), php_str(b"github-copilot")),
        (php_str(b"COPILOT_GITHUB_TOKEN"), php_str(b"github-copilot")),
        (php_str(b"COPILOT_CLI"), php_str(b"github-copilot")),
        (php_str(b"ANTIGRAVITY_AGENT"), php_str(b"antigravity")),
        (php_str(b"PI_CODING_AGENT"), php_str(b"pi")),
        (php_str(b"MATTERHORN_SESSION_ID"), php_str(b"junie")),
        (php_str(b"KIRO_AGENT_PATH"), php_str(b"kiro")),
    ];

    /// Known AI_AGENT values and aliases mapped to agent names
    ///
    /// Inspired by https://docs.rs/is-ai-agent
    const KNOWN_AI_AGENT_NAMES: &'static [(&'static BStr, &'static BStr)] = &[
        (php_str(b"amp"), php_str(b"amp")),
        (php_str(b"amazonq"), php_str(b"amazon-q")),
        (php_str(b"amazon-q"), php_str(b"amazon-q")),
        (php_str(b"amazon-q-cli"), php_str(b"amazon-q")),
        (php_str(b"antigravity"), php_str(b"antigravity")),
        (php_str(b"augment"), php_str(b"augment")),
        (php_str(b"augment-cli"), php_str(b"augment")),
        (php_str(b"claude"), php_str(b"claude-code")),
        (php_str(b"claude-code"), php_str(b"claude-code")),
        (php_str(b"claudecode"), php_str(b"claude-code")),
        (php_str(b"cline"), php_str(b"cline")),
        (php_str(b"codebuddy"), php_str(b"codebuddy")),
        (php_str(b"codex"), php_str(b"codex")),
        (php_str(b"cowork"), php_str(b"cowork")),
        (php_str(b"crush"), php_str(b"crush")),
        (php_str(b"cursor"), php_str(b"cursor")),
        (php_str(b"cursor-cli"), php_str(b"cursor-cli")),
        (php_str(b"deepseek-harness"), php_str(b"deepseek-harness")),
        (php_str(b"dsh"), php_str(b"deepseek-harness")),
        (php_str(b"devin"), php_str(b"devin")),
        (php_str(b"firebender"), php_str(b"firebender")),
        (php_str(b"gemini"), php_str(b"gemini-cli")),
        (php_str(b"gemini-cli"), php_str(b"gemini-cli")),
        (php_str(b"github-copilot"), php_str(b"github-copilot")),
        (php_str(b"github-copilot-cli"), php_str(b"github-copilot")),
        (
            php_str(b"github_copilot_vscode_agent"),
            php_str(b"github-copilot"),
        ),
        (
            php_str(b"github_copilot_app_agent"),
            php_str(b"github-copilot"),
        ),
        (php_str(b"goose"), php_str(b"goose")),
        (php_str(b"grok"), php_str(b"grok-cli")),
        (php_str(b"grok-cli"), php_str(b"grok-cli")),
        (php_str(b"grok-build"), php_str(b"grok-build")),
        (php_str(b"hermes"), php_str(b"hermes")),
        (php_str(b"hermes-agent"), php_str(b"hermes")),
        (php_str(b"iflow"), php_str(b"iflow-cli")),
        (php_str(b"iflow-cli"), php_str(b"iflow-cli")),
        (php_str(b"junie"), php_str(b"junie")),
        (php_str(b"kilo"), php_str(b"kilo-code")),
        (php_str(b"kilo-code"), php_str(b"kilo-code")),
        (php_str(b"kilocode"), php_str(b"kilo-code")),
        (php_str(b"kiro"), php_str(b"kiro")),
        (php_str(b"kiro-cli"), php_str(b"kiro")),
        (php_str(b"openclaw"), php_str(b"openclaw")),
        (php_str(b"opencode"), php_str(b"opencode")),
        (php_str(b"openhands"), php_str(b"openhands")),
        (php_str(b"pi"), php_str(b"pi")),
        (php_str(b"qwen"), php_str(b"qwen-code")),
        (php_str(b"qwen-code"), php_str(b"qwen-code")),
        (php_str(b"qwencode"), php_str(b"qwen-code")),
        (php_str(b"replit"), php_str(b"replit")),
        (php_str(b"roo"), php_str(b"roo-code")),
        (php_str(b"roo-code"), php_str(b"roo-code")),
        (php_str(b"roocode"), php_str(b"roo-code")),
        (php_str(b"trae"), php_str(b"trae")),
        (php_str(b"v0"), php_str(b"v0")),
        (php_str(b"vecli"), php_str(b"vecli")),
        (php_str(b"vtcode"), php_str(b"vtcode")),
        (php_str(b"warp"), php_str(b"warp")),
        (php_str(b"oz"), php_str(b"warp")),
    ];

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
        Self::reset_ai_agent(path_to_bytes(std::path::Path::new(name)).as_bstr());
        Ok(())
    }

    /// putenv('X') equivalent but updates the runtime global variables too
    pub fn clear_env(name: impl AsRef<[u8]>) -> anyhow::Result<()> {
        let name = os_str_from_bytes(&name);
        unsafe { putenv(name) }?;
        PHP_SERVER.lock().unwrap().clear(name);
        PHP_ENV.lock().unwrap().clear(name);
        Self::reset_ai_agent(path_to_bytes(std::path::Path::new(name)).as_bstr());
        Ok(())
    }

    fn reset_ai_agent(env_name: &BStr) {
        if env_name == "AI_AGENT" || find_by_key(Self::CODING_AGENT_ENV_VARS, env_name).is_some() {
            *AI_AGENT.lock().unwrap() = None;
        }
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

        if !path.starts_with(b"$") && !path.starts_with(b"%") {
            return path.into();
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

    /// Whether the path is on a Windows drive mounted into WSL (e.g. /mnt/c), where filesystem IO is very slow
    pub fn is_windows_mount_in_wsl(path: impl AsRef<[u8]>) -> bool {
        let mut path = BString::from(path.as_ref());

        // relative paths would end up resolving against the CWD below
        if !path.starts_with(b"/")
            || !Self::is_windows_subsystem_for_linux()
            || !is_readable("/proc/mounts")
        {
            return false;
        }

        // resolve symlinks, walking up to the closest existing parent if the dir does not exist yet
        let real_path = loop {
            if let Some(real_path) = realpath(path_from_bytes(&path)) {
                break real_path;
            }
            let parent = dirname(&path);
            if parent == path {
                return false;
            }
            path = parent;
        };

        Self::is_drvfs_mount(
            path_to_bytes(&real_path),
            file_get_contents("/proc/mounts").unwrap_or_default(),
        )
    }

    /// `real_path` is an absolute path with symlinks resolved, and `proc_mounts` the contents of /proc/mounts
    pub fn is_drvfs_mount(real_path: impl AsRef<[u8]>, proc_mounts: impl AsRef<[u8]>) -> bool {
        let real_path = real_path.as_ref();
        let mut best_match = BString::default();
        let mut is_drvfs = false;
        for line in explode("\n", proc_mounts) {
            let parts = explode(" ", line);
            if parts.len() < 4 {
                continue;
            }
            // /proc/mounts octal-escapes spaces and other special chars
            let mount_point = stripcslashes(&parts[1]);
            // >= as a later entry for the same mount point is mounted over the earlier one
            if mount_point.len() >= best_match.len()
                && (mount_point == real_path
                    || real_path.starts_with(&bformat!("{}/", rtrim_chars(&mount_point, "/"))))
            {
                best_match = mount_point;
                // WSL1 uses drvfs, WSL2 drvfs over 9p; otherwise (e.g. virtiofs) a drive letter device gives it away
                is_drvfs = parts[2] == "drvfs"
                    || (parts[2] == "9p" && parts[3].contains_str("aname=drvfs"))
                    || preg_is_match(php_regex!(r"{^[a-z]:\\}i"), stripcslashes(&parts[0]));
            }
        }

        is_drvfs
    }

    pub fn is_windows() -> bool {
        defined("PHP_WINDOWS_VERSION_BUILD")
    }

    /// Returns the name of the AI coding agent running Composer, 'unknown' if it cannot be identified, or None if run by a human
    pub fn get_ai_agent() -> Option<BString> {
        // the cache is reset by put_env/clear_env when AI_AGENT or one of the CODING_AGENT_ENV_VARS is modified
        let mut cached = AI_AGENT.lock().unwrap();
        cached.get_or_insert_with(Self::detect_ai_agent).clone()
    }

    /// For testing only.
    pub fn __known_ai_agent_names() -> &'static [(&'static BStr, &'static BStr)] {
        Self::KNOWN_AI_AGENT_NAMES
    }

    fn detect_ai_agent() -> Option<BString> {
        // a known AI_AGENT name wins over other markers, an unknown one (sanitized) is only used as fallback
        let mut fallback = None;
        let mut value = strtolower(trim(Self::get_env("AI_AGENT").unwrap_or_default()));
        if !["", "0", "false", "no", "off"].iter().any(|v| value == *v) {
            let mut name = find_by_key(Self::KNOWN_AI_AGENT_NAMES, &value);
            if name.is_none() {
                // strip anything after a separator (e.g. "codex@1.2" or "claude-code v2") and a trailing version
                let strip_version =
                    |value: BString| preg_replace(php_regex!(r"{-?v?\d+(\.\d+)*$}"), "", value);
                value = preg_replace(php_regex!(r"{[\s@/:].*$}s"), "", value);
                // also try the part before an underscore for values like "claude-code_2-1-201_agent"
                name = find_by_key(
                    Self::KNOWN_AI_AGENT_NAMES,
                    strip_version(strtr(&value, "_", "-")),
                )
                .or_else(|| {
                    find_by_key(
                        Self::KNOWN_AI_AGENT_NAMES,
                        strip_version(explode("_", &value)[0].clone()),
                    )
                });
                value = strip_version(strtr(&value, "_", "-"));
            }
            if let Some(name) = name {
                return Some(name.into());
            }
            value = preg_replace(php_regex!("{[^a-z-]+}"), "", value);
            value = preg_replace(php_regex!("{-{2,}}"), "-", value);
            value = substr(trim_chars(value, "-"), 0, Some(20));
            fallback = Some(if value.is_empty() {
                BString::from("unknown")
            } else {
                value
            });
        }

        for (env_var, name) in Self::CODING_AGENT_ENV_VARS {
            if Self::get_env(env_var).is_some_and(|value| !value.is_empty()) {
                return Some(BString::from(*name));
            }
        }

        // devin does not expose an env var but mounts this directory, cannot check it if open_basedir is set
        if !ini_get("open_basedir").is_some_and(|s| PhpMixed::string(s).to_bool())
            && file_exists("/opt/.devin")
        {
            return Some(BString::from("devin"));
        }

        fallback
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

    /// For testing only. Overrides `is_input_completion_process()`, like a test that replaces
    /// `$_SERVER['argv']`.
    pub fn __set_input_completion_process(value: Option<bool>) {
        *INPUT_COMPLETION_PROCESS_MOCK.lock().unwrap() = value;
    }

    /// Whether the current command is for bash completion
    pub fn is_input_completion_process() -> bool {
        if let Some(value) = *INPUT_COMPLETION_PROCESS_MOCK.lock().unwrap() {
            return value;
        }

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

    /// Whether the top-level segment of an archive entry path is OS metadata (resource forks, thumbnail caches, etc.)
    pub fn is_metadata_path(name: impl AsRef<[u8]>) -> bool {
        let name = ltrim_chars(str_replace("\\", "/", name), "/");
        let top = &explode("/", name)[0];

        preg_is_match(Self::METADATA_NAME_REGEX, top)
    }
}
