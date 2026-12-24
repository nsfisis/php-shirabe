//! ref: composer/tests/Composer/Test/Command/CheckPlatformReqsCommandTest.php sha1:514ac85f22500c100bc669504e03490be9741366

use crate::test_case::{
    RunOptions, create_composer_lock, create_installed_json, get_application_tester,
    get_complete_package, init_temp_composer,
};
use bstr::{BStr, ByteSlice as _};
use shirabe::package::PackageInterfaceHandle;
use shirabe_php_shim::{error_message, trim};
use shirabe_symfony_console::input::{InputValue, ParameterName};

/// ref: CheckPlatformReqsCommandTest::testPlatformReqsAreSatisfied (data provider rolled into one body).
fn run_platform_reqs_are_satisfied_case(
    composer_json: serde_json::Value,
    command: &[(&BStr, InputValue)],
    expected: &BStr,
    lock: bool,
) {
    let tear_down = init_temp_composer(Some(&composer_json), None, None, false);

    let packages: Vec<PackageInterfaceHandle> =
        vec![get_complete_package("ext-foobar", "2.3.4").into()];
    let dev_packages: Vec<PackageInterfaceHandle> =
        vec![get_complete_package("ext-barbaz", "2.3.4.5").into()];

    create_installed_json(&packages, &dev_packages, true);

    if lock {
        create_composer_lock(&packages, &dev_packages);
    }

    let mut input: Vec<(ParameterName, InputValue)> = vec![(
        ParameterName::of("command"),
        InputValue::from("check-platform-reqs"),
    )];
    for (k, v) in command {
        input.push((ParameterName::of(k), v.clone()));
    }

    let mut app_tester = get_application_tester();
    let status_code = app_tester.run(input, RunOptions::default()).unwrap();

    // assertCommandIsSuccessful
    assert_eq!(
        0,
        status_code,
        "{}",
        app_tester.get_display().display_lossy()
    );
    assert_eq!(trim(expected), trim(app_tester.get_display()));

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_platform_reqs_are_satisfied() {
    // 'Disables checking of require-dev packages requirements.'
    run_platform_reqs_are_satisfied_case(
        serde_json::json!({
            "require": { "ext-foobar": "^2.0" },
            "require-dev": { "ext-barbaz": "~4.0" },
        }),
        &[(BStr::new("--no-dev"), InputValue::from(true))],
        BStr::new(
            "Checking non-dev platform requirements for packages in the vendor dir
ext-foobar 2.3.4   success",
        ),
        true,
    );

    // 'Checks requirements only from the lock file, not from installed packages.'
    run_platform_reqs_are_satisfied_case(
        serde_json::json!({
            "require": { "ext-foobar": "^2.3" },
            "require-dev": { "ext-barbaz": "~2.0" },
        }),
        &[(BStr::new("--lock"), InputValue::from(true))],
        BStr::new(
            "Checking platform requirements using the lock file\next-barbaz 2.3.4.5   success \next-foobar 2.3.4     success",
        ),
        true,
    );
}

#[test]
#[serial_test::serial]
fn test_exception_thrown_if_no_lockfile_found() {
    let tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, false);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            vec![(
                ParameterName::of("command"),
                InputValue::from("check-platform-reqs"),
            )],
            RunOptions::default(),
        )
        .expect_err("expected LogicException for missing lockfile");
    assert!(
        error_message(&err).contains_str("No lockfile found. Unable to read locked packages"),
        "got: {}",
        err
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_package_data_is_escaped_and_sanitized() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": { "ext-foobar": "^0.3 || dev-\x1B[31m<fg=foo>x" },
        })),
        None,
        None,
        true,
    );

    let packages: Vec<PackageInterfaceHandle> =
        vec![get_complete_package("ext-foobar", "2.3.4").into()];
    create_installed_json(&packages, &[], true);
    create_composer_lock(&packages, &[]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![(
                ParameterName::of("command"),
                InputValue::from("check-platform-reqs"),
            )],
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(1, app_tester.get_status_code());
    let output = app_tester.get_display();
    assert!(!output.contains(&0x1B), "{output:?}");
    assert!(
        output.contains_str("requires ext-foobar (^0.3 || dev-<fg=foo>x)"),
        "{output:?}"
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_failed_platform_requirement() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": { "ext-foobar": "^0.3" },
            "require-dev": { "ext-barbaz": "^2.3" },
        })),
        None,
        None,
        false,
    );

    let packages: Vec<PackageInterfaceHandle> =
        vec![get_complete_package("ext-foobar", "2.3.4").into()];
    let dev_packages: Vec<PackageInterfaceHandle> =
        vec![get_complete_package("ext-barbaz", "2.3.4.5").into()];

    create_installed_json(&packages, &dev_packages, true);

    create_composer_lock(&packages, &dev_packages);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("check-platform-reqs"),
                ),
                (ParameterName::of("--format"), InputValue::from("json")),
            ],
            RunOptions::default(),
        )
        .unwrap();

    let expected = r#"Checking platform requirements for packages in the vendor dir
[
    {
        "name": "ext-barbaz",
        "version": "2.3.4.5",
        "status": "success",
        "failed_requirement": null,
        "provider": null
    },
    {
        "name": "ext-foobar",
        "version": "2.3.4",
        "status": "failed",
        "failed_requirement": {
            "source": "__root__",
            "type": "requires",
            "target": "ext-foobar",
            "constraint": "^0.3"
        },
        "provider": null
    }
]"#;

    assert_eq!(trim(expected), trim(app_tester.get_display()));

    drop(tear_down);
}
