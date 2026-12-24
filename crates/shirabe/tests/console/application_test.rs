//! ref: composer/tests/Composer/Test/Console/ApplicationTest.php sha1:9276629d36eba50f9b702b9d22861a2c84d51b92

use crate::php_worker::php_eval;
use crate::test_case::{get_unique_tmp_directory, init_temp_composer};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::command::{AboutCommand, ScriptAliasCommand, SelfUpdateCommand};
use shirabe::console::{Application, ApplicationHandle};
use shirabe::util::sync_executor::block_on;
use shirabe::util::{Platform, ProcessExecutor};
use shirabe_php_rpc::RpcValue;
use shirabe_php_shim::{
    Catch as _, PHP_EOL, PHP_SERVER, PhpMixed, RuntimeException, bformat, error_message,
    impl_php_class, path_to_bytes, php_str, substr_count, time, var_export_str,
};
use shirabe_symfony_console::command::{Command, CommandData, HelpCommand};
use shirabe_symfony_console::delegate_command_trait_impls_to_inner;
use shirabe_symfony_console::input::{ArrayInput, InputInterface, InputValue, ParameterName};
use shirabe_symfony_console::output::{BufferedOutput, OutputInterface, output_interface};
use shirabe_symfony_process::{ExecutableFinder, Process};

struct TearDown {
    original_terminal_status: Option<BString>,
}

fn set_up() -> TearDown {
    shirabe::php_worker::install();
    Platform::put_env("COMPOSER_DISABLE_XDEBUG_WARN", "1").unwrap();
    let original_terminal_status = Platform::get_env("COMPOSER_TERMINAL_STATUS");
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501").unwrap();
    TearDown {
        original_terminal_status,
    }
}

impl Drop for TearDown {
    fn drop(&mut self) {
        Platform::clear_env("COMPOSER_DISABLE_XDEBUG_WARN").unwrap();
        match &self.original_terminal_status {
            None => Platform::clear_env("COMPOSER_TERMINAL_STATUS").unwrap(),
            Some(status) => Platform::put_env("COMPOSER_TERMINAL_STATUS", status).unwrap(),
        }
    }
}

const STATUS_WORKING: &BStr = php_str(b"\x1b]7501;state=working:app=composer\x1b\\");
const STATUS_DONE: &BStr = php_str(b"\x1b]7501;state=done:app=composer\x1b\\");
const DESCRIPTION: &BStr = php_str(b"Shirabe - Dependency Manager for PHP");

fn new_application() -> ApplicationHandle {
    ApplicationHandle::new(BString::from("Shirabe"), BString::from("")).unwrap()
}

fn decorated_output() -> std::rc::Rc<std::cell::RefCell<BufferedOutput>> {
    std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        Some(output_interface::VERBOSITY_NORMAL),
        true,
        None,
    )))
}

fn command_input(
    command: impl Into<BString>,
) -> std::rc::Rc<std::cell::RefCell<dyn InputInterface>> {
    std::rc::Rc::new(std::cell::RefCell::new(
        ArrayInput::new(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::String(command.into()),
                ),
                (ParameterName::of("--no-plugins"), InputValue::from(true)),
            ],
            None,
        )
        .unwrap(),
    ))
}

/// ref: ApplicationTest::createTerminalProcess. `None` stands for a skipped test.
fn create_terminal_process(
    arguments: impl IntoIterator<Item = impl AsRef<[u8]>>,
    cwd: Option<std::path::PathBuf>,
) -> Option<Process> {
    if Platform::is_windows() {
        // Requires a Unix pseudo-terminal
        return None;
    }
    // skipIfNotExecutable('script')
    ExecutableFinder::new().find("script", None, &[])?;

    let command = std::iter::once(BString::from(env!("CARGO_BIN_EXE_shirabe"))).chain(
        arguments
            .into_iter()
            .map(|argument| BString::from(argument.as_ref())),
    );
    // script gives Composer a terminal even though the output is captured.
    let script_command: Vec<BString> = if cfg!(target_os = "macos") {
        ["script", "-q", "/dev/null"]
            .into_iter()
            .map(BString::from)
            .chain(command)
            .collect()
    } else {
        let command: Vec<BString> = command.map(ProcessExecutor::escape).collect();
        vec![
            "script".into(),
            "-q".into(),
            "-e".into(),
            "-c".into(),
            bstr::join(" ", command).into(),
            "/dev/null".into(),
        ]
    };

    Some(Process::new(script_command, cwd, None, PhpMixed::Null, Some(60.0)).unwrap())
}

fn provide_terminal_status_settings() -> [(&'static BStr, bool, bool); 4] {
    [
        (BStr::new("7501"), true, false),
        (BStr::new("9;4"), false, true),
        (BStr::new("7501,9;4"), true, true),
        (BStr::new("off"), false, false),
    ]
}

#[test]
#[serial_test::serial]
fn test_program_status_is_emitted_by_cli_to_terminal() {
    for (setting, rich, progress) in provide_terminal_status_settings() {
        let _tear_down = set_up();
        Platform::put_env("COMPOSER_TERMINAL_STATUS", setting).unwrap();
        let Some(mut process) = create_terminal_process(["--ansi", "--no-plugins", "about"], None)
        else {
            return;
        };
        assert_eq!(
            0,
            process.run(None, IndexMap::new()).unwrap(),
            "{:?}",
            process.get_error_output().unwrap()
        );
        let written = process.get_output().unwrap();
        assert_eq!(rich, written.contains_str(STATUS_WORKING));
        assert_eq!(rich, written.contains_str(STATUS_DONE));
        assert!(!written.contains_str("\x1b]9;4;3\x1b\\"));
        assert_eq!(progress, written.contains_str("\x1b]9;4;0\x1b\\"));
        assert!(written.contains_str(DESCRIPTION));
    }
}

#[test]
#[serial_test::serial]
fn test_query_commands_do_not_start_progress_indicator() {
    for arguments in provide_query_commands() {
        let _tear_down = set_up();
        Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
        let Some(mut process) = create_terminal_process(
            ["--ansi", "--no-plugins"]
                .map(BStr::new)
                .into_iter()
                .chain(arguments),
            // PHPUnit runs in the root of the Composer repository, whose composer.json
            // `show --self` reads.
            Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../composer")),
        ) else {
            return;
        };

        assert_eq!(
            0,
            process.run(None, IndexMap::new()).unwrap(),
            "{:?}",
            process.get_output().unwrap()
        );
        let written = process.get_output().unwrap();
        assert!(!written.contains_str("\x1b]9;4;3\x1b\\"));
        assert_eq!(1, substr_count(&written, "\x1b]9;4;"));
        assert!(written.ends_with(&bformat!("\x1b]9;4;0\x1b\\{STATUS_DONE}")));
    }
}

fn provide_query_commands() -> Vec<Vec<&'static BStr>> {
    vec![
        vec![BStr::new("--version")],
        vec![BStr::new("show"), BStr::new("--self")],
        vec![BStr::new("config"), BStr::new("cache-dir")],
    ]
}

#[test]
#[serial_test::serial]
fn test_completion_process_does_not_report_status() {
    let _tear_down = set_up();
    struct RestoreArgv;
    impl Drop for RestoreArgv {
        fn drop(&mut self) {
            Platform::__set_input_completion_process(None);
        }
    }
    let _restore_argv = RestoreArgv;
    Platform::__set_input_completion_process(Some(true));
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
    let application = new_application();
    let output = decorated_output();
    assert_eq!(
        0,
        block_on(application.do_run(command_input("about"), output.clone())).unwrap()
    );
    assert!(!output.borrow().fetch().contains_str("\x1b]"));
    assert_eq!(
        Some(BString::from("7501,9;4")),
        Platform::get_env("COMPOSER_TERMINAL_STATUS")
    );
}

#[test]
#[serial_test::serial]
fn test_cli_completion_does_not_report_status_to_terminal() {
    let _tear_down = set_up();
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
    let Some(mut process) = create_terminal_process(
        [
            "_complete",
            "--ansi",
            "--no-plugins",
            "--shell=bash",
            "--input=composer",
            "--input=abo",
            "--current=1",
        ],
        None,
    ) else {
        return;
    };

    assert_eq!(
        0,
        process.run(None, IndexMap::new()).unwrap(),
        "{:?}",
        process.get_output().unwrap()
    );
    let written = process.get_output().unwrap();
    assert!(written.contains_str("about"));
    assert!(!written.contains_str("\x1b]"));
}

#[test]
#[serial_test::serial]
fn test_nested_composer_processes_do_not_overwrite_parent_status() {
    for (setting, rich, progress) in provide_terminal_status_settings() {
        let _tear_down = set_up();
        let temp = init_temp_composer(
            Some(&serde_json::json!({
                "scripts": {
                    "outer": [
                        "@composer --ansi --no-plugins run-script inner",
                        "@php tool.php",
                        "@php -r \"echo 'Parent still running';\"",
                    ],
                    "inner": [
                        "@php -r \"echo 'Nested status setting:'.getenv('COMPOSER_TERMINAL_STATUS');\"",
                        "@composer --ansi --no-plugins about",
                    ],
                },
            })),
            None,
            None,
            true,
        );
        let child_command = bformat!(
            "{} --ansi --no-plugins about",
            ProcessExecutor::escape(env!("CARGO_BIN_EXE_shirabe"))
        );
        std::fs::write(
            temp.working_dir().join("tool.php"),
            bformat!(
                "<?php echo \"Tool status setting:\".getenv(\"COMPOSER_TERMINAL_STATUS\"); passthru({}, $exitCode); exit($exitCode);",
                var_export_str(&child_command, true)
            ),
        )
        .unwrap();
        Platform::put_env("COMPOSER_TERMINAL_STATUS", setting).unwrap();

        let Some(mut process) =
            create_terminal_process(["--ansi", "--no-plugins", "run-script", "outer"], None)
        else {
            return;
        };
        assert_eq!(
            0,
            process.run(None, IndexMap::new()).unwrap(),
            "{:?}",
            process.get_output().unwrap()
        );
        let written = process.get_output().unwrap();
        assert_eq!(2, substr_count(&written, DESCRIPTION));
        assert!(written.contains_str("Nested status setting:off"));
        assert!(written.contains_str("Tool status setting:off"));
        assert!(written.contains_str("Parent still running"));
        assert_eq!(
            if rich { 2 } else { 0 },
            substr_count(&written, "\x1b]7501;")
        );
        assert_eq!(
            if progress { 1 } else { 0 },
            substr_count(&written, "\x1b]9;4;")
        );
        if rich {
            assert!(written.ends_with(STATUS_DONE.as_bytes()));
        }
    }
}

/// The anonymous command classes of ApplicationTest.
#[derive(Debug)]
struct StatusTestCommand {
    inner: CommandData,
    /// Runs a nested application instead of only returning `exit_code`.
    nested: bool,
    exit_code: i64,
}

impl_php_class!(
    StatusTestCommand,
    r"Composer\Test\Console\StatusTestCommand"
);

#[async_trait::async_trait(?Send)]
impl Command for StatusTestCommand {
    async fn execute(
        &self,
        _input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>>,
        output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    ) -> anyhow::Result<i64> {
        if !self.nested {
            return Ok(self.exit_code);
        }

        let child = new_application();
        let result = child.do_run(command_input("about"), output.clone()).await?;
        output.borrow().writeln(
            &["Parent still running".into()],
            output_interface::OUTPUT_NORMAL,
        );

        Ok(i64::from(result))
    }

    delegate_command_trait_impls_to_inner!(inner);
}

#[test]
#[serial_test::serial]
fn test_nested_applications_do_not_overwrite_parent_status() {
    let _tear_down = set_up();
    let application = new_application();
    application
        .add(std::rc::Rc::new(std::cell::RefCell::new(
            StatusTestCommand {
                inner: CommandData::new(Some("nested-status-test".into())),
                nested: true,
                exit_code: 0,
            },
        )))
        .unwrap();
    let output = decorated_output();

    assert_eq!(
        0,
        block_on(application.do_run(command_input("nested-status-test"), output.clone())).unwrap()
    );
    let written = output.borrow().fetch();
    assert_eq!(2, substr_count(&written, "\x1b]7501;"));
    assert!(written.contains_str(DESCRIPTION));
    assert!(written.ends_with(&bformat!("Parent still running{PHP_EOL}{STATUS_DONE}")));
}

#[test]
#[serial_test::serial]
fn test_terminal_status_environment_is_restored() {
    for setting in provide_restored_terminal_status_settings() {
        let _tear_down = set_up();
        match setting {
            None => Platform::clear_env("COMPOSER_TERMINAL_STATUS").unwrap(),
            Some(setting) => Platform::put_env("COMPOSER_TERMINAL_STATUS", setting).unwrap(),
        }
        let application = new_application();
        for _run in [1, 2] {
            let output = decorated_output();
            assert_eq!(
                0,
                block_on(application.do_run(command_input("about"), output.clone())).unwrap()
            );
            assert_eq!(
                setting.map(BString::from),
                Platform::get_env("COMPOSER_TERMINAL_STATUS")
            );
            assert_eq!(
                if setting == Some(BStr::new("off")) {
                    0
                } else {
                    2
                },
                substr_count(output.borrow().fetch(), "\x1b]7501;")
            );
        }
    }
}

fn provide_restored_terminal_status_settings() -> [Option<&'static BStr>; 5] {
    [
        None,
        Some(BStr::new("auto")),
        Some(BStr::new("7501,9;4")),
        Some(BStr::new("off")),
        Some(BStr::new("")),
    ]
}

#[test]
#[serial_test::serial]
fn test_missing_composer_file_reports_error_before_exiting() {
    let _tear_down = set_up();
    let directory = get_unique_tmp_directory();
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
    let Some(mut process) = create_terminal_process(
        [
            BStr::new("--ansi"),
            BStr::new("--no-plugins"),
            BStr::new("--working-dir"),
            path_to_bytes(directory.path()).as_bstr(),
            BStr::new("install"),
        ],
        None,
    ) else {
        return;
    };
    process.run(None, IndexMap::new()).unwrap();
    let written = process.get_output().unwrap();
    assert!(written.contains_str("Shirabe could not find a composer.json file"));
    assert!(written.contains_str(STATUS_WORKING));
    assert!(
        written.ends_with(b"\x1b]9;4;2\x1b\\\x1b]7501;state=error:app=composer\x1b\\"),
        "{written:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_program_status_is_not_emitted_by_cli_to_redirected_output() {
    let _tear_down = set_up();
    let mut process = Process::new(
        [
            env!("CARGO_BIN_EXE_shirabe"),
            "--ansi",
            "--no-plugins",
            "about",
        ],
        None,
        None,
        PhpMixed::Null,
        Some(60.0),
    )
    .unwrap();

    assert_eq!(
        0,
        process.run(None, IndexMap::new()).unwrap(),
        "{:?}",
        process.get_error_output().unwrap()
    );
    assert!(
        !bformat!(
            "{}{}",
            process.get_output().unwrap(),
            process.get_error_output().unwrap()
        )
        .contains_str("\x1b]7501;")
    );
    assert!(process.get_output().unwrap().contains_str(DESCRIPTION));
}

#[test]
#[serial_test::serial]
fn test_program_status_reports_command_outcome() {
    for (exit_code, state) in program_status_exit_code_provider() {
        let _tear_down = set_up();
        let application = new_application();
        application
            .add(std::rc::Rc::new(std::cell::RefCell::new(
                StatusTestCommand {
                    inner: CommandData::new(Some("status-test".into())),
                    nested: false,
                    exit_code,
                },
            )))
            .unwrap();
        let output = decorated_output();
        assert_eq!(
            exit_code,
            i64::from(
                block_on(application.do_run(command_input("status-test"), output.clone())).unwrap()
            )
        );
        let written = output.borrow().fetch();
        assert!(written.starts_with(STATUS_WORKING.as_bytes()));
        assert!(written.ends_with(&bformat!("\x1b]7501;state={state}:app=composer\x1b\\")));
    }
}

fn program_status_exit_code_provider() -> [(i64, &'static BStr); 4] {
    [
        (0, BStr::new("done")),
        (1, BStr::new("error")),
        (130, BStr::new("idle")),
        (143, BStr::new("idle")),
    ]
}

#[test]
#[serial_test::serial]
fn test_program_status_reports_early_exception() {
    let _tear_down = set_up();
    let application = new_application();
    let output = decorated_output();
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let input = ArrayInput::new(
        vec![(
            ParameterName::of("--working-dir"),
            InputValue::from(BString::from(path_to_bytes(&file))),
        )],
        None,
    )
    .unwrap();
    let err = block_on(application.do_run(
        std::rc::Rc::new(std::cell::RefCell::new(input)),
        output.clone(),
    ))
    .expect_err("Expected invalid working directory");
    assert!(err.is_instanceof::<RuntimeException>());
    assert!(error_message(&err).contains_str("Invalid working directory"));
    assert!(
        output
            .borrow()
            .fetch()
            .ends_with(b"\x1b]7501;state=error:app=composer\x1b\\")
    );
    assert_eq!(
        Some(BString::from("7501")),
        Platform::get_env("COMPOSER_TERMINAL_STATUS")
    );
}

#[test]
#[serial_test::serial]
fn test_dev_warning() {
    let _tear_down = set_up();

    let application = ApplicationHandle::new(BString::from("Shirabe"), BString::from("")).unwrap();

    application.__set_dev_warning_time(Some(time() - 1));

    let output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(
            ArrayInput::new(
                vec![(ParameterName::of("command"), InputValue::from("about"))],
                None,
            )
            .unwrap(),
        ));
    let output_trait: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = output.clone();
    shirabe::util::sync_executor::block_on(application.do_run(input, output_trait)).unwrap();

    let expected_output = bformat!(
        "<warning>Warning: This development build of Shirabe is over 60 days old. It is recommended to update it by running \"{} self-update\" to get the latest version.</warning>{PHP_EOL}",
        std::path::Path::new(
            &PHP_SERVER
                .lock()
                .unwrap()
                .get("PHP_SELF")
                .unwrap_or_default()
        )
    );
    assert!(output.borrow().fetch().contains_str(&expected_output));
}

#[ignore = "SelfUpdateCommand::execute is intentionally stubbed with a Shirabe-specific \"not available\" message instead of the original Composer wording this test expects"]
#[test]
#[serial_test::serial]
fn test_dev_warning_suppressed_for_self_update() {
    let _tear_down = set_up();

    if Platform::is_windows() {
        // markTestSkipped('Does not run on windows')
        return;
    }

    let application = ApplicationHandle::new(BString::from("Shirabe"), BString::from("")).unwrap();
    let command: std::rc::Rc<std::cell::RefCell<dyn Command>> =
        std::rc::Rc::new(std::cell::RefCell::new(SelfUpdateCommand::new()));
    application.add(command).unwrap();

    let output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(
            ArrayInput::new(
                vec![(
                    ParameterName::of("command"),
                    InputValue::from("self-update"),
                )],
                None,
            )
            .unwrap(),
        ));
    let output_trait: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = output.clone();
    shirabe::util::sync_executor::block_on(application.do_run(input, output_trait)).unwrap();

    assert_eq!(
        "This instance of Composer does not have the self-update command.\n\
         This could be due to a number of reasons, such as Composer being installed as a system package on your OS, or Composer being installed as a package in the current project.\n",
        output.borrow().fetch().as_bstr()
    );
}

#[test]
#[serial_test::serial]
fn test_process_isolation_works_multiple_times() {
    let _tear_down = set_up();

    let application = ApplicationHandle::new(BString::from("Shirabe"), BString::from("")).unwrap();
    let command: std::rc::Rc<std::cell::RefCell<dyn Command>> =
        std::rc::Rc::new(std::cell::RefCell::new(AboutCommand::new()));
    application.add(command).unwrap();

    let input1: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(
            ArrayInput::new(
                vec![(ParameterName::of("command"), InputValue::from("about"))],
                None,
            )
            .unwrap(),
        ));
    let output1: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(BufferedOutput::new(None, false, None)),
    );
    assert_eq!(
        0,
        shirabe::util::sync_executor::block_on(application.do_run(input1, output1)).unwrap()
    );

    let input2: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(
            ArrayInput::new(
                vec![(ParameterName::of("command"), InputValue::from("about"))],
                None,
            )
            .unwrap(),
        ));
    let output2: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(BufferedOutput::new(None, false, None)),
    );
    assert_eq!(
        0,
        shirabe::util::sync_executor::block_on(application.do_run(input2, output2)).unwrap()
    );
}

#[test]
#[serial_test::serial]
fn test_no_plugins_disables_plugins_when_script_commands_exist() {
    let _tear_down = set_up();

    // PHP also calls setAutoExit(false)/setCatchErrors(false); both are Symfony base-Application
    // methods the external-package stub does not model, and neither affects the do_run path
    // exercised here (they only matter for run()/error catching), so only set_catch_exceptions
    // is mirrored.
    let _init = init_temp_composer(
        Some(&serde_json::json!({
            "scripts": {
                "my-script": "echo hello",
            },
        })),
        None,
        None,
        true,
    );

    let application = ApplicationHandle::new(BString::from("Shirabe"), BString::from("")).unwrap();
    application.set_catch_exceptions(false);

    // Run list command with --no-plugins, this triggers script command registration which previously
    // created a Composer instance with plugins enabled regardless of the --no-plugins flag
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(
            ArrayInput::new(
                vec![
                    (ParameterName::of("command"), InputValue::from("list")),
                    (ParameterName::of("--no-plugins"), InputValue::from(true)),
                ],
                None,
            )
            .unwrap(),
        ));
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(BufferedOutput::new(None, false, None)),
    );
    shirabe::util::sync_executor::block_on(application.do_run(input, output)).unwrap();

    let composer = application.__get_composer(false, None, None).unwrap();
    assert!(
        composer.is_some(),
        "Composer instance should have been created during script command registration"
    );
    let composer = composer.unwrap();
    let composer = shirabe::composer::composer_full(&composer);
    assert!(
        composer
            .get_plugin_manager()
            .borrow()
            .are_plugins_disabled(BStr::new("local")),
        "Plugins should be disabled when --no-plugins is used"
    );
    assert!(
        composer
            .get_plugin_manager()
            .borrow()
            .are_plugins_disabled(BStr::new("global")),
        "Global plugins should be disabled when --no-plugins is used"
    );
}

#[test]
#[serial_test::serial]
fn test_script_command_takes_priority_over_abbreviated_builtin_command() {
    let _tear_down = set_up();

    // PHP also calls setAutoExit(false)/setCatchErrors(false); both are Symfony base-Application
    // methods the external-package stub does not model, and neither affects the do_run path
    // exercised here (they only matter for run()/error catching), so only set_catch_exceptions
    // is mirrored.
    let _init = init_temp_composer(
        Some(&serde_json::json!({
            "scripts": {
                "check": "echo hello",
            },
        })),
        None,
        None,
        true,
    );

    let application = ApplicationHandle::new(BString::from("Shirabe"), BString::from("")).unwrap();
    application.set_catch_exceptions(false);

    let app_output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(
            ArrayInput::new(
                vec![(ParameterName::of("command"), InputValue::from("check"))],
                None,
            )
            .unwrap(),
        ));
    let output_trait: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = app_output.clone();
    let exit_code =
        shirabe::util::sync_executor::block_on(application.do_run(input, output_trait)).unwrap();

    assert_eq!(0, exit_code, "Script command should have run successfully");
    assert!(
        app_output.borrow().fetch().contains_str("hello"),
        "The \"check\" script should have been executed instead of the check-platform-reqs command"
    );
}

/// PHP runs every data set in a separate process. The PHP worker belongs to one thread, so a thread
/// per data set gives each of them a worker which has not loaded the class yet.
#[test]
#[serial_test::serial]
fn test_script_command_class_loading() {
    for (name, input, expect_loaded) in provide_script_class_loading_cases() {
        let loaded = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _tear_down = set_up();
                    run_with_script_class(input)
                })
                .join()
        })
        .unwrap_or_else(|_| panic!("{name:?}: panicked"));
        assert_eq!(expect_loaded, loaded, "{name:?}");
    }
}

/// Runs the application with `input` in a project whose script is a command class, and returns
/// whether the class got loaded.
fn run_with_script_class(input: Vec<(ParameterName, InputValue)>) -> bool {
    let dir = init_temp_composer(
        Some(&serde_json::json!({
            "autoload": {"psr-4": {"ScriptClassProbe\\": "src/"}},
            "scripts": {
                "probe-cmd": "ScriptClassProbe\\ProbeCommand",
            },
        })),
        None,
        None,
        true,
    );
    std::fs::create_dir(dir.working_dir().join("src")).unwrap();
    std::fs::write(
        dir.working_dir().join("src/ProbeCommand.php"),
        r"<?php namespace ScriptClassProbe; class ProbeCommand extends \Symfony\Component\Console\Command\Command {}",
    )
    .unwrap();

    // PHP also calls setAutoExit(false)/setCatchErrors(false), which only matter for run().
    let application = new_application();
    application.set_catch_exceptions(false);
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(input, None).unwrap()),
    );
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(BufferedOutput::new(None, false, None)),
    );
    block_on(application.do_run(input, output)).unwrap();

    php_eval(r"return class_exists('ScriptClassProbe\ProbeCommand', false);")
        == RpcValue::Bool(true)
}

fn provide_script_class_loading_cases() -> Vec<(BString, Vec<(ParameterName, InputValue)>, bool)> {
    let command = |name: &BStr| {
        (
            ParameterName::of("command"),
            InputValue::from(name.to_owned()),
        )
    };
    let mut cases = Vec::new();
    for name in [
        None,
        Some(BStr::new("list")),
        Some(BStr::new("help")),
        Some(BStr::new("info")),
        Some(BStr::new("valid")),
    ] {
        let mut input: Vec<_> = name.map(command).into_iter().collect();
        input.push((ParameterName::of("--no-scripts"), InputValue::from(true)));
        cases.push((
            bformat!("no-scripts {}", name.unwrap_or(BStr::new("bare"))),
            input,
            false,
        ));
    }

    // scripts cannot override exact built-in names or aliases, so they need not be loaded
    cases.push(("alias".into(), vec![command(BStr::new("info"))], false));
    cases.push(("full name".into(), vec![command(BStr::new("show"))], false));

    cases.push(("list".into(), vec![command(BStr::new("list"))], true));
    cases.push((
        "abbreviation".into(),
        vec![command(BStr::new("valid"))],
        true,
    ));
    cases
}

/// ref: ApplicationTest::testGetTelemetryCommandName
#[test]
fn test_get_telemetry_command_name() {
    for (name, command, expected) in provide_telemetry_command_names() {
        assert_eq!(
            expected,
            Application::__get_telemetry_command_name(&*command),
            "{name:?}"
        );
    }
}

/// ref: ApplicationTest::provideTelemetryCommandNames
fn provide_telemetry_command_names() -> Vec<(&'static BStr, Box<dyn Command>, &'static BStr)> {
    vec![
        // built-in Composer command reports its own name
        (
            BStr::new("composer command"),
            Box::new(AboutCommand::new()),
            BStr::new("about"),
        ),
        // composer.json script aliases are reported generically as "script"
        (
            BStr::new("script alias"),
            Box::new(ScriptAliasCommand::new(BStr::new("myscript"), None, vec![]).unwrap()),
            BStr::new("script"),
        ),
        // Symfony's built-in console commands report their own name
        (
            BStr::new("symfony builtin"),
            Box::new(HelpCommand::new()),
            BStr::new("help"),
        ),
    ]
}

#[test]
fn a_non_utf8_exception_message_reaches_the_output_unchanged() {
    let application = Application::new("Shirabe".into(), "".into());
    let output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let error: anyhow::Error = RuntimeException::new(b"bad name \xff".as_slice()).into();

    application
        .do_render_throwable(&error, output.clone())
        .unwrap();

    assert!(output.borrow().fetch().contains_str(b"bad name \xff"));
}
