//! ref: composer/tests/Composer/Test/Command/ExecCommandTest.php sha1:9ecbe28b81b78148282dd842b32144cbb1f5dedb

use crate::test_case::{
    RunOptions, create_installed_json, get_application_tester, get_package, init_temp_composer,
};
use bstr::ByteSlice as _;
use shirabe::installer::BinaryInstaller;
use shirabe::io::NullIO;
use shirabe_php_shim::{bformat, error_message, trim};
use shirabe_symfony_console::input::{InputValue, ParameterName};

/// ref: ExecCommandTest::testExecFindsInstalledBinaryOnPath
#[test]
#[serial_test::serial]
fn test_exec_finds_installed_binary_on_path() {
    let tear_down = init_temp_composer(None, None, None, true);
    let directory = tear_down.working_dir();
    let package = get_package("vendor/tool", "1.0.0");
    package.__set_binaries(vec!["fixture-tool".into()]);
    create_installed_json(std::slice::from_ref(&package), &[], true);
    std::fs::write(
        "vendor/vendor/tool/fixture-tool",
        r#"<?php file_put_contents("binary-result.txt", "executed");"#,
    )
    .unwrap();
    let mut installer = BinaryInstaller::new(
        std::rc::Rc::new(NullIO::new()),
        "vendor/bin".into(),
        "auto".into(),
        None,
        None,
    );
    installer
        .install_binaries(package, std::path::Path::new("vendor/vendor/tool"), true)
        .unwrap();
    // PHP runs `[PHP_BINARY, 'bin/composer', ...]`.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_shirabe"))
        .args(["exec", "fixture-tool", "--no-interaction"])
        .current_dir(directory)
        .output()
        .unwrap();

    assert_eq!(
        Some(0),
        output.status.code(),
        "{:?}",
        output.stderr.as_bstr()
    );
    assert_eq!(
        b"executed".as_slice(),
        std::fs::read("binary-result.txt").unwrap()
    );
}

/// ref: ExecCommandTest::testListThrowsIfNoBinariesExist
#[test]
#[serial_test::serial]
fn test_list_throws_if_no_binaries_exist() {
    let tear_down = init_temp_composer(Some(&serde_json::json!({})), None, None, false);
    let composer_dir = tear_down.working_dir();

    let composer_bin_dir = composer_dir.join("vendor/bin");

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            vec![
                (ParameterName::of("command"), InputValue::from("exec")),
                (ParameterName::of("--list"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .expect_err("exec --list with no binaries should raise a RuntimeException");

    assert!(
        error_message(&err).contains_str(bformat!(
            "No binaries found in composer.json or in bin-dir ({composer_bin_dir})"
        )),
        "expected RuntimeException about no binaries, got: {:?}",
        error_message(&err),
    );

    drop(tear_down);
}

/// ref: ExecCommandTest::testList
#[test]
#[serial_test::serial]
fn test_list() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "bin": [
                "a",
            ],
        })),
        None,
        None,
        false,
    );
    let composer_dir = tear_down.working_dir();

    let composer_bin_dir = composer_dir.join("vendor/bin");
    std::fs::create_dir_all(&composer_bin_dir).unwrap();
    std::fs::write(composer_bin_dir.join("b"), "").unwrap();
    std::fs::write(composer_bin_dir.join("b.bat"), "").unwrap();
    std::fs::write(composer_bin_dir.join("c"), "").unwrap();

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![
                (ParameterName::of("command"), InputValue::from("exec")),
                (ParameterName::of("--list"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .unwrap();

    let output = app_tester.get_display();

    assert_eq!("Available binaries:\n- b\n- c\n- a (local)", trim(&output));

    drop(tear_down);
}
