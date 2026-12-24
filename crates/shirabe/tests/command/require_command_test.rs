//! ref: composer/tests/Composer/Test/Command/RequireCommandTest.php sha1:57427b71ac9705510ff4176695d664c8d73038ca

use crate::test_case::{
    RunOptions, create_composer_lock, create_installed_json, get_application_tester, get_package,
    init_temp_composer,
};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::json::JsonFile;
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, PhpMixed, bformat, date_utc, error_message, time, trim,
    utf8_text,
};
use shirabe_symfony_console::input::{InputValue, ParameterName};

fn input(pairs: Vec<(&BStr, InputValue)>) -> Vec<(ParameterName, InputValue)> {
    pairs
        .into_iter()
        .map(|(k, v)| (ParameterName::of(k), v))
        .collect()
}

#[test]
#[serial_test::serial]
fn test_require_throws_if_none_matches() {
    let composer_json = serde_json::json!({
        "repositories": {
            "packages": {
                "type": "package",
                "package": [
                    { "name": "required/pkg", "version": "1.0.0", "require": { "ext-foobar": "^1" } },
                ],
            },
        },
    });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("require")),
                (BStr::new("--dry-run"), InputValue::from(true)),
                (BStr::new("--no-audit"), InputValue::from(true)),
                (
                    BStr::new("packages"),
                    InputValue::Array(vec!["required/pkg".into()]),
                ),
            ]),
            RunOptions::default(),
        )
        .expect_err("expected InvalidArgumentException for incompatible platform requirements");

    assert!(
        error_message(&err).contains_str(
            "Package required/pkg has requirements incompatible with your PHP version, PHP extensions and Composer version:"
        ) && error_message(&err)
            .contains_str("- required/pkg 1.0.0 requires ext-foobar ^1 but it is not present."),
        "got: {err}"
    );
}

#[test]
#[serial_test::serial]
fn test_require_reports_stability_when_only_prerelease_is_in_cooldown() {
    let time = date_utc("Y-m-d H:i:s", Some(time() - 3600));
    let composer_json = serde_json::json!({
        "repositories": {
            "packages": {
                "type": "package",
                "package": [
                    { "name": "required/pkg", "version": "1.0.0-beta1", "time": utf8_text(&time) },
                ],
            },
        },
        "config": { "policy": { "cooldown": { "period": "7 days" } } },
    });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("require")),
                (BStr::new("--dry-run"), InputValue::from(true)),
                (BStr::new("--no-audit"), InputValue::from(true)),
                (
                    BStr::new("packages"),
                    InputValue::Array(vec!["required/pkg".into()]),
                ),
            ]),
            RunOptions::default(),
        )
        .unwrap_err();

    let exception = err.catch::<InvalidArgumentException>().unwrap();
    assert!(
        exception.get_message().contains_str(
            "Could not find a version of package required/pkg matching your minimum-stability (stable)."
        ),
        "got: {err}"
    );
}

#[test]
#[serial_test::serial]
fn test_require_throws_on_unquoted_inline_alias() {
    let _tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("require")),
                (BStr::new("--dry-run"), InputValue::from(true)),
                (BStr::new("--no-audit"), InputValue::from(true)),
                (
                    BStr::new("packages"),
                    InputValue::Array(vec![
                        "required/pkg".into(),
                        "dev-main".into(),
                        "as".into(),
                        "1.2.x-dev".into(),
                    ]),
                ),
            ]),
            RunOptions::default(),
        )
        .expect_err("expected InvalidArgumentException");

    assert!(
        err.is_instanceof::<InvalidArgumentException>(),
        "got: {err}"
    );
    assert!(
        error_message(&err).contains_str(
            "Cannot use \"as\" as a separate argument. Quote the inline alias as one argument, e.g. \"vendor/package:dev-main as 1.2.x-dev\"."
        ),
        "got: {err}"
    );
}

#[test]
#[serial_test::serial]
fn test_require_warns_if_resolved_to_feature_branch() {
    let composer_json = serde_json::json!({
        "repositories": {
            "packages": {
                "type": "package",
                "package": [
                    { "name": "required/pkg", "version": "2.0.0", "require": { "common/dep": "^1" } },
                    { "name": "required/pkg", "version": "dev-foo-bar", "require": { "common/dep": "^2" } },
                    { "name": "common/dep", "version": "2.0.0" },
                ],
            },
        },
        "require": { "common/dep": "^2.0" },
        "minimum-stability": "dev",
        "prefer-stable": true,
    });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let mut app_tester = get_application_tester();
    app_tester.set_inputs(vec![BString::from("n")]);
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("require")),
                (BStr::new("--dry-run"), InputValue::from(true)),
                (BStr::new("--no-audit"), InputValue::from(true)),
                (
                    BStr::new("packages"),
                    InputValue::Array(vec!["required/pkg".into()]),
                ),
            ]),
            RunOptions {
                interactive: Some(true),
                ..RunOptions::default()
            },
        )
        .unwrap();

    assert_eq!(
        "./composer.json has been updated
Running shirabe update required/pkg
Loading composer repositories with package information
Updating dependencies
Lock file operations: 2 installs, 0 updates, 0 removals
  - Locking common/dep (2.0.0)
  - Locking required/pkg (dev-foo-bar)
Installing dependencies from lock file (including require-dev)
Package operations: 2 installs, 0 updates, 0 removals
  - Installing common/dep (2.0.0)
  - Installing required/pkg (dev-foo-bar)
Using version dev-foo-bar for required/pkg
<warning>Version dev-foo-bar looks like it may be a feature branch which is unlikely to keep working in the long run and may be in an unstable state</warning>
Are you sure you want to use this constraint (y) or would you rather abort (n) the whole operation [y,n]? \
\nInstallation failed, reverting ./composer.json to its original content.
",
        app_tester.get_display()
    );
}

/// ref: RequireCommandTest::provideRequire
fn provide_require() -> Vec<(
    &'static BStr,
    serde_json::Value,
    Vec<(&'static BStr, InputValue)>,
    &'static BStr,
)> {
    vec![
        (
            BStr::new("warn once for missing ext but a lower package matches"),
            serde_json::json!({
                "repositories": { "packages": { "type": "package", "package": [
                    { "name": "required/pkg", "version": "1.2.0", "require": { "ext-foobar": "^1" } },
                    { "name": "required/pkg", "version": "1.1.0", "require": { "ext-foobar": "^1" } },
                    { "name": "required/pkg", "version": "1.0.0" },
                ] } },
            }),
            vec![(BStr::new("packages"), InputValue::Array(vec!["required/pkg".into()]))],
            BStr::new("<warning>Cannot use required/pkg's latest version 1.2.0 as it requires ext-foobar ^1 which is missing from your platform.
./composer.json has been updated
Running shirabe update required/pkg
Loading composer repositories with package information
Updating dependencies
Lock file operations: 1 install, 0 updates, 0 removals
  - Locking required/pkg (1.0.0)
Installing dependencies from lock file (including require-dev)
Package operations: 1 install, 0 updates, 0 removals
  - Installing required/pkg (1.0.0)
Using version ^1.0 for required/pkg"),
        ),
        (
            BStr::new("warn multiple times when verbose"),
            serde_json::json!({
                "repositories": { "packages": { "type": "package", "package": [
                    { "name": "required/pkg", "version": "1.2.0", "require": { "ext-foobar": "^1" } },
                    { "name": "required/pkg", "version": "1.1.0", "require": { "ext-foobar": "^1" } },
                    { "name": "required/pkg", "version": "1.0.0" },
                ] } },
            }),
            vec![
                (BStr::new("packages"), InputValue::Array(vec!["required/pkg".into()])),
                (BStr::new("--no-install"), InputValue::from(true)),
                (BStr::new("-v"), InputValue::from(true)),
            ],
            BStr::new("<warning>Cannot use required/pkg's latest version 1.2.0 as it requires ext-foobar ^1 which is missing from your platform.
<warning>Cannot use required/pkg 1.1.0 as it requires ext-foobar ^1 which is missing from your platform.
./composer.json has been updated
Running shirabe update required/pkg
Loading composer repositories with package information
Updating dependencies
Dependency resolution completed in %d seconds
Analyzed %d packages to resolve dependencies
Analyzed %d rules to resolve dependencies
Lock file operations: 1 install, 0 updates, 0 removals
Installs: required/pkg:1.0.0
  - Locking required/pkg (1.0.0)
Using version ^1.0 for required/pkg"),
        ),
        (
            BStr::new("warn for not satisfied req which is satisfied by lower version"),
            serde_json::json!({
                "repositories": { "packages": { "type": "package", "package": [
                    { "name": "required/pkg", "version": "1.1.0", "require": { "php": "^20" } },
                    { "name": "required/pkg", "version": "1.0.0", "require": { "php": ">=7" } },
                ] } },
            }),
            vec![
                (BStr::new("packages"), InputValue::Array(vec!["required/pkg".into()])),
                (BStr::new("--no-install"), InputValue::from(true)),
            ],
            BStr::new("<warning>Cannot use required/pkg's latest version 1.1.0 as it requires php ^20 which is not satisfied by your platform.
./composer.json has been updated
Running shirabe update required/pkg
Loading composer repositories with package information
Updating dependencies
Lock file operations: 1 install, 0 updates, 0 removals
  - Locking required/pkg (1.0.0)
Using version ^1.0 for required/pkg"),
        ),
        (
            BStr::new("version selection happens early even if not completely accurate if no update is requested"),
            serde_json::json!({
                "repositories": { "packages": { "type": "package", "package": [
                    { "name": "required/pkg", "version": "1.1.0", "require": { "php": "^20" } },
                    { "name": "required/pkg", "version": "1.0.0", "require": { "php": ">=7" } },
                ] } },
            }),
            vec![
                (BStr::new("packages"), InputValue::Array(vec!["required/pkg".into()])),
                (BStr::new("--no-update"), InputValue::from(true)),
            ],
            BStr::new("<warning>Cannot use required/pkg's latest version 1.1.0 as it requires php ^20 which is not satisfied by your platform.
Using version ^1.0 for required/pkg
./composer.json has been updated"),
        ),
        (
            BStr::new("pick best matching version when not provided"),
            serde_json::json!({
                "repositories": { "packages": { "type": "package", "package": [
                    { "name": "existing/dep", "version": "1.1.0", "require": { "required/pkg": "^1" } },
                    { "name": "required/pkg", "version": "2.0.0" },
                    { "name": "required/pkg", "version": "1.1.0" },
                    { "name": "required/pkg", "version": "1.0.0" },
                ] } },
                "require": { "existing/dep": "^1" },
            }),
            vec![
                (BStr::new("packages"), InputValue::Array(vec!["required/pkg".into()])),
                (BStr::new("--no-install"), InputValue::from(true)),
            ],
            BStr::new("./composer.json has been updated
Running shirabe update required/pkg
Loading composer repositories with package information
Updating dependencies
Lock file operations: 2 installs, 0 updates, 0 removals
  - Locking existing/dep (1.1.0)
  - Locking required/pkg (1.1.0)
Using version ^1.1 for required/pkg"),
        ),
        (
            BStr::new("use exact constraint with --fixed"),
            serde_json::json!({
                "type": "project",
                "repositories": { "packages": { "type": "package", "package": [
                    { "name": "required/pkg", "version": "1.1.0" },
                ] } },
            }),
            vec![
                (BStr::new("packages"), InputValue::Array(vec!["required/pkg".into()])),
                (BStr::new("--no-install"), InputValue::from(true)),
                (BStr::new("--fixed"), InputValue::from(true)),
            ],
            BStr::new("./composer.json has been updated
Running shirabe update required/pkg
Loading composer repositories with package information
Updating dependencies
Lock file operations: 1 install, 0 updates, 0 removals
  - Locking required/pkg (1.1.0)
Using version 1.1.0 for required/pkg"),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_require() {
    for (label, composer_json, command, expected) in provide_require() {
        let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

        let mut app_tester = get_application_tester();
        let mut args = vec![
            (BStr::new("command"), InputValue::from("require")),
            (BStr::new("--dry-run"), InputValue::from(true)),
            (BStr::new("--no-audit"), InputValue::from(true)),
        ];
        args.extend(command);
        app_tester.run(input(args), RunOptions::default()).unwrap();

        let display = app_tester.get_display();
        let display = trim(&display);
        if expected.contains_str("%d") {
            // The PHP test builds a regex by quoting the expected and replacing %d with [0-9.]+.
            // Compare line-by-line, treating "%d" as a numeric wildcard.
            let trimmed_expected = trim(expected);
            let exp_lines: Vec<&[u8]> = trimmed_expected.split_str("\n").collect();
            let got_lines: Vec<&[u8]> = display.split_str("\n").collect();
            assert_eq!(
                exp_lines.len(),
                got_lines.len(),
                "case: {label}\n--- expected ---\n{expected}\n--- got ---\n{}",
                display.display_lossy(),
                label = label.display_lossy(),
                expected = expected.display_lossy()
            );
            for (exp, got) in exp_lines.iter().zip(got_lines.iter()) {
                if exp.contains_str("%d") {
                    let prefix = &exp[..exp.find("%d").unwrap()];
                    assert!(
                        got.starts_with(prefix),
                        "case: {label}\nexpected line prefix {:?}, got {:?}",
                        prefix.as_bstr(),
                        got.as_bstr(),
                        label = label.display_lossy()
                    );
                } else {
                    assert_eq!(
                        exp.as_bstr(),
                        got.as_bstr(),
                        "case: {label}",
                        label = label.display_lossy()
                    );
                }
            }
        } else {
            assert_eq!(
                trim(expected),
                display,
                "case: {label}",
                label = label.display_lossy()
            );
        }
    }
}

/// ref: RequireCommandTest::provideRequireKeepsEmptyRemoveKey
fn provide_require_keeps_empty_remove_key() -> Vec<(&'static BStr, bool)> {
    vec![
        (BStr::new("require"), false),
        (BStr::new("require --dev"), true),
    ]
}

#[test]
#[serial_test::serial]
fn test_require_keeps_empty_remove_key() {
    for (label, is_dev) in provide_require_keeps_empty_remove_key() {
        let require_key = if is_dev { "require-dev" } else { "require" };
        let remove_key = if is_dev { "require" } else { "require-dev" };

        let tear_down = init_temp_composer(
            Some(&serde_json::json!({
                "repositories": { "packages": { "type": "package", "package": [
                    { "name": "required/pkg", "version": "1.0.0" },
                ] } },
                remove_key: {},
            })),
            None,
            None,
            true,
        );
        let composer_json = tear_down.working_dir().join("composer.json");

        let mut app_tester = get_application_tester();
        app_tester
            .run(
                input(vec![
                    (BStr::new("command"), InputValue::from("require")),
                    (BStr::new("--no-audit"), InputValue::from(true)),
                    (BStr::new("--no-install"), InputValue::from(true)),
                    (BStr::new("--dev"), InputValue::from(is_dev)),
                    (
                        BStr::new("packages"),
                        InputValue::Array(vec!["required/pkg".into()]),
                    ),
                ]),
                RunOptions::default(),
            )
            .unwrap();

        let contents = std::fs::read(&composer_json).unwrap();
        assert!(
            contents.contains_str(bformat!("\"{remove_key}\": {{}}")),
            "case: {label}\ngot: {}",
            contents.as_bstr().display_lossy(),
            label = label.display_lossy()
        );
        let content = JsonFile::new(composer_json, None, None)
            .unwrap()
            .read()
            .unwrap();
        assert_eq!(
            Some(&PhpMixed::Array(IndexMap::from([(
                "required/pkg".into(),
                PhpMixed::string("^1.0"),
            )]))),
            content.get(require_key),
            "case: {label}",
            label = label.display_lossy()
        );
    }
}

// TODO(mock): lowers pcre.backtrack_limit to make the JsonManipulator regexes fail. The port of
// JsonManipulator does not use PCRE, so nothing can make it fail on this input.
#[test]
#[ignore = "requires JsonManipulator to fail by lowering pcre.backtrack_limit"]
fn test_update_file_fallback_matches_manipulator() {
    todo!()
}

/// ref: RequireCommandTest::provideInconsistentRequireKeys
fn provide_inconsistent_require_keys() -> Vec<(bool, bool, &'static BStr)> {
    vec![
        (
            true,
            false,
            BStr::new(
                "<warning>required/pkg is currently present in the require key and you ran the command with the --dev flag, which will move it to the require-dev key.</warning>",
            ),
        ),
        (
            false,
            false,
            BStr::new(
                "<warning>required/pkg is currently present in the require-dev key and you ran the command without the --dev flag, which will move it to the require key.</warning>",
            ),
        ),
        (
            true,
            true,
            BStr::new(
                "<warning>required/pkg is currently present in the require key and you ran the command with the --dev flag, which will move it to the require-dev key.</warning>",
            ),
        ),
        (
            false,
            true,
            BStr::new(
                "<warning>required/pkg is currently present in the require-dev key and you ran the command without the --dev flag, which will move it to the require key.</warning>",
            ),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_inconsistent_require_keys() {
    for (is_dev, is_interactive, expected_warning) in provide_inconsistent_require_keys() {
        let current_key = if is_dev { "require" } else { "require-dev" };
        let other_key = if is_dev { "require-dev" } else { "require" };

        let composer_json = serde_json::json!({
            "repositories": { "packages": { "type": "package", "package": [
                { "name": "required/pkg", "version": "1.0.0" },
            ] } },
            current_key: { "required/pkg": "^1.0" },
        });
        let tear_down = init_temp_composer(Some(&composer_json), None, None, true);
        let dir = tear_down.working_dir();

        let package = get_package("required/pkg", "1.0.0");
        if is_dev {
            create_composer_lock(&[], std::slice::from_ref(&package));
            create_installed_json(&[], std::slice::from_ref(&package), true);
        } else {
            create_composer_lock(std::slice::from_ref(&package), &[]);
            create_installed_json(std::slice::from_ref(&package), &[], false);
        }

        let mut app_tester = get_application_tester();
        let mut command = vec![
            (BStr::new("command"), InputValue::from("require")),
            (BStr::new("--no-audit"), InputValue::from(true)),
            (BStr::new("--dev"), InputValue::from(is_dev)),
            (BStr::new("--no-install"), InputValue::from(true)),
            (
                BStr::new("packages"),
                InputValue::Array(vec!["required/pkg".into()]),
            ),
        ];
        if is_interactive {
            app_tester.set_inputs(vec![BString::from("yes")]);
        } else {
            command.push((BStr::new("--no-interaction"), InputValue::from(true)));
        }

        app_tester
            .run(input(command), RunOptions::default())
            .unwrap();

        assert!(
            app_tester.get_display().contains_str(expected_warning),
            "case is_dev={is_dev} is_interactive={is_interactive}\ngot: {}",
            app_tester.get_display().display_lossy()
        );

        let composer_content = JsonFile::new(dir.join("composer.json"), None, None).unwrap();
        let content = composer_content.read().unwrap();
        let content: serde_json::Value =
            serde_json::from_slice(&JsonFile::encode(&content).unwrap()).unwrap();
        assert!(
            content.get(other_key).is_some(),
            "expected key {other_key} present"
        );
        assert!(
            content.get(current_key).is_none(),
            "expected key {current_key} absent"
        );
    }
}
