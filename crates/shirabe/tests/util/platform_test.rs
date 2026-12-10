//! ref: composer/tests/Composer/Test/Util/PlatformTest.php sha1:43881d8cdeabed73429bb2d136a302e39b59f2de

use bstr::{BStr, ByteSlice as _};
use shirabe::util::Platform;
use shirabe_php_shim::{Catch as _, RuntimeException, bformat, defined};

/// ref: PlatformTest::tearDown
struct TearDown;

impl Drop for TearDown {
    fn drop(&mut self) {
        Platform::clear_env("COMPOSER_TEST_BOOL_ENV").unwrap();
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

#[test]
fn test_is_windows() {
    // Compare 2 common tests for Windows to the built-in Windows test
    assert_eq!(cfg!(windows), Platform::is_windows());
    assert_eq!(defined("PHP_WINDOWS_VERSION_MAJOR"), Platform::is_windows());
}

fn default_provider() -> Vec<Option<bool>> {
    vec![Some(false), Some(true), None]
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_get_bool_env_returns_default_when_unset() {
    for default in default_provider() {
        let _tear_down = TearDown;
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
        let _tear_down = TearDown;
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
        let _tear_down = TearDown;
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
