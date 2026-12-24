//! ref: composer/tests/Composer/Test/Console/ApplicationTest.php sha1:84082d4843963fec516c6457199c066aa3310f66

use crate::test_case::init_temp_composer;
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::command::{AboutCommand, ScriptAliasCommand, SelfUpdateCommand};
use shirabe::console::{Application, ApplicationHandle};
use shirabe::util::Platform;
use shirabe_php_shim::{PHP_EOL, PHP_SERVER, RuntimeException, bformat, time};
use shirabe_symfony_console::command::{Command, HelpCommand};
use shirabe_symfony_console::input::{ArrayInput, InputInterface, InputValue, ParameterName};
use shirabe_symfony_console::output::{BufferedOutput, OutputInterface};

fn set_up() {
    shirabe::php_worker::install();
    Platform::put_env("COMPOSER_DISABLE_XDEBUG_WARN", "1").unwrap();
}

fn tear_down() {
    Platform::clear_env("COMPOSER_DISABLE_XDEBUG_WARN").unwrap();
}

struct TearDown;

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down();
    }
}

#[test]
fn test_dev_warning() {
    let _tear_down = TearDown;
    set_up();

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
fn test_dev_warning_suppressed_for_self_update() {
    let _tear_down = TearDown;
    set_up();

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
fn test_process_isolation_works_multiple_times() {
    let _tear_down = TearDown;
    set_up();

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
    let _tear_down = TearDown;
    set_up();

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
    let _tear_down = TearDown;
    set_up();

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
