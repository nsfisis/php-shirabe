//! ref: composer/tests/Composer/Test/Command/InitCommandTest.php sha1:a8d2056f11a64e67455982c648d8fadc98ee2785

use crate::test_case::{
    RestoreEnv, RunOptions, get_application_tester, get_unique_tmp_directory, init_temp_composer,
};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::command::InitCommand;
use shirabe::json::JsonFile;
use shirabe::util::Platform;
use shirabe_php_shim::{
    PHP_SERVER, PhpJson, PhpMixed, error_chain_message, path_to_bytes, utf8_text,
};
use shirabe_symfony_console::input::{InputValue, ParameterName};

fn set_up() {
    let mut server = PHP_SERVER.lock().unwrap();
    server.put("COMPOSER_DEFAULT_AUTHOR".into(), "John Smith".into());
    server.put("COMPOSER_DEFAULT_EMAIL".into(), "john@example.com".into());
}

/// const DEFAULT_AUTHORS in PHP.
fn default_authors() -> serde_json::Value {
    serde_json::json!({ "name": "John Smith", "email": "john@example.com" })
}

/// Reads CWD's `composer.json` like PHP's `(new JsonFile(...))->read()`, projected onto a
/// `serde_json::Value` so the comparison ignores object key order (matching PHPUnit's `assertEquals`
/// on arrays) while staying order-sensitive for lists.
fn read_composer_json(dir: &std::path::Path) -> serde_json::Value {
    let file = JsonFile::new(dir.join("composer.json"), None, None).unwrap();
    serde_json::to_value(PhpJson::new(&file.read().unwrap())).unwrap()
}

/// `['command' => 'init', '--no-interaction' => true] + $arguments`.
fn non_interactive_input(
    arguments: Vec<(ParameterName, InputValue)>,
) -> Vec<(ParameterName, InputValue)> {
    let mut input = vec![
        (ParameterName::of("command"), InputValue::from("init")),
        (
            ParameterName::of("--no-interaction"),
            InputValue::Bool(true),
        ),
    ];
    input.extend(arguments);
    input
}

fn opt(name: &BStr, value: &BStr) -> (ParameterName, InputValue) {
    (ParameterName::of(name), InputValue::from(value))
}

fn opt_list(name: &BStr, values: &[&BStr]) -> (ParameterName, InputValue) {
    (
        ParameterName::of(name),
        InputValue::Array(values.iter().map(|v| (*v).into()).collect()),
    )
}

fn valid_author_string_provider() -> Vec<(&'static BStr, Option<&'static BStr>, &'static BStr)> {
    vec![
        // simple
        (
            BStr::new("John Smith"),
            Some(BStr::new("john@example.com")),
            BStr::new("John Smith <john@example.com>"),
        ),
        // without email
        (BStr::new("John Smith"), None, BStr::new("John Smith")),
        // UTF-8
        (
            BStr::new("Matti Meikäläinen"),
            Some(BStr::new("matti@example.com")),
            BStr::new("Matti Meikäläinen <matti@example.com>"),
        ),
        // UTF-8 with non-spacing marks (\xCC\x88 is U+0308 combining diaeresis)
        (
            BStr::new("Matti Meika\u{0308}la\u{0308}inen"),
            Some(BStr::new("matti@example.com")),
            BStr::new("Matti Meika\u{0308}la\u{0308}inen <matti@example.com>"),
        ),
        // numeric author name
        (
            BStr::new("h4x0r"),
            Some(BStr::new("h4x@example.com")),
            BStr::new("h4x0r <h4x@example.com>"),
        ),
        // alias 1 (issue #5631)
        (
            BStr::new("Johnathon \"Johnny\" Smith"),
            Some(BStr::new("john@example.com")),
            BStr::new("Johnathon \"Johnny\" Smith <john@example.com>"),
        ),
        // alias 2 (issue #5631)
        (
            BStr::new("Johnathon (Johnny) Smith"),
            Some(BStr::new("john@example.com")),
            BStr::new("Johnathon (Johnny) Smith <john@example.com>"),
        ),
    ]
}

#[test]
fn test_parse_valid_author_string() {
    set_up();

    for (name, email, input) in valid_author_string_provider() {
        let command = InitCommand::new();
        let author = command
            .__parse_author_string(bstr::BStr::new(input))
            .unwrap();
        assert_eq!(
            Some(BString::from(name)),
            author.get(bstr::B("name")).cloned().flatten()
        );
        assert_eq!(
            email.map(BString::from),
            author.get(bstr::B("email")).cloned().flatten()
        );
    }
}

#[test]
fn test_parse_empty_author_string() {
    set_up();

    let command = InitCommand::new();
    let result = command.__parse_author_string(BStr::new(""));
    assert!(result.is_err());
}

#[test]
fn test_parse_author_string_with_invalid_email() {
    set_up();

    let command = InitCommand::new();
    let result = command.__parse_author_string(BStr::new("John Smith <john>"));
    assert!(result.is_err());
}

#[test]
fn test_namespace_from_valid_package_name() {
    set_up();

    let command = InitCommand::new();
    let namespace = command.namespace_from_package_name("new_projects.acme-extra/package-name");
    assert_eq!(
        Some(BString::from("NewProjectsAcmeExtra\\PackageName")),
        namespace
    );
}

#[test]
fn test_namespace_from_invalid_package_name() {
    set_up();

    let command = InitCommand::new();
    let namespace = command.namespace_from_package_name("invalid-package-name");
    assert_eq!(None, namespace);
}

#[test]
fn test_namespace_from_missing_package_name() {
    set_up();

    let command = InitCommand::new();
    let namespace = command.namespace_from_package_name("");
    assert_eq!(None, namespace);
}

fn run_data_provider() -> Vec<(serde_json::Value, Vec<(ParameterName, InputValue)>)> {
    vec![
        // name argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
            }),
            vec![opt(BStr::new("--name"), BStr::new("test/pkg"))],
        ),
        // name and author arguments
        (
            serde_json::json!({
                "name": "test/pkg",
                "require": [],
                "authors": [{ "name": "Mr. Test", "email": "test@example.org" }],
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(
                    BStr::new("--author"),
                    BStr::new("Mr. Test <test@example.org>"),
                ),
            ],
        ),
        // name and author arguments without email
        (
            serde_json::json!({
                "name": "test/pkg",
                "require": [],
                "authors": [{ "name": "Mr. Test" }],
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--author"), BStr::new("Mr. Test")),
            ],
        ),
        // single repository argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "repositories": [{ "type": "vcs", "url": "http://packages.example.com" }],
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(
                    BStr::new("--repository"),
                    &[BStr::new(
                        "{\"type\":\"vcs\",\"url\":\"http://packages.example.com\"}",
                    )],
                ),
            ],
        ),
        // multiple repository arguments
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "repositories": [
                    { "type": "vcs", "url": "http://vcs.example.com" },
                    { "type": "composer", "url": "http://composer.example.com" },
                    {
                        "type": "composer",
                        "url": "http://composer2.example.com",
                        "options": { "ssl": { "verify_peer": "true" } },
                    },
                ],
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(
                    BStr::new("--repository"),
                    &[
                        BStr::new("{\"type\":\"vcs\",\"url\":\"http://vcs.example.com\"}"),
                        BStr::new(
                            "{\"type\":\"composer\",\"url\":\"http://composer.example.com\"}",
                        ),
                        BStr::new(
                            "{\"type\":\"composer\",\"url\":\"http://composer2.example.com\",\"options\":{\"ssl\":{\"verify_peer\":\"true\"}}}",
                        ),
                    ],
                ),
            ],
        ),
        // stability argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "minimum-stability": "dev",
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--stability"), BStr::new("dev")),
            ],
        ),
        // require one argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": { "first/pkg": "1.0.0" },
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(BStr::new("--require"), &[BStr::new("first/pkg:1.0.0")]),
            ],
        ),
        // require multiple arguments
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": { "first/pkg": "1.0.0", "second/pkg": "^3.4" },
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(
                    BStr::new("--require"),
                    &[BStr::new("first/pkg:1.0.0"), BStr::new("second/pkg:^3.4")],
                ),
            ],
        ),
        // require-dev one argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "require-dev": { "first/pkg": "1.0.0" },
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(BStr::new("--require-dev"), &[BStr::new("first/pkg:1.0.0")]),
            ],
        ),
        // require-dev multiple arguments
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "require-dev": { "first/pkg": "1.0.0", "second/pkg": "^3.4" },
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(
                    BStr::new("--require-dev"),
                    &[BStr::new("first/pkg:1.0.0"), BStr::new("second/pkg:^3.4")],
                ),
            ],
        ),
        // autoload argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "autoload": { "psr-4": { "Test\\Pkg\\": "testMapping/" } },
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--autoload"), BStr::new("testMapping/")),
            ],
        ),
        // homepage argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "homepage": "https://example.org/",
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--homepage"), BStr::new("https://example.org/")),
            ],
        ),
        // description argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "description": "My first example package",
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(
                    BStr::new("--description"),
                    BStr::new("My first example package"),
                ),
            ],
        ),
        // type argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "type": "project",
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--type"), BStr::new("project")),
            ],
        ),
        // license argument
        (
            serde_json::json!({
                "name": "test/pkg",
                "authors": [default_authors()],
                "require": [],
                "license": "MIT",
            }),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--license"), BStr::new("MIT")),
            ],
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_run_command() {
    set_up();

    for (expected, arguments) in run_data_provider() {
        let tear_down = init_temp_composer(None, None, None, true);
        let dir = tear_down.working_dir();
        std::fs::remove_file(dir.join("composer.json")).unwrap();
        std::fs::remove_file(dir.join("auth.json")).unwrap();

        let mut app_tester = get_application_tester();
        app_tester
            .run(non_interactive_input(arguments), RunOptions::default())
            .unwrap();

        assert_eq!(0, app_tester.get_status_code());

        assert_eq!(expected, read_composer_json(&dir));
    }
}

/// Either the run throws (optionally carrying a message), or it returns exit code 1 and writes a
/// message matching the regex to stderr.
enum InvalidExpectation {
    Throws(Option<&'static BStr>),
    StderrMatches(&'static BStr),
}

fn run_invalid_data_provider() -> Vec<(InvalidExpectation, Vec<(ParameterName, InputValue)>)> {
    vec![
        // invalid name argument
        (
            InvalidExpectation::Throws(None),
            vec![opt(BStr::new("--name"), BStr::new("test"))],
        ),
        // invalid name argument that used to exhaust the backtrack limit
        (
            InvalidExpectation::Throws(Some(BStr::new(
                "The package name php-regex/regex-parser-symfony-Bundle is invalid",
            ))),
            vec![opt(
                BStr::new("--name"),
                BStr::new("php-regex/regex-parser-symfony-Bundle"),
            )],
        ),
        // invalid author argument
        (
            InvalidExpectation::Throws(None),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--author"), BStr::new("Mr. Test <test>")),
            ],
        ),
        // invalid stability argument
        //
        // WORDING NOTE: upstream asserts justinrainbow/json-schema package's message. Shirabe
        // validates with the `jsonschema` crate instead, whose wording differs by design. See also
        // composer_schema_test.rs.
        (
            InvalidExpectation::StderrMatches(BStr::new(
                r#"minimum-stability\s*:\s*"bogus" is not one of "dev", "alpha" or 4 other candidates"#,
            )),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--stability"), BStr::new("bogus")),
            ],
        ),
        // invalid require argument
        (
            InvalidExpectation::Throws(Some(BStr::new(
                "Option first is missing a version constraint, use e.g. first:^1.0",
            ))),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(BStr::new("--require"), &[BStr::new("first")]),
            ],
        ),
        // invalid require-dev argument
        (
            InvalidExpectation::Throws(Some(BStr::new(
                "Option first is missing a version constraint, use e.g. first:^1.0",
            ))),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt_list(BStr::new("--require-dev"), &[BStr::new("first")]),
            ],
        ),
        // invalid homepage argument
        //
        // WORDING NOTE: upstream asserts justinrainbow/json-schema package's message. Shirabe
        // validates with the `jsonschema` crate instead, whose wording differs by design. See also
        // composer_schema_test.rs.
        (
            InvalidExpectation::StderrMatches(BStr::new(
                r#"homepage\s*:\s*"not-a-url" is not a "uri""#,
            )),
            vec![
                opt(BStr::new("--name"), BStr::new("test/pkg")),
                opt(BStr::new("--homepage"), BStr::new("not-a-url")),
            ],
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_run_command_invalid() {
    set_up();

    for (expectation, arguments) in run_invalid_data_provider() {
        let tear_down = init_temp_composer(None, None, None, true);
        let dir = tear_down.working_dir();
        std::fs::remove_file(dir.join("composer.json")).unwrap();
        std::fs::remove_file(dir.join("auth.json")).unwrap();

        let mut app_tester = get_application_tester();
        let options = RunOptions {
            capture_stderr_separately: true,
            ..Default::default()
        };
        let result = app_tester.run(non_interactive_input(arguments), options);

        match expectation {
            InvalidExpectation::Throws(message) => {
                let error = result.expect_err("expected the command to surface an exception");
                if let Some(message) = message {
                    let rendered = error_chain_message(&error);
                    assert!(
                        rendered.contains_str(message),
                        "error {:?} did not contain {:?}",
                        rendered,
                        message
                    );
                }
            }
            InvalidExpectation::StderrMatches(pattern) => {
                result.unwrap();
                assert_eq!(1, app_tester.get_status_code());
                let regex = regex::bytes::Regex::new(utf8_text(pattern).unwrap()).unwrap();
                let stderr = app_tester.get_error_output();
                assert!(
                    regex.is_match(&stderr),
                    "stderr {:?} did not match {:?}",
                    stderr,
                    pattern
                );
            }
        }
    }
}

#[test]
#[serial_test::serial]
fn test_run_guess_name_from_dir_sanitizes_dir() {
    set_up();

    let tear_down = init_temp_composer(None, None, None, true);

    let dir_name = "_foo_--bar__baz.--..qux__";
    std::fs::create_dir(dir_name).unwrap();
    std::env::set_current_dir(dir_name).unwrap();

    PHP_SERVER
        .lock()
        .unwrap()
        .put("COMPOSER_DEFAULT_VENDOR".into(), ".vendorName".into());

    let mut app_tester = get_application_tester();
    let result = app_tester.run(non_interactive_input(vec![]), RunOptions::default());

    PHP_SERVER.lock().unwrap().clear("COMPOSER_DEFAULT_VENDOR");
    result.unwrap();

    assert_eq!(0, app_tester.get_status_code());

    let expected = serde_json::json!({
        "name": "vendor-name/foo-bar_baz.qux",
        "authors": [default_authors()],
        "require": [],
    });
    assert_eq!(
        expected,
        read_composer_json(&std::env::current_dir().unwrap())
    );

    drop(tear_down);
}

#[test]
#[serial_test::serial]
fn test_interactive_run() {
    set_up();

    let tear_down = init_temp_composer(None, None, None, true);
    let dir = tear_down.working_dir();
    std::fs::remove_file(dir.join("composer.json")).unwrap();
    std::fs::remove_file(dir.join("auth.json")).unwrap();

    let mut app_tester = get_application_tester();
    app_tester.set_inputs(vec![
        BString::from("vendor/pkg"),                  // Pkg name
        BString::from("my description"),              // Description
        BString::from("Mr. Test <test@example.org>"), // Author
        BString::from("stable"),                      // Minimum stability
        BString::from("library"),                     // Type
        BString::from("AGPL-3.0-only"),               // License
        BString::from("no"),                          // Define dependencies
        BString::from("no"),                          // Define dev dependencies
        BString::from("n"),                           // Add PSR-4 autoload mapping
        BString::from(""),                            // Confirm generation
    ]);

    app_tester
        .run(
            vec![(ParameterName::of("command"), InputValue::from("init"))],
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(0, app_tester.get_status_code());

    let expected = serde_json::json!({
        "name": "vendor/pkg",
        "description": "my description",
        "type": "library",
        "license": "AGPL-3.0-only",
        "authors": [{ "name": "Mr. Test", "email": "test@example.org" }],
        "minimum-stability": "stable",
        "require": [],
    });
    assert_eq!(expected, read_composer_json(&dir));
}

#[test]
fn test_format_authors() {
    set_up();

    let author_with_email = "John Smith <john@example.com>";
    let author_without_email = "John Smith";
    let command = InitCommand::new();

    let authors = command
        .__format_authors(bstr::BStr::new(author_with_email))
        .unwrap();
    let mut expected: indexmap::IndexMap<BString, PhpMixed> = indexmap::IndexMap::new();
    expected.insert("name".into(), PhpMixed::string(BString::from("John Smith")));
    expected.insert(
        "email".into(),
        PhpMixed::string(BString::from("john@example.com")),
    );
    assert_eq!(expected, authors[0]);

    let authors = command
        .__format_authors(bstr::BStr::new(author_without_email))
        .unwrap();
    let mut expected: indexmap::IndexMap<BString, PhpMixed> = indexmap::IndexMap::new();
    expected.insert("name".into(), PhpMixed::string(BString::from("John Smith")));
    assert_eq!(expected, authors[0]);
}

/// ref: InitCommandTest::testGetGitConfig.
///
/// Composer's own CI runs `git config --global user.name/user.email` before the test suite so a
/// global config is guaranteed to exist; here `HOME` is pointed at a throwaway directory carrying
/// its own `.gitconfig` with those keys so the test doesn't depend on (or mutate) the real user's
/// global git config.
#[test]
#[serial_test::serial]
fn test_get_git_config() {
    set_up();

    let home = tempfile::TempDir::new().unwrap();
    std::fs::write(
        home.path().join(".gitconfig"),
        "[user]\n\tname = Test User\n\temail = test-user@example.com\n",
    )
    .unwrap();
    let original_home = Platform::get_env("HOME");
    Platform::put_env("HOME", path_to_bytes(&home.path())).unwrap();
    let _restore_home = RestoreEnv::new("HOME", original_home);

    let command = InitCommand::new();
    let git_config = command.__get_git_config().unwrap();
    assert!(git_config.contains_key(bstr::B("user.name")));
    assert!(git_config.contains_key(bstr::B("user.email")));
}

#[test]
fn test_add_vendor_ignore() {
    set_up();

    let tmp = get_unique_tmp_directory();
    let ignore_file = tmp.path().join("ignore");

    let command = InitCommand::new();
    command
        .__add_vendor_ignore(&ignore_file, BStr::new("/vendor/"))
        .unwrap();
    assert!(std::path::Path::new(&ignore_file).exists());
    let content = bstr::BString::from(std::fs::read(&ignore_file).unwrap());
    assert!(content.contains_str("/vendor/"));
}

#[test]
fn test_has_vendor_ignore() {
    set_up();

    let tmp = get_unique_tmp_directory();
    let ignore_file = tmp.path().join("ignore");

    let command = InitCommand::new();
    assert!(!command.__has_vendor_ignore(&ignore_file, BStr::new("vendor")));
    command
        .__add_vendor_ignore(&ignore_file, BStr::new("/vendor/"))
        .unwrap();
    assert!(command.__has_vendor_ignore(&ignore_file, BStr::new("vendor")));
}

#[test]
fn test_add_vendor_ignore_keeps_trailing_newline() {
    set_up();

    let tmp = get_unique_tmp_directory();
    let ignore_file = tmp.path().join("ignore");
    std::fs::write(&ignore_file, "foo\n").unwrap();

    let command = InitCommand::new();
    command
        .__add_vendor_ignore(&ignore_file, BStr::new("/vendor/"))
        .unwrap();
    assert_eq!(
        "foo\n/vendor/\n",
        BString::from(std::fs::read(&ignore_file).unwrap())
    );
}

/// ref: InitCommandTest::provideExportIgnoreForLockfile
#[test]
fn test_export_ignore_for_lockfile() {
    set_up();

    let cases: Vec<(&BStr, Option<&BStr>, bool, &BStr)> = vec![
        (
            BStr::new("missing file"),
            None,
            false,
            BStr::new("composer.lock export-ignore\n"),
        ),
        (
            BStr::new("empty file"),
            Some(BStr::new("")),
            false,
            BStr::new("composer.lock export-ignore\n"),
        ),
        (
            BStr::new("no trailing newline"),
            Some(BStr::new("*.php diff=php")),
            false,
            BStr::new("*.php diff=php\ncomposer.lock export-ignore\n"),
        ),
        (
            BStr::new("already present"),
            Some(BStr::new("/composer.lock export-ignore\n")),
            true,
            BStr::new("/composer.lock export-ignore\n"),
        ),
        (
            BStr::new("present with crlf and trailing space"),
            Some(BStr::new("composer.lock -diff export-ignore \r\n")),
            true,
            BStr::new("composer.lock -diff export-ignore \r\n"),
        ),
        (
            BStr::new("bare lockfile line is left alone"),
            Some(BStr::new("composer.lock\n")),
            false,
            BStr::new("composer.lock\ncomposer.lock export-ignore\n"),
        ),
        (
            BStr::new("unset export-ignore is overridden"),
            Some(BStr::new("composer.lock -export-ignore\n")),
            false,
            BStr::new("composer.lock -export-ignore\ncomposer.lock export-ignore\n"),
        ),
        (
            BStr::new("similar paths are left alone"),
            Some(BStr::new("composer.lock.dist text\n")),
            false,
            BStr::new("composer.lock.dist text\ncomposer.lock export-ignore\n"),
        ),
    ];

    let lockfile = BStr::new("composer.lock");
    for (label, initial, detected, expected) in cases {
        let command = InitCommand::new();
        let tmp = get_unique_tmp_directory();
        let attributes_file = tmp.path().join(".gitattributes");
        if let Some(initial) = initial {
            std::fs::write(&attributes_file, initial).unwrap();
        }

        assert_eq!(
            detected,
            command.__has_export_ignore_for_lockfile(&attributes_file, lockfile),
            "{label:?}"
        );
        if !detected {
            command
                .__add_export_ignore_for_lockfile(&attributes_file, lockfile)
                .unwrap();
            assert!(
                command.__has_export_ignore_for_lockfile(&attributes_file, lockfile),
                "{label:?}"
            );
        }
        assert_eq!(
            expected,
            BString::from(std::fs::read(&attributes_file).unwrap()),
            "{label:?}"
        );
    }
}
