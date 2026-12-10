//! ref: composer/tests/Composer/Test/Command/AuditCommandTest.php sha1:97d4777ec72ecba8e5fc89f1e4c5ee5f3ec6a509

use crate::test_case::{
    RunOptions, TearDown, create_composer_lock, create_installed_json, get_application_tester,
    get_package, init_temp_composer,
};
use bstr::ByteSlice as _;
use shirabe::advisory::Auditor;
use shirabe::package::PackageInterfaceHandle;
use shirabe::policy::list_policy_config;
use shirabe_php_shim::{error_message, trim, utf8_text};
use shirabe_symfony_console::input::{InputValue, ParameterName};

#[test]
#[serial_test::serial]
fn test_successful_response_code_when_no_packages_are_required() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![(ParameterName::of("command"), InputValue::from("audit"))],
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(0, app_tester.get_status_code());
    assert_eq!(
        "No packages - skipping audit.",
        trim(app_tester.get_display())
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_error_auditing_lock_file_when_it_is_missing() {
    let tear_down = init_temp_composer(None, None, None, true);
    let packages: Vec<PackageInterfaceHandle> = vec![get_package("dummy/pkg", "1.0.0")];
    create_installed_json(&packages, &[], true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            vec![
                (ParameterName::of("command"), InputValue::from("audit")),
                (ParameterName::of("--locked"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .expect_err("expected UnexpectedValueException");
    assert!(
        error_message(&err).contains_str(
            "Valid composer.json and composer.lock files are required to run this command with --locked"
        ),
        "unexpected error: {err}"
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_audit_package_with_no_security_vulnerabilities() {
    let tear_down = init_temp_composer(None, None, None, true);
    let packages: Vec<PackageInterfaceHandle> = vec![get_package("dummy/pkg", "1.0.0")];
    create_installed_json(&packages, &[], true);
    create_composer_lock(&packages, &[]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![
                (ParameterName::of("command"), InputValue::from("audit")),
                (ParameterName::of("--locked"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();

    assert!(
        trim(app_tester.get_display()).contains_str("No security vulnerability advisories found."),
        "unexpected display: {}",
        app_tester.get_display().display_lossy()
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_error_audit_with_no_installed_packages() {
    let composer_json = serde_json::json!({ "require": { "dummy/pkg": "1.0.0" } });
    let tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![(ParameterName::of("command"), InputValue::from("audit"))],
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(
        Auditor::STATUS_FAILED,
        i64::from(app_tester.get_status_code())
    );
    assert!(
        trim(app_tester.get_display()).contains_str(
            "No installed packages found. Please run \"composer install\" before running \"audit\""
        ),
        "unexpected display: {}",
        app_tester.get_display().display_lossy()
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_audit_package_with_no_dev_option_passed() {
    let tear_down = init_temp_composer(None, None, None, true);
    let dev_package: Vec<PackageInterfaceHandle> = vec![get_package("dummy/pkg", "1.0.0")];
    create_installed_json(&[], &dev_package, true);
    create_composer_lock(&[], &dev_package);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![
                (ParameterName::of("command"), InputValue::from("audit")),
                (ParameterName::of("--no-dev"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();

    assert!(
        trim(app_tester.get_display()).contains_str("No packages - skipping audit."),
        "unexpected display: {}",
        app_tester.get_display().display_lossy()
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_audit_with_malware_and_custom_list_both_fail() {
    let packages = serde_json::json!([
        { "name": "safe/pkg", "version": "1.0.0" },
        { "name": "malicious/pkg", "version": "1.0.0" },
        { "name": "banned/pkg", "version": "1.0.0" },
    ]);
    let tear_down = init_temp_composer_with_filter_lists(&packages);
    create_composer_lock_with_packages(&packages);

    let mut app_tester = get_application_tester();
    let exit_code = app_tester
        .run(
            vec![
                (ParameterName::of("command"), InputValue::from("audit")),
                (ParameterName::of("--locked"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();

    let display = app_tester.get_display();
    assert!(
        display.contains_str("Found 2 packages matching filters"),
        "unexpected display: {}",
        display.display_lossy()
    );
    assert!(
        display.contains_str("malicious/pkg"),
        "unexpected display: {}",
        display.display_lossy()
    );
    assert!(
        display.contains_str("banned/pkg"),
        "unexpected display: {}",
        display.display_lossy()
    );

    assert_eq!(Auditor::STATUS_FAILED, i64::from(exit_code));

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_audit_with_custom_list_audit_report_does_not_fail() {
    let packages = serde_json::json!([
        { "name": "safe/pkg", "version": "1.0.0" },
        { "name": "banned/pkg", "version": "1.0.0" },
    ]);
    let composer_json = serde_json::json!({
        "repositories": {
            "packages": {
                "type": "package",
                "package": packages,
                "filter": {
                    "company-banned": [
                        { "package": "banned/pkg", "constraint": "*", "reason": "company policy" },
                    ],
                },
            },
        },
        "config": {
            "policy": {
                "company-banned": { "audit": utf8_text(list_policy_config::AUDIT_REPORT).unwrap() },
            },
        },
    });
    let tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    create_composer_lock_with_packages(&packages);

    let mut app_tester = get_application_tester();
    let exit_code = app_tester
        .run(
            vec![
                (ParameterName::of("command"), InputValue::from("audit")),
                (ParameterName::of("--locked"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();

    let display = app_tester.get_display();
    assert!(
        display.contains_str("Found 1 package matching filters"),
        "unexpected display: {}",
        display.display_lossy()
    );
    assert!(
        display.contains_str("banned/pkg"),
        "unexpected display: {}",
        display.display_lossy()
    );
    assert_eq!(Auditor::STATUS_OK, i64::from(exit_code));

    drop(tear_down);
}

/// `$packages` is a list of `{name, version}` objects.
fn init_temp_composer_with_filter_lists(packages: &serde_json::Value) -> TearDown {
    let composer_json = serde_json::json!({
        "repositories": {
            "packages": {
                "type": "package",
                "package": packages,
                "filter": {
                    "malware": [
                        { "package": "malicious/pkg", "constraint": "*", "reason": "malware sample" },
                    ],
                    "company-banned": [
                        { "package": "banned/pkg", "constraint": "*", "reason": "company policy" },
                    ],
                },
            },
        },
        "config": {
            "policy": {
                "company-banned": true,
            },
        },
    });
    init_temp_composer(Some(&composer_json), None, None, true)
}

/// `$packages` is a list of `{name, version}` objects.
fn create_composer_lock_with_packages(packages: &serde_json::Value) {
    let packages: Vec<PackageInterfaceHandle> = packages
        .as_array()
        .unwrap()
        .iter()
        .map(|package| {
            get_package(
                package["name"].as_str().unwrap(),
                package["version"].as_str().unwrap(),
            )
        })
        .collect();

    create_installed_json(&packages, &[], true);
    create_composer_lock(&packages, &[]);
}
