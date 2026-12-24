//! ref: composer/tests/Composer/Test/Command/DumpAutoloadCommandTest.php sha1:0c12161bf409a3128cd228715587fd34cf8aa2ad

use crate::test_case::{RunOptions, get_application_tester, init_temp_composer};
use bstr::ByteSlice as _;
use regex::bytes::Regex;
use shirabe_php_shim::{error_message, php_regex, preg_is_match};
use shirabe_symfony_console::input::{InputValue, ParameterName};

/// ref: DumpAutoloadCommandTest::testDumpAutoload
#[test]
#[serial_test::serial]
fn test_dump_autoload() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![(
                ParameterName::of("command"),
                InputValue::from("dump-autoload"),
            )],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let output = app_tester.get_display();
    assert!(output.contains_str("Generating autoload files"));
    assert!(output.contains_str("Generated autoload files"));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testDumpDevAutoload
#[test]
#[serial_test::serial]
fn test_dump_dev_autoload() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (ParameterName::of("--dev"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let output = app_tester.get_display();
    assert!(output.contains_str("Generating autoload files"));
    assert!(output.contains_str("Generated autoload files"));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testDumpNoDevAutoload
#[test]
#[serial_test::serial]
fn test_dump_no_dev_autoload() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (ParameterName::of("--dev"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let output = app_tester.get_display();
    assert!(output.contains_str("Generating autoload files"));
    assert!(output.contains_str("Generated autoload files"));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testUsingOptimizeAndStrictPsr
#[test]
#[serial_test::serial]
fn test_using_optimize_and_strict_psr() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (ParameterName::of("--optimize"), InputValue::from(true)),
                (ParameterName::of("--strict-psr"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let output = app_tester.get_display();
    assert!(output.contains_str("Generating optimized autoload files"));
    let re = Regex::new(r"Generated optimized autoload files containing \d+ classes").unwrap();
    assert!(re.is_match(&output));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testFailsUsingStrictPsrIfClassMapViolationsAreFound
#[test]
#[serial_test::serial]
fn test_fails_using_strict_psr_if_class_map_violations_are_found() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "autoload": {
                "psr-4": {
                    "Application\\": "src",
                },
            },
        })),
        None,
        None,
        true,
    );
    let dir = tear_down.working_dir();
    std::fs::create_dir(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("src/Foo.php"),
        "<?php namespace Application\\Src; class Foo {}",
    )
    .unwrap();

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (ParameterName::of("--optimize"), InputValue::from(true)),
                (ParameterName::of("--strict-psr"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(1, status_code);

    let output = app_tester.get_display();
    let re = Regex::new(
        r"Class Application\\Src\\Foo located in .*? does not comply with psr-4 autoloading standard \(rule: Application\\ => \./src\)\. Skipping\.",
    )
    .unwrap();
    assert!(re.is_match(&output));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testUsingClassmapAuthoritative
#[test]
#[serial_test::serial]
fn test_using_classmap_authoritative() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (
                    ParameterName::of("--classmap-authoritative"),
                    InputValue::from(true),
                ),
            ],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let output = app_tester.get_display();
    assert!(output.contains_str("Generating optimized autoload files (authoritative)"));
    let re =
        Regex::new(r"Generated optimized autoload files \(authoritative\) containing \d+ classes")
            .unwrap();
    assert!(re.is_match(&output));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testUsingClassmapAuthoritativeAndStrictPsr
#[test]
#[serial_test::serial]
fn test_using_classmap_authoritative_and_strict_psr() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (
                    ParameterName::of("--classmap-authoritative"),
                    InputValue::from(true),
                ),
                (ParameterName::of("--strict-psr"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let output = app_tester.get_display();
    assert!(output.contains_str("Generating optimized autoload files"));
    let re =
        Regex::new(r"Generated optimized autoload files \(authoritative\) containing \d+ classes")
            .unwrap();
    assert!(re.is_match(&output));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testStrictPsrDoesNotWorkWithoutOptimizedAutoloader
#[test]
#[serial_test::serial]
fn test_strict_psr_does_not_work_without_optimized_autoloader() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (ParameterName::of("--strict-psr"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .expect_err("expected --strict-psr without optimize to error");
    assert!(error_message(&err).contains_str(
        "--strict-psr mode only works with optimized autoloader, use --optimize or --classmap-authoritative if you want a strict return value."
    ));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testDevAndNoDevCannotBeCombined
#[test]
#[serial_test::serial]
fn test_dev_and_no_dev_cannot_be_combined() {
    let tear_down = init_temp_composer(None, None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("dump-autoload"),
                ),
                (ParameterName::of("--dev"), InputValue::from(true)),
                (ParameterName::of("--no-dev"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .expect_err("expected --dev and --no-dev combination to error");
    assert!(
        error_message(&err).contains_str(
            "You can not use both --no-dev and --dev as they conflict with each other."
        )
    );

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testWithCustomAutoloaderSuffix
#[test]
#[serial_test::serial]
fn test_with_custom_autoloader_suffix() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "config": {
                "autoloader-suffix": "Foobar",
            },
        })),
        None,
        None,
        true,
    );
    let dir = tear_down.working_dir();

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![(
                ParameterName::of("command"),
                InputValue::from("dump-autoload"),
            )],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let contents =
        bstr::BString::from(std::fs::read(dir.join("vendor/autoload.php")).unwrap_or_default());
    assert!(contents.contains_str("ComposerAutoloaderInitFoobar"));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testWithExistingComposerLockAndAutoloaderSuffix
#[test]
#[serial_test::serial]
fn test_with_existing_composer_lock_and_autoloader_suffix() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "config": {
                "autoloader-suffix": "Foobar",
            },
        })),
        None,
        Some(&serde_json::json!({
            "_readme": [
                "This file locks the dependencies of your project to a known state",
                "Read more about it at https://getcomposer.org/doc/01-basic-usage.md#installing-dependencies",
                "This file is @generated automatically",
            ],
            "content-hash": "d751713988987e9331980363e24189ce",
            "packages": [],
            "packages-dev": [],
            "aliases": [],
            "minimum-stability": "stable",
            "stability-flags": [],
            "prefer-stable": false,
            "prefer-lowest": false,
            "platform": [],
            "platform-dev": [],
            "plugin-api-version": "2.6.0",
        })),
        true,
    );
    let dir = tear_down.working_dir();

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![(
                ParameterName::of("command"),
                InputValue::from("dump-autoload"),
            )],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let contents =
        bstr::BString::from(std::fs::read(dir.join("vendor/autoload.php")).unwrap_or_default());
    assert!(contents.contains_str("ComposerAutoloaderInitFoobar"));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testWithExistingComposerLockWithoutAutoloaderSuffix
#[test]
#[serial_test::serial]
fn test_with_existing_composer_lock_without_autoloader_suffix() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "name": "foo/bar",
        })),
        None,
        Some(&serde_json::json!({
            "_readme": [
                "This file locks the dependencies of your project to a known state",
                "Read more about it at https://getcomposer.org/doc/01-basic-usage.md#installing-dependencies",
                "This file is @generated automatically",
            ],
            "content-hash": "2d4a6be9a93712c5d6a119b26734a047",
            "packages": [],
            "packages-dev": [],
            "aliases": [],
            "minimum-stability": "stable",
            "stability-flags": [],
            "prefer-stable": false,
            "prefer-lowest": false,
            "platform": [],
            "platform-dev": [],
            "plugin-api-version": "2.6.0",
        })),
        true,
    );
    let dir = tear_down.working_dir();

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![(
                ParameterName::of("command"),
                InputValue::from("dump-autoload"),
            )],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let contents =
        bstr::BString::from(std::fs::read(dir.join("vendor/autoload.php")).unwrap_or_default());
    assert!(contents.contains_str("ComposerAutoloaderInit2d4a6be9a93712c5d6a119b26734a047"));

    drop(tear_down);
}

/// ref: DumpAutoloadCommandTest::testWithConflictedComposerLockWithoutAutoloaderSuffix
#[test]
#[serial_test::serial]
fn test_with_conflicted_composer_lock_without_autoloader_suffix() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "name": "foo/bar",
        })),
        None,
        Some(&serde_json::json!({
            "_readme": [
                "This file locks the dependencies of your project to a known state",
                "Read more about it at https://getcomposer.org/doc/01-basic-usage.md#installing-dependencies",
                "This file is @generated automatically",
            ],
            // what JsonFile::parse_json() puts in place of a conflicted content-hash
            "content-hash": "VCS merge conflict detected. Please run `composer update --lock`.",
            "packages": [],
            "packages-dev": [],
            "aliases": [],
            "minimum-stability": "stable",
            "stability-flags": [],
            "prefer-stable": false,
            "prefer-lowest": false,
            "platform": [],
            "platform-dev": [],
            "plugin-api-version": "2.6.0",
        })),
        true,
    );
    let dir = tear_down.working_dir();

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            vec![(
                ParameterName::of("command"),
                InputValue::from("dump-autoload"),
            )],
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code);

    let contents =
        bstr::BString::from(std::fs::read(dir.join("vendor/autoload.php")).unwrap_or_default());

    assert!(!contents.contains_str("merge conflict detected"));
    assert!(preg_is_match(
        php_regex!(r"{ComposerAutoloaderInit[a-f0-9]{32}::getLoader\(\);}"),
        &contents
    ));

    drop(tear_down);
}
