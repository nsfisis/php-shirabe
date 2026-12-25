//! ref: composer/tests/Composer/Test/Command/ReinstallCommandTest.php sha1:ce63460b443092cb34015164797e09602ac6347f

use crate::test_case::{
    RunOptions, create_composer_lock, create_installed_json, get_application_tester, get_package,
    init_temp_composer,
};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::exception::SecurityException;
use shirabe::util::Platform;
use shirabe_php_shim::{Catch as _, error_message, trim};
use shirabe_symfony_console::input::{InputValue, ParameterName};

fn input(pairs: Vec<(&BStr, InputValue)>) -> Vec<(ParameterName, InputValue)> {
    pairs
        .into_iter()
        .map(|(k, v)| (ParameterName::of(k), v))
        .collect()
}

/// ref: ReinstallCommandTest::tearDown
struct ClearEnv;

impl Drop for ClearEnv {
    fn drop(&mut self) {
        Platform::clear_env("COMPOSER_TEST_PRE_AUTOLOAD_DUMP").unwrap();
        Platform::clear_env("COMPOSER_TEST_POST_AUTOLOAD_DUMP").unwrap();
        Platform::clear_env("COMPOSER_DEV_MODE").unwrap();
    }
}

/// ref: ReinstallCommandTest::caseProvider
fn cases() -> Vec<(
    &'static BStr,
    Vec<(&'static BStr, InputValue)>,
    &'static BStr,
)> {
    vec![
        (
            BStr::new("reinstall a package by name"),
            vec![(
                BStr::new("packages"),
                InputValue::Array(vec!["root/req".into(), "root/anotherreq*".into()]),
            )],
            BStr::new(
                "- Removing root/req (1.0.0)
  - Removing root/anotherreq2 (1.0.0)
  - Removing root/anotherreq (1.0.0)
  - Installing root/anotherreq (1.0.0)
  - Installing root/anotherreq2 (1.0.0)
  - Installing root/req (1.0.0)",
            ),
        ),
        (
            BStr::new("reinstall packages by type"),
            vec![(
                BStr::new("--type"),
                InputValue::Array(vec!["metapackage".into()]),
            )],
            BStr::new(
                "- Removing root/req (1.0.0)
  - Removing root/lala (1.0.0)
  - Removing root/anotherreq2 (1.0.0)
  - Removing root/anotherreq (1.0.0)
  - Installing root/anotherreq (1.0.0)
  - Installing root/anotherreq2 (1.0.0)
  - Installing root/lala (1.0.0)
  - Installing root/req (1.0.0)",
            ),
        ),
        (
            BStr::new("reinstall a package that is not installed"),
            vec![(
                BStr::new("packages"),
                InputValue::Array(vec!["root/unknownreq".into()]),
            )],
            BStr::new(
                r#"<warning>Pattern "root/unknownreq" does not match any currently installed packages.</warning>
<warning>Found no packages to reinstall, aborting.</warning>"#,
            ),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_reinstall_command() {
    for (label, options, expected) in cases() {
        let composer_json = serde_json::json!({
            "require": { "root/req": "1.*" },
            "require-dev": {
                "root/anotherreq": "2.*",
                "root/anotherreq2": "2.*",
                "root/lala": "2.*",
            },
        });
        let _clear_env = ClearEnv;
        let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

        let root_req_package = get_package("root/req", "1.0.0");
        let another_req_package = get_package("root/anotherreq", "1.0.0");
        let another_req_package2 = get_package("root/anotherreq2", "1.0.0");
        let another_req_package3 = get_package("root/lala", "1.0.0");
        root_req_package.__set_type(BString::from("metapackage"));
        another_req_package.__set_type(BString::from("metapackage"));
        another_req_package2.__set_type(BString::from("metapackage"));
        another_req_package3.__set_type(BString::from("metapackage"));

        let dev = [
            another_req_package.clone(),
            another_req_package2.clone(),
            another_req_package3.clone(),
        ];
        create_composer_lock(std::slice::from_ref(&root_req_package), &dev);
        create_installed_json(std::slice::from_ref(&root_req_package), &dev, true);

        let mut app_tester = get_application_tester();
        let mut args = vec![
            (BStr::new("command"), InputValue::from("reinstall")),
            (BStr::new("--no-progress"), InputValue::from(true)),
            (BStr::new("--no-plugins"), InputValue::from(true)),
        ];
        args.extend(options);
        app_tester.run(input(args), RunOptions::default()).unwrap();

        assert_eq!(
            expected,
            trim(app_tester.get_display()),
            "case: {label}",
            label = label.display_lossy()
        );
    }
}

#[test]
#[serial_test::serial]
fn test_reinstall_aborts_on_invalid_installed_package_name() {
    let _clear_env = ClearEnv;
    let _tear_down = init_temp_composer(None, None, None, true);

    let package = get_package("root/../../evil", "1.0.0");
    package.__set_type(BString::from("metapackage"));
    create_installed_json(&[package], &[], true);

    let e = get_application_tester()
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("reinstall")),
                (BStr::new("--no-progress"), InputValue::from(true)),
                (BStr::new("--no-plugins"), InputValue::from(true)),
                (
                    BStr::new("packages"),
                    InputValue::Array(vec!["root/*".into()]),
                ),
            ]),
            RunOptions::default(),
        )
        .expect_err("expected SecurityException");

    assert!(e.is_instanceof::<SecurityException>(), "{e:?}");
    assert!(error_message(&e).contains_str("root/../../evil is invalid"));
}

/// ref: ReinstallCommandTest::autoloadDumpEventsProvider
fn autoload_dump_events_provider() -> Vec<(
    &'static BStr,
    Vec<(&'static BStr, InputValue)>,
    &'static BStr,
)> {
    vec![
        (
            BStr::new("scripts run around the autoloader dump"),
            vec![],
            BStr::new(
                "- Removing root/req (1.0.0)
  - Installing root/req (1.0.0)
> @putenv COMPOSER_TEST_PRE_AUTOLOAD_DUMP=1
> @putenv COMPOSER_TEST_POST_AUTOLOAD_DUMP=1",
            ),
        ),
        (
            BStr::new("scripts do not run with --no-scripts"),
            vec![(BStr::new("--no-scripts"), InputValue::from(true))],
            BStr::new(
                "- Removing root/req (1.0.0)
  - Installing root/req (1.0.0)",
            ),
        ),
        (
            BStr::new("scripts do not run with --no-autoloader"),
            vec![(BStr::new("--no-autoloader"), InputValue::from(true))],
            BStr::new(
                "- Removing root/req (1.0.0)
  - Installing root/req (1.0.0)",
            ),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_reinstall_dispatches_autoload_dump_events() {
    for (label, options, expected) in autoload_dump_events_provider() {
        let _clear_env = ClearEnv;
        let _tear_down = init_temp_composer(
            Some(&serde_json::json!({
                "require": { "root/req": "1.*" },
                "scripts": {
                    "pre-autoload-dump": "@putenv COMPOSER_TEST_PRE_AUTOLOAD_DUMP=1",
                    "post-autoload-dump": "@putenv COMPOSER_TEST_POST_AUTOLOAD_DUMP=1",
                },
            })),
            None,
            None,
            true,
        );

        let package = get_package("root/req", "1.0.0");
        package.__set_type(BString::from("metapackage"));

        create_composer_lock(std::slice::from_ref(&package), &[]);
        create_installed_json(std::slice::from_ref(&package), &[], true);

        let mut app_tester = get_application_tester();
        let mut args = vec![
            (BStr::new("command"), InputValue::from("reinstall")),
            (BStr::new("--no-progress"), InputValue::from(true)),
            (BStr::new("--no-plugins"), InputValue::from(true)),
            (
                BStr::new("packages"),
                InputValue::Array(vec!["root/req".into()]),
            ),
        ];
        args.extend(options);
        let status_code = app_tester.run(input(args), RunOptions::default()).unwrap();

        assert_eq!(0, status_code, "{label:?}: assertCommandIsSuccessful");
        assert_eq!(expected, trim(app_tester.get_display()), "{label:?}");
    }
}
