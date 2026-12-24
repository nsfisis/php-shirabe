//! ref: composer/tests/Composer/Test/Util/PlatformTest.php sha1:5561862e5682645ef9adc34d07e51a25a7712fd8

use bstr::{BStr, BString, ByteSlice as _};
use shirabe::util::Platform;
use shirabe_php_shim::{
    Catch as _, RuntimeException, bformat, defined, error_message, file_exists, php_regex,
    preg_is_match,
};

/// Clears the environment variables of the coding agents, so that the tests are not affected by an
/// agent running them, and restores them on drop.
pub(crate) struct CodingAgentEnv {
    original: Vec<(BString, Option<BString>)>,
}

impl CodingAgentEnv {
    pub(crate) fn clear() -> Self {
        let original = std::iter::once(BStr::new("AI_AGENT"))
            .chain(Platform::CODING_AGENT_ENV_VARS.iter().map(|(k, _)| *k))
            .map(|env_var| {
                let value = Platform::get_env(env_var);
                Platform::clear_env(env_var).unwrap();
                (env_var.to_owned(), value)
            })
            .collect();
        Self { original }
    }
}

impl Drop for CodingAgentEnv {
    fn drop(&mut self) {
        for (env_var, value) in &self.original {
            match value {
                None => Platform::clear_env(env_var).unwrap(),
                Some(value) => Platform::put_env(env_var, value).unwrap(),
            }
        }
    }
}

/// ref: PlatformTest::setUp, PlatformTest::tearDown
struct TearDown {
    original_allow_unsafe_phar_metadata: Option<BString>,
}

impl TearDown {
    fn set_up() -> Self {
        // What `main` registers before anything can spawn the PHP worker.
        shirabe::php_worker::install();

        Self {
            original_allow_unsafe_phar_metadata: Platform::get_env(
                "COMPOSER_ALLOW_UNSAFE_PHAR_METADATA",
            ),
        }
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        Platform::clear_env("COMPOSER_TEST_BOOL_ENV").unwrap();
        match &self.original_allow_unsafe_phar_metadata {
            None => Platform::clear_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA").unwrap(),
            Some(original) => {
                Platform::put_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA", original).unwrap()
            }
        }
    }
}

#[test]
fn test_expand_path() {
    Platform::put_env("TESTENV", "/home/test").unwrap();
    assert_eq!(
        "/home/test/myPath",
        Platform::expand_path("%TESTENV%/myPath")
    );
    assert_eq!(
        "/home/test/myPath",
        Platform::expand_path("$TESTENV/myPath")
    );
    assert_eq!(
        bformat!(
            "{}/test",
            Platform::get_env("HOME")
                .or_else(|| Platform::get_env("USERPROFILE"))
                .unwrap_or_default()
        ),
        Platform::expand_path("~/test")
    );
}

/// ref: PlatformTest::drvfsMountProvider
fn drvfs_mount_provider() -> Vec<(&'static BStr, bool, &'static BStr)> {
    vec![
        (
            BStr::new("WSL2 9p drvfs mount"),
            true,
            BStr::new("/mnt/c/Users/foo/cache"),
        ),
        (BStr::new("mount point itself"), true, BStr::new("/mnt/c")),
        (
            BStr::new("WSL1 drvfs mount"),
            true,
            BStr::new("/mnt/d/cache"),
        ),
        (
            BStr::new("drive letter device on other fs type"),
            true,
            BStr::new("/mnt/e/cache"),
        ),
        (
            BStr::new("linux root fs"),
            false,
            BStr::new("/home/foo/.cache/composer"),
        ),
        (
            BStr::new("prefix of mount point name only"),
            false,
            BStr::new("/mnt/cache"),
        ),
        (
            BStr::new("non-drvfs 9p mount"),
            false,
            BStr::new("/usr/lib/wsl/drivers/foo"),
        ),
        (
            BStr::new("nested ext4 mount with escaped space"),
            false,
            BStr::new("/mnt/c/linux disk/cache"),
        ),
        (
            BStr::new("drvfs mount overmounted by ext4"),
            false,
            BStr::new("/mnt/f/cache"),
        ),
        (
            BStr::new("ext4 mount overmounted by drvfs"),
            true,
            BStr::new("/mnt/g/cache"),
        ),
    ]
}

#[test]
fn test_is_drvfs_mount() {
    let mounts = r"none /mnt/wsl tmpfs rw,relatime 0 0
drivers /usr/lib/wsl/drivers 9p ro,nosuid,nodev,noatime,aname=drivers;fmask=222;dmask=222 0 0
/dev/sdc / ext4 rw,relatime,discard,errors=remount-ro,data=ordered 0 0
C:\134 /mnt/c 9p rw,noatime,aname=drvfs;path=C:\;uid=1000;gid=1000;symlinkroot=/mnt/ 0 0
D:\134 /mnt/d drvfs rw,noatime,uid=1000,gid=1000 0 0
E:\134 /mnt/e virtiofs rw,relatime 0 0
/dev/sdd /mnt/c/linux\040disk ext4 rw,relatime 0 0
F:\134 /mnt/f 9p rw,noatime,aname=drvfs;path=F:\ 0 0
/dev/sde /mnt/f ext4 rw,relatime 0 0
/dev/sdf /mnt/g ext4 rw,relatime 0 0
G:\134 /mnt/g 9p rw,noatime,aname=drvfs;path=G:\ 0 0";

    for (label, expected, path) in drvfs_mount_provider() {
        assert_eq!(
            expected,
            Platform::is_drvfs_mount(path, mounts),
            "case: {}",
            label.display_lossy()
        );
    }
}

#[test]
fn test_is_windows() {
    // Compare 2 common tests for Windows to the built-in Windows test
    assert_eq!(cfg!(windows), Platform::is_windows());
    assert_eq!(defined("PHP_WINDOWS_VERSION_MAJOR"), Platform::is_windows());
}

/// Whether PlatformTest skips the tests that expect no agent to be found.
fn running_inside_devin() -> bool {
    file_exists("/opt/.devin")
}

#[test]
#[serial_test::serial]
fn test_get_ai_agent_without_any_agent_env_var() {
    if running_inside_devin() {
        return;
    }
    let _env = CodingAgentEnv::clear();

    assert_eq!(None, Platform::get_ai_agent());
}

#[test]
#[serial_test::serial]
fn test_get_ai_agent_detects_known_env_vars() {
    for (env_var, expected) in Platform::CODING_AGENT_ENV_VARS {
        let _env = CodingAgentEnv::clear();
        Platform::put_env(env_var, "1").unwrap();

        assert_eq!(Some((*expected).to_owned()), Platform::get_ai_agent());
    }
}

#[test]
#[serial_test::serial]
fn test_get_ai_agent_ignores_empty_env_var() {
    if running_inside_devin() {
        return;
    }
    let _env = CodingAgentEnv::clear();
    Platform::put_env("CLAUDECODE", "").unwrap();

    assert_eq!(None, Platform::get_ai_agent());
}

fn provide_ai_agent_precedence() -> Vec<(
    &'static BStr,
    Vec<(&'static BStr, &'static BStr)>,
    &'static BStr,
)> {
    vec![
        (
            BStr::new("known AI_AGENT name wins over env vars"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("AI_AGENT"), BStr::new("cursor")),
            ],
            BStr::new("cursor"),
        ),
        (
            BStr::new("known AI_AGENT name after cleanup wins over env vars"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("AI_AGENT"), BStr::new("Codex@1.0")),
            ],
            BStr::new("codex"),
        ),
        (
            BStr::new("unknown AI_AGENT name loses to env vars"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("AI_AGENT"), BStr::new("whatever")),
            ],
            BStr::new("claude-code"),
        ),
        (
            BStr::new("bare true AI_AGENT loses to env vars"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("AI_AGENT"), BStr::new("1")),
            ],
            BStr::new("claude-code"),
        ),
        (
            BStr::new("falsy AI_AGENT does not disable env vars"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("AI_AGENT"), BStr::new("false")),
            ],
            BStr::new("claude-code"),
        ),
        (
            BStr::new("blank AI_AGENT does not disable env vars"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("AI_AGENT"), BStr::new(" ")),
            ],
            BStr::new("claude-code"),
        ),
        (
            BStr::new("first matching env var wins"),
            vec![
                (BStr::new("CODEX_THREAD_ID"), BStr::new("abc")),
                (BStr::new("CURSOR_AGENT"), BStr::new("1")),
            ],
            BStr::new("cursor"),
        ),
        (
            BStr::new("empty env var is skipped"),
            vec![
                (BStr::new("CURSOR_AGENT"), BStr::new("")),
                (BStr::new("CODEX_THREAD_ID"), BStr::new("abc")),
            ],
            BStr::new("codex"),
        ),
        (
            BStr::new("amp over claude-code"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("AMP_CURRENT_THREAD_ID"), BStr::new("T-123")),
            ],
            BStr::new("amp"),
        ),
        (
            BStr::new("codebuddy over claude-code"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("CODEBUDDY"), BStr::new("1")),
            ],
            BStr::new("codebuddy"),
        ),
        (
            BStr::new("cowork over claude-code"),
            vec![
                (BStr::new("CLAUDECODE"), BStr::new("1")),
                (BStr::new("CLAUDE_CODE_IS_COWORK"), BStr::new("1")),
            ],
            BStr::new("cowork"),
        ),
        (
            BStr::new("qwen-code over gemini-cli"),
            vec![
                (BStr::new("GEMINI_CLI"), BStr::new("1")),
                (BStr::new("QWEN_CODE"), BStr::new("1")),
            ],
            BStr::new("qwen-code"),
        ),
        (
            BStr::new("vecli over gemini-cli"),
            vec![
                (BStr::new("GEMINI_CLI"), BStr::new("1")),
                (BStr::new("VECLI_DIR"), BStr::new("/tmp")),
            ],
            BStr::new("vecli"),
        ),
        (
            BStr::new("kilo-code over opencode"),
            vec![
                (BStr::new("OPENCODE"), BStr::new("1")),
                (BStr::new("OPENCODE_CLIENT"), BStr::new("cli")),
                (BStr::new("KILO"), BStr::new("1")),
            ],
            BStr::new("kilo-code"),
        ),
        (
            BStr::new("known AI_AGENT name still wins over forks"),
            vec![
                (BStr::new("GEMINI_CLI"), BStr::new("1")),
                (BStr::new("QWEN_CODE"), BStr::new("1")),
                (BStr::new("AI_AGENT"), BStr::new("gemini")),
            ],
            BStr::new("gemini-cli"),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_get_ai_agent_precedence() {
    for (data_set, env, expected) in provide_ai_agent_precedence() {
        let _env = CodingAgentEnv::clear();
        for (name, value) in env {
            Platform::put_env(name, value).unwrap();
        }

        assert_eq!(
            Some(expected.to_owned()),
            Platform::get_ai_agent(),
            "{data_set:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_get_ai_agent_unknown_ai_agent_name_is_used_without_other_markers() {
    if running_inside_devin() {
        return;
    }
    let _env = CodingAgentEnv::clear();
    Platform::put_env("AI_AGENT", "whatever").unwrap();

    assert_eq!(Some(BString::from("whatever")), Platform::get_ai_agent());
}

#[test]
#[serial_test::serial]
fn test_get_ai_agent_cache_is_reset_when_env_changes() {
    let _env = CodingAgentEnv::clear();
    Platform::put_env("CLAUDECODE", "1").unwrap();
    assert_eq!(Some(BString::from("claude-code")), Platform::get_ai_agent());

    Platform::put_env("AI_AGENT", "cursor").unwrap();
    assert_eq!(Some(BString::from("cursor")), Platform::get_ai_agent());

    Platform::clear_env("AI_AGENT").unwrap();
    Platform::put_env("AMP_CURRENT_THREAD_ID", "T-123").unwrap();
    assert_eq!(Some(BString::from("amp")), Platform::get_ai_agent());
}

fn provide_ai_agent_values() -> Vec<(&'static BStr, &'static BStr, Option<&'static BStr>)> {
    vec![
        (
            BStr::new("known name"),
            BStr::new("claude-code"),
            Some(BStr::new("claude-code")),
        ),
        (
            BStr::new("alias and case"),
            BStr::new(" Claude "),
            Some(BStr::new("claude-code")),
        ),
        (
            BStr::new("exact name with underscores"),
            BStr::new("github_copilot_vscode_agent"),
            Some(BStr::new("github-copilot")),
        ),
        (
            BStr::new("at version"),
            BStr::new("codex@0.5.1"),
            Some(BStr::new("codex")),
        ),
        (
            BStr::new("space and version"),
            BStr::new("gemini-cli 1.2.3"),
            Some(BStr::new("gemini-cli")),
        ),
        (
            BStr::new("slash version"),
            BStr::new("cursor/2.0"),
            Some(BStr::new("cursor")),
        ),
        (
            BStr::new("dash version"),
            BStr::new("opencode-1.2"),
            Some(BStr::new("opencode")),
        ),
        (
            BStr::new("v-prefixed version"),
            BStr::new("goose v1.0"),
            Some(BStr::new("goose")),
        ),
        (
            BStr::new("short name that looks like a version"),
            BStr::new("v0"),
            Some(BStr::new("v0")),
        ),
        (
            BStr::new("bare true value"),
            BStr::new("1"),
            Some(BStr::new("unknown")),
        ),
        (
            BStr::new("unknown name is preserved"),
            BStr::new("New-Agent"),
            Some(BStr::new("new-agent")),
        ),
        (
            BStr::new("unknown name is sanitized"),
            BStr::new("New_Agent2.0 (beta)"),
            Some(BStr::new("new-agent")),
        ),
        (
            BStr::new("underscore in known name"),
            BStr::new("roo_code"),
            Some(BStr::new("roo-code")),
        ),
        (
            BStr::new("underscore suffix after known name"),
            BStr::new("claude-code_2-1-201_agent"),
            Some(BStr::new("claude-code")),
        ),
        (
            BStr::new("repeated dashes are collapsed"),
            BStr::new("foo--9-bar"),
            Some(BStr::new("foo-bar")),
        ),
        (
            BStr::new("unknown name with version"),
            BStr::new("foo-bar-1.2.3"),
            Some(BStr::new("foo-bar")),
        ),
        (
            BStr::new("unknown name strips invalid chars"),
            BStr::new("foo.bar!"),
            Some(BStr::new("foobar")),
        ),
        (
            BStr::new("unknown name is truncated"),
            BStr::new("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            Some(BStr::new("aaaaaaaaaaaaaaaaaaaa")),
        ),
        (
            BStr::new("unknown name with only invalid chars"),
            BStr::new("42!"),
            Some(BStr::new("unknown")),
        ),
        (
            BStr::new("long known name"),
            BStr::new("dsh"),
            Some(BStr::new("deepseek-harness")),
        ),
        (BStr::new("falsy value"), BStr::new("false"), None),
        (BStr::new("off value"), BStr::new("OFF"), None),
        (BStr::new("zero value"), BStr::new("0"), None),
        (BStr::new("blank value"), BStr::new("  "), None),
    ]
}

#[test]
#[serial_test::serial]
fn test_get_ai_agent_from_ai_agent_env_var() {
    if running_inside_devin() {
        return;
    }
    for (data_set, value, expected) in provide_ai_agent_values() {
        let _env = CodingAgentEnv::clear();
        Platform::put_env("AI_AGENT", value).unwrap();

        assert_eq!(
            expected.map(ToOwned::to_owned),
            Platform::get_ai_agent(),
            "{data_set:?}"
        );
    }
}

#[test]
fn test_get_ai_agent_names_are_at_most_20_chars() {
    for (_, name) in Platform::CODING_AGENT_ENV_VARS
        .iter()
        .chain(Platform::__known_ai_agent_names())
    {
        assert!(preg_is_match(php_regex!(r"{^[a-z0-9-]{1,20}$}"), name));
    }
}

fn default_provider() -> Vec<Option<bool>> {
    vec![Some(false), Some(true), None]
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_get_bool_env_returns_default_when_unset() {
    for default in default_provider() {
        let _tear_down = TearDown::set_up();
        assert_eq!(
            default,
            Platform::get_bool_env("COMPOSER_TEST_BOOL_ENV", default).unwrap(),
            "data set {default:?}"
        );
    }
}

fn provide_bool_env_values() -> Vec<(&'static BStr, &'static BStr, bool)> {
    vec![
        (BStr::new("true"), BStr::new("true"), true),
        (BStr::new("false"), BStr::new("false"), false),
        (BStr::new("1"), BStr::new("1"), true),
        (BStr::new("0"), BStr::new("0"), false),
        (BStr::new("on"), BStr::new("on"), true),
        (BStr::new("off"), BStr::new("off"), false),
    ]
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_get_bool_env_returns_expected_value() {
    for (name, value, expected) in provide_bool_env_values() {
        let _tear_down = TearDown::set_up();
        Platform::put_env("COMPOSER_TEST_BOOL_ENV", value).unwrap();
        assert_eq!(
            Some(expected),
            Platform::get_bool_env("COMPOSER_TEST_BOOL_ENV", None).unwrap(),
            "data set {name:?}"
        );
    }
}

fn provide_invalid_bool_env_values() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (BStr::new("integer above 1"), BStr::new("2")),
        (BStr::new("integer below 0"), BStr::new("-1")),
        (BStr::new("arbitrary string"), BStr::new("abc")),
        (BStr::new("whitespace"), BStr::new(" 1 ")),
    ]
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_get_bool_env_throws_for_invalid_value() {
    for (name, value) in provide_invalid_bool_env_values() {
        let _tear_down = TearDown::set_up();
        Platform::put_env("COMPOSER_TEST_BOOL_ENV", value).unwrap();

        let err = match Platform::get_bool_env("COMPOSER_TEST_BOOL_ENV", None) {
            Ok(value) => panic!("data set {name:?}: expected an error, got {value:?}"),
            Err(err) => err,
        };
        let err = err
            .catch::<RuntimeException>()
            .unwrap_or_else(|| panic!("data set {name:?}: {err}"));
        assert!(
            err.get_message()
                .contains_str("Invalid value for COMPOSER_TEST_BOOL_ENV"),
            "data set {name:?}: {:?}",
            err.get_message()
        );
    }
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_assert_phar_metadata_safe_allows_when_opted_in() {
    let _tear_down = TearDown::set_up();
    Platform::put_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA", "1").unwrap();

    Platform::assert_phar_metadata_safe().unwrap();
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_assert_phar_metadata_safe_allows_on_php8_without_opt_in() {
    let _tear_down = TearDown::set_up();
    if shirabe_php_rpc::get_php_version().unwrap().version_id < 80000 {
        eprintln!("skipping: Only relevant on PHP 8.0+");
        return;
    }

    Platform::clear_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA").unwrap();

    Platform::assert_phar_metadata_safe().unwrap();
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_assert_phar_metadata_safe_throws_on_php7_without_opt_in() {
    let _tear_down = TearDown::set_up();
    if shirabe_php_rpc::get_php_version().unwrap().version_id >= 80000 {
        eprintln!("skipping: Only relevant on PHP < 8.0");
        return;
    }

    Platform::clear_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA").unwrap();

    let error = Platform::assert_phar_metadata_safe().unwrap_err();
    assert!(error.is_instanceof::<RuntimeException>());
    assert!(
        error_message(&error).contains_str("Refusing to parse a tar/phar archive on PHP < 8.0")
    );
}

fn provide_metadata_paths() -> Vec<(bool, &'static BStr)> {
    vec![
        (true, BStr::new(".DS_Store")),
        (true, BStr::new("__MACOSX")),
        (true, BStr::new("__MACOSX/foo/._bar")),
        (true, BStr::new("._composer.json")),
        (false, BStr::new("folder/._nested")), // only the top-level segment decides; "folder" is a real dir
        (true, BStr::new("Thumbs.db")),
        (true, BStr::new("desktop.ini")),
        (true, BStr::new("Desktop.ini")),
        (true, BStr::new("thumbs.db")),
        (false, BStr::new(".ds_store")),
        (true, BStr::new(".AppleDouble")),
        (true, BStr::new(".fseventsd/0001")),
        (false, BStr::new("composer.json")),
        (false, BStr::new("src/Client.php")),
        (false, BStr::new("folder")),
    ]
}

#[test]
fn test_is_metadata_path() {
    for (expected, path) in provide_metadata_paths() {
        assert_eq!(expected, Platform::is_metadata_path(path), "{path:?}");
    }
}
