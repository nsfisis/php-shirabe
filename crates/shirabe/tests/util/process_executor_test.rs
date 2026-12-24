//! ref: composer/tests/Composer/Test/Util/ProcessExecutorTest.php sha1:958a94094f6ad1be05f6d444968fa4ac0c269771

// These run real subprocesses (capturing output/stderr/timeout) and assert ProcessExecutor's
// password hiding, line splitting and argument escaping. A few data points remain unportable —
// see the individual `// TODO(async)` comments below.

use bstr::{BStr, BString, ByteSlice as _};
use shirabe::io::{BufferIO, ConsoleIO, IOInterface};
use shirabe::util::ProcessExecutor;
use shirabe_php_shim::{PHP_EOL, bformat, trim};
use shirabe_symfony_console::helper::{HelperSet, QuestionHelper};
use shirabe_symfony_console::input::{ArrayInput, InputInterface};
use shirabe_symfony_console::output::{
    BufferedOutput, OutputInterface, VERBOSITY_DEBUG, VERBOSITY_NORMAL,
};

#[test]
fn test_execute_captures_output() {
    let process = ProcessExecutor::new(None);
    let mut output = BString::default();
    process.execute("echo foo", &mut output, None).unwrap();
    assert_eq!(bformat!("foo{PHP_EOL}"), output);
}

#[test]
fn test_execute_outputs_if_not_captured() {
    // ob_start() and ob_get_clean() have no counterparts in Rust. It is known incompatibility; See
    // docs/known-incompatibilities.md.
}

#[test]
fn test_use_io_is_not_null_and_if_not_captured() {
    use crate::io_stub::IOStub;

    let io = std::rc::Rc::new(IOStub::new());
    let process = ProcessExecutor::new(Some(io.clone() as std::rc::Rc<dyn IOInterface>));

    process
        .execute("echo foo", ProcessExecutor::FORWARD_OUTPUT, None)
        .unwrap();

    assert_eq!(
        vec![(bformat!("foo{PHP_EOL}"), false)],
        io.write_raw_calls()
    );
}

#[test]
fn test_execute_captures_stderr() {
    let process = ProcessExecutor::new(None);
    let mut output = BString::default();
    process.execute("cat foo", &mut output, None).unwrap();
    assert!(
        process
            .get_error_output()
            .contains_str("foo: No such file or directory")
    );
}

#[test]
fn test_timeout() {
    ProcessExecutor::set_timeout(1_i64);
    let process = ProcessExecutor::new(None);
    assert_eq!(1, ProcessExecutor::get_timeout());
    let _ = &process;
    ProcessExecutor::set_timeout(60_i64);
}

fn hide_password_provider() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new("echo https://foo:bar@example.org/"),
            BStr::new("echo https://foo:***@example.org/"),
        ),
        (
            BStr::new("echo http://foo@example.org"),
            BStr::new("echo http://foo@example.org"),
        ),
        (
            BStr::new("echo http://abcdef1234567890234578:x-oauth-token@github.com/"),
            BStr::new("echo http://abc***:***@github.com/"),
        ),
        (
            BStr::new(
                "echo http://github_pat_1234567890abcdefghijkl_1234567890abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVW:x-oauth-token@github.com/",
            ),
            BStr::new("echo http://git***:***@github.com/"),
        ),
        (
            BStr::new("echo http://ghp_1234567890abcdefghijklmnopqrstuvwxyzAB@github.com/"),
            BStr::new("echo http://ghp***@github.com/"),
        ),
        (
            BStr::new("echo http://abcdef1234567890234578@github.com/"),
            BStr::new("echo http://abc***@github.com/"),
        ),
        (
            BStr::new(
                "svn ls --verbose --non-interactive  --username 'foo' --password 'bar'  'https://foo.example.org/svn/'",
            ),
            BStr::new(
                "svn ls --verbose --non-interactive  --username 'foo' --password '***'  'https://foo.example.org/svn/'",
            ),
        ),
        (
            BStr::new(
                "svn ls --verbose --non-interactive  --username 'foo' --password 'bar 'bar'  'https://foo.example.org/svn/'",
            ),
            BStr::new(
                "svn ls --verbose --non-interactive  --username 'foo' --password '***'  'https://foo.example.org/svn/'",
            ),
        ),
    ]
}

#[test]
fn test_hide_passwords() {
    for (command, expected_command_output) in hide_password_provider() {
        let buffer =
            std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_DEBUG, None).unwrap());
        let process = ProcessExecutor::new(Some(buffer.clone() as std::rc::Rc<dyn IOInterface>));
        let mut output = BString::default();
        process
            .execute(command.to_owned(), &mut output, None)
            .unwrap();
        assert_eq!(
            bformat!("Executing command (CWD): {expected_command_output}"),
            trim(buffer.get_output())
        );
    }
}

fn hide_password_in_array_commands_provider() -> Vec<(Vec<&'static BStr>, Vec<&'static BStr>)> {
    vec![
        (
            [
                "echo",
                "--username",
                "foo",
                "--password",
                "s3cr3t",
                "--",
                "https://foo.example.org/svn/",
            ]
            .map(BStr::new)
            .to_vec(),
            [
                "echo",
                "--username",
                "foo",
                "--password",
                "***",
                "--",
                "https://foo.example.org/svn/",
            ]
            .map(BStr::new)
            .to_vec(),
        ),
        (
            [
                "echo",
                "--username",
                "foo",
                "--password=s3cr3t",
                "--",
                "https://foo.example.org/svn/",
            ]
            .map(BStr::new)
            .to_vec(),
            [
                "echo",
                "--username",
                "foo",
                "--password=***",
                "--",
                "https://foo.example.org/svn/",
            ]
            .map(BStr::new)
            .to_vec(),
        ),
    ]
}

#[test]
fn test_hide_passwords_in_array_commands() {
    for (command, expected_command) in hide_password_in_array_commands_provider() {
        let buffer =
            std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_DEBUG, None).unwrap());
        let process = ProcessExecutor::new(Some(buffer.clone() as std::rc::Rc<dyn IOInterface>));
        let mut output = BString::default();
        process
            .execute(
                command
                    .into_iter()
                    .map(ToOwned::to_owned)
                    .collect::<Vec<BString>>(),
                &mut output,
                None,
            )
            .unwrap();
        let expected = bstr::join(" ", expected_command.iter().map(ProcessExecutor::escape));
        assert_eq!(
            bformat!("Executing command (CWD): {}", BString::from(expected)),
            trim(buffer.get_output())
        );
        assert!(!buffer.get_output().contains_str("s3cr3t"));
    }
}

#[test]
fn test_doesnt_hide_ports() {
    let buffer =
        std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_DEBUG, None).unwrap());
    let process = ProcessExecutor::new(Some(buffer.clone() as std::rc::Rc<dyn IOInterface>));
    let mut output = BString::default();
    process
        .execute("echo https://localhost:1234/", &mut output, None)
        .unwrap();
    assert_eq!(
        "Executing command (CWD): echo https://localhost:1234/",
        trim(buffer.get_output())
    );
}

#[test]
fn test_split_lines() {
    let process = ProcessExecutor::new(None);
    assert!(process.split_lines("").is_empty());
    // PHP: $process->splitLines(null). `split_lines` takes a string where PHP takes `?string`, and
    // its body opens with `trim((string) $output)`, so the caller performs the null-to-"" cast.
    assert!(process.split_lines("").is_empty());
    assert_eq!(vec!["foo"], process.split_lines("foo"));
    assert_eq!(vec!["foo", "bar"], process.split_lines("foo\nbar"));
    assert_eq!(vec!["foo", "bar"], process.split_lines("foo\r\nbar"));
    assert_eq!(vec!["foo", "bar"], process.split_lines("foo\r\nbar\n"));
}

#[test]
fn test_console_io_does_not_format_symfony_console_style() {
    let output = std::rc::Rc::new(std::cell::RefCell::new(BufferedOutput::new(
        Some(VERBOSITY_NORMAL),
        true,
        None,
    )));
    let input: std::rc::Rc<std::cell::RefCell<dyn InputInterface>> = std::rc::Rc::new(
        std::cell::RefCell::new(ArrayInput::new(vec![], None).unwrap()),
    );
    let console_io = ConsoleIO::new(
        input,
        output.clone() as std::rc::Rc<std::cell::RefCell<dyn OutputInterface>>,
        HelperSet::new(vec![(
            None,
            std::rc::Rc::new(std::cell::RefCell::new(QuestionHelper::default())),
        )]),
    );
    let process = ProcessExecutor::new(Some(
        std::rc::Rc::new(console_io) as std::rc::Rc<dyn IOInterface>
    ));

    process
        .execute(
            r#"php -ddisplay_errors=0 -derror_reporting=0 -r "echo '<error>foo</error>'.PHP_EOL;""#,
            ProcessExecutor::FORWARD_OUTPUT,
            None,
        )
        .unwrap();
    assert_eq!(
        bformat!("<error>foo</error>{PHP_EOL}"),
        output.borrow().fetch()
    );
}

#[ignore = "none of the three symbols this test drives exist: execute_async returns a plain future with no cancel(), and ProcessExecutor has no count_active_jobs or wait (PHP's $jobs/$maxJobs queue is a tokio semaphore here)"]
#[test]
fn test_execute_async_cancel() {
    // TODO(async): PHP's executeAsync returns a React\Promise\PromiseInterface with cancel(),
    // and the test reads countActiveJobs() around it and then calls wait(). execute_async here
    // returns a plain future with no cancel(), and ProcessExecutor has neither count_active_jobs
    // nor wait: the PHP job queue those methods expose is a tokio semaphore in this port.
    todo!()
}

fn data_escape_arguments() -> Vec<(&'static BStr, &'static BStr)> {
    // (argument, unix-expected). Not on Windows, so the unix column is used.
    // null and false arguments are coerced to the empty string.
    vec![
        (BStr::new(""), BStr::new("''")),
        (BStr::new(""), BStr::new("''")),
        (BStr::new(""), BStr::new("''")),
        (BStr::new("a'bc"), BStr::new("'a'\\''bc'")),
        (BStr::new("a\nb\nc"), BStr::new("'a\nb\nc'")),
        (BStr::new("a b c"), BStr::new("'a b c'")),
        (BStr::new("a\tb\tc"), BStr::new("'a\tb\tc'")),
        (BStr::new("abc"), BStr::new("'abc'")),
        (BStr::new("a,bc"), BStr::new("'a,bc'")),
        (BStr::new("a\"bc"), BStr::new("'a\"bc'")),
        (BStr::new("a\\\"bc"), BStr::new("'a\\\"bc'")),
        (BStr::new("ab\\\\c\\"), BStr::new("'ab\\\\c\\'")),
        (BStr::new("a b c\\\\"), BStr::new("'a b c\\\\'")),
        (BStr::new("a \"b\" c"), BStr::new("'a \"b\" c'")),
        (BStr::new("%path%"), BStr::new("'%path%'")),
        (BStr::new("%path"), BStr::new("'%path'")),
        (BStr::new("%%path"), BStr::new("'%%path'")),
        (BStr::new("!path!"), BStr::new("'!path!'")),
        (BStr::new("!path"), BStr::new("'!path'")),
        (BStr::new("!!path"), BStr::new("'!!path'")),
        (BStr::new("<>\"&|()^"), BStr::new("'<>\"&|()^'")),
        (BStr::new("<> &| ()^"), BStr::new("'<> &| ()^'")),
        (BStr::new("<>&|()^"), BStr::new("'<>&|()^'")),
    ]
}

#[test]
fn test_escape_argument() {
    for (argument, unix) in data_escape_arguments() {
        assert_eq!(unix, ProcessExecutor::escape(argument));
    }
}

// Exercises the ProcessExecutorMock infrastructure (cf.
// composer/tests/Composer/Test/Mock/ProcessExecutorMock.php): expectations are matched in order,
// stdout is captured back, stderr surfaces via get_error_output, and assert_complete (via the
// guard) verifies the queue was fully consumed.
#[test]
fn test_mock_consumes_expectations_in_order() {
    use crate::process_executor_mock::{cmd_full, get_process_executor_mock};
    use shirabe::util::MockHandler;

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full("git command", 1, "out one", ""),
            cmd_full(["git", "--version"], 0, "git version 2.0.0", "warn"),
        ],
        true,
        MockHandler::default(),
    );

    let mut output = BString::default();
    let rc = process.execute("git command", &mut output, None).unwrap();
    assert_eq!(1, rc);
    assert_eq!("out one", output);

    let mut output2 = BString::default();
    let rc2 = process
        .execute(&["git", "--version"], &mut output2, None)
        .unwrap();
    assert_eq!(0, rc2);
    assert_eq!("git version 2.0.0", output2);
    assert_eq!("warn", process.get_error_output());
}

// Non-strict mode falls back to the default handler for unexpected commands.
#[test]
fn test_mock_default_handler_for_unexpected_command() {
    use crate::process_executor_mock::get_process_executor_mock;
    use shirabe::util::MockHandler;

    let (process, _guard) = get_process_executor_mock(
        vec![],
        false,
        MockHandler {
            r#return: 7,
            stdout: BString::from("fallback"),
            stderr: BString::default(),
        },
    );

    let mut output = BString::default();
    let rc = process.execute("anything goes", &mut output, None).unwrap();
    assert_eq!(7, rc);
    assert_eq!("fallback", output);
}
