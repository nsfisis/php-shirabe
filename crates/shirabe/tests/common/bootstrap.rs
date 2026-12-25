//! ref: composer/tests/bootstrap.php sha1:b47f69718bc6b55673e28693e4c61f66f06b7c84

use shirabe::util::Platform;

/// PHPUnit loads `bootstrap.php` once for the entire test run (see `composer/phpunit.xml.dist`'s
/// `bootstrap` attribute), so every PHP test implicitly gets `COMPOSER_TESTS_ARE_RUNNING=1`
/// before it runs. Without it, `Application::do_run` disables interactivity whenever stdin isn't
/// a tty (as it isn't under `cargo test`), so interactive `ApplicationTester` runs silently no-op
/// instead of consuming `set_inputs`.
///
/// TODO(port): this is only wired into `get_application_tester()` (used by the `command` test
/// binary) rather than into every test binary's `main.rs`, unlike PHPUnit's bootstrap which
/// covers the whole suite unconditionally. Rust's libtest has no per-binary setup hook, so a true
/// equivalent needs either the `ctor` crate (new dependency, user decision) or wiring a call into
/// every shared fixture constructor.
pub fn bootstrap() {
    // What `main` registers before anything can spawn the PHP worker.
    shirabe::php_worker::install();

    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // PHP: error_reporting(E_ALL) has no counterpart here.

        // PHP: require src/bootstrap.php and refresh vendor/composer/InstalledVersions.php.
        // TODO(php-runtime): port remaining bootstrap processes (the src/bootstrap.php include and
        // the InstalledVersions refresh are PHP autoload mechanics with no Rust counterpart yet).

        // composer/phpunit.xml.dist
        Platform::put_env("COMPOSER_TEST_SUITE", "1").unwrap();

        Platform::put_env("COMPOSER_TESTS_ARE_RUNNING", "1").unwrap();

        // allow the test suite to exercise the tar/phar code paths on PHP < 8.0 (no-op on PHP 8.0+)
        Platform::put_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA", "1").unwrap();

        // ensure Windows color support detection does not attempt to use colors
        // as this is dependent on env vars and not actual stream capabilities, see
        // https://github.com/composer/composer/issues/11598
        Platform::put_env("NO_COLOR", "1").unwrap();

        // symfony/phpunit-bridge sets some default env vars which we do not need polluting the test env
        Platform::clear_env("COMPOSER").unwrap();
        Platform::clear_env("COMPOSER_VENDOR_DIR").unwrap();
        Platform::clear_env("COMPOSER_BIN_DIR").unwrap();
    });
}
