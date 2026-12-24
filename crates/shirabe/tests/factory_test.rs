//! ref: composer/tests/Composer/Test/FactoryTest.php sha1:97fe0ee7ff8e20b3842f1477ce37ea0ecb1f932b

use bstr::ByteSlice as _;
use shirabe::composer::PartialComposerHandle;
use shirabe::factory::{DisablePlugins, Factory};
use shirabe::io::{BufferIO, IOInterface, io_interface};
use shirabe::util::Platform;
use shirabe_php_shim::{
    PhpMixed, bformat, display_to_bytes, error_message, json_decode_assoc, path_to_bytes,
};
use shirabe_symfony_console::output::output_interface;

#[path = "common/bootstrap.rs"]
mod bootstrap;
#[path = "common/config_stub.rs"]
mod config_stub;
#[path = "common/io_mock.rs"]
#[allow(dead_code)] // io_mock exposes more helpers than this binary uses
mod io_mock;
#[path = "common/test_case.rs"]
mod test_case;
use config_stub::ConfigStubBuilder;
use io_mock::{Expectation, get_io_mock};
use test_case::init_temp_composer;

fn tear_down() {
    Platform::clear_env("COMPOSER").unwrap();
    Platform::clear_env("COMPOSER_AUTH").unwrap();
}

struct TearDown;

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down();
    }
}

#[test]
#[serial_test::serial]
fn test_default_values_are_as_expected() {
    let _tear_down = TearDown;

    let (io_mock, _io_guard) = get_io_mock(io_interface::DEBUG).unwrap();
    io_mock
        .expects(
            vec![Expectation::text(
                "<warning>You are running Shirabe with SSL/TLS protection disabled.</warning>",
            )],
            false,
        )
        .unwrap();

    let config = ConfigStubBuilder::new()
        .with("disable-tls", PhpMixed::Bool(true))
        .build_shared();

    let io: std::rc::Rc<dyn IOInterface> = io_mock;
    Factory::create_http_downloader(io, &config, shirabe::util::StreamContextOptions::new())
        .unwrap();
}

#[test]
#[serial_test::serial]
fn test_get_composer_json_path() {
    let _tear_down = TearDown;

    assert_eq!(
        bstr::BStr::new("./composer.json"),
        bstr::BStr::new(path_to_bytes(&Factory::get_composer_file().unwrap()))
    );
}

#[test]
#[serial_test::serial]
fn test_get_composer_json_path_fails_if_dir() {
    let _tear_down = TearDown;

    let dir = env!("CARGO_MANIFEST_DIR");
    Platform::put_env("COMPOSER", dir).unwrap();
    let err = Factory::get_composer_file().unwrap_err();
    assert_eq!(
        bformat!(
            "The COMPOSER environment variable is set to {dir} which is a directory, this variable should point to a composer.json or be left unset."
        ),
        error_message(&err)
    );
}

#[test]
#[serial_test::serial]
fn test_get_composer_json_path_from_env() {
    let _tear_down = TearDown;

    Platform::put_env("COMPOSER", " foo.json ").unwrap();
    assert_eq!(
        bstr::BStr::new("foo.json"),
        bstr::BStr::new(path_to_bytes(&Factory::get_composer_file().unwrap()))
    );
}

fn create_composer(io: std::rc::Rc<BufferIO>) -> PartialComposerHandle {
    Factory::default()
        .create_composer(io, None, DisablePlugins::All, None, false, false)
        .unwrap()
}

fn buffer_io() -> std::rc::Rc<BufferIO> {
    std::rc::Rc::new(BufferIO::new("", output_interface::VERBOSITY_NORMAL, None).unwrap())
}

#[test]
#[serial_test::serial]
fn test_home_cannot_be_set_by_composer_json() {
    let _tear_down = TearDown;

    let dir = init_temp_composer(
        Some(&serde_json::json!({ "config": { "home": "custom-home" } })),
        None,
        None,
        true,
    );
    let io = buffer_io();

    let composer = create_composer(io.clone());

    assert_eq!(
        PhpMixed::string(path_to_bytes(&dir.working_dir().join("composer-home"))),
        composer.get_config().get("home").unwrap()
    );
    assert!(
        io.get_output()
            .contains_str("Ignoring the \"home\" config set in ./composer.json")
    );
}

#[test]
#[serial_test::serial]
fn test_auth_json_only_applies_auth_config() {
    let _tear_down = TearDown;

    let http_basic = serde_json::json!({ "example.org": { "username": "foo", "password": "bar" } });
    let dir = init_temp_composer(
        None,
        Some(&serde_json::json!({
            "http-basic": http_basic.clone(),
            "gitlab-domains": ["gitlab.example.org"],
            "vendor-dir": "custom-vendor",
        })),
        None,
        true,
    );
    let io = buffer_io();

    let config = create_composer(io.clone()).get_config();

    assert_eq!(
        json_decode_assoc(display_to_bytes(&http_basic)).unwrap(),
        config.get("http-basic").unwrap()
    );
    assert!(
        config
            .get("gitlab-domains")
            .unwrap()
            .values()
            .contains(&&PhpMixed::string("gitlab.example.org"))
    );
    assert_eq!(
        PhpMixed::string(path_to_bytes(&dir.working_dir().join("vendor"))),
        config.get("vendor-dir").unwrap()
    );
    assert!(io.get_output().contains_str(bformat!(
        "Ignoring the \"vendor-dir\" config set in {}/auth.json",
        dir.working_dir()
    )));
}

#[test]
#[serial_test::serial]
fn test_composer_auth_env_only_applies_auth_config() {
    let _tear_down = TearDown;

    let dir = init_temp_composer(None, None, None, true);
    Platform::put_env(
        "COMPOSER_AUTH",
        display_to_bytes(
            serde_json::json!({ "bearer": { "example.org": "token" }, "vendor-dir": "custom-vendor" }),
        ),
    )
    .unwrap();
    let io = buffer_io();

    let config = create_composer(io.clone()).get_config();

    assert_eq!(
        json_decode_assoc(r#"{"example.org": "token"}"#).unwrap(),
        config.get("bearer").unwrap()
    );
    assert_eq!(
        PhpMixed::string(path_to_bytes(&dir.working_dir().join("vendor"))),
        config.get("vendor-dir").unwrap()
    );
    assert!(
        io.get_output()
            .contains_str("Ignoring the \"vendor-dir\" config set in COMPOSER_AUTH")
    );
}
