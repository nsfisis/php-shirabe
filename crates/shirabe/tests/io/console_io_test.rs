//! ref: composer/tests/Composer/Test/IO/ConsoleIOTest.php sha1:63d02bb984b797c87b2582c27eab976c22c46cdd

// PHP drives ConsoleIO with PHPUnit mocks of Symfony's InputInterface/OutputInterface/HelperSet
// (and QuestionHelper). There is no mocking framework here, so the mocks are reproduced with real,
// side-effect-free Symfony console types:
//   * `expects()->method('write')->with(...)` call/argument expectations are replaced by reading
//     back what a real `BufferedOutput` collected and asserting on it.
//   * `isInteractive` consecutive return values are reproduced by toggling a real `ArrayInput`'s
//     interactive flag between calls.
//   * QuestionHelper `ask`/`get` expectations are replaced by feeding a prepared answer through a
//     `php://memory` input stream (exactly as StrictConfirmationQuestionTest does) and asserting on
//     the returned value.

use bstr::{BStr, BString, ByteSlice as _};
use indexmap::{IndexMap, indexmap};
use shirabe::console::{
    AbstractOscProgramStatusEncoder as _, Osc7501ProgramStatusEncoder, OscHelper, ProgramStatus,
};
use shirabe::io::{ConsoleIO, IOInterface, IOInterfaceWrite};
use shirabe::util::Platform;
use shirabe_php_shim::{
    Catch as _, PhpResource, RuntimeException, base64_encode, bformat, error_message, fwrite,
    microtime, php_fopen_resource, rewind, str_repeat, stream_get_contents,
};
use shirabe_symfony_console::formatter::{OutputFormatter, OutputFormatterInterface as _};
use shirabe_symfony_console::helper::{HelperSet, QuestionHelper};
use shirabe_symfony_console::input::{
    ArrayInput, InputInterface, InputValue, StreamableInputInterface,
};
use shirabe_symfony_console::output::{
    BufferedOutput, ConsoleOutput, ConsoleOutputInterface, OutputInterface, StreamOutput,
    output_interface,
};

fn helper_set(question_helper: QuestionHelper) -> std::rc::Rc<std::cell::RefCell<HelperSet>> {
    HelperSet::new(vec![(
        None,
        std::rc::Rc::new(std::cell::RefCell::new(question_helper)),
    )])
}

/// ref: ConsoleIOTest::setUp, ConsoleIOTest::tearDown
struct TerminalStatusEnv {
    original_terminal_status: Option<BString>,
}

impl TerminalStatusEnv {
    fn set_up() -> Self {
        let original_terminal_status = Platform::get_env("COMPOSER_TERMINAL_STATUS");
        Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501").unwrap();
        Self {
            original_terminal_status,
        }
    }
}

impl Drop for TerminalStatusEnv {
    fn drop(&mut self) {
        match &self.original_terminal_status {
            None => Platform::clear_env("COMPOSER_TERMINAL_STATUS").unwrap(),
            Some(status) => Platform::put_env("COMPOSER_TERMINAL_STATUS", status).unwrap(),
        }
    }
}

fn decorated_output() -> std::rc::Rc<std::cell::RefCell<BufferedOutput>> {
    std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        Some(output_interface::VERBOSITY_NORMAL),
        true,
        None,
    )))
}

fn status_io(
    output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    helper_set: std::rc::Rc<std::cell::RefCell<HelperSet>>,
) -> ConsoleIO {
    ConsoleIO::new(
        std::rc::Rc::new(std::cell::RefCell::new(
            ArrayInput::new(vec![], None).unwrap(),
        )),
        output,
        helper_set,
    )
}

#[test]
#[serial_test::serial]
fn test_selected_status_protocols() {
    let _env = TerminalStatusEnv::set_up();
    for (setting, expected) in terminal_status_provider() {
        Platform::put_env("COMPOSER_TERMINAL_STATUS", setting).unwrap();
        let output = decorated_output();
        let io = status_io(output.clone(), HelperSet::new(vec![]));
        // Selection stays fixed for the lifetime of this IO instance.
        Platform::put_env("COMPOSER_TERMINAL_STATUS", "off").unwrap();
        io.write_program_status(ProgramStatus::working(None).with_progress(Some(42)));

        assert_eq!(expected, output.borrow().fetch());
    }
}

fn terminal_status_provider() -> Vec<(&'static BStr, BString)> {
    let rich = "\x1b]7501;state=working:app=composer:progress=42\x1b\\";
    let progress = "\x1b]9;4;1;42\x1b\\";

    vec![
        (BStr::new("off"), "".into()),
        (BStr::new("7501"), rich.into()),
        (BStr::new("9;4"), progress.into()),
        (BStr::new("7501,9;4"), bformat!("{progress}{rich}")),
    ]
}

#[test]
#[serial_test::serial]
fn test_command_start_does_not_activate_progress() {
    let _env = TerminalStatusEnv::set_up();
    let working = "\x1b]7501;state=working:app=composer\x1b\\";
    for (setting, expected) in [
        ("off", ""),
        ("7501", working),
        ("9;4", ""),
        ("7501,9;4", working),
    ] {
        Platform::put_env("COMPOSER_TERMINAL_STATUS", setting).unwrap();
        let output = decorated_output();
        let io = status_io(output.clone(), HelperSet::new(vec![]));
        io.start_program_status();

        assert_eq!(expected, output.borrow().fetch());
    }
}

#[test]
#[serial_test::serial]
fn test_progress_activates_indicator_after_command_start() {
    let _env = TerminalStatusEnv::set_up();
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
    let output = decorated_output();
    let io = status_io(output.clone(), HelperSet::new(vec![]));
    io.start_program_status();
    output.borrow().fetch();

    io.write_progress(Some(42));
    assert_eq!(
        "\x1b]9;4;1;42\x1b\\\x1b]7501;state=working:app=composer:progress=42\x1b\\",
        output.borrow().fetch()
    );
    io.write_progress(None);
    assert_eq!(
        "\x1b]9;4;3\x1b\\\x1b]7501;state=working:app=composer\x1b\\",
        output.borrow().fetch()
    );
}

#[test]
#[serial_test::serial]
fn test_prompt_activates_and_resumes_indicator_after_command_start() {
    let _env = TerminalStatusEnv::set_up();
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
    let output = decorated_output();
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let helper = QuestionHelper::__mock_ask(Box::new({
        let asked = asked.clone();
        move || {
            asked.set(asked.get() + 1);
            Ok(InputValue::from(true))
        }
    }));
    let io = status_io(output.clone(), helper_set(helper));
    io.start_program_status();
    output.borrow().fetch();

    assert!(io.ask_confirmation("Continue?", true).unwrap());
    assert_eq!(1, asked.get());
    assert_eq!(
        bformat!(
            "\x1b]9;4;4\x1b\\\x1b]7501;state=blocked:app=composer:kind=permission:msg={}\x1b\\\x1b]9;4;3\x1b\\\x1b]7501;state=working:app=composer\x1b\\",
            base64_encode("Continue?")
        ),
        output.borrow().fetch()
    );
}

#[test]
#[serial_test::serial]
fn test_program_status_enabled() {
    let _env = TerminalStatusEnv::set_up();
    let output = |decorated: bool| {
        std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
            Some(output_interface::VERBOSITY_NORMAL),
            decorated,
            None,
        )))
    };
    assert!(status_io(output(true), HelperSet::new(vec![])).is_program_status_enabled());
    assert!(!status_io(output(false), HelperSet::new(vec![])).is_program_status_enabled());

    Platform::put_env("COMPOSER_TERMINAL_STATUS", "off").unwrap();
    assert!(!status_io(output(true), HelperSet::new(vec![])).is_program_status_enabled());
}

#[test]
#[serial_test::serial]
fn test_explicit_protocols_respect_output_settings() {
    let _env = TerminalStatusEnv::set_up();
    for (verbosity, decorated) in [
        (output_interface::VERBOSITY_QUIET, true),
        (output_interface::VERBOSITY_NORMAL, false),
    ] {
        Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
        let output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
            Some(verbosity),
            decorated,
            None,
        )));
        let io = status_io(output.clone(), HelperSet::new(vec![]));
        io.write_program_status(ProgramStatus::working(None));

        assert_eq!("", output.borrow().fetch());
    }
}

/// PHP mocks ConsoleOutputInterface so that getErrorOutput() returns `stderr` and write() is never
/// called. Here stdout is replaced by a memory stream, which `assert_nothing_written` reads back.
fn console_output_with_stderr(
    stderr: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
) -> (
    std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
    PhpResource,
) {
    let stdout = php_fopen_resource("php://memory", "w+");
    let mut console_output = ConsoleOutput::new(None, Some(true), None).unwrap();
    console_output.__set_stream(stdout.clone());
    console_output.set_error_output(stderr);
    (
        std::rc::Rc::new(std::cell::RefCell::new(console_output)),
        stdout,
    )
}

fn assert_nothing_written(stream: &PhpResource) {
    rewind(stream);
    assert!(stream_get_contents(stream).unwrap().is_empty());
}

#[test]
#[serial_test::serial]
fn test_explicit_protocols_respect_redirected_stderr() {
    let _env = TerminalStatusEnv::set_up();
    Platform::put_env("COMPOSER_TERMINAL_STATUS", "7501,9;4").unwrap();
    let stream = php_fopen_resource("php://memory", "w+");
    let stderr = StreamOutput::new(
        stream.clone(),
        Some(output_interface::VERBOSITY_NORMAL),
        Some(true),
        None,
    )
    .unwrap()
    .unwrap();
    let (output, stdout) =
        console_output_with_stderr(std::rc::Rc::new(std::cell::RefCell::new(stderr)));
    let io = status_io(output, HelperSet::new(vec![]));
    io.write_program_status(ProgramStatus::working(None));

    assert_nothing_written(&stream);
    assert_nothing_written(&stdout);
}

#[test]
#[serial_test::serial]
fn test_osc_helper_is_registered_and_reused_across_outputs() {
    let _env = TerminalStatusEnv::set_up();
    let helper_set = HelperSet::new(vec![]);
    let first_output = decorated_output();
    let first_io = status_io(first_output.clone(), helper_set.clone());
    let helper = helper_set.borrow().get(BStr::new("osc")).unwrap();
    assert!((*helper.borrow()).as_any().is::<OscHelper>());
    assert!(std::rc::Rc::ptr_eq(
        &helper_set,
        &helper.borrow().get_helper_set().unwrap()
    ));

    let second_output = decorated_output();
    let second_io = status_io(second_output.clone(), helper_set.clone());
    assert!(std::rc::Rc::ptr_eq(
        &helper,
        &helper_set.borrow().get(BStr::new("osc")).unwrap()
    ));
    first_io
        .write_osc(BStr::new("2"), BStr::new("First"))
        .unwrap();
    second_io
        .write_osc(BStr::new("2"), BStr::new("Second"))
        .unwrap();
    first_io
        .write_osc(BStr::new("2"), BStr::new("First again"))
        .unwrap();

    assert_eq!(
        "\x1b]2;First\x1b\\\x1b]2;First again\x1b\\",
        first_output.borrow().fetch()
    );
    assert_eq!("\x1b]2;Second\x1b\\", second_output.borrow().fetch());
}

#[test]
#[serial_test::serial]
fn test_osc_uses_stderr_without_profiling_prefixes() {
    let _env = TerminalStatusEnv::set_up();
    let stderr = decorated_output();
    let (output, stdout) = console_output_with_stderr(stderr.clone());
    let io = status_io(output, HelperSet::new(vec![]));
    io.enable_debugging(microtime());
    io.enable_timestamps(None);
    io.write_osc(BStr::new("7501"), BStr::new("state=working"))
        .unwrap();

    assert_eq!("\x1b]7501;state=working\x1b\\", stderr.borrow().fetch());
    assert_nothing_written(&stdout);
}

#[test]
#[serial_test::serial]
fn test_question_reports_blocked_and_restores_progress() {
    let _env = TerminalStatusEnv::set_up();
    for (method, kind) in [
        ("ask", Osc7501ProgramStatusEncoder::KIND_QUESTION),
        (
            "askConfirmation",
            Osc7501ProgramStatusEncoder::KIND_PERMISSION,
        ),
        ("askAndHideAnswer", Osc7501ProgramStatusEncoder::KIND_AUTH),
    ] {
        let output = decorated_output();
        let asked = std::rc::Rc::new(std::cell::Cell::new(0));
        let helper = QuestionHelper::__mock_ask(Box::new({
            let output = output.clone();
            let asked = asked.clone();
            move || {
                assert_eq!(
                    bformat!(
                        "\x1b]7501;state=blocked:app=composer:kind={kind}:msg={}\x1b\\",
                        base64_encode("Continue?")
                    ),
                    output.borrow().fetch()
                );
                asked.set(asked.get() + 1);

                // PHP answers true to every method; askAndHideAnswer() gives a string here.
                Ok(if method == "askAndHideAnswer" {
                    InputValue::from("1")
                } else {
                    InputValue::from(true)
                })
            }
        }));
        let io = status_io(output.clone(), helper_set(helper));
        let status =
            ProgramStatus::working(Some(BString::from("Installing"))).with_progress(Some(42));
        io.write_program_status(status.clone());
        output.borrow().fetch();
        match method {
            "askConfirmation" => {
                io.ask_confirmation("<info>Continue?</info>", true).unwrap();
            }
            "askAndHideAnswer" => {
                io.ask_and_hide_answer("<info>Continue?</info>").unwrap();
            }
            _ => {
                io.ask("<info>Continue?</info>", InputValue::Null).unwrap();
            }
        }
        assert_eq!(1, asked.get());

        assert_eq!(
            bformat!(
                "\x1b]7501;{}\x1b\\",
                Osc7501ProgramStatusEncoder.encode(&status)
            ),
            output.borrow().fetch()
        );
    }
}

#[test]
#[serial_test::serial]
fn test_non_interactive_question_does_not_report_blocked() {
    let _env = TerminalStatusEnv::set_up();
    let mut input = ArrayInput::new(vec![], None).unwrap();
    input.set_interactive(false);
    let output = decorated_output();
    let io = ConsoleIO::new(
        std::rc::Rc::new(std::cell::RefCell::new(input)),
        output.clone(),
        helper_set(QuestionHelper::default()),
    );

    assert_eq!(
        InputValue::from("default"),
        io.ask("Question?", InputValue::from("default")).unwrap()
    );
    assert_eq!("", output.borrow().fetch());
}

#[test]
#[serial_test::serial]
fn test_failed_question_restores_working_status() {
    let _env = TerminalStatusEnv::set_up();
    let output = decorated_output();
    let helper = QuestionHelper::__mock_ask(Box::new(|| {
        Err(RuntimeException::new(BString::from("No input")).into())
    }));
    let io = status_io(output.clone(), helper_set(helper));
    let err = io
        .ask("Question?", InputValue::Null)
        .expect_err("Expected question failure");
    assert!(err.is_instanceof::<RuntimeException>());
    assert_eq!("No input", error_message(&err));
    assert!(
        output
            .borrow()
            .fetch()
            .ends_with(b"\x1b]7501;state=working:app=composer\x1b\\")
    );
}

/// Builds a ConsoleIO backed by real, side-effect-free Input/Output/QuestionHelper. PHP uses
/// PHPUnit mocks here, but for tests that exercise only the authentication map they carry no
/// expectations, so concrete implementations are an exact substitute.
fn make_console_io() -> ConsoleIO {
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(BufferedOutput::new(None, false, None)),
    );
    ConsoleIO::new(input, output, helper_set(QuestionHelper::default()))
}

/// Opens a `php://memory` stream pre-filled with `input`, mirroring
/// StrictConfirmationQuestionTest::getInputStream.
fn get_input_stream(input: &BStr) -> PhpResource {
    let stream = php_fopen_resource("php://memory", "r+");
    fwrite(&stream, input, None);
    rewind(&stream);
    stream
}

/// Builds a ConsoleIO whose interactive input stream yields `answer`, plus a handle on the
/// `BufferedOutput` so the prompt can be inspected. The input is an `ArrayInput` (interactive by
/// default) with the answer stream attached, exactly as the question-helper tests set things up.
fn make_console_io_with_answer(
    answer: &BStr,
) -> (ConsoleIO, std::rc::Rc<std::cell::RefCell<BufferedOutput>>) {
    let mut array_input = ArrayInput::new(vec![], None).unwrap();
    array_input.set_stream(get_input_stream(answer));
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(array_input));
    let buffered = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = buffered.clone();
    (
        ConsoleIO::new(input, output, helper_set(QuestionHelper::default())),
        buffered,
    )
}

#[test]
fn test_is_interactive() {
    // PHP mocks isInteractive to return true then false on consecutive calls. A real ArrayInput
    // exposes a mutable interactive flag, so toggling it between the two asserts is equivalent.
    let array_input = ArrayInput::new(vec![], None).unwrap();
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(array_input));
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(BufferedOutput::new(None, false, None)),
    );
    let console_io = ConsoleIO::new(input.clone(), output, helper_set(QuestionHelper::default()));

    input.borrow_mut().set_interactive(true);
    assert!(console_io.is_interactive());
    input.borrow_mut().set_interactive(false);
    assert!(!console_io.is_interactive());
}

#[test]
fn test_write() {
    // PHP: expects write('some information about something', false) at VERBOSITY_NORMAL.
    // A plain (non-Console) OutputInterface routes write to the main output, so the message lands
    // in the BufferedOutput verbatim (no trailing EOL since newline is false).
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );
    let buffered = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = buffered.clone();
    let console_io = ConsoleIO::new(input, output, helper_set(QuestionHelper::default()));

    console_io.write_no_newline("some information about something");

    assert_eq!(
        "some information about something",
        buffered.borrow().fetch()
    );
}

#[test]
fn test_write_error() {
    // PHP mocks ConsoleOutputInterface so getErrorOutput() returns the mock itself and expects
    // write('some information about something', false) once at VERBOSITY_NORMAL. A real
    // ConsoleOutput's error sink is stderr, which cannot be read back, but ConsoleOutputInterface
    // includes setErrorOutput; swapping in a BufferedOutput error sink lets the error-routed
    // write be read back, and writeError only ever reaches the sink returned by getErrorOutput.
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );
    let console_output = ConsoleOutput::new(None, Some(false), None).unwrap();
    let error_buffer = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    console_output.set_error_output(error_buffer.clone());
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(console_output));
    let console_io = ConsoleIO::new(input, output, helper_set(QuestionHelper::default()));

    console_io.write_error_no_newline("some information about something");

    assert_eq!(
        "some information about something",
        error_buffer.borrow().fetch()
    );
}

#[ignore = "ConsoleIO::write_with_verbosity takes a single string; the test feeds a 2-element array ['First line','Second lines'] and asserts a per-element regex on the debugging-prefixed messages array, which the string signature cannot represent"]
#[test]
fn test_write_with_multiple_line_string_when_debugging() {
    // TODO(type-model): ConsoleIO::write_with_verbosity takes a single string; the test feeds a 2-element array
    // ['First line','Second lines'] and asserts a per-element regex on the debugging-prefixed
    // messages array, which the string signature cannot represent.
    todo!()
}

#[test]
fn test_overwrite() {
    // PHP asserts the exact series of write() calls overwrite produces (backspaces, padding, etc.).
    // PHP's mock intercepts each raw write() argument, before the output formatter runs. A real
    // BufferedOutput captures the *rendered* text, so the `<question>/<comment>/<info>` tags are
    // turned into color codes while the backspace/space runs are identical. The backspace counts
    // still derive from `strlen(strip_tags(lastMessage))`, so they match PHP exactly. The series, in
    // order, is:
    //   'something (strlen = 23)' + "\n"   (initial write, newline defaults true)
    //   "\x08" * 23                        (clear previous, strip_tags len = 23)
    //   'shorter (12)'                     (new message, strip_tags len = 12)
    //   " " * 11                           (fill: 23 - 12)
    //   "\x08" * 11                        (move cursor back)
    //   "\x08" * 12                        (clear previous, len = 12)
    //   'something longer than initial (34)' (new message)
    // The final overwrite needs no fill and newline defaults true, appending a trailing "\n".
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );
    let buffered = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, true, None,
    )));
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = buffered.clone();
    let console_io = ConsoleIO::new(input, output, helper_set(QuestionHelper::default()));

    console_io.write("something (<question>strlen = 23</question>)");
    console_io.overwrite_no_newline("shorter (<comment>12</comment>)");
    console_io.overwrite("something longer than initial (<info>34</info>)");

    let bs = |n: usize| str_repeat("\u{08}", n);
    let expected = bformat!(
        "something (\x1b[30;46mstrlen = 23\x1b[39;49m)\n{}shorter (\x1b[33m12\x1b[39m){}{}{}something longer than initial (\x1b[32m34\x1b[39m)\n",
        bs(23),
        str_repeat(" ", 11),
        bs(11),
        bs(12)
    );
    assert_eq!(expected, buffered.borrow().fetch());
}

#[test]
fn test_overwrite_sanitizes_messages() {
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );
    // The mock is not a ConsoleOutputInterface, so the errors go to the same output.
    let buffered = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> = buffered.clone();
    let console_io = ConsoleIO::new(input, output, helper_set(QuestionHelper::default()));

    console_io.overwrite("Reading \x1B[2Jbranch\x08");
    console_io.overwrite_error("Reading \x1B]0;title\x07tag");

    // PHP's mock records the messages without the newline each of them is written with.
    assert_eq!("Reading branch\nReading tag\n", buffered.borrow().fetch());
}

#[test]
fn test_overwrite_error_without_decoration_writes_no_backspaces() {
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );
    let buffered = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));
    let console_output = ConsoleOutput::new(None, Some(false), None).unwrap();
    console_output.set_error_output(buffered.clone());
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(console_output));

    let console_io = ConsoleIO::new(input, output, helper_set(QuestionHelper::default()));
    console_io.write_error("Loading composer repositories with package information");
    console_io.overwrite_error_no_newline("");

    let written = buffered.borrow().fetch();
    assert!(!written.contains_str("\x08"));
    assert!(written.contains_str("Loading composer repositories with package information"));
}

#[test]
fn test_overwrite_error_checks_the_error_output_decoration() {
    // stdout is a decorated terminal but the error output is redirected (not decorated),
    // so overwriteError must write a plain line and no backspaces to the error output
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );

    let error_output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        None, false, None,
    )));

    let console_output = ConsoleOutput::new(None, Some(true), None).unwrap();
    console_output.set_error_output(error_output.clone());
    let output: std::rc::Rc<std::cell::RefCell<dyn OutputInterface>> =
        std::rc::Rc::new(std::cell::RefCell::new(console_output));

    let console_io = ConsoleIO::new(input, output, helper_set(QuestionHelper::default()));
    console_io.write_error("Loading composer repositories with package information");
    console_io.overwrite_error_no_newline("Reading composer.json of acme/foo (1.0.0)");

    let written = error_output.borrow().fetch();
    assert!(!written.contains_str("\x08"));
    assert!(written.contains_str("Reading composer.json of acme/foo (1.0.0)"));
}

#[test]
fn test_ask() {
    // PHP asserts QuestionHelper::ask receives a Question. Behaviorally, an interactive input whose
    // stream yields the answer makes ConsoleIO::ask return that answer.
    let (console_io, _output) = make_console_io_with_answer(BStr::new("answer\n"));
    let result = console_io
        .ask("Why?", InputValue::String(BString::from("default")))
        .unwrap();
    assert_eq!(InputValue::String(BString::from("answer")), result);
}

#[test]
fn test_ask_confirmation() {
    // PHP asserts the helper receives a StrictConfirmationQuestion. Behaviorally, a "yes" answer
    // confirms and a "no" answer denies via the StrictConfirmationQuestion ConsoleIO builds.
    let (console_io, _output) = make_console_io_with_answer(BStr::new("yes\n"));
    assert!(console_io.ask_confirmation("Why?", false).unwrap());

    let (console_io, _output) = make_console_io_with_answer(BStr::new("no\n"));
    assert!(!console_io.ask_confirmation("Why?", false).unwrap());
}

#[test]
fn test_ask_and_validate() {
    // PHP asserts the helper receives a Question with a validator. Behaviorally, an always-true
    // validator passes the answer straight through.
    let (console_io, _output) = make_console_io_with_answer(BStr::new("answer\n"));
    let validator: Box<dyn Fn(InputValue) -> anyhow::Result<InputValue>> = Box::new(Ok);
    let result = console_io
        .ask_and_validate(
            "Why?",
            validator,
            Some(10),
            InputValue::String(BString::from("default")),
        )
        .unwrap();
    assert_eq!(InputValue::String(BString::from("answer")), result);
}

#[test]
fn test_select() {
    // PHP mocks the helper to return ['item2'] and asserts select maps it to ['1']. Behaviorally,
    // feeding "item2" to a multiselect ChoiceQuestion over the non-associative list
    // ["item1","item2"] resolves to that choice, which select maps back to its index '1'.
    let (console_io, _output) = make_console_io_with_answer(BStr::new("item2\n"));
    let result = console_io.select(
        "Select item",
        indexmap! {
            BString::from("0") => BString::from("item1"),
            BString::from("1") => BString::from("item2"),
        },
        InputValue::String(BString::from("item1")),
        None,
        "Error message",
        true,
    );
    assert_eq!(InputValue::Array(vec![BString::from("1")]), result.unwrap());
}

#[test]
fn test_set_and_get_authentication() {
    let console_io = make_console_io();
    console_io.set_authentication(
        bstr::BString::from("repoName"),
        bstr::BString::from("l3l0"),
        Some(bstr::BString::from("passwd")),
    );

    let mut expected: IndexMap<bstr::BString, Option<bstr::BString>> = IndexMap::new();
    expected.insert(BString::from("username"), Some(bstr::BString::from("l3l0")));
    expected.insert(
        BString::from("password"),
        Some(bstr::BString::from("passwd")),
    );
    assert_eq!(
        expected,
        console_io.get_authentication(bstr::BStr::new("repoName"))
    );
}

#[test]
fn test_get_authentication_when_did_not_set() {
    let console_io = make_console_io();

    let mut expected: IndexMap<bstr::BString, Option<bstr::BString>> = IndexMap::new();
    expected.insert(BString::from("username"), None);
    expected.insert(BString::from("password"), None);
    assert_eq!(
        expected,
        console_io.get_authentication(bstr::BStr::new("repoName"))
    );
}

#[test]
fn test_has_authentication() {
    let console_io = make_console_io();
    console_io.set_authentication(
        bstr::BString::from("repoName"),
        bstr::BString::from("l3l0"),
        Some(bstr::BString::from("passwd")),
    );

    assert!(console_io.has_authentication(bstr::BStr::new("repoName")));
    assert!(!console_io.has_authentication(bstr::BStr::new("repoName2")));
}

#[test]
fn test_sanitize() {
    // A PHP `string|string[]` input is sanitized element by element, so each case holds a list.
    let cases: Vec<(&BStr, Vec<&[u8]>, bool, Vec<&[u8]>)> = vec![
        (
            BStr::new("string with \\n allowed"),
            vec![b"Hello\nWorld".as_slice()],
            true,
            vec![b"Hello\nWorld".as_slice()],
        ),
        (
            BStr::new("string with \\r\\n allowed"),
            vec![b"Hello\r\nWorld".as_slice()],
            true,
            vec![b"Hello\r\nWorld".as_slice()],
        ),
        (
            BStr::new("string with standalone \\r removed"),
            vec![b"Hello\rWorld".as_slice()],
            true,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("string with escape sequence removed"),
            vec![b"Hello\x1B[31mWorld".as_slice()],
            true,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("string with control chars removed"),
            vec![b"Hello\x01\x08\x09World".as_slice()],
            true,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("string with mixed control chars and newlines"),
            vec![b"Line1\n\x1B[32mLine2\x08\rLine3".as_slice()],
            true,
            vec![b"Line1\nLine2Line3".as_slice()],
        ),
        (
            BStr::new("string with null bytes are allowed"),
            vec![b"Hello\x00World".as_slice()],
            true,
            vec![b"Hello\x00World".as_slice()],
        ),
        (
            BStr::new("string with \\n removed"),
            vec![b"Hello\nWorld".as_slice()],
            false,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("string with \\r\\n removed"),
            vec![b"Hello\r\nWorld".as_slice()],
            false,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("string with escape sequence removed (no newlines)"),
            vec![b"Hello\x1B[31mWorld".as_slice()],
            false,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("string with all control chars removed"),
            vec![b"Hello\x01\x08\x09\x0A\x0DWorld".as_slice()],
            false,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("array with newlines allowed"),
            vec![b"Hello\nWorld".as_slice(), b"Foo\r\nBar".as_slice()],
            true,
            vec![b"Hello\nWorld".as_slice(), b"Foo\r\nBar".as_slice()],
        ),
        (
            BStr::new("array with control chars removed"),
            vec![b"Hello\x1B[31mWorld".as_slice(), b"Foo\x08Bar\r".as_slice()],
            true,
            vec![b"HelloWorld".as_slice(), b"FooBar".as_slice()],
        ),
        (
            BStr::new("array with newlines removed"),
            vec![b"Hello\nWorld".as_slice(), b"Foo\r\nBar".as_slice()],
            false,
            vec![b"HelloWorld".as_slice(), b"FooBar".as_slice()],
        ),
        (
            BStr::new("array with all control chars removed"),
            vec![b"Test\x01\x0A".as_slice(), b"Data\x1B[m\x0D".as_slice()],
            false,
            vec![b"Test".as_slice(), b"Data".as_slice()],
        ),
        (
            BStr::new("empty string"),
            vec![b"".as_slice()],
            true,
            vec![b"".as_slice()],
        ),
        (BStr::new("empty array"), vec![], true, vec![]),
        (
            BStr::new("string with no control chars"),
            vec![b"Hello World".as_slice()],
            true,
            vec![b"Hello World".as_slice()],
        ),
        (
            BStr::new("string with unicode"),
            vec![b"Hello \xE4\xB8\x96\xE7\x95\x8C\nTest".as_slice()],
            true,
            vec![b"Hello \xE4\xB8\x96\xE7\x95\x8C\nTest".as_slice()],
        ),
        (
            BStr::new("CSI with multiple parameters"),
            vec![b"Text\x1B[1;31;40mColored\x1B[0mNormal".as_slice()],
            true,
            vec![b"TextColoredNormal".as_slice()],
        ),
        (
            BStr::new("CSI SGR reset"),
            vec![b"Before\x1B[mAfter".as_slice()],
            true,
            vec![b"BeforeAfter".as_slice()],
        ),
        (
            BStr::new("CSI cursor positioning"),
            vec![b"Line\x1B[2J\x1B[H\x1B[10;5HText".as_slice()],
            true,
            vec![b"LineText".as_slice()],
        ),
        (
            BStr::new("OSC with BEL terminator"),
            vec![b"Text\x1B]0;Window Title\x07More".as_slice()],
            true,
            vec![b"TextMore".as_slice()],
        ),
        (
            BStr::new("OSC with ST terminator"),
            vec![b"Text\x1B]2;Title\x1B\\More".as_slice()],
            true,
            vec![b"TextMore".as_slice()],
        ),
        (
            BStr::new("Simple ESC sequences"),
            vec![b"Text\x1B7Saved\x1B8Restored\x1BcReset".as_slice()],
            true,
            vec![b"TextSavedRestoredReset".as_slice()],
        ),
        (
            BStr::new("ESC D (Index)"),
            vec![b"Line1\x1BDLine2".as_slice()],
            true,
            vec![b"Line1Line2".as_slice()],
        ),
        (
            BStr::new("ESC E (Next Line)"),
            vec![b"Line1\x1BELine2".as_slice()],
            true,
            vec![b"Line1Line2".as_slice()],
        ),
        (
            BStr::new("ESC M (Reverse Index)"),
            vec![b"Text\x1BMMore".as_slice()],
            true,
            vec![b"TextMore".as_slice()],
        ),
        (
            BStr::new("ESC N (SS2) and ESC O (SS3)"),
            vec![b"Text\x1BNchar\x1BOanother".as_slice()],
            true,
            vec![b"Textcharanother".as_slice()],
        ),
        (
            BStr::new("Multiple escape sequences in sequence"),
            vec![b"\x1B[1m\x1B[31m\x1B[44mBold Red on Blue\x1B[0m".as_slice()],
            true,
            vec![b"Bold Red on Blue".as_slice()],
        ),
        (
            BStr::new("CSI with question mark (private mode)"),
            vec![b"Text\x1B[?25lHidden\x1B[?25hVisible".as_slice()],
            true,
            vec![b"TextHiddenVisible".as_slice()],
        ),
        (
            BStr::new("CSI erase sequences"),
            vec![b"Clear\x1B[2J\x1B[K\x1B[1KScreen".as_slice()],
            true,
            vec![b"ClearScreen".as_slice()],
        ),
        (
            BStr::new("Hyperlink OSC 8"),
            vec![b"Click \x1B]8;;https://example.com\x1B\\here\x1B]8;;\x1B\\ for link".as_slice()],
            true,
            vec![b"Click here for link".as_slice()],
        ),
        (
            BStr::new("Mixed content with complex sequences"),
            vec![
                b"\x1B[1;33mWarning:\x1B[0m File\x1B[31m not\x1B[0m found\n\x1B[2KRetrying..."
                    .as_slice(),
            ],
            true,
            vec![b"Warning: File not found\nRetrying...".as_slice()],
        ),
        (
            BStr::new("lone ESC before a line break"),
            vec![b"Hello\x1B\n[31mWorld\x1B\r\n[0m".as_slice()],
            true,
            vec![b"Hello\n[31mWorld\r\n[0m".as_slice()],
        ),
        (
            BStr::new("lone ESC at the end"),
            vec![b"Hello\x1B".as_slice()],
            true,
            vec![b"Hello".as_slice()],
        ),
        (
            BStr::new("remaining C0 controls and DEL"),
            vec![b"Hello\x1C\x1D\x1E\x1F\x7FWorld".as_slice()],
            true,
            vec![b"HelloWorld".as_slice()],
        ),
        (
            BStr::new("C1 controls"),
            vec!["Hello\u{9B}31mWorld\u{85}\u{9D}".as_bytes()],
            true,
            vec![b"Hello31mWorld".as_slice()],
        ),
        (
            BStr::new("C1 controls (no newlines)"),
            vec!["Hello\u{9B}31m\x1FWorld\x1B\n".as_bytes()],
            false,
            vec![b"Hello31mWorld".as_slice()],
        ),
        (
            BStr::new("malformed UTF-8 single byte"),
            vec![b"Hello\xFFWorld".as_slice()],
            true,
            vec![b"Hello?World".as_slice()],
        ),
        (
            BStr::new("malformed UTF-8 multiple bytes"),
            vec![b"Test\xC3\x28Data".as_slice()],
            true,
            vec![b"Test?(Data".as_slice()],
        ),
        (
            BStr::new("malformed UTF-8 with ANSI escape"),
            vec![b"Line\xFF\x1B[31mColor\xFE".as_slice()],
            true,
            vec![b"Line?Color?".as_slice()],
        ),
        (
            BStr::new("malformed UTF-8 in array"),
            vec![b"Item\xFF".as_slice(), b"Data\xC3\x28".as_slice()],
            true,
            vec![b"Item?".as_slice(), b"Data?(".as_slice()],
        ),
        (
            BStr::new("valid UTF-8 unchanged"),
            vec![b"Hello \xE4\xB8\x96\xE7\x95\x8C Test".as_slice()],
            true,
            vec![b"Hello \xE4\xB8\x96\xE7\x95\x8C Test".as_slice()],
        ),
        (
            BStr::new("mixed valid and invalid UTF-8"),
            vec![b"Hello\xFF\xE4\xB8\x96\xE7\x95\x8C\xFETest".as_slice()],
            true,
            vec![b"Hello?\xE4\xB8\x96\xE7\x95\x8C?Test".as_slice()],
        ),
    ];
    for (name, input, allow_newlines, expected) in cases {
        let actual: Vec<bstr::BString> = input
            .iter()
            .map(|message| ConsoleIO::sanitize(message, allow_newlines))
            .collect();
        let expected: Vec<bstr::BString> =
            expected.iter().map(|e| bstr::BString::from(*e)).collect();
        assert_eq!(expected, actual, "{}", name.display_lossy());
    }
}

#[test]
fn test_sanitize_keeps_escaped_markup_escaped() {
    let cases: Vec<(&BStr, &BStr, &BStr)> = vec![
        (
            BStr::new("ESC before tag chars"),
            BStr::new("a\x1B<fg=nope\x1B>b\x1B</\x1B>"),
            BStr::new("a<fg=nope>b</>"),
        ),
        (
            BStr::new("CSI before tag chars"),
            BStr::new("a\x1B[<fg=nope\x1B[1>b"),
            BStr::new("a<fg=nope1>b"),
        ),
        (
            BStr::new("OSC before tag chars"),
            BStr::new("a\x1B]\x1B<fg=nope\x1B]\x1B>b"),
            BStr::new("a<fg=nope>b"),
        ),
        (
            BStr::new("ST is still removed"),
            BStr::new("a\x1B]0;title\x1B\\b\x1B\\c"),
            BStr::new("abc"),
        ),
    ];

    for (name, input, expected) in cases {
        let mut formatter = OutputFormatter::new(true, IndexMap::new());
        let sanitized = ConsoleIO::sanitize(OutputFormatter::escape(input).unwrap(), true);

        assert_eq!(
            expected,
            formatter
                .format(Some(sanitized.as_bstr()))
                .unwrap()
                .unwrap(),
            "{name:?}"
        );
    }
}
