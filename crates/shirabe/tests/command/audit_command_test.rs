//! ref: composer/tests/Composer/Test/Command/AuditCommandTest.php sha1:472424da5e1e5aa704879be49d359d5226294eea

use crate::test_case::{
    RunOptions, TearDown, create_composer_lock, create_installed_json, get_application_tester,
    get_complete_package, get_package, init_temp_composer,
};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::advisory::Auditor;
use shirabe::package::{Link, PackageInterfaceHandle};
use shirabe::policy::list_policy_config;
use shirabe::util::Platform;
use shirabe_php_shim::{PhpMixed, error_message, trim, utf8_text};
use shirabe_semver::constraint::MatchAllConstraint;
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
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({"repositories": []})),
        None,
        None,
        true,
    );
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
fn test_error_audit_locked_with_no_locked_packages() {
    let composer_json = serde_json::json!({ "require": { "dummy/pkg": "1.0.0" } });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);
    create_composer_lock(&[], &[]);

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

    assert_eq!(
        Auditor::STATUS_FAILED,
        i64::from(app_tester.get_status_code())
    );
    assert!(
        trim(app_tester.get_display()).contains_str("run \"composer update\""),
        "unexpected display: {}",
        app_tester.get_display().display_lossy()
    );
}

#[test]
#[serial_test::serial]
fn test_successful_response_code_when_only_platform_packages_are_required() {
    let composer_json =
        serde_json::json!({ "require": { "php": "*" }, "require-dev": { "ext-json": "*" } });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);
    create_composer_lock(&[], &[]);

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

    assert_eq!(0, app_tester.get_status_code());
    assert_eq!(
        "No packages - skipping audit.",
        trim(app_tester.get_display())
    );
}

#[test]
#[serial_test::serial]
fn test_successful_response_code_when_only_platform_packages_are_installed() {
    let composer_json = serde_json::json!({ "require": { "php": "*", "ext-json": "*" } });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);
    create_installed_json(&[], &[], true);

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
}

#[test]
#[serial_test::serial]
fn test_no_dev_ignores_missing_dev_requires() {
    let composer_json =
        serde_json::json!({ "require": { "php": "*" }, "require-dev": { "dummy/pkg": "1.0.0" } });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);
    create_installed_json(&[], &[], true);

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
    assert_eq!(0, app_tester.get_status_code());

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
}

#[test]
#[serial_test::serial]
fn test_successful_response_code_when_requires_are_provided_by_root_package() {
    let composer_json = serde_json::json!({
        "require": { "acme/foo": "*", "acme/bar": "*" },
        "provide": { "acme/foo": "1.0.0" },
        "replace": { "acme/bar": "self.version" },
    });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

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
    let tear_down = init_temp_composer_with_filter_lists(&packages, serde_json::json!({}));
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

#[test]
#[serial_test::serial]
fn test_audit_does_nothing_when_policy_is_disabled_in_config() {
    let packages = serde_json::json!([
        { "name": "malicious/pkg", "version": "1.0.0" },
        { "name": "banned/pkg", "version": "1.0.0" },
    ]);
    let _tear_down = init_temp_composer_with_filter_lists(
        &packages,
        serde_json::json!({ "config": { "policy": false } }),
    );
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

    assert_eq!(
        "<warning>Dependency policies are disabled (via the \"policy\" config or COMPOSER_POLICY env var), so the audit does not check anything.</warning>",
        trim(app_tester.get_display())
    );
    assert_eq!(Auditor::STATUS_OK, i64::from(exit_code));
}

#[test]
#[serial_test::serial]
fn test_audit_does_nothing_when_policy_is_disabled_via_env() {
    let packages = serde_json::json!([
        { "name": "malicious/pkg", "version": "1.0.0" },
        { "name": "banned/pkg", "version": "1.0.0" },
    ]);
    let _tear_down = init_temp_composer_with_filter_lists(&packages, serde_json::json!({}));
    create_composer_lock_with_packages(&packages);

    Platform::put_env("COMPOSER_POLICY", "0").unwrap();
    let mut app_tester = get_application_tester();
    let result = app_tester.run(
        vec![
            (ParameterName::of("command"), InputValue::from("audit")),
            (ParameterName::of("--locked"), InputValue::from(true)),
            (ParameterName::of("--format"), InputValue::from("json")),
        ],
        RunOptions::default(),
    );
    Platform::clear_env("COMPOSER_POLICY").unwrap();
    let exit_code = result.unwrap();

    let display = app_tester.get_display();
    assert!(
        display.contains_str("Dependency policies are disabled"),
        "{display:?}"
    );
    assert!(!display.contains_str("\"advisories\""), "{display:?}");
    assert!(!display.contains_str("malicious/pkg"), "{display:?}");
    assert_eq!(Auditor::STATUS_OK, i64::from(exit_code));
}

fn run_audit(options: &[&'static BStr]) -> (i64, BString) {
    let mut app_tester = get_application_tester();
    let mut input = vec![(ParameterName::of("command"), InputValue::from("audit"))];
    input.extend(
        options
            .iter()
            .map(|option| (ParameterName::of(option), InputValue::from(true))),
    );
    let exit_code = app_tester.run(input, RunOptions::default()).unwrap();
    (i64::from(exit_code), app_tester.get_display())
}

#[test]
#[serial_test::serial]
fn test_audit_direct_skips_transitive_dependencies() {
    let packages = serde_json::json!([
        { "name": "safe/pkg", "version": "1.0.0" },
        { "name": "malicious/pkg", "version": "1.0.0" },
    ]);
    let tear_down = init_temp_composer_with_filter_lists(
        &packages,
        serde_json::json!({ "require": { "safe/pkg": "1.0.0" } }),
    );
    create_composer_lock_with_packages(&packages);

    for options in [
        &[BStr::new("--direct")][..],
        &[BStr::new("--direct"), BStr::new("--locked")],
    ] {
        let (exit_code, display) = run_audit(options);

        assert_eq!(Auditor::STATUS_OK, exit_code);
        assert!(!display.contains_str("malicious/pkg"), "{display:?}");
    }

    assert_eq!(
        Auditor::STATUS_FAILED,
        run_audit(&[BStr::new("--locked")]).0
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_audit_direct_includes_replacing_package() {
    let tear_down = init_temp_composer_with_filter_lists(
        &serde_json::json!([{ "name": "malicious/pkg", "version": "1.0.0" }]),
        serde_json::json!({ "require": { "replaced/pkg": "*" } }),
    );
    let package = get_package("malicious/pkg", "1.0.0");
    package.__set_replaces(IndexMap::from([(
        "replaced/pkg".into(),
        Link::new(
            "malicious/pkg".into(),
            "replaced/pkg".into(),
            MatchAllConstraint::new(None).into(),
            Some(Link::TYPE_REPLACE.to_owned()),
            Some("*".into()),
        ),
    )]));
    create_installed_json(&[package], &[], true);

    let (exit_code, display) = run_audit(&[BStr::new("--direct")]);

    assert_eq!(Auditor::STATUS_FAILED, exit_code);
    assert!(display.contains_str("malicious/pkg"), "{display:?}");

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_audit_direct_with_no_direct_packages_installed() {
    let composer_json = serde_json::json!({ "require": { "php": "*" } });
    let tear_down = init_temp_composer(Some(&composer_json), None, None, true);
    create_installed_json(&[get_package("dummy/pkg", "1.0.0")], &[], true);

    let (exit_code, display) = run_audit(&[BStr::new("--direct")]);

    assert_eq!(0, exit_code);
    assert_eq!("No direct dependencies - skipping audit.", trim(display));

    drop(tear_down);
}

/// `$packages` is a list of `{name, version}` objects.
fn init_temp_composer_with_filter_lists(
    packages: &serde_json::Value,
    extra_config: serde_json::Value,
) -> TearDown {
    let mut composer_json = serde_json::json!({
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
    composer_json
        .as_object_mut()
        .unwrap()
        .extend(extra_config.as_object().unwrap().clone());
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

#[test]
#[serial_test::serial]
fn test_abandoned_replacement_is_printed_literally() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({"repositories": []})),
        None,
        None,
        true,
    );
    let package = get_complete_package("vendor/pkg", "1.0.0");
    package.set_abandoned(PhpMixed::string(BString::from("<fg=foo>new/pkg</>")));
    let packages: Vec<PackageInterfaceHandle> = vec![package.into()];
    create_installed_json(&packages, &[], true);
    create_composer_lock(&packages, &[]);

    for format in ["plain", "table"] {
        let mut app_tester = get_application_tester();
        app_tester
            .run(
                vec![
                    (ParameterName::of("command"), InputValue::from("audit")),
                    (ParameterName::of("--locked"), InputValue::from(true)),
                    (ParameterName::of("--format"), InputValue::from(format)),
                    (ParameterName::of("--abandoned"), InputValue::from("report")),
                ],
                RunOptions::default(),
            )
            .unwrap();

        let display = app_tester.get_display();
        assert!(
            display.contains_str("<fg=foo>new/pkg</>"),
            "{format}: {display:?}"
        );
    }
}
