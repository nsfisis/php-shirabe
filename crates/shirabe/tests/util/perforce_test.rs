//! ref: composer/tests/Composer/Test/Util/PerforceTest.php sha1:c520eb2325e3ac31e8540f9272abf742eb501249

use crate::io_stub::IOStub;
use crate::process_executor_mock::{cmd, cmd_full, get_process_executor_mock};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::exception::SecurityException;
use shirabe::io::{IOInterface, NullIO};
use shirabe::util::{Filesystem, MockHandler, Perforce, ProcessExecutor};
use shirabe_php_shim::{
    Catch as _, PHP_EOL, PhpMixed, RuntimeException, ToPhpString, bformat, error_message,
    path_from_bytes, path_to_bytes, php_str,
};
use shirabe_symfony_console::input::InputValue;

const TEST_DEPOT: &BStr = php_str(b"depot");
const TEST_BRANCH: &BStr = php_str(b"branch");
const TEST_P4USER: &BStr = php_str(b"user");
const TEST_CLIENT_NAME: &BStr = php_str(b"TEST");
const TEST_PORT: &BStr = php_str(b"port");
const TEST_PATH: &BStr = php_str(b"path");

fn get_test_repo_config() -> IndexMap<BString, PhpMixed> {
    let mut config = IndexMap::new();
    config.insert("depot".into(), PhpMixed::string(TEST_DEPOT.to_php_string()));
    config.insert(
        "branch".into(),
        PhpMixed::string(TEST_BRANCH.to_php_string()),
    );
    config.insert(
        "p4user".into(),
        PhpMixed::string(TEST_P4USER.to_php_string()),
    );
    config.insert(
        "unique_perforce_client_name".into(),
        PhpMixed::string(TEST_CLIENT_NAME.to_php_string()),
    );
    config
}

fn create_new_perforce_with_windows_flag(flag: bool) -> Perforce {
    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    Perforce::new(
        get_test_repo_config(),
        TEST_PORT.into(),
        path_from_bytes(TEST_PATH).to_path_buf(),
        process,
        flag,
        io,
    )
    .unwrap()
}

// Mirrors PHP `createNewPerforceWithWindowsFlag` but lets each test inject the mocked
// ProcessExecutor and IO it configured, matching the PHP `setUp` wiring.
fn create_perforce(
    flag: bool,
    process: std::rc::Rc<ProcessExecutor>,
    io: std::rc::Rc<dyn IOInterface>,
) -> Perforce {
    Perforce::new(
        get_test_repo_config(),
        TEST_PORT.into(),
        path_from_bytes(TEST_PATH).to_path_buf(),
        process,
        flag,
        io,
    )
    .unwrap()
}

// The expected decoded composer.json, equivalent to PerforceTest::getComposerJson()
// after json_decode($json, true): an empty `psr-0` object decodes to an empty array.
fn expected_composer_information() -> IndexMap<BString, PhpMixed> {
    let mut autoload = IndexMap::new();
    autoload.insert("psr-0".into(), PhpMixed::Array(IndexMap::new()));

    let mut expected = IndexMap::new();
    expected.insert(
        "name".into(),
        PhpMixed::string(BString::from("test/perforce")),
    );
    expected.insert(
        "description".into(),
        PhpMixed::string(BString::from("Basic project for testing")),
    );
    expected.insert(
        "minimum-stability".into(),
        PhpMixed::string(BString::from("dev")),
    );
    expected.insert("autoload".into(), PhpMixed::Array(autoload));
    expected
}

// Valid composer.json content fed as p4 print stdout. Equivalent to
// PerforceTest::getComposerJson(): the exact formatting is irrelevant because the
// production code json_decodes it.
const COMPOSER_JSON: &BStr = php_str(r#"{"name":"test/perforce","description":"Basic project for testing","minimum-stability":"dev","autoload":{"psr-0":{}}}"#.as_bytes());

#[test]
fn test_get_client_without_stream() {
    let mut perforce = create_new_perforce_with_windows_flag(true);

    let client = perforce.get_client();

    let expected = "composer_perforce_TEST_depot";
    assert_eq!(expected, client);
}

#[test]
fn test_get_client_from_stream() {
    let mut perforce = create_new_perforce_with_windows_flag(true);
    perforce.set_stream("//depot/branch".into());

    let client = perforce.get_client();

    let expected = "composer_perforce_TEST_depot_branch";
    assert_eq!(expected, client);
}

#[test]
fn test_get_stream_without_stream() {
    let mut perforce = create_new_perforce_with_windows_flag(true);

    let stream = perforce.get_stream();
    assert_eq!("//depot", stream);
}

#[test]
fn test_get_stream_with_stream() {
    let mut perforce = create_new_perforce_with_windows_flag(true);
    perforce.set_stream("//depot/branch".into());

    let stream = perforce.get_stream();
    assert_eq!("//depot/branch", stream);
}

#[test]
fn test_get_stream_without_label_with_stream_without_label() {
    let perforce = create_new_perforce_with_windows_flag(true);

    let stream = perforce.get_stream_without_label("//depot/branch".into());
    assert_eq!("//depot/branch", stream);
}

#[test]
fn test_get_stream_without_label_with_stream_with_label() {
    let perforce = create_new_perforce_with_windows_flag(true);

    let stream = perforce.get_stream_without_label("//depot/branching@label".into());
    assert_eq!("//depot/branching", stream);
}

#[test]
fn test_get_client_spec() {
    let mut perforce = create_new_perforce_with_windows_flag(true);

    let client_spec = perforce.get_p4_client_spec();
    let expected = "path/composer_perforce_TEST_depot.p4.spec";
    assert_eq!(expected, BStr::new(path_to_bytes(&client_spec)));
}

#[test]
fn test_generate_p4_command() {
    let mut perforce = create_new_perforce_with_windows_flag(true);

    let p4_command = perforce.generate_p4_command(vec!["do".into(), "something".into()], true);
    let expected = vec![
        BString::from("p4"),
        BString::from("-u"),
        BString::from("user"),
        BString::from("-c"),
        BString::from("composer_perforce_TEST_depot"),
        BString::from("-p"),
        BString::from("port"),
        BString::from("do"),
        BString::from("something"),
    ];
    assert_eq!(expected, p4_command);
}

#[test]
fn test_query_p4_user_with_user_already_set() {
    let mut perforce = create_new_perforce_with_windows_flag(true);

    perforce.query_p4_user().unwrap();
    assert_eq!(Some(BString::from(TEST_P4USER)), perforce.get_user());
}

#[test]
fn test_query_p4_user_with_user_set_in_p4_variables_with_windows_os() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            "p4 set",
            0,
            bformat!("P4USER=TEST_P4VARIABLE_USER{PHP_EOL}").to_owned(),
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);
    perforce.set_user(None);

    perforce.query_p4_user().unwrap();
    assert_eq!(
        Some(BString::from("TEST_P4VARIABLE_USER")),
        perforce.get_user()
    );
}

#[test]
fn test_query_p4_user_with_user_set_in_p4_variables_not_windows_os() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            "echo $P4USER",
            0,
            bformat!("TEST_P4VARIABLE_USER{PHP_EOL}").to_owned(),
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(false, process, io);
    perforce.set_user(None);

    perforce.query_p4_user().unwrap();
    assert_eq!(
        Some(BString::from("TEST_P4VARIABLE_USER")),
        perforce.get_user()
    );
}

#[test]
fn test_query_p4_user_queries_for_user() {
    // Non-strict empty process mock: the p4-variable lookup returns empty so the
    // code falls through to io->ask().
    let (process, _guard) = get_process_executor_mock(vec![], false, MockHandler::default());
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new().with_ask(InputValue::String(BString::from("TEST_QUERY_USER"))),
    );
    let mut perforce = create_perforce(true, process, io);
    perforce.set_user(None);

    perforce.query_p4_user().unwrap();
    assert_eq!(Some(BString::from("TEST_QUERY_USER")), perforce.get_user());
}

#[test]
fn test_query_p4_user_stores_response_to_query_for_user_with_windows() {
    let expected_command = bformat!(
        "p4 set P4USER={}",
        ProcessExecutor::escape("TEST_QUERY_USER")
    );
    let (process, _guard) = get_process_executor_mock(
        vec![cmd("p4 set"), cmd(expected_command.as_bstr())],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new().with_ask(InputValue::String(BString::from("TEST_QUERY_USER"))),
    );
    let mut perforce = create_perforce(true, process, io);
    perforce.set_user(None);

    perforce.query_p4_user().unwrap();
}

#[test]
fn test_query_p4_user_stores_response_to_query_for_user_without_windows() {
    let expected_command = bformat!(
        "export P4USER={}",
        ProcessExecutor::escape("TEST_QUERY_USER")
    );
    let (process, _guard) = get_process_executor_mock(
        vec![cmd("echo $P4USER"), cmd(expected_command.as_bstr())],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new().with_ask(InputValue::String(BString::from("TEST_QUERY_USER"))),
    );
    let mut perforce = create_perforce(false, process, io);
    perforce.set_user(None);

    perforce.query_p4_user().unwrap();
}

#[test]
fn test_query_p4_user_escapes_injection_on_windows() {
    let expected_command = bformat!(
        "p4 set P4USER={}",
        ProcessExecutor::escape("foo && calc.exe")
    );
    let (process, _guard) = get_process_executor_mock(
        vec![cmd("p4 set"), cmd(expected_command.as_bstr())],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new().with_ask(InputValue::String(BString::from("foo && calc.exe"))),
    );
    let mut perforce = create_perforce(true, process, io);
    perforce.set_user(None);

    perforce.query_p4_user().unwrap();
}

#[test]
fn test_query_p4_user_escapes_injection_on_unix() {
    let expected_command = bformat!("export P4USER={}", ProcessExecutor::escape("foo; id"));
    let (process, _guard) = get_process_executor_mock(
        vec![cmd("echo $P4USER"), cmd(expected_command.as_bstr())],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> =
        std::rc::Rc::new(IOStub::new().with_ask(InputValue::String(BString::from("foo; id"))));
    let mut perforce = create_perforce(false, process, io);
    perforce.set_user(None);

    perforce.query_p4_user().unwrap();
}

#[test]
fn test_query_p4_password_with_password_already_set() {
    let mut repo_config = IndexMap::new();
    repo_config.insert("depot".into(), PhpMixed::string(BString::from("depot")));
    repo_config.insert("branch".into(), PhpMixed::string(BString::from("branch")));
    repo_config.insert("p4user".into(), PhpMixed::string(BString::from("user")));
    repo_config.insert(
        "p4password".into(),
        PhpMixed::string(BString::from("TEST_PASSWORD")),
    );
    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = Perforce::new(
        repo_config,
        "port".into(),
        "path".into(),
        process,
        false,
        io,
    )
    .unwrap();

    let password = perforce.query_p4_password().unwrap();
    assert_eq!(Some(BString::from("TEST_PASSWORD")), password);
}

#[test]
fn test_query_p4_password_with_password_set_in_p4_variables_with_windows_os() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            "p4 set",
            0,
            bformat!("P4PASSWD=TEST_P4VARIABLE_PASSWORD{PHP_EOL}").to_owned(),
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    let password = perforce.query_p4_password().unwrap();
    assert_eq!(Some(BString::from("TEST_P4VARIABLE_PASSWORD")), password);
}

#[test]
fn test_query_p4_password_with_password_set_in_p4_variables_not_windows_os() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            "echo $P4PASSWD",
            0,
            bformat!("TEST_P4VARIABLE_PASSWORD{PHP_EOL}").to_owned(),
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(false, process, io);

    let password = perforce.query_p4_password().unwrap();
    assert_eq!(Some(BString::from("TEST_P4VARIABLE_PASSWORD")), password);
}

#[test]
fn test_query_p4_password_queries_for_password() {
    // Non-strict empty process mock: the p4-variable lookup returns empty so the
    // code falls through to io->askAndHideAnswer().
    let (process, _guard) = get_process_executor_mock(vec![], false, MockHandler::default());
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
        IOStub::new().with_ask_and_hide_answer(Some(BString::from("TEST_QUERY_PASSWORD"))),
    );
    let mut perforce = create_perforce(true, process, io);

    let password = perforce.query_p4_password().unwrap();
    assert_eq!(Some(BString::from("TEST_QUERY_PASSWORD")), password);
}

#[test]
fn test_is_logged_in() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd(vec!["p4", "-u", "user", "-p", "port", "login", "-s"])],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    perforce.is_logged_in().unwrap();
}

#[test]
fn test_get_branches_with_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-c",
                    "composer_perforce_TEST_depot_branch",
                    "-p",
                    "port",
                    "streams",
                    "//depot/...",
                ],
                0,
                bformat!("Stream //depot/branch mainline none 'branch'{PHP_EOL}").to_owned(),
                "",
            ),
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-p",
                    "port",
                    "changes",
                    "//depot/branch/...",
                ],
                0,
                "Change 1234 on 2014/03/19 by Clark.Stuth@Clark.Stuth_test_client 'test changelist'",
                "",
            ),
        ],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);
    perforce.set_stream("//depot/branch".into());

    let branches = perforce.get_branches();
    assert_eq!("//depot/branch@1234", branches[B("master")]);
}

#[test]
fn test_get_branches_without_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec!["p4", "-u", "user", "-p", "port", "changes", "//depot/..."],
            0,
            "Change 5678 on 2014/03/19 by Clark.Stuth@Clark.Stuth_test_client 'test changelist'",
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    let branches = perforce.get_branches();
    assert_eq!("//depot@5678", branches[B("master")]);
}

#[test]
fn test_get_tags_without_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot",
                "-p",
                "port",
                "labels",
            ],
            0,
            bformat!("Label 0.0.1 2013/07/31 'First Label!'{PHP_EOL}Label 0.0.2 2013/08/01 'Second Label!'{PHP_EOL}")
            .to_owned(),
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    let tags = perforce.get_tags();
    assert_eq!("//depot@0.0.1", tags[B("0.0.1")]);
    assert_eq!("//depot@0.0.2", tags[B("0.0.2")]);
}

#[test]
fn test_get_tags_with_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot_branch",
                "-p",
                "port",
                "labels",
            ],
            0,
            bformat!("Label 0.0.1 2013/07/31 'First Label!'{PHP_EOL}Label 0.0.2 2013/08/01 'Second Label!'{PHP_EOL}")
            .to_owned(),
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);
    perforce.set_stream("//depot/branch".into());

    let tags = perforce.get_tags();
    assert_eq!("//depot/branch@0.0.1", tags[B("0.0.1")]);
    assert_eq!("//depot/branch@0.0.2", tags[B("0.0.2")]);
}

#[test]
fn test_check_stream_without_stream() {
    let mut perforce = create_new_perforce_with_windows_flag(true);

    let result = perforce.check_stream();
    assert!(!result);
    assert!(!perforce.is_stream());
}

#[test]
fn test_check_stream_with_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec!["p4", "-u", "user", "-p", "port", "depots"],
            0,
            "Depot depot 2013/06/25 stream /p4/1/depots/depot/... 'Created by Me'",
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    let result = perforce.check_stream();
    assert!(result);
    assert!(perforce.is_stream());
}

#[test]
fn test_get_composer_information_without_label_without_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot",
                "-p",
                "port",
                "print",
                "//depot/composer.json",
            ],
            0,
            COMPOSER_JSON,
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    let result = perforce.get_composer_information("//depot".into()).unwrap();
    assert_eq!(Some(expected_composer_information()), result);
}

#[test]
fn test_get_composer_information_with_label_without_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-p",
                    "port",
                    "files",
                    "//depot/composer.json@0.0.1",
                ],
                0,
                "//depot/composer.json#1 - branch change 10001 (text)",
                "",
            ),
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-c",
                    "composer_perforce_TEST_depot",
                    "-p",
                    "port",
                    "print",
                    "//depot/composer.json@10001",
                ],
                0,
                COMPOSER_JSON,
                "",
            ),
        ],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    let result = perforce
        .get_composer_information("//depot@0.0.1".into())
        .unwrap();
    assert_eq!(Some(expected_composer_information()), result);
}

#[test]
fn test_get_composer_information_without_label_with_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot_branch",
                "-p",
                "port",
                "print",
                "//depot/branch/composer.json",
            ],
            0,
            COMPOSER_JSON,
            "",
        )],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);
    perforce.set_stream("//depot/branch".into());

    let result = perforce
        .get_composer_information("//depot/branch".into())
        .unwrap();
    assert_eq!(Some(expected_composer_information()), result);
}

#[test]
fn test_get_composer_information_with_label_with_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-p",
                    "port",
                    "files",
                    "//depot/branch/composer.json@0.0.1",
                ],
                0,
                "//depot/composer.json#1 - branch change 10001 (text)",
                "",
            ),
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-c",
                    "composer_perforce_TEST_depot_branch",
                    "-p",
                    "port",
                    "print",
                    "//depot/branch/composer.json@10001",
                ],
                0,
                COMPOSER_JSON,
                "",
            ),
        ],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);
    perforce.set_stream("//depot/branch".into());

    let result = perforce
        .get_composer_information("//depot/branch@0.0.1".into())
        .unwrap();
    assert_eq!(Some(expected_composer_information()), result);
}

#[test]
#[serial_test::serial]
fn test_sync_code_base_without_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd(vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot",
                "-p",
                "port",
                "fstat",
                "-T",
                "clientFile,headType,headAction",
                "//composer_perforce_TEST_depot/...@label",
            ]),
            cmd(vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot",
                "-p",
                "port",
                "sync",
                "-f",
                "@label",
            ]),
        ],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);

    perforce.sync_code_base(Some("label".into())).unwrap();
}

#[test]
#[serial_test::serial]
fn test_sync_code_base_with_stream() {
    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd(vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot_branch",
                "-p",
                "port",
                "fstat",
                "-T",
                "clientFile,headType,headAction",
                "//composer_perforce_TEST_depot_branch/...@label",
            ]),
            cmd(vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot_branch",
                "-p",
                "port",
                "sync",
                "-f",
                "@label",
            ]),
        ],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process, io);
    perforce.set_stream("//depot/branch".into());

    perforce.sync_code_base(Some("label".into())).unwrap();
}

#[test]
#[serial_test::serial]
fn test_sync_code_base_allows_symlinks_and_deleted_files_below_them() {
    let fstat = concat!(
        "... clientFile /path/src/Foo.php\n... headType text\n... headAction add\n\n",
        "... clientFile /path/docs/latest\n... headType symlink\n... headAction edit\n\n",
        "... clientFile /path/docs/latest/old.md\n... headType text\n... headAction delete\n\n",
        "... clientFile /path/docs/latest-notes.md\n... headType text\n... headAction add\n\n",
    );

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-c",
                    "composer_perforce_TEST_depot",
                    "-p",
                    "port",
                    "fstat",
                    "-T",
                    "clientFile,headType,headAction",
                    "//composer_perforce_TEST_depot/...@label",
                ],
                0,
                fstat,
                "",
            ),
            cmd(vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot",
                "-p",
                "port",
                "sync",
                "-f",
                "@label",
            ]),
        ],
        true,
        MockHandler::default(),
    );
    let mut perforce = create_perforce(true, process, std::rc::Rc::new(NullIO::new()));

    perforce.sync_code_base(Some("label".into())).unwrap();
}

#[test]
#[serial_test::serial]
fn test_sync_code_base_allows_backslash_in_file_names_outside_windows() {
    let fstat = concat!(
        "... clientFile /path/docs/latest\n... headType symlink\n... headAction add\n\n",
        "... clientFile /path/docs/latest\\\\notes.md\n... headType text\n... headAction add\n\n",
    );

    let (process, _guard) = get_process_executor_mock(
        vec![
            cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-c",
                    "composer_perforce_TEST_depot",
                    "-p",
                    "port",
                    "fstat",
                    "-T",
                    "clientFile,headType,headAction",
                    "//composer_perforce_TEST_depot/...@label",
                ],
                0,
                fstat,
                "",
            ),
            cmd(vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot",
                "-p",
                "port",
                "sync",
                "-f",
                "@label",
            ]),
        ],
        true,
        MockHandler::default(),
    );
    let mut perforce = create_perforce(false, process, std::rc::Rc::new(NullIO::new()));

    perforce.sync_code_base(Some("label".into())).unwrap();
}

#[test]
#[serial_test::serial]
fn test_sync_code_base_does_not_sync_if_files_cannot_be_listed() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec![
                "p4",
                "-u",
                "user",
                "-c",
                "composer_perforce_TEST_depot",
                "-p",
                "port",
                "fstat",
                "-T",
                "clientFile,headType,headAction",
                "//composer_perforce_TEST_depot/...@label",
            ],
            1,
            "",
            "Request too large",
        )],
        true,
        MockHandler::default(),
    );
    let mut perforce = create_perforce(true, process, std::rc::Rc::new(NullIO::new()));

    let e = perforce.sync_code_base(Some("label".into())).unwrap_err();
    assert!(e.is_instanceof::<RuntimeException>(), "{e:?}");
    assert!(error_message(&e).contains_str(
        "Failed to list the files of the Perforce source //depot: Request too large"
    ));
}

#[test]
#[serial_test::serial]
fn test_sync_code_base_rejects_files_below_symlinks() {
    for (name, fstat) in provide_files_below_symlinks() {
        let (process, _guard) = get_process_executor_mock(
            vec![cmd_full(
                vec![
                    "p4",
                    "-u",
                    "user",
                    "-c",
                    "composer_perforce_TEST_depot",
                    "-p",
                    "port",
                    "fstat",
                    "-T",
                    "clientFile,headType,headAction",
                    "//composer_perforce_TEST_depot/...@label",
                ],
                0,
                fstat,
                "",
            )],
            true,
            MockHandler::default(),
        );
        let mut perforce = create_perforce(true, process, std::rc::Rc::new(NullIO::new()));

        let e = perforce.sync_code_base(Some("label".into())).unwrap_err();
        assert!(e.is_instanceof::<RuntimeException>(), "{name:?}: {e:?}");
        assert!(
            error_message(&e).contains_str("contains the symbolic link"),
            "{name:?}: {e:?}"
        );
    }
}

fn provide_files_below_symlinks() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new("direct child"),
            BStr::new(concat!(
                "... clientFile /path/docs/latest\n... headType symlink\n... headAction add\n\n",
                "... clientFile /path/docs/latest/file.md\n... headType text\n... headAction add\n\n",
            )),
        ),
        (
            BStr::new("nested, listed before the link, modified type"),
            BStr::new(concat!(
                "... clientFile /path/docs/latest/a/b/file.md\n... headType text\n... headAction edit\n\n",
                "... clientFile /path/docs/latest\n... headType symlink+w\n... headAction add\n\n",
            )),
        ),
        (
            BStr::new("link and directory differing in case"),
            BStr::new(concat!(
                "... clientFile /path/docs/Latest\n... headType symlink\n... headAction add\n\n",
                "... clientFile /path/docs/latest/file.md\n... headType text\n... headAction add\n\n",
            )),
        ),
        (
            BStr::new("windows paths and line endings"),
            BStr::new(concat!(
                "... clientFile C:\\path\\docs\\latest\r\n... headType symlink\r\n... headAction add\r\n\r\n",
                "... clientFile C:\\path\\docs\\latest\\file.md\r\n... headType text\r\n... headAction add\r\n\r\n",
            )),
        ),
    ]
}

#[test]
fn test_check_server_exists() {
    let (process, _guard) = get_process_executor_mock(
        vec![cmd(vec![
            "p4",
            "-p",
            "perforce.does.exist:port",
            "info",
            "-s",
        ])],
        true,
        MockHandler::default(),
    );

    let result =
        Perforce::check_server_exists("perforce.does.exist:port".into(), &process).unwrap();
    assert!(result);
}

#[test]
fn test_check_server_client_error() {
    // PHP mocks ProcessExecutor::execute -> 127. The mock harness returns the
    // configured return code for the matched command.
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            vec!["p4", "-p", "perforce.does.exist:port", "info", "-s"],
            127,
            "",
            "",
        )],
        true,
        MockHandler::default(),
    );

    let result =
        Perforce::check_server_exists("perforce.does.exist:port".into(), &process).unwrap();
    assert!(!result);
}

#[test]
fn test_check_server_exists_rejects_command_executing_port() {
    // no process must be started at all for a rsh:/jsh: endpoint, as the p4 client would
    // execute it instead of connecting to a server
    let (process, _guard) = get_process_executor_mock(vec![], true, MockHandler::default());

    assert!(!Perforce::check_server_exists("rsh:touch /tmp/pwned".into(), &process).unwrap());
}

#[test]
fn test_is_valid_port_accepts_network_endpoints() {
    for port in provide_valid_ports() {
        assert!(Perforce::is_valid_port(port), "{port:?}");
    }
}

fn provide_valid_ports() -> Vec<&'static BStr> {
    vec![
        BStr::new("1666"),
        BStr::new("perforce"),
        BStr::new("p4.example.org:1666"),
        BStr::new("perforce.does.exist:port"),
        BStr::new("tcp:p4.example.org:1666"),
        BStr::new("tcp4:p4.example.org:1666"),
        BStr::new("ssl:p4.example.org:1666"),
        BStr::new("SSL:p4.example.org:1666"),
        BStr::new("ssl64:[2001:db8::1]:1666"),
        BStr::new("tcp6:[::1]:1666"),
    ]
}

#[test]
fn test_is_valid_port_rejects_non_network_endpoints() {
    for port in provide_invalid_ports() {
        assert!(!Perforce::is_valid_port(port), "{port:?}");
    }
}

fn provide_invalid_ports() -> Vec<&'static BStr> {
    vec![
        // rsh:/jsh: make the p4 client run the rest of the value as a local command
        BStr::new("rsh:/tmp/evil.sh"),
        BStr::new("rsh:evil"),
        BStr::new("RSH:evil"),
        BStr::new(" rsh:evil"),
        BStr::new("jsh:evil"),
        BStr::new("JsH:evil"),
        BStr::new("rsh :evil"),
        // not valid endpoints either way
        BStr::new("tcp:p4.example.org:1666; touch /tmp/pwned"),
        BStr::new("https://example.org/vendor/pkg.git"),
        BStr::new("-p1666"),
        BStr::new(""),
    ]
}

#[test]
fn test_creating_perforce_with_command_executing_port_throws() {
    let process = std::rc::Rc::new(ProcessExecutor::new(None));
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let error = Perforce::new(
        get_test_repo_config(),
        "rsh:touch /tmp/pwned".into(),
        path_from_bytes(TEST_PATH).to_path_buf(),
        process,
        false,
        io,
    )
    .unwrap_err();

    assert!(error.is_instanceof::<SecurityException>());
    assert!(
        error_message(&error).contains_str("Invalid Perforce port (rsh:touch /tmp/pwned)"),
        "{error}"
    );
}

#[test]
fn test_cleanup_client_spec_should_delete_client() {
    let test_client = BStr::new("composer_perforce_TEST_depot");
    let (process, _guard) = get_process_executor_mock(
        vec![cmd(vec![
            BStr::new("p4"),
            BStr::new("-u"),
            TEST_P4USER,
            BStr::new("-p"),
            TEST_PORT,
            BStr::new("client"),
            BStr::new("-d"),
            test_client,
        ])],
        true,
        MockHandler::default(),
    );
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut perforce = create_perforce(true, process.clone(), io);

    let fs = std::rc::Rc::new(Filesystem::new(Some(process)));
    perforce.set_filesystem(fs);

    perforce.cleanup_client_spec();
}
