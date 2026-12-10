//! ref: composer/tests/Composer/Test/Command/PolicyCommandTest.php sha1:ceac16d1ef310107630ef30732b5bd1ec7a66496

use crate::test_case::{RunOptions, get_application_tester, init_temp_composer};
use bstr::{BStr, ByteSlice as _};
use shirabe::json::JsonFile;
use shirabe::util::Platform;
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, RuntimeException, error_message, path_from_bytes,
};
use shirabe_symfony_console::input::{InputValue, ParameterName};

/// `json_decode(file_get_contents($path), true)`.
fn read_json(path: impl AsRef<std::path::Path>) -> serde_json::Value {
    let json = JsonFile::new(path.as_ref(), None, None).unwrap();
    let read = json.read().unwrap();
    serde_json::from_slice(&JsonFile::encode(&read).unwrap()).unwrap()
}

fn policy_input(command: Vec<(&BStr, InputValue)>) -> Vec<(ParameterName, InputValue)> {
    let mut input = vec![(ParameterName::of("command"), InputValue::from("policy"))];
    input.extend(
        command
            .into_iter()
            .map(|(name, value)| (ParameterName::of(name), value)),
    );
    input
}

fn add_source_input(
    name: &BStr,
    arg1: &BStr,
    arg2: Option<&BStr>,
    extra: Vec<(&BStr, InputValue)>,
) -> Vec<(ParameterName, InputValue)> {
    let mut command = vec![
        (BStr::new("action"), InputValue::from("add-source")),
        (BStr::new("name"), InputValue::from(name)),
        (BStr::new("arg1"), InputValue::from(arg1)),
    ];
    if let Some(arg2) = arg2 {
        command.push((BStr::new("arg2"), InputValue::from(arg2)));
    }
    command.extend(extra);
    policy_input(command)
}

fn assert_command_is_successful(status_code: i32, message: &BStr) {
    assert_eq!(0, status_code, "{}", message.display_lossy());
}

fn run_expecting_runtime_exception(command: Vec<(ParameterName, InputValue)>) -> anyhow::Error {
    let _tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(command, RunOptions::default())
        .expect_err("expected RuntimeException");
    assert!(err.is_instanceof::<RuntimeException>(), "got: {:?}", err);
    err
}

fn assert_message_contains(err: &anyhow::Error, expected: &BStr) {
    assert!(
        error_message(err).contains_str(expected),
        "expected {:?}, got: {:?}",
        expected,
        err
    );
}

#[test]
#[serial_test::serial]
fn test_add_source_creates_new_list() {
    let _tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            add_source_input(
                BStr::new("my-list"),
                BStr::new("url"),
                Some(BStr::new("https://example.org/list.json")),
                vec![],
            ),
            RunOptions::default(),
        )
        .unwrap();

    assert_command_is_successful(status_code, app_tester.get_display().as_bstr());
    assert_eq!(
        serde_json::json!({
            "config": {
                "policy": {
                    "my-list": {
                        "sources": [
                            {"type": "url", "url": "https://example.org/list.json"},
                        ],
                    },
                },
            },
        }),
        read_json("composer.json")
    );
}

#[test]
#[serial_test::serial]
fn test_add_source_appends_to_existing_list() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "config": {
                "policy": {
                    "my-list": {
                        "block": true,
                        "sources": [
                            {"type": "url", "url": "https://first.example.org/list.json"},
                        ],
                    },
                },
            },
        })),
        None,
        None,
        true,
    );

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            add_source_input(
                BStr::new("my-list"),
                BStr::new("url"),
                Some(BStr::new("https://second.example.org/list.json")),
                vec![],
            ),
            RunOptions::default(),
        )
        .unwrap();

    assert_command_is_successful(status_code, app_tester.get_display().as_bstr());
    assert_eq!(
        serde_json::json!({
            "config": {
                "policy": {
                    "my-list": {
                        "block": true,
                        "sources": [
                            {"type": "url", "url": "https://first.example.org/list.json"},
                            {"type": "url", "url": "https://second.example.org/list.json"},
                        ],
                    },
                },
            },
        }),
        read_json("composer.json")
    );
}

#[test]
#[serial_test::serial]
fn test_add_source_is_noop_when_url_already_present() {
    let _tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "config": {
                "policy": {
                    "my-list": {
                        "sources": [
                            {"type": "url", "url": "https://example.org/list.json"},
                        ],
                    },
                },
            },
        })),
        None,
        None,
        true,
    );

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            add_source_input(
                BStr::new("my-list"),
                BStr::new("url"),
                Some(BStr::new("https://example.org/list.json")),
                vec![],
            ),
            RunOptions::default(),
        )
        .unwrap();

    assert_command_is_successful(status_code, BStr::new(""));
    assert!(
        app_tester.get_display().contains_str("already present"),
        "{}",
        app_tester.get_display().display_lossy()
    );
    let json = read_json("composer.json");
    assert_eq!(
        1,
        json["config"]["policy"]["my-list"]["sources"]
            .as_array()
            .unwrap()
            .len()
    );
}

#[test]
#[serial_test::serial]
fn test_add_source_with_json() {
    let _tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            add_source_input(
                BStr::new("my-list"),
                BStr::new(r#"{"type":"url","url":"https://example.org/list.json"}"#),
                None,
                vec![],
            ),
            RunOptions::default(),
        )
        .unwrap();

    assert_command_is_successful(status_code, app_tester.get_display().as_bstr());
    assert_eq!(
        serde_json::json!({
            "config": {
                "policy": {
                    "my-list": {
                        "sources": [
                            {"type": "url", "url": "https://example.org/list.json"},
                        ],
                    },
                },
            },
        }),
        read_json("composer.json")
    );
}

#[test]
#[serial_test::serial]
fn test_add_source_with_global_flag_writes_to_home_config_json() {
    let _tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, true);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            add_source_input(
                BStr::new("my-list"),
                BStr::new("url"),
                Some(BStr::new("https://example.org/list.json")),
                vec![(BStr::new("--global"), InputValue::from(true))],
            ),
            RunOptions::default(),
        )
        .unwrap();

    assert_command_is_successful(status_code, app_tester.get_display().as_bstr());

    let global_config_path =
        path_from_bytes(&Platform::get_env("COMPOSER_HOME").unwrap()).join("config.json");
    assert!(
        global_config_path.exists(),
        "{} does not exist",
        global_config_path.display()
    );
    assert_eq!(
        serde_json::json!({
            "config": {
                "policy": {
                    "my-list": {
                        "sources": [
                            {"type": "url", "url": "https://example.org/list.json"},
                        ],
                    },
                },
            },
        }),
        read_json(&global_config_path)
    );

    // local composer.json should be untouched
    assert_eq!(serde_json::json!([]), read_json("composer.json"));
}

#[test]
#[serial_test::serial]
fn test_add_source_with_file_flag_writes_to_custom_file() {
    let _tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, true);
    std::fs::write("alt.composer.json", "{\n}\n").unwrap();

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            add_source_input(
                BStr::new("my-list"),
                BStr::new("url"),
                Some(BStr::new("https://example.org/list.json")),
                vec![(BStr::new("--file"), InputValue::from("alt.composer.json"))],
            ),
            RunOptions::default(),
        )
        .unwrap();

    assert_command_is_successful(status_code, app_tester.get_display().as_bstr());

    assert_eq!(
        serde_json::json!({
            "config": {
                "policy": {
                    "my-list": {
                        "sources": [
                            {"type": "url", "url": "https://example.org/list.json"},
                        ],
                    },
                },
            },
        }),
        read_json("alt.composer.json")
    );

    // primary composer.json should be untouched
    assert_eq!(serde_json::json!([]), read_json("composer.json"));
}

#[test]
#[serial_test::serial]
fn test_add_source_rejects_built_in_list_name() {
    let err = run_expecting_runtime_exception(add_source_input(
        BStr::new("advisories"),
        BStr::new("url"),
        Some(BStr::new("https://example.org/list.json")),
        vec![],
    ));
    assert_message_contains(
        &err,
        BStr::new("Built-in dependency policy \"advisories\" does not support sources"),
    );
}

#[test]
#[serial_test::serial]
fn test_add_source_rejects_ignore_unreachable_name() {
    let err = run_expecting_runtime_exception(add_source_input(
        BStr::new("ignore-unreachable"),
        BStr::new("url"),
        Some(BStr::new("https://example.org/list.json")),
        vec![],
    ));
    assert_message_contains(&err, BStr::new("reserved prefix \"ignore\""));
}

#[test]
#[serial_test::serial]
fn test_add_source_rejects_non_https_url() {
    let err = run_expecting_runtime_exception(add_source_input(
        BStr::new("my-list"),
        BStr::new("url"),
        Some(BStr::new("http://insecure.example.org/list.json")),
        vec![],
    ));
    assert_message_contains(&err, BStr::new("must start with \"https://\""));
}

#[test]
#[serial_test::serial]
fn test_add_source_rejects_unsupported_type() {
    let err = run_expecting_runtime_exception(add_source_input(
        BStr::new("my-list"),
        BStr::new("file"),
        Some(BStr::new("https://example.org/list.json")),
        vec![],
    ));
    assert_message_contains(&err, BStr::new("Unsupported source type"));
}

#[test]
#[serial_test::serial]
fn test_add_source_rejects_name_containing_dot() {
    let err = run_expecting_runtime_exception(add_source_input(
        BStr::new("bad.name"),
        BStr::new("url"),
        Some(BStr::new("https://example.org/list.json")),
        vec![],
    ));
    assert_message_contains(
        &err,
        BStr::new("Invalid dependency policy name \"bad.name\""),
    );
}

#[test]
#[serial_test::serial]
fn test_add_source_rejects_json_missing_url() {
    let err = run_expecting_runtime_exception(add_source_input(
        BStr::new("my-list"),
        BStr::new(r#"{"type":"url"}"#),
        None,
        vec![],
    ));
    assert_message_contains(&err, BStr::new("missing a string \"url\""));
}

#[test]
#[serial_test::serial]
fn test_unknown_action_throws() {
    let _tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, true);

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            policy_input(vec![(BStr::new("action"), InputValue::from("bogus"))]),
            RunOptions::default(),
        )
        .expect_err("expected InvalidArgumentException");
    assert!(
        err.is_instanceof::<InvalidArgumentException>(),
        "got: {:?}",
        err
    );
    assert_message_contains(&err, BStr::new("Unknown action"));
}
