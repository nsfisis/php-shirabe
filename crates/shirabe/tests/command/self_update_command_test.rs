//! ref: composer/tests/Composer/Test/Command/SelfUpdateCommandTest.php sha1:0a300cd2e6a0c7ed0f3f7503e4429e574f91c038

use crate::test_case::{RunOptions, TearDown, get_application_tester, init_temp_composer};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    PHP_BINARY, PhpMixed, ToPhpString, error_message, extension_loaded, path_from_bytes,
};
use shirabe_symfony_console::input::{InputValue, ParameterName};
use shirabe_symfony_process::Process;

/// ref: SelfUpdateCommandTest::setUp. The `composer-test.phar` copy PHP also performs here lives in
/// `set_up_with_phar` instead, so the one test that never touches the phar is not blocked by the
/// missing fixture.
fn set_up() -> TearDown {
    init_temp_composer(None, None, None, true)
}

/// ref: SelfUpdateCommandTest::setUp, including the `composer-test.phar` copy. Returns the tear-down
/// guard and `$this->phar`.
fn set_up_with_phar() -> (TearDown, BString) {
    let tear_down = set_up();
    let phar = tear_down.working_dir().join("composer.phar");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../composer/tests/composer-test.phar"),
        &phar,
    )
    .unwrap();

    (tear_down, phar.to_php_string())
}

/// Runs the process with the output callback the PHP tests pass to `Process::run()`, which collects
/// stdout and stderr in the order they arrive.
fn run_capturing_output(process: &mut Process) -> (i64, BString) {
    let output = std::rc::Rc::new(std::cell::RefCell::new(BString::default()));
    let captured = output.clone();
    let status = process
        .run(
            Some(Box::new(move |_type, data| {
                captured.borrow_mut().extend_from_slice(data);
                Ok(false)
            })),
            IndexMap::new(),
        )
        .unwrap();
    let output = output.borrow().clone();

    (status, output)
}

/// Copies the phar into `$this->home`, where the phar subprocess looks for rollback backups:
/// `init_temp_composer` points `COMPOSER_HOME` (and thus data-dir) there.
fn plant_backup(tear_down: &TearDown, name: &BStr) {
    let home = tear_down.working_dir().join("composer-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::copy(
        tear_down.working_dir().join("composer.phar"),
        home.join(path_from_bytes(name)),
    )
    .unwrap();
}

fn rollback_process(phar: BString) -> Process {
    Process::new(
        vec![
            PHP_BINARY.to_owned(),
            phar,
            BString::from("self-update"),
            BString::from("--rollback"),
            BString::from("--no-interaction"),
        ],
        None,
        None,
        PhpMixed::Null,
        None,
    )
    .unwrap()
}

/// ref: SelfUpdateCommandTest::channelOptions
fn channel_options() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (BStr::new("--stable"), BStr::new("stable channel")),
        (BStr::new("--preview"), BStr::new("preview channel")),
        (BStr::new("--snapshot"), BStr::new("snapshot channel")),
    ]
}

#[test]
#[serial_test::serial]
#[ignore = "composer-test.phar is built by AllFunctionalTest::testBuildPhar via bin/compile, which has no equivalent here, so the fixture set_up_with_phar copies can never exist"]
fn test_successful_update() {
    let (_tear_down, phar) = set_up_with_phar();

    if shirabe::composer::VERSION != concat!("@package_version", "@") {
        eprintln!(
            "skipping: On releases this test can fail to upgrade as we are already on latest version"
        );
        return;
    }

    let mut app_tester = Process::new(
        vec![PHP_BINARY.to_owned(), phar, BString::from("self-update")],
        None,
        None,
        PhpMixed::Null,
        None,
    )
    .unwrap();
    let status = app_tester.run(None, IndexMap::new()).unwrap();
    assert_eq!(
        0,
        status,
        "{}",
        app_tester.get_error_output().unwrap().display_lossy()
    );

    assert!(
        app_tester
            .get_output()
            .unwrap()
            .contains_str("Upgrading to version")
    );
}

#[test]
#[serial_test::serial]
#[ignore = "composer-test.phar is built by AllFunctionalTest::testBuildPhar via bin/compile, which has no equivalent here, so the fixture set_up_with_phar copies can never exist"]
fn test_update_to_specific_version() {
    let (_tear_down, phar) = set_up_with_phar();

    let mut app_tester = Process::new(
        vec![
            PHP_BINARY.to_owned(),
            phar,
            BString::from("self-update"),
            BString::from("2.4.0"),
        ],
        None,
        None,
        PhpMixed::Null,
        None,
    )
    .unwrap();
    let status = app_tester.run(None, IndexMap::new()).unwrap();
    assert_eq!(
        0,
        status,
        "{}",
        app_tester.get_error_output().unwrap().display_lossy()
    );

    assert!(
        app_tester
            .get_output()
            .unwrap()
            .contains_str("Upgrading to version 2.4.0")
    );
}

#[test]
#[serial_test::serial]
fn test_update_with_invalid_option_throws_exception() {
    let _tear_down = set_up();

    let mut app_tester = get_application_tester();
    let err = app_tester
        .run(
            vec![
                (
                    ParameterName::of("command"),
                    InputValue::from("self-update"),
                ),
                (ParameterName::of("invalid-option"), InputValue::from(true)),
            ],
            RunOptions::default(),
        )
        .expect_err("expected InvalidArgumentException for the unknown argument");

    assert!(
        error_message(&err).contains_str("The \"invalid-option\" argument does not exist."),
        "expected error about unknown argument, got: {:?}",
        err,
    );
}

#[test]
#[serial_test::serial]
#[ignore = "composer-test.phar is built by AllFunctionalTest::testBuildPhar via bin/compile, which has no equivalent here, so the fixture set_up_with_phar copies can never exist"]
fn test_update_to_different_channel() {
    for (option, expected_output) in channel_options() {
        let (_tear_down, phar) = set_up_with_phar();

        if shirabe::composer::VERSION != concat!("@package_version", "@")
            && [BStr::new("--stable"), BStr::new("--preview")].contains(&option)
        {
            eprintln!(
                "skipping: On releases this test can fail to upgrade as we are already on latest version"
            );
            continue;
        }

        let mut app_tester = Process::new(
            vec![
                PHP_BINARY.to_owned(),
                phar,
                BString::from("self-update"),
                option.to_php_string(),
            ],
            None,
            None,
            PhpMixed::Null,
            None,
        )
        .unwrap();
        let (status, output) = run_capturing_output(&mut app_tester);
        assert_eq!(0, status, "{}", output.display_lossy());

        if option == "--snapshot" {
            // the snapshot channel is published as a commit sha, so if getcomposer.org built the
            // latest snapshot from the exact commit this phar was compiled from (a race when CI runs
            // right after a push) there is nothing to upgrade to and reporting the latest version is
            // a valid outcome
            assert!(
                output.contains_str("Upgrading to version")
                    || output.contains_str(
                        "You are already using the latest available Composer version"
                    ),
                "{}",
                output.display_lossy()
            );
        } else {
            assert!(output.contains_str("Upgrading to version"));
        }
        assert!(output.contains_str(expected_output));
    }
}

#[test]
#[serial_test::serial]
#[ignore = "composer-test.phar is built by AllFunctionalTest::testBuildPhar via bin/compile, which has no equivalent here, so the fixture set_up_with_phar copies can never exist"]
fn test_rollback_refuses_tampered_tagged_backup() {
    let (tear_down, phar) = set_up_with_phar();

    if !extension_loaded("openssl") {
        eprintln!("skipping: The openssl extension is required to verify phar signatures");
        return;
    }

    // Plant a backup named as the 2.4.0 release but whose contents are not the genuine 2.4.0 phar,
    // simulating a malicious backup dropped into a writable data-dir. The published 2.4.0 signature
    // is downloaded and must not match these contents, so the rollback has to be refused.
    plant_backup(&tear_down, BStr::new("2024-01-01_00-00-00-2.4.0-old.phar"));

    let mut app_tester = rollback_process(phar);
    let (status, output) = run_capturing_output(&mut app_tester);

    assert_ne!(0, status, "{}", output.display_lossy());
    assert!(output.contains_str("The phar signature did not match"));
}

#[test]
#[serial_test::serial]
#[ignore = "composer-test.phar is built by AllFunctionalTest::testBuildPhar via bin/compile, which has no equivalent here, so the fixture set_up_with_phar copies can never exist"]
fn test_rollback_to_snapshot_backup_warns_but_proceeds() {
    let (tear_down, phar) = set_up_with_phar();

    // Snapshot/dev backups (7-char commit sha) have no published signature, so verification is skipped
    // with a warning; in non-interactive mode it proceeds (interactively it would prompt for confirmation).
    plant_backup(
        &tear_down,
        BStr::new("2024-01-01_00-00-00-abc1234-old.phar"),
    );

    let mut app_tester = rollback_process(phar);
    let (status, output) = run_capturing_output(&mut app_tester);

    assert_eq!(0, status, "{}", output.display_lossy());
    assert!(output.contains_str("no signature is published for snapshot/dev builds"));
}

#[test]
#[ignore = "SelfUpdateCommand::parseBackupVersion is not ported: the self-update command is disabled, since Shirabe is not distributed as a phar"]
fn test_parse_backup_version() {
    // TODO(distribution): SelfUpdateCommand has no parseBackupVersion, because the phar-based
    // rollback it belongs to does not exist in Shirabe.
    todo!()
}
