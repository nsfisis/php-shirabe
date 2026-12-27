//! ref: composer/tests/Composer/Test/Command/ShowCommandTest.php sha1:9e31cde81c854c5d37ce3a334d77507eacaecb30

use crate::bootstrap::bootstrap;
use crate::test_case::{
    RunOptions, TearDown, get_application_tester, get_complete_package, get_package,
    get_version_constraint, init_temp_composer,
};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::package::version::VersionParser;
use shirabe::package::{Link, PackageInterfaceHandle};
use shirabe::repository::PlatformRepository;
use shirabe::util::Platform;
use shirabe_php_shim::{
    PhpMixed, STR_PAD_RIGHT, ToPhpString, bformat, date_local, date_time_immutable_now,
    error_message, implode, path_to_bytes, php_regex, preg_is_match, realpath, rtrim, str_pad,
    trim, utf8_text,
};

/// Build a `Vec<(ParameterName, InputValue)>` command input from `(key, value)` pairs.
fn input(pairs: Vec<(&BStr, InputValue)>) -> Vec<(ParameterName, InputValue)> {
    pairs
        .into_iter()
        .map(|(k, v)| (ParameterName::of(k), v))
        .collect()
}

/// ref: ShowCommandTest::testShow composer.json fixture.
fn show_composer_json(requires: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "name": "root/pkg",
        "version": "1.2.3",
        "repositories": {
            "packages": {
                "type": "package",
                "package": [
                    {"name": "vendor/package", "description": "generic description", "version": "v1.0.0"},

                    {"name": "outdated/major", "description": "outdated/major v1.0.0 description", "version": "v1.0.0"},
                    {"name": "outdated/major", "description": "outdated/major v1.0.1 description", "version": "v1.0.1"},
                    {"name": "outdated/major", "description": "outdated/major v1.1.0 description", "version": "v1.1.0"},
                    {"name": "outdated/major", "description": "outdated/major v1.1.1 description", "version": "v1.1.1"},
                    {"name": "outdated/major", "description": "outdated/major v2.0.0 description", "version": "v2.0.0"},

                    {"name": "outdated/minor", "description": "outdated/minor v1.0.0 description", "version": "1.0.0"},
                    {"name": "outdated/minor", "description": "outdated/minor v1.0.1 description", "version": "1.0.1"},
                    {"name": "outdated/minor", "description": "outdated/minor v1.1.0 description", "version": "1.1.0"},
                    {"name": "outdated/minor", "description": "outdated/minor v1.1.1 description", "version": "1.1.1"},

                    {"name": "outdated/patch", "description": "outdated/patch v1.0.0 description", "version": "1.0.0"},
                    {"name": "outdated/patch", "description": "outdated/patch v1.0.1 description", "version": "1.0.1"},
                ],
            },
        },
        "require": requires,
    })
}

/// ref: ShowCommandTest::testShow (one data-provider case).
fn run_show_case(
    command: Vec<(ParameterName, InputValue)>,
    expected: &BStr,
    requires: serde_json::Value,
) {
    let _tear_down = init_temp_composer(Some(&show_composer_json(requires)), None, None, true);

    let pkg = get_complete_package("vendor/package", "v1.0.0");
    pkg.set_description(BString::from("description of installed package"));
    let major = get_complete_package("outdated/major", "v1.0.0");
    major.set_release_date(Some(date_time_immutable_now()));
    let minor = get_complete_package("outdated/minor", "1.0.0");
    minor.set_release_date(Some(
        date_time_immutable_now() - chrono::Duration::days(365 * 2),
    ));
    let patch = get_complete_package("outdated/patch", "1.0.0");
    patch.set_release_date(Some(date_time_immutable_now() - chrono::Duration::weeks(2)));

    let packages: Vec<PackageInterfaceHandle> =
        vec![pkg.into(), major.into(), minor.into(), patch.into()];
    create_installed_json(&packages, &[], true);

    let locked = get_complete_package("vendor/locked", "3.0.0");
    locked.set_description(BString::from("description of locked package"));
    create_composer_lock(&[locked.into()], &[]);

    let mut app_tester = get_application_tester();
    app_tester.run(command, RunOptions::default()).unwrap();
    assert_eq!(trim(expected), trim(app_tester.get_display()));
}

use crate::test_case::{create_composer_lock, create_installed_json};
use shirabe_symfony_console::input::{InputValue, ParameterName};

#[test]
#[serial_test::serial]
fn test_show_licensed_package_as_json() {
    let _tear_down = init_temp_composer(None, None, None, true);
    let package = get_complete_package("vendor/package", "1.0.0");
    package.set_license(vec!["MIT".into()]);
    create_installed_json(&[package.into()], &[], true);
    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("package"), InputValue::from("vendor/package")),
                (BStr::new("--format"), InputValue::from("json")),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(0, status_code, "assertCommandIsSuccessful");
    let json: serde_json::Value = serde_json::from_slice(&trim(app_tester.get_display())).unwrap();
    assert_eq!(
        serde_json::json!([
            {"name": "MIT License", "osi": "MIT", "url": "https://spdx.org/licenses/MIT.html#licenseText"},
        ]),
        json["licenses"]
    );
}

#[test]
#[serial_test::serial]
fn test_show_default_shows_installed_with_version_and_description() {
    run_show_case(
        input(vec![(BStr::new("command"), InputValue::from("show"))]),
        BStr::new(
            "outdated/major 1.0.0
outdated/minor 1.0.0
outdated/patch 1.0.0
vendor/package 1.0.0 description of installed package",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_with_installed_and_self() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("show")),
            (BStr::new("--installed"), InputValue::from(true)),
            (BStr::new("--self"), InputValue::from(true)),
        ]),
        BStr::new(
            "outdated/major 1.0.0
outdated/minor 1.0.0
outdated/patch 1.0.0
root/pkg       1.2.3
vendor/package 1.0.0 description of installed package",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_with_locked_and_self() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("show")),
            (BStr::new("--locked"), InputValue::from(true)),
            (BStr::new("--self"), InputValue::from(true)),
        ]),
        BStr::new(
            "root/pkg      1.2.3
vendor/locked 3.0.0 description of locked package",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_with_available() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("show")),
            (BStr::new("-a"), InputValue::from(true)),
        ]),
        BStr::new(
            "outdated/major outdated/major v2.0.0 description
outdated/minor outdated/minor v1.1.1 description
outdated/patch outdated/patch v1.0.1 description
vendor/package generic description",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_with_direct_shows_nothing_if_no_deps() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("show")),
            (BStr::new("--direct"), InputValue::from(true)),
        ]),
        BStr::new(""),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_with_direct_shows_only_root_deps() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("show")),
            (BStr::new("--direct"), InputValue::from(true)),
        ]),
        BStr::new("outdated/major 1.0.0"),
        serde_json::json!({"outdated/major": "*"}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_outdated_deps() {
    run_show_case(
        input(vec![(BStr::new("command"), InputValue::from("outdated"))]),
        BStr::new(
            "Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
outdated/major 1.0.0 ~ 2.0.0
outdated/minor 1.0.0 <highlight>! 1.1.1</highlight>
outdated/patch 1.0.0 <highlight>! 1.0.1</highlight>",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_outdated_deps_sorting_by_age() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("outdated")),
            (BStr::new("--sort-by-age"), InputValue::from(true)),
        ]),
        BStr::new(
            "Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
outdated/minor 1.0.0 <highlight>! 1.1.1</highlight> 2 years old
outdated/patch 1.0.0 <highlight>! 1.0.1</highlight> 2 weeks old
outdated/major 1.0.0 ~ 2.0.0 from today",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_outdated_deps_with_direct_only_show_direct_deps_with_updated() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("outdated")),
            (BStr::new("--direct"), InputValue::from(true)),
        ]),
        BStr::new(
            "Legend:
! patch or minor release available - update recommended
~ major release available - update possible
outdated/major 1.0.0 ~ 2.0.0",
        ),
        serde_json::json!({
            "vendor/package": "*",
            "outdated/major": "*",
        }),
    );
}

#[test]
#[serial_test::serial]
fn test_show_outdated_deps_with_direct_show_msg_if_all_up_to_date() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("outdated")),
            (BStr::new("--direct"), InputValue::from(true)),
        ]),
        BStr::new("All your direct dependencies are up to date"),
        serde_json::json!({"vendor/package": "*"}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_outdated_deps_with_major_only() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("outdated")),
            (BStr::new("--major-only"), InputValue::from(true)),
        ]),
        BStr::new(
            "Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
outdated/major 1.0.0 ~ 2.0.0",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_outdated_deps_with_minor_only() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("outdated")),
            (BStr::new("--minor-only"), InputValue::from(true)),
        ]),
        BStr::new(
            "Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
outdated/minor 1.0.0 <highlight>! 1.1.1</highlight>

Transitive dependencies not required in composer.json:
outdated/major 1.0.0 <highlight>! 1.1.1</highlight>
outdated/patch 1.0.0 <highlight>! 1.0.1</highlight>",
        ),
        serde_json::json!({"outdated/minor": "*"}),
    );
}

#[test]
#[serial_test::serial]
fn test_show_outdated_deps_with_patch_only() {
    run_show_case(
        input(vec![
            (BStr::new("command"), InputValue::from("outdated")),
            (BStr::new("--patch-only"), InputValue::from(true)),
        ]),
        BStr::new(
            "Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
outdated/major 1.0.0 <highlight>! 1.0.1</highlight>
outdated/minor 1.0.0 <highlight>! 1.0.1</highlight>
outdated/patch 1.0.0 <highlight>! 1.0.1</highlight>",
        ),
        serde_json::json!({}),
    );
}

#[test]
#[serial_test::serial]
fn test_outdated_filters_according_to_platform_reqs_and_warns() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        {"name": "vendor/package", "description": "generic description", "version": "1.0.0"},
                        {"name": "vendor/package", "description": "generic description", "version": "1.1.0", "require": {"ext-missing": "3"}},
                        {"name": "vendor/package", "description": "generic description", "version": "1.2.0", "require": {"ext-missing": "3"}},
                        {"name": "vendor/package", "description": "generic description", "version": "1.3.0", "require": {"ext-missing": "3"}},
                    ],
                },
            },
        })),
        None,
        None,
        true,
    );

    create_installed_json(&[get_package("vendor/package", "1.1.0")], &[], true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![(BStr::new("command"), InputValue::from("outdated"))]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "<warning>Cannot use vendor/package 1.1.0 as it requires ext-missing 3 which is missing from your platform.
Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
vendor/package 1.1.0 ~ 1.0.0",
        trim(app_tester.get_display())
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("outdated")),
                (BStr::new("--verbose"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "<warning>Cannot use vendor/package's latest version 1.3.0 as it requires ext-missing 3 which is missing from your platform.
<warning>Cannot use vendor/package 1.2.0 as it requires ext-missing 3 which is missing from your platform.
<warning>Cannot use vendor/package 1.1.0 as it requires ext-missing 3 which is missing from your platform.
Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
vendor/package 1.1.0 ~ 1.0.0",
        trim(app_tester.get_display())
    );
}

#[test]
#[serial_test::serial]
fn test_outdated_filters_according_to_platform_reqs_without_warning_for_higher_versions() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        {"name": "vendor/package", "description": "generic description", "version": "1.0.0"},
                        {"name": "vendor/package", "description": "generic description", "version": "1.1.0"},
                        {"name": "vendor/package", "description": "generic description", "version": "1.2.0"},
                        {"name": "vendor/package", "description": "generic description", "version": "1.3.0", "require": {"php": "^99"}},
                    ],
                },
            },
        })),
        None,
        None,
        true,
    );

    create_installed_json(&[get_package("vendor/package", "1.1.0")], &[], true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![(BStr::new("command"), InputValue::from("outdated"))]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
vendor/package 1.1.0 <highlight>! 1.2.0</highlight>",
        trim(app_tester.get_display())
    );
}

fn run_command(pairs: Vec<(&BStr, InputValue)>) -> (i32, BString) {
    let mut app_tester = get_application_tester();
    let exit_code = app_tester.run(input(pairs), RunOptions::default()).unwrap();
    (exit_code, app_tester.get_display())
}

#[test]
#[serial_test::serial]
fn test_outdated_strict_ignores_packages_without_an_installable_version() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        {"name": "vendor/needs-ext", "version": "1.0.0", "require": {"ext-missing": "*"}},
                    ],
                },
            },
            "require": {"vendor/needs-ext": "^1.0"},
        })),
        None,
        None,
        true,
    );

    create_installed_json(&[get_package("vendor/needs-ext", "1.0.0")], &[], true);

    let (exit_code, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("outdated")),
        (BStr::new("--strict"), InputValue::from(true)),
    ]);
    assert_eq!(0, exit_code);
    assert_eq!(
        "<warning>Cannot use vendor/needs-ext's latest version 1.0.0 as it requires ext-missing * which is missing from your platform.

Direct dependencies required in composer.json:
Everything up to date

Transitive dependencies not required in composer.json:
Everything up to date",
        trim(display)
    );

    let (exit_code, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("outdated")),
        (BStr::new("--all"), InputValue::from(true)),
        (BStr::new("--strict"), InputValue::from(true)),
    ]);
    assert_eq!(0, exit_code);
    assert!(
        display.contains_str("vendor/needs-ext 1.0.0 = 1.0.0"),
        "{display:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_outdated_strict_fails_for_packages_missing_from_all_repositories() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [],
            "require": {"vendor/removed": "^1.0"},
        })),
        None,
        None,
        true,
    );

    create_installed_json(&[get_package("vendor/removed", "1.0.0")], &[], true);

    let (exit_code, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("outdated")),
        (BStr::new("--strict"), InputValue::from(true)),
    ]);
    assert_eq!(1, exit_code);
    assert!(
        display.contains_str("vendor/removed 1.0.0 = [none matched]"),
        "{display:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_outdated_strict_fails_for_an_outdated_package_next_to_one_without_an_installable_version() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        {"name": "vendor/needs-ext", "version": "1.0.0", "require": {"ext-missing": "*"}},
                        {"name": "vendor/outdated", "version": "1.0.0"},
                        {"name": "vendor/outdated", "version": "1.1.0"},
                    ],
                },
            },
            "require": {"vendor/needs-ext": "^1.0", "vendor/outdated": "^1.0"},
        })),
        None,
        None,
        true,
    );

    create_installed_json(
        &[
            get_package("vendor/needs-ext", "1.0.0"),
            get_package("vendor/outdated", "1.0.0"),
        ],
        &[],
        true,
    );

    let (exit_code, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("outdated")),
        (BStr::new("--strict"), InputValue::from(true)),
    ]);
    assert_eq!(1, exit_code);
    assert_eq!(
        "<warning>Cannot use vendor/needs-ext's latest version 1.0.0 as it requires ext-missing * which is missing from your platform.
Legend:
! patch or minor release available - update recommended
~ major release available - update possible

Direct dependencies required in composer.json:
vendor/outdated 1.0.0 <highlight>! 1.1.0</highlight>

Transitive dependencies not required in composer.json:
Everything up to date",
        trim(display)
    );
}

#[test]
#[serial_test::serial]
fn test_show_direct_with_name_does_not_show_transient_dependencies() {
    // NOTE: PHP also wires `direct/dependent` -> `vendor/package` via configureLinks, which has no
    // public handle API. It is omitted: vendor/package is installed but not a direct root dependency
    // either way, so the same InvalidArgumentException is thrown.
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [],
            "require": {
                "direct/dependent": "*",
            },
        })),
        None,
        None,
        false,
    );

    create_installed_json(
        &[
            get_package("direct/dependent", "1.0.0"),
            get_package("vendor/package", "1.0.0"),
        ],
        &[],
        true,
    );

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--direct"), InputValue::from(true)),
                (BStr::new("package"), InputValue::from("vendor/package")),
            ]),
            RunOptions::default(),
        )
        .expect_err("expected an InvalidArgumentException");
    assert!(
        error_message(&err).contains_str(
            "Package \"vendor/package\" is installed but not a direct dependent of the root package."
        ),
        "unexpected error: {}",
        err
    );
}

#[test]
#[serial_test::serial]
fn test_show_direct_with_name_only_shows_direct_dependents() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [],
            "require": {
                "direct/dependent": "*",
            },
            "require-dev": {
                "direct/dependent2": "*",
            },
        })),
        None,
        None,
        false,
    );

    create_installed_json(
        &[
            get_package("direct/dependent", "1.0.0"),
            get_package("direct/dependent2", "1.0.0"),
        ],
        &[],
        true,
    );

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--direct"), InputValue::from(true)),
                (BStr::new("package"), InputValue::from("direct/dependent")),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);
    assert!(
        app_tester
            .get_display()
            .contains_str("name     : direct/dependent\n")
    );

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--direct"), InputValue::from(true)),
                (BStr::new("package"), InputValue::from("direct/dependent2")),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);
    assert!(
        app_tester
            .get_display()
            .contains_str("name     : direct/dependent2\n")
    );
}

/// ref: ShowCommandTest's `foreach (Regex::matchAll('{^(\w+)}m', $output)->matches as $m) {
/// self::assertTrue(PlatformRepository::isPlatformPackage((string) $m[1])); }`.
///
/// `MatchAllResult::$matches` is keyed by capture group (0 = whole match, 1 = group 1), and since
/// this pattern's single group spans the whole match, both keys hold the identical per-line list.
/// The PHP loop therefore iterates that outer (group-indexed) array twice, each time reading index
/// `[1]` of it — i.e. it only ever asserts on the *second* matched line, not on every line. Ported
/// verbatim, quirk included.
fn assert_all_platform_packages(output: &[u8]) {
    let re = regex::bytes::Regex::new(r"(?m)^(\w+)").unwrap();
    let matches: Vec<&bstr::BStr> = re
        .captures_iter(output)
        .map(|caps| caps.get(1).unwrap().as_bytes().as_bstr())
        .collect();
    if let Some(m) = matches.get(1) {
        assert!(
            PlatformRepository::is_platform_package(m),
            "{} is not a platform package",
            m.display_lossy()
        );
    }
}

#[test]
#[serial_test::serial]
fn test_show_platform_only_shows_platform_packages() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        {"name": "vendor/package", "description": "generic description", "version": "1.0.0"},
                    ],
                },
            },
        })),
        None,
        None,
        true,
    );

    create_installed_json(&[get_package("vendor/package", "1.0.0")], &[], true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("-p"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    let output = app_tester.get_display();
    assert_all_platform_packages(&trim(&output));
}

#[test]
#[serial_test::serial]
fn test_show_platform_works_without_composer_json() {
    let _tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, true);
    let _ = std::fs::remove_file("./composer.json");
    let _ = std::fs::remove_file("./auth.json");

    // listing packages
    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("-p"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    let output = app_tester.get_display();
    assert_all_platform_packages(&trim(&output));

    // getting a single package
    let status_code = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("-p"), InputValue::from(true)),
                (BStr::new("package"), InputValue::from("php")),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let status_code = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("-p"), InputValue::from(true)),
                (BStr::new("-f"), InputValue::from("json")),
                (BStr::new("package"), InputValue::from("php")),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);
}

#[test]
#[serial_test::serial]
fn test_outdated_with_zero_major() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        {"name": "zerozero/major", "description": "generic description", "version": "0.0.1"},
                        {"name": "zerozero/major", "description": "generic description", "version": "0.0.2"},
                        {"name": "zero/major", "description": "generic description", "version": "0.1.0"},
                        {"name": "zero/major", "description": "generic description", "version": "0.2.0"},
                        {"name": "zero/minor", "description": "generic description", "version": "0.1.0"},
                        {"name": "zero/minor", "description": "generic description", "version": "0.1.2"},
                        {"name": "zero/patch", "description": "generic description", "version": "0.1.2"},
                        {"name": "zero/patch", "description": "generic description", "version": "0.1.2.1"},
                    ],
                },
            },
            "require": {
                "zerozero/major": "^0.0.1",
                "zero/major": "^0.1",
                "zero/minor": "^0.1",
                "zero/patch": "^0.1",
            },
        })),
        None,
        None,
        true,
    );

    create_installed_json(
        &[
            get_package("zerozero/major", "0.0.1"),
            get_package("zero/major", "0.1.0"),
            get_package("zero/minor", "0.1.0"),
            get_package("zero/patch", "0.1.2"),
        ],
        &[],
        true,
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("outdated")),
                (BStr::new("--direct"), InputValue::from(true)),
                (BStr::new("--patch-only"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "Legend:
! patch or minor release available - update recommended
~ major release available - update possible
zero/patch 0.1.2 <highlight>! 0.1.2.1</highlight>",
        trim(app_tester.get_display())
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("outdated")),
                (BStr::new("--direct"), InputValue::from(true)),
                (BStr::new("--minor-only"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "Legend:
! patch or minor release available - update recommended
~ major release available - update possible
zero/minor 0.1.0 <highlight>! 0.1.2  </highlight>
zero/patch 0.1.2 <highlight>! 0.1.2.1</highlight>",
        trim(app_tester.get_display())
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("outdated")),
                (BStr::new("--direct"), InputValue::from(true)),
                (BStr::new("--major-only"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "Legend:
! patch or minor release available - update recommended
~ major release available - update possible
zero/major     0.1.0 ~ 0.2.0
zerozero/major 0.0.1 ~ 0.0.2",
        trim(app_tester.get_display())
    );
}

#[test]
#[serial_test::serial]
fn test_show_all_shows_all_sections() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        {"name": "vendor/available", "description": "generic description", "version": "1.0.0"},
                    ],
                },
            },
        })),
        None,
        None,
        true,
    );

    let pkg = get_complete_package("vendor/installed", "2.0.0");
    pkg.set_description(BString::from("description of installed package"));
    create_installed_json(&[pkg.into()], &[], true);

    let locked = get_complete_package("vendor/locked", "3.0.0");
    locked.set_description(BString::from("description of locked package"));
    create_composer_lock(&[locked.into()], &[]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--all"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    let output = app_tester.get_display();
    let output = trim(&output);
    let re = regex::bytes::Regex::new(r"platform:(\n  .*)+").unwrap();
    let output = bstr::BString::from(re.replace(&output, &b"platform: wiped"[..]).into_owned());

    assert_eq!(
        "platform: wiped

locked:
  vendor/locked 3.0.0 description of locked package

available:
  vendor/available generic description

installed:
  vendor/installed 2.0.0 description of installed package",
        output
    );
}

#[test]
#[serial_test::serial]
fn test_locked_requires_valid_lock_file() {
    let _tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--locked"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .expect_err("expected an exception");
    assert!(
        error_message(&err).contains_str(
            "A valid composer.json and composer.lock files is required to run this command with --locked"
        ),
        "unexpected error: {}",
        err
    );
}

#[test]
#[serial_test::serial]
fn test_locked_shows_all_locked() {
    let _tear_down = init_temp_composer(None, None, None, true);

    let pkg = get_complete_package("vendor/locked", "3.0.0");
    pkg.set_description(BString::from("description of locked package"));
    create_composer_lock(&[pkg.clone().into()], &[]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--locked"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "vendor/locked 3.0.0 description of locked package",
        trim(app_tester.get_display())
    );

    let pkg2 = get_complete_package("vendor/locked2", "2.0.0");
    pkg2.set_description(BString::from("description of locked2 package"));
    create_composer_lock(&[pkg.into(), pkg2.into()], &[]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--locked"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "vendor/locked  3.0.0 description of locked package
vendor/locked2 2.0.0 description of locked2 package",
        trim(app_tester.get_display())
    );
}

/// PHP's `getcwd()`.
fn cwd() -> BString {
    BString::from(path_to_bytes(&std::env::current_dir().unwrap()))
}

/// Runs `show` with the given options, asserts that it succeeds and returns its output.
fn show(options: Vec<(&BStr, InputValue)>) -> BString {
    let mut pairs = vec![(BStr::new("command"), InputValue::from("show"))];
    pairs.extend(options);
    let (exit_code, display) = run_command(pairs);
    assert_eq!(0, exit_code);
    display
}

#[test]
#[serial_test::serial]
fn test_locked_path_of_package_which_is_not_installed() {
    let _tear_down = init_temp_composer(None, None, None, true);
    create_composer_lock(&[get_package("vendor/locked", "3.0.0")], &[]);

    let locked = || (BStr::new("--locked"), InputValue::from(true));
    let path = || (BStr::new("--path"), InputValue::from(true));
    let json = || (BStr::new("--format"), InputValue::from("json"));
    let package = || (BStr::new("package"), InputValue::from("vendor/locked"));

    assert_eq!("vendor/locked null", trim(show(vec![locked(), path()])));

    let display = show(vec![locked(), path(), json()]);
    let decoded: serde_json::Value = serde_json::from_slice(&display).unwrap();
    assert_eq!(
        serde_json::json!([{
            "name": "vendor/locked",
            "direct-dependency": false,
            "homepage": null,
            "source": null,
            "path": null,
            "abandoned": false,
        }]),
        decoded["locked"]
    );

    assert_eq!(
        "vendor/locked null",
        trim(show(vec![locked(), path(), package()]))
    );

    let display = show(vec![locked(), package()]);
    assert!(display.contains_str("\npath     : null\n"), "{display:?}");

    let display = show(vec![locked(), package(), json()]);
    let decoded: serde_json::Value = serde_json::from_slice(&display).unwrap();
    assert_eq!(Some(&serde_json::Value::Null), decoded.get("path"));
}

#[test]
#[serial_test::serial]
fn test_invalid_option_combinations() {
    let combos: Vec<Vec<(&BStr, InputValue)>> = vec![
        vec![
            (BStr::new("--direct"), InputValue::from(true)),
            (BStr::new("--all"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--direct"), InputValue::from(true)),
            (BStr::new("--available"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--direct"), InputValue::from(true)),
            (BStr::new("--platform"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--tree"), InputValue::from(true)),
            (BStr::new("--all"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--tree"), InputValue::from(true)),
            (BStr::new("--available"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--tree"), InputValue::from(true)),
            (BStr::new("--latest"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--tree"), InputValue::from(true)),
            (BStr::new("--path"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--patch-only"), InputValue::from(true)),
            (BStr::new("--minor-only"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--patch-only"), InputValue::from(true)),
            (BStr::new("--major-only"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--minor-only"), InputValue::from(true)),
            (BStr::new("--major-only"), InputValue::from(true)),
        ],
        vec![
            (BStr::new("--minor-only"), InputValue::from(true)),
            (BStr::new("--major-only"), InputValue::from(true)),
            (BStr::new("--patch-only"), InputValue::from(true)),
        ],
        vec![(BStr::new("--format"), InputValue::from("test"))],
    ];

    for combo in combos {
        let mut pairs = vec![(BStr::new("command"), InputValue::from("show"))];
        pairs.extend(combo.clone());
        let mut app_tester = get_application_tester();
        let status_code = app_tester.run(input(pairs), RunOptions::default()).unwrap();
        assert_eq!(1, status_code, "combo {:?}", combo);
    }
}

#[test]
#[serial_test::serial]
fn test_ignored_option_combinations() {
    let _tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--installed"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert!(
        app_tester
            .get_display()
            .contains_str("You are using the deprecated option \"installed\".")
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (
                    BStr::new("--ignore"),
                    InputValue::Array(vec!["vendor/package".into()]),
                ),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert!(
        app_tester
            .get_display()
            .contains_str("You are using the option \"ignore\"")
    );
}

#[test]
#[serial_test::serial]
fn test_self_and_name_only() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({"name": "vendor/package", "version": "1.2.3"})),
        None,
        None,
        true,
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--self"), InputValue::from(true)),
                (BStr::new("--name-only"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!("vendor/package", trim(app_tester.get_display()));
}

#[test]
#[serial_test::serial]
fn test_self_and_package_combination() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({"name": "vendor/package"})),
        None,
        None,
        true,
    );

    let mut app_tester = get_application_tester();
    let result = app_tester.run(
        input(vec![
            (BStr::new("command"), InputValue::from("show")),
            (BStr::new("--self"), InputValue::from(true)),
            (BStr::new("package"), InputValue::from("vendor/package")),
        ]),
        RunOptions::default(),
    );
    assert!(
        result.is_err(),
        "expected an InvalidArgumentException, got {:?}",
        result
    );
}

#[test]
#[serial_test::serial]
fn test_self() {
    let today = date_local("Y-m-d", None);
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "name": "vendor/package",
            "version": "1.2.3",
            "time": utf8_text(&today).unwrap(),
        })),
        None,
        None,
        true,
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--self"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    let expected: Vec<(&BStr, BString)> = vec![
        (BStr::new("name"), BString::from("vendor/package")),
        (BStr::new("descrip."), BString::from("")),
        (BStr::new("keywords"), BString::from("")),
        (BStr::new("versions"), BString::from("* 1.2.3")),
        (BStr::new("released"), bformat!("{today}, today").to_owned()),
        (BStr::new("type"), BString::from("library")),
        (BStr::new("homepage"), BString::from("")),
        (BStr::new("source"), BString::from("[]  ")),
        (BStr::new("dist"), BString::from("[]  ")),
        (BStr::new("path"), cwd()),
        (BStr::new("names"), BString::from("vendor/package")),
    ];
    let lines: Vec<BString> = expected
        .iter()
        .map(|(k, v)| bformat!("{} : {v}", str_pad(k, 8, " ", STR_PAD_RIGHT)))
        .collect();
    let expected_string = bformat!("{}\n", implode("\n", &lines));

    assert_eq!(expected_string, app_tester.get_display());
}

#[test]
#[serial_test::serial]
fn test_self_path_is_working_dir() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({"name": "vendor/package", "version": "1.2.3"})),
        None,
        None,
        true,
    );
    create_composer_lock(&[get_package("vendor/locked", "3.0.0")], &[]);
    let cwd = cwd();

    let (_, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("--self"), InputValue::from(true)),
        (BStr::new("--path"), InputValue::from(true)),
    ]);
    assert_eq!(bformat!("vendor/package {cwd}"), trim(display));

    let (_, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("--self"), InputValue::from(true)),
        (BStr::new("--format"), InputValue::from("json")),
    ]);
    let decoded: serde_json::Value = serde_json::from_slice(&display).unwrap();
    assert_eq!(utf8_text(&cwd), decoded["path"].as_str());

    let (_, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("--locked"), InputValue::from(true)),
        (BStr::new("--self"), InputValue::from(true)),
        (BStr::new("--path"), InputValue::from(true)),
    ]);
    assert_eq!(
        bformat!("vendor/locked null\nvendor/package {cwd}"),
        trim(display)
    );
}

#[test]
#[serial_test::serial]
fn test_self_path_follows_composer_env() {
    struct ClearComposerEnv;

    impl Drop for ClearComposerEnv {
        fn drop(&mut self) {
            Platform::clear_env("COMPOSER").unwrap();
        }
    }

    let _tear_down = init_temp_composer(None, None, None, true);
    std::fs::create_dir("sub").unwrap();
    std::fs::write("sub/composer.json", r#"{"name": "vendor/sub"}"#).unwrap();
    let expected = realpath("sub").unwrap();

    // The first bootstrap of the process clears COMPOSER, so it has to come before the override.
    bootstrap();
    Platform::put_env("COMPOSER", "sub/composer.json").unwrap();
    let _clear_env = ClearComposerEnv;
    let (_, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("--self"), InputValue::from(true)),
        (BStr::new("--path"), InputValue::from(true)),
    ]);
    assert_eq!(bformat!("vendor/sub {expected}"), trim(display));
}

#[test]
#[serial_test::serial]
fn test_not_installed_error() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": {"vendor/package": "1.0.0"},
            "require-dev": {"vendor/package-dev": "1.0.0"},
        })),
        None,
        None,
        true,
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![(BStr::new("command"), InputValue::from("show"))]),
            RunOptions::default(),
        )
        .unwrap();
    assert!(
        trim(app_tester.get_display())
            .contains_str("No dependencies installed. Try running shirabe install or update."),
        "Should show error message when no dependencies are installed"
    );
}

#[test]
#[serial_test::serial]
fn test_no_dev_option() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": {"vendor/package": "1.0.0"},
            "require-dev": {"vendor/package-dev": "1.0.0"},
        })),
        None,
        None,
        true,
    );
    create_installed_json(
        &[
            get_package("vendor/package", "1.0.0"),
            get_package("vendor/package-dev", "1.0.0"),
        ],
        &[],
        true,
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--no-dev"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!("vendor/package 1.0.0", trim(app_tester.get_display()));
}

#[test]
#[serial_test::serial]
fn test_package_filter() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": {
                "vendor/package": "1.0.0",
                "vendor/other-package": "1.0.0",
                "company/package": "1.0.0",
                "company/other-package": "1.0.0",
            },
        })),
        None,
        None,
        true,
    );
    create_installed_json(
        &[
            get_package("vendor/package", "1.0.0"),
            get_package("vendor/other-package", "1.0.0"),
            get_package("company/package", "1.0.0"),
            get_package("company/other-package", "1.0.0"),
        ],
        &[],
        true,
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("package"), InputValue::from("vendor/package")),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    let output = app_tester.get_display();
    let output = trim(&output);
    assert!(output.contains_str("vendor/package"));
    assert!(!output.contains_str("vendor/other-package"));
    assert!(!output.contains_str("company/package"));
    assert!(!output.contains_str("company/other-package"));

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("package"), InputValue::from("company/*")),
                (BStr::new("--name-only"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    let output = app_tester.get_display();
    let output = trim(&output);
    assert!(!output.contains_str("vendor/package"));
    assert!(!output.contains_str("vendor/other-package"));
    assert!(output.contains_str("company/package"));
    assert!(output.contains_str("company/other-package"));
}

/// ref: ShowCommandTest::testNotExistingPackage (one data-provider case).
fn run_not_existing_package_case(
    package: &BStr,
    options: Vec<(&BStr, InputValue)>,
    expected: &BStr,
) {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [],
            "require": {"vendor/package": "1.0.0"},
        })),
        None,
        None,
        true,
    );
    let pkg = get_package("vendor/package", "1.0.0");
    create_installed_json(std::slice::from_ref(&pkg), &[], true);
    create_composer_lock(&[pkg], &[]);

    let mut pairs = vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("package"), InputValue::from(package)),
    ];
    pairs.extend(options);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(input(pairs), RunOptions::default())
        .expect_err("expected an exception");
    assert!(
        error_message(&err).contains_str(expected),
        "expected message starting with {:?}, got: {}",
        expected,
        err
    );
}

#[test]
#[serial_test::serial]
fn test_not_existing_package_with_no_options() {
    run_not_existing_package_case(
        BStr::new("not/existing"),
        vec![],
        BStr::new(
            "Package \"not/existing\" not found, try using --available (-a) to show all available packages.",
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_not_existing_package_with_all_option() {
    run_not_existing_package_case(
        BStr::new("not/existing"),
        vec![(BStr::new("--all"), InputValue::from(true))],
        BStr::new("Package \"not/existing\" not found."),
    );
}

#[test]
#[serial_test::serial]
fn test_not_existing_package_with_locked_option() {
    run_not_existing_package_case(
        BStr::new("not/existing"),
        vec![(BStr::new("--locked"), InputValue::from(true))],
        BStr::new(
            "Package \"not/existing\" not found in lock file, try using --available (-a) to show all available packages.",
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_not_existing_platform_with_platform_option() {
    run_not_existing_package_case(
        BStr::new("ext-nonexisting"),
        vec![(BStr::new("--platform"), InputValue::from(true))],
        BStr::new(
            "Package \"ext-nonexisting\" not found, try using --available (-a) to show all available packages.",
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_not_existing_platform_without_platform_option() {
    run_not_existing_package_case(
        BStr::new("ext-nonexisting"),
        vec![],
        BStr::new(
            "Package \"ext-nonexisting\" not found, try using --platform (-p) to show platform packages, try using --available (-a) to show all available packages.",
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_not_existing_package_with_working_dir() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [],
            "require": {"vendor/package": "1.0.0"},
        })),
        None,
        None,
        true,
    );
    let dir = tear_down.working_dir();
    create_installed_json(&[get_package("vendor/package", "1.0.0")], &[], true);

    let expected = bformat!(
        "Package \"not/existing\" not found in {dir}/composer.json, try using --available (-a) to show all available packages."
    );

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("package"), InputValue::from("not/existing")),
                (
                    BStr::new("--working-dir"),
                    InputValue::from(dir.to_php_string().as_bstr()),
                ),
            ]),
            RunOptions::default(),
        )
        .expect_err("expected an exception");
    assert!(
        error_message(&err).contains_str(&expected),
        "expected message starting with {:?}, got: {}",
        expected,
        err
    );

    drop(tear_down);
}

/// ref: ShowCommandTest::testSpecificPackageAndTree (one data-provider case).
fn run_specific_package_and_tree_case(
    packages: Vec<PackageInterfaceHandle>,
    options: Vec<(&BStr, InputValue)>,
    expected: &BStr,
) {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": {"vendor/package": "1.0.0"},
        })),
        None,
        None,
        true,
    );

    create_installed_json(&packages, &[], true);

    let mut pairs = vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("package"), InputValue::from("vendor/package")),
        (BStr::new("--tree"), InputValue::from(true)),
    ];
    pairs.extend(options);

    let mut app_tester = get_application_tester();
    app_tester.run(input(pairs), RunOptions::default()).unwrap();
    assert_eq!(expected, trim(app_tester.get_display()));
}

#[test]
#[serial_test::serial]
fn test_specific_package_and_tree_just_package() {
    let pkg = get_package("vendor/package", "1.0.0");
    run_specific_package_and_tree_case(vec![pkg], vec![], BStr::new("vendor/package 1.0.0"));
}

#[test]
#[serial_test::serial]
fn test_specific_package_and_tree_with_one_package_requirement() {
    let pkg = get_complete_package("vendor/package", "1.0.0");
    let mut requires = indexmap::IndexMap::new();
    requires.insert(
        BString::from("vendor/required-package"),
        Link::new(
            BString::from("vendor/package"),
            BString::from("vendor/required-package"),
            get_version_constraint("=", "1.0.0"),
            Some(Link::TYPE_REQUIRE.to_owned()),
            Some(BString::from("1.0.0")),
        ),
    );
    pkg.__set_requires(requires.into_iter().collect::<indexmap::IndexMap<_, _>>());
    run_specific_package_and_tree_case(
        vec![pkg.into()],
        vec![],
        BStr::new(
            "vendor/package 1.0.0
`--vendor/required-package 1.0.0",
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_specific_package_and_tree_with_platform_requirement() {
    let pkg = get_complete_package("vendor/package", "1.0.0");
    let mut requires = indexmap::IndexMap::new();
    requires.insert(
        BString::from("php"),
        Link::new(
            BString::from("vendor/package"),
            BString::from("php"),
            get_version_constraint("=", "8.2.0"),
            Some(Link::TYPE_REQUIRE.to_owned()),
            Some(BString::from("8.2.0")),
        ),
    );
    pkg.__set_requires(requires.into_iter().collect::<indexmap::IndexMap<_, _>>());
    run_specific_package_and_tree_case(
        vec![pkg.into()],
        vec![],
        BStr::new(
            "vendor/package 1.0.0
`--php 8.2.0",
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_specific_package_and_tree_with_json_format() {
    let pkg = get_package("vendor/package", "1.0.0");
    run_specific_package_and_tree_case(
        vec![pkg],
        vec![(BStr::new("--format"), InputValue::from("json"))],
        BStr::new(
            "{
    \"installed\": [
        {
            \"name\": \"vendor/package\",
            \"version\": \"1.0.0\",
            \"description\": null
        }
    ]
}",
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_specific_package_and_tree_with_json_format_includes_installed_version_of_requirements() {
    let pkg = get_complete_package("vendor/package", "1.0.0");
    pkg.__set_requires(indexmap::IndexMap::from([(
        BString::from("vendor/required-package"),
        Link::new(
            BString::from("vendor/package"),
            BString::from("vendor/required-package"),
            get_version_constraint(">=", "1.0.0"),
            Some(Link::TYPE_REQUIRE.to_owned()),
            Some(BString::from("^1.0")),
        ),
    )]));

    let required = get_complete_package("vendor/required-package", "1.2.0");
    required.__set_requires(indexmap::IndexMap::from([(
        BString::from("vendor/sub-dependency"),
        Link::new(
            BString::from("vendor/required-package"),
            BString::from("vendor/sub-dependency"),
            get_version_constraint(">=", "2.0.0"),
            Some(Link::TYPE_REQUIRE.to_owned()),
            Some(BString::from("^2.0")),
        ),
    )]));

    let sub_dependency = get_package("vendor/sub-dependency", "2.5.0");

    run_specific_package_and_tree_case(
        vec![pkg.into(), required.into(), sub_dependency],
        vec![(BStr::new("--format"), InputValue::from("json"))],
        BStr::new(
            r#"{
    "installed": [
        {
            "name": "vendor/package",
            "version": "1.0.0",
            "description": null,
            "requires": [
                {
                    "name": "vendor/required-package",
                    "version": "^1.0",
                    "installed": "1.2.0",
                    "requires": [
                        {
                            "name": "vendor/sub-dependency",
                            "version": "^2.0",
                            "installed": "2.5.0"
                        }
                    ]
                }
            ]
        }
    ]
}"#,
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_specific_package_and_tree_with_json_format_reports_installed_version_of_a_provided_requirement()
 {
    let pkg = get_complete_package("vendor/package", "1.0.0");
    pkg.__set_requires(indexmap::IndexMap::from([(
        BString::from("vendor/virtual"),
        Link::new(
            BString::from("vendor/package"),
            BString::from("vendor/virtual"),
            get_version_constraint(">=", "1.0.0"),
            Some(Link::TYPE_REQUIRE.to_owned()),
            Some(BString::from("^1.0")),
        ),
    )]));

    let provider = get_complete_package("vendor/provider", "3.0.0");
    provider.__set_provides(indexmap::IndexMap::from([(
        BString::from("vendor/virtual"),
        Link::new(
            BString::from("vendor/provider"),
            BString::from("vendor/virtual"),
            VersionParser::new().parse_constraints("^1.0").unwrap(),
            Some(Link::TYPE_PROVIDE.to_owned()),
            Some(BString::from("^1.0")),
        ),
    )]));

    run_specific_package_and_tree_case(
        vec![pkg.into(), provider.into()],
        vec![(BStr::new("--format"), InputValue::from("json"))],
        BStr::new(
            r#"{
    "installed": [
        {
            "name": "vendor/package",
            "version": "1.0.0",
            "description": null,
            "requires": [
                {
                    "name": "vendor/virtual",
                    "version": "^1.0",
                    "installed": "3.0.0"
                }
            ]
        }
    ]
}"#,
        ),
    );
}

#[test]
#[serial_test::serial]
fn test_name_only_prints_no_trailing_whitespace() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": [
                        // CAUTION: package names matter - output is sorted, and we want shorter before longer ones
                        {"name": "vendor/apackage", "description": "generic description", "version": "1.0.0"},
                        {"name": "vendor/apackage", "description": "generic description", "version": "1.1.0"},
                        {"name": "vendor/longpackagename", "description": "generic description", "version": "1.0.0"},
                        {"name": "vendor/longpackagename", "description": "generic description", "version": "1.1.0"},
                        {"name": "vendor/somepackage", "description": "generic description", "version": "1.0.0"},
                    ],
                },
            },
        })),
        None,
        None,
        true,
    );

    create_installed_json(
        &[
            get_package("vendor/apackage", "1.0.0"),
            get_package("vendor/longpackagename", "1.0.0"),
            get_package("vendor/somepackage", "1.0.0"),
        ],
        &[],
        true,
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("-N"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "vendor/apackage
vendor/longpackagename
vendor/somepackage",
        trim(app_tester.get_display())
    );

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("--outdated"), InputValue::from(true)),
                (BStr::new("-N"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(
        "Legend:
! patch or minor release available - update recommended
~ major release available - update possible
vendor/apackage
vendor/longpackagename",
        trim(app_tester.get_display())
    );
}

/// `versions`: version => published-time
fn init_project_with_cooldown_period(
    installed_version: impl AsRef<[u8]>,
    versions: &serde_json::Value,
) -> TearDown {
    let packages: Vec<serde_json::Value> = versions
        .as_object()
        .unwrap()
        .iter()
        .map(|(version, published_time)| {
            serde_json::json!({
                "name": "vendor/package",
                "description": "generic description",
                "version": version,
                "published-time": published_time,
            })
        })
        .collect();

    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": packages,
                },
            },
            "require": {"vendor/package": "*"},
            "config": {"policy": {"cooldown": {"period": "1 week"}}},
        })),
        None,
        None,
        true,
    );

    create_installed_json(
        &[get_package("vendor/package", installed_version)],
        &[],
        true,
    );

    tear_down
}

/// The default `$versions` of `initProjectWithCooldownPeriod()`.
fn default_versions() -> serde_json::Value {
    serde_json::json!({
        "1.0.0": "2020-01-01T00:00:00+00:00",
        "1.1.0": "2020-02-01T00:00:00+00:00",
        "2.0.0": "2999-01-01T00:00:00+00:00",
    })
}

fn outdated(options: Vec<(&BStr, InputValue)>) -> (i32, BString) {
    let mut pairs = vec![(BStr::new("command"), InputValue::from("outdated"))];
    pairs.extend(options);
    run_command(pairs)
}

#[test]
#[serial_test::serial]
fn test_outdated_shows_the_installable_update_alongside_a_release_still_in_the_cooldown_period() {
    let _tear_down = init_project_with_cooldown_period("1.0.0", &default_versions());

    let (exit_code, display) = outdated(vec![(BStr::new("--strict"), InputValue::from(true))]);
    assert_eq!(1, exit_code);
    assert!(
        display.contains_str("c newer release still in the cooldown period - not installable yet"),
        "{display:?}"
    );
    assert!(
        preg_is_match(
            php_regex!(
                r"{^vendor/package 1\.0\.0 <highlight>! 1\.1\.0 \(2\.0\.0 in \d+d(?: \d+h)?\)</highlight>}m"
            ),
            &display
        ),
        "{display:?}"
    );

    let (_, display) = outdated(vec![(BStr::new("--format"), InputValue::from("json"))]);
    let json: serde_json::Value = serde_json::from_slice(&display).unwrap();
    let package = &json["installed"][0];
    assert_eq!("1.1.0", package["latest"]);
    assert_eq!("semver-safe-update", package["latest-status"]);
    assert_eq!("2.0.0", package["cooldown-latest"]);
    assert!(package.get("cooldown-available-in").is_some());

    let (_, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("package"), InputValue::from("vendor/package")),
        (BStr::new("--latest"), InputValue::from(true)),
    ]);
    assert!(
        preg_is_match(
            php_regex!(r"{^latest   : <highlight>1\.1\.0</highlight>$}m"),
            &display
        ),
        "{display:?}"
    );
    assert!(
        preg_is_match(
            php_regex!(
                r"{^cooldown : 2\.0\.0 \(still in the cooldown period, \d+ days?(?: \d+ hours?)? left\)$}m"
            ),
            &display
        ),
        "{display:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_outdated_ignores_withheld_releases_older_than_the_installable_update() {
    let _tear_down = init_project_with_cooldown_period(
        "1.0.0",
        &serde_json::json!({
            "1.0.0": "2020-01-01T00:00:00+00:00",
            "1.0.1": "2999-01-01T00:00:00+00:00",
            "1.1.0": "2020-02-01T00:00:00+00:00",
        }),
    );

    let (_, display) = outdated(vec![]);
    assert!(
        display.contains_str("vendor/package 1.0.0 <highlight>! 1.1.0</highlight>"),
        "{display:?}"
    );
    assert!(!display.contains_str("1.0.1"), "{display:?}");
}

#[test]
#[serial_test::serial]
fn test_outdated_shows_a_release_still_in_the_cooldown_period_once_on_the_newest_installable_version()
 {
    let _tear_down = init_project_with_cooldown_period("1.1.0", &default_versions());

    // listed with the time left, but not counted as outdated since it cannot be installed yet
    let (exit_code, display) = outdated(vec![(BStr::new("--strict"), InputValue::from(true))]);
    assert_eq!(0, exit_code);
    assert!(
        preg_is_match(
            php_regex!(r"{^vendor/package 1\.1\.0 c 2\.0\.0 \(\d+d(?: \d+h)? left\)}m"),
            &display
        ),
        "{display:?}"
    );

    let (_, display) = outdated(vec![(BStr::new("--format"), InputValue::from("json"))]);
    let json: serde_json::Value = serde_json::from_slice(&display).unwrap();
    let package = &json["installed"][0];
    assert_eq!("2.0.0", package["latest"]);
    assert_eq!("cooldown", package["latest-status"]);
    // the release date stays the package-supplied one, which this fixture does not set
    assert_eq!("", package["latest-release-date"]);
    assert!(package.get("cooldown-available-in").is_some());

    // overriding the period shows the newest release regardless of the policy
    let (_, display) = outdated(vec![(
        BStr::new("--cooldown-period"),
        InputValue::from("0"),
    )]);
    assert!(
        display.contains_str("vendor/package 1.1.0 ~ 2.0.0"),
        "{display:?}"
    );
    assert!(!display.contains_str("cooldown period"), "{display:?}");
}

#[test]
#[serial_test::serial]
fn test_outdated_ignores_withheld_backports_older_than_the_installed_version() {
    let _tear_down = init_project_with_cooldown_period(
        "2.0.0",
        &serde_json::json!({
            "1.9.5": "2999-01-01T00:00:00+00:00",
            "2.0.0": "2020-01-01T00:00:00+00:00",
            "2.0.1": "2999-06-01T00:00:00+00:00",
        }),
    );

    let (exit_code, display) = outdated(vec![(BStr::new("--strict"), InputValue::from(true))]);
    assert_eq!(0, exit_code);
    // the backport clears first but is older than what is installed, so the newer release is the one shown
    assert!(
        preg_is_match(
            php_regex!(r"{^vendor/package 2\.0\.0 c 2\.0\.1 \(\d+d(?: \d+h)? left\)}m"),
            &display
        ),
        "{display:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_outdated_treats_an_installed_version_still_in_the_cooldown_period_as_up_to_date() {
    let _tear_down = init_project_with_cooldown_period(
        "1.1.0",
        &serde_json::json!({
            "1.0.0": "2020-01-01T00:00:00+00:00",
            "1.1.0": "2999-01-01T00:00:00+00:00",
        }),
    );

    // the selector cannot offer 1.1.0, but falling back to 1.0.0 would be a downgrade, not an update
    let (exit_code, display) = outdated(vec![(BStr::new("--strict"), InputValue::from(true))]);
    assert_eq!(0, exit_code);
    assert!(!display.contains_str("1.0.0"), "{display:?}");
    assert!(!display.contains_str("[none matched]"), "{display:?}");
}

/// ref: ShowCommandTest::provideRangeOnlyOptions
fn provide_range_only_options() -> [&'static BStr; 2] {
    [BStr::new("--minor-only"), BStr::new("--patch-only")]
}

/// `$versions` is a list of package definitions.
fn init_project_with_dev_branch_and_cooldown_period(versions: serde_json::Value) -> TearDown {
    init_temp_composer(
        Some(&serde_json::json!({
            "repositories": {
                "packages": {
                    "type": "package",
                    "package": versions,
                },
            },
            "require": { "vendor/package": "^1.0" },
            "minimum-stability": "dev",
            "prefer-stable": true,
            "config": { "policy": { "cooldown": { "period": "1 week" } } },
        })),
        None,
        None,
        true,
    )
}

#[test]
#[serial_test::serial]
fn test_outdated_range_only_does_not_offer_the_dev_branch_when_the_installed_version_is_still_in_the_cooldown_period()
 {
    for option in provide_range_only_options() {
        let _tear_down = init_project_with_dev_branch_and_cooldown_period(serde_json::json!([
            { "name": "vendor/package", "description": "generic description", "version": "1.0.0", "published-time": "2020-01-01T00:00:00+00:00" },
            { "name": "vendor/package", "description": "generic description", "version": "1.1.0", "published-time": "2999-01-01T00:00:00+00:00" },
            { "name": "vendor/package", "description": "generic description", "version": "1.1.1", "published-time": "2999-02-01T00:00:00+00:00" },
            { "name": "vendor/package", "description": "generic description", "version": "1.1.x-dev" },
        ]));
        create_installed_json(&[get_package("vendor/package", "1.1.0")], &[], true);

        // no stable release in range is installable yet, so prefer-stable falls back to 1.1.x-dev, which is no update
        let (exit_code, display) = outdated(vec![
            (BStr::new("--strict"), InputValue::from(true)),
            (option, InputValue::from(true)),
        ]);
        assert_eq!(0, exit_code, "{option:?}");
        assert!(
            !display.contains_str("1.1.x-dev"),
            "{option:?}: {display:?}"
        );
        assert!(
            preg_is_match(
                php_regex!(r"{^vendor/package 1\.1\.0 c 1\.1\.1 \(\d+d(?: \d+h)? left\)}m"),
                &display
            ),
            "{option:?}: {display:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_outdated_range_only_offers_the_dev_branch_when_the_installed_version_is_gone() {
    for option in provide_range_only_options() {
        let _tear_down = init_project_with_dev_branch_and_cooldown_period(serde_json::json!([
            { "name": "vendor/package", "description": "generic description", "version": "1.1.1", "published-time": "2999-02-01T00:00:00+00:00" },
            { "name": "vendor/package", "description": "generic description", "version": "1.1.x-dev" },
        ]));
        create_installed_json(&[get_package("vendor/package", "1.1.0")], &[], true);

        // update would move to 1.1.x-dev, and the withheld 1.1.1 is older than it so it is not mentioned
        let (exit_code, display) = outdated(vec![
            (BStr::new("--strict"), InputValue::from(true)),
            (option, InputValue::from(true)),
        ]);
        assert_eq!(1, exit_code, "{option:?}");
        assert!(
            display.contains_str("vendor/package 1.1.0 <highlight>! 1.1.x-dev</highlight>\n"),
            "{option:?}: {display:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_showing_a_single_package_mentions_a_release_still_in_the_cooldown_period() {
    let _tear_down = init_project_with_cooldown_period("1.1.0", &default_versions());

    let show = vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("package"), InputValue::from("vendor/package")),
        (BStr::new("--latest"), InputValue::from(true)),
    ];
    let (_, display) = run_command(show.clone());
    assert!(
        preg_is_match(
            php_regex!(
                r"{^latest   : 2\.0\.0 \(still in the cooldown period, \d+ days?(?: \d+ hours?)? left\)$}m"
            ),
            &display
        ),
        "{display:?}"
    );

    let mut show = show;
    show.push((BStr::new("--format"), InputValue::from("json")));
    let (_, display) = run_command(show);
    let json: serde_json::Value = serde_json::from_slice(&display).unwrap();
    assert_eq!("2.0.0", json["latest"]);
    assert_eq!("cooldown", json["latest-status"]);
    assert!(json.get("cooldown-available-in").is_some());
}

/// A `vendor/package` fixture carrying one link of every type `show <package>` renders.
fn package_with_every_link_type() -> PackageInterfaceHandle {
    let link =
        |target: &BStr, operator: &BStr, version: &BStr, pretty: &BStr, r#type: &bstr::BStr| {
            indexmap::IndexMap::from([(
                target.to_php_string(),
                Link::new(
                    BString::from("vendor/package"),
                    target.to_php_string(),
                    get_version_constraint(operator, version),
                    Some(r#type.to_owned()),
                    Some(pretty.to_php_string()),
                ),
            )])
        };

    let pkg = get_complete_package("vendor/package", "1.0.0");
    pkg.__set_requires(
        link(
            BStr::new("vendor/required"),
            BStr::new("="),
            BStr::new("1.0.0"),
            BStr::new("1.0.0"),
            Link::TYPE_REQUIRE,
        )
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    pkg.__set_dev_requires(
        link(
            BStr::new("vendor/dev-required"),
            BStr::new("="),
            BStr::new("2.0.0"),
            BStr::new("2.0.0"),
            Link::TYPE_DEV_REQUIRE,
        )
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    pkg.__set_provides(
        link(
            BStr::new("vendor/provided"),
            BStr::new("="),
            BStr::new("1.0.0"),
            BStr::new("1.0.0"),
            Link::TYPE_PROVIDE,
        )
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    pkg.__set_conflicts(
        link(
            BStr::new("vendor/conflicted"),
            BStr::new("<"),
            BStr::new("1.0.0"),
            BStr::new("<1.0.0"),
            Link::TYPE_CONFLICT,
        )
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    pkg.__set_replaces(
        link(
            BStr::new("vendor/replaced"),
            BStr::new("="),
            BStr::new("3.0.0"),
            BStr::new("3.0.0"),
            Link::TYPE_REPLACE,
        )
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    pkg.__set_suggests(
        indexmap::IndexMap::from([(
            BString::from("vendor/suggested"),
            BString::from("for testing"),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    pkg.into()
}

fn init_temp_composer_with_linked_package() -> TearDown {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": {"vendor/package": "1.0.0"},
        })),
        None,
        None,
        true,
    );
    create_installed_json(&[package_with_every_link_type()], &[], true);
    tear_down
}

#[test]
#[serial_test::serial]
fn test_show_package_prints_every_link_section() {
    let _tear_down = init_temp_composer_with_linked_package();

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("package"), InputValue::from("vendor/package")),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    let display = app_tester.get_display();
    let expected = "requires
vendor/required 1.0.0

requires (dev)
vendor/dev-required 2.0.0

suggests
vendor/suggested for testing

provides
vendor/provided 1.0.0

conflicts
vendor/conflicted <1.0.0

replaces
vendor/replaced 3.0.0";
    assert!(
        rtrim(&display).ends_with_str(expected),
        "expected link sections at the end of:\n{}",
        display.display_lossy()
    );
}

#[test]
#[serial_test::serial]
fn test_show_package_as_json_includes_every_link_type() {
    let _tear_down = init_temp_composer_with_linked_package();

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("show")),
                (BStr::new("package"), InputValue::from("vendor/package")),
                (BStr::new("--format"), InputValue::from("json")),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    let display = app_tester.get_display();
    let json: serde_json::Value = serde_json::from_slice(&trim(&display)).unwrap();
    assert_eq!(
        serde_json::json!({"vendor/required": "1.0.0"}),
        json["requires"]
    );
    assert_eq!(
        serde_json::json!({"vendor/dev-required": "2.0.0"}),
        json["devRequires"]
    );
    assert_eq!(
        serde_json::json!({"vendor/provided": "1.0.0"}),
        json["provides"]
    );
    assert_eq!(
        serde_json::json!({"vendor/conflicted": "<1.0.0"}),
        json["conflicts"]
    );
    assert_eq!(
        serde_json::json!({"vendor/replaced": "3.0.0"}),
        json["replaces"]
    );
}

#[test]
#[serial_test::serial]
fn test_version_is_printed_literally() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [],
            "require": { "vendor/pkg": "*" },
        })),
        None,
        None,
        true,
    );
    create_installed_json(&[get_package("vendor/pkg", "dev-<fg=foo>x</>")], &[], true);

    let (status_code, display) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("package"), InputValue::from("vendor/pkg")),
    ]);
    assert_eq!(0, status_code, "assertCommandIsSuccessful");
    assert!(
        display.contains_str("versions : * dev-<fg=foo>x</>"),
        "{display:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_package_metadata_is_printed_literally() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [],
            "require": { "vendor/pkg": "*" },
        })),
        None,
        None,
        true,
    );
    let package = get_complete_package("vendor/pkg", "1.0.0");
    package.set_description(BString::from("A <fg=foo>description</>"));
    package.set_keywords(vec![BString::from("<href=https://example.org>keyword</>")]);
    package.set_homepage(BString::from("<fg=foo>https://example.org</>"));
    package.set_support(indexmap::IndexMap::from([(
        BString::from("issues"),
        BString::from("<error>https://example.org</error>"),
    )]));
    package.__set_suggests(indexmap::IndexMap::from([(
        BString::from("other/pkg"),
        BString::from("<fg=foo>reason</>"),
    )]));
    package.set_license(vec![BString::from("<fg=foo>MIT</>")]);
    package.set_abandoned(PhpMixed::string(BString::from("<fg=foo>new/pkg</>")));
    create_installed_json(&[package.into()], &[], true);

    let (status_code, output) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("package"), InputValue::from("vendor/pkg")),
    ]);
    assert_eq!(0, status_code, "assertCommandIsSuccessful");
    for expected in [
        "descrip. : A <fg=foo>description</>",
        "keywords : <href=https://example.org>keyword</>",
        "homepage : <fg=foo>https://example.org</>",
        "issues : <error>https://example.org</error>",
        "other/pkg <fg=foo>reason</>",
        "license  : <fg=foo>MIT</>",
        "The author suggests using the <fg=foo>new/pkg</> package instead.",
    ] {
        assert!(
            output.contains_str(expected),
            "{expected:?} not found in {output:?}"
        );
    }

    let (status_code, output) = run_command(vec![(BStr::new("command"), InputValue::from("show"))]);
    assert_eq!(0, status_code, "assertCommandIsSuccessful");
    assert!(
        output.contains_str("A <fg=foo>description</>"),
        "{output:?}"
    );

    let (status_code, output) = run_command(vec![
        (BStr::new("command"), InputValue::from("show")),
        (BStr::new("--tree"), InputValue::from(true)),
    ]);
    assert_eq!(0, status_code, "assertCommandIsSuccessful");
    assert!(
        output.contains_str("vendor/pkg 1.0.0 A <fg=foo>description</>"),
        "{output:?}"
    );
}
