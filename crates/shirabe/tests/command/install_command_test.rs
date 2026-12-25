//! ref: composer/tests/Composer/Test/Command/InstallCommandTest.php sha1:c7e2ddaee093fe66af6bc2a75ce6c179e5e14780

use crate::test_case::{
    RunOptions, create_composer_lock, create_installed_json, get_application_tester,
    get_complete_package, get_package, init_temp_composer,
};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::installer::Installer;
use shirabe_php_shim::{PhpMixed, trim};
use shirabe_symfony_console::input::{InputValue, ParameterName};

fn input(pairs: Vec<(&BStr, InputValue)>) -> Vec<(ParameterName, InputValue)> {
    pairs
        .into_iter()
        .map(|(k, v)| (ParameterName::of(k), v))
        .collect()
}

#[test]
#[serial_test::serial]
fn test_install_rejects_conflicted_lock_file() {
    let composer_json = serde_json::json!({ "name": "vendor/test" });
    let tear_down = init_temp_composer(Some(&composer_json), None, None, true);
    let dir = tear_down.working_dir();
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../composer/tests/Composer/Test/Json/Fixtures/composer-lock-merge-conflict-simple.txt"),
        dir.join("composer.lock"),
    )
    .unwrap();

    let mut app_tester = get_application_tester();
    let exit_code = app_tester
        .run(
            input(vec![(BStr::new("command"), InputValue::from("install"))]),
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(Installer::ERROR_LOCK_FILE_INVALID, i64::from(exit_code));
    let display = app_tester.get_display();
    assert!(
        display.contains_str("VCS merge conflict detected. Please run `shirabe update --lock`."),
        "{display:?}"
    );
    assert!(!dir.join("vendor").exists());

    drop(tear_down);
}

/// ref: InstallCommandTest::errorCaseProvider
fn error_cases() -> Vec<(
    &'static BStr,
    serde_json::Value,
    Vec<(&'static BStr, InputValue)>,
    &'static BStr,
)> {
    vec![
        (
            BStr::new("it writes an error when the dev flag is passed"),
            serde_json::json!({ "repositories": [] }),
            vec![(BStr::new("--dev"), InputValue::from(true))],
            BStr::new(
                r#"<warning>You are using the deprecated option "--dev". It has no effect and will break in Composer 3.</warning>
Installing dependencies from lock file (including require-dev)
Verifying lock file contents can be installed on current platform.
Nothing to install, update or remove
Generating autoload files"#,
            ),
        ),
        (
            BStr::new("it writes an error when no-suggest flag passed"),
            serde_json::json!({ "repositories": [] }),
            vec![(BStr::new("--no-suggest"), InputValue::from(true))],
            BStr::new(
                r#"<warning>You are using the deprecated option "--no-suggest". It has no effect and will break in Composer 3.</warning>
Installing dependencies from lock file (including require-dev)
Verifying lock file contents can be installed on current platform.
Nothing to install, update or remove
Generating autoload files"#,
            ),
        ),
        (
            BStr::new("it writes an error when packages passed"),
            serde_json::json!({ "repositories": [] }),
            vec![(
                BStr::new("packages"),
                InputValue::Array(vec!["vendor/package".into()]),
            )],
            BStr::new(
                r#"Invalid argument vendor/package. Use "shirabe require vendor/package" instead to add packages to your composer.json."#,
            ),
        ),
        (
            BStr::new("it writes an error when no-install flag is passed"),
            serde_json::json!({ "repositories": [] }),
            vec![(BStr::new("--no-install"), InputValue::from(true))],
            BStr::new(
                r#"Invalid option "--no-install". Use "shirabe update --no-install" instead if you are trying to update the composer.lock file."#,
            ),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_install_command_errors() {
    for (label, composer_json, command, expected) in error_cases() {
        let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

        let packages = [get_package("vendor/package", "1.2.3")];
        let dev_packages = [get_package("vendor/devpackage", "2.3.4")];

        create_composer_lock(&packages, &dev_packages);
        create_installed_json(&packages, &dev_packages, true);

        let mut app_tester = get_application_tester();
        let mut args = vec![(BStr::new("command"), InputValue::from("install"))];
        args.extend(command);
        let _ = app_tester.run(input(args), RunOptions::default());

        assert_eq!(
            trim(expected),
            trim(app_tester.get_display()),
            "case: {label}",
            label = label.display_lossy()
        );
    }
}

#[test]
#[serial_test::serial]
fn test_install_from_empty_vendor() {
    let composer_json = serde_json::json!({
        "repositories": [],
        "require": { "root/req": "1.*" },
        "require-dev": { "root/another": "1.*" },
    });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let root_req_package = get_package("root/req", "1.0.0");
    let another_package = get_package("root/another", "1.0.0");
    // Set as a metapackage so that we can do the whole post-remove update & install process without
    // Composer trying to download them (DownloadManager::getDownloaderForPackage).
    root_req_package.__set_type(BString::from("metapackage"));
    another_package.__set_type(BString::from("metapackage"));

    create_composer_lock(&[root_req_package], &[another_package]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("install")),
                (BStr::new("--no-progress"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(
        "Installing dependencies from lock file (including require-dev)
Verifying lock file contents can be installed on current platform.
Package operations: 2 installs, 0 updates, 0 removals
  - Installing root/another (1.0.0)
  - Installing root/req (1.0.0)
Generating autoload files",
        trim(app_tester.get_display())
    );
}

#[test]
#[serial_test::serial]
fn test_install_from_empty_vendor_no_dev() {
    let composer_json = serde_json::json!({
        "repositories": [],
        "require": { "root/req": "1.*" },
        "require-dev": { "root/another": "1.*" },
    });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let root_req_package = get_package("root/req", "1.0.0");
    let another_package = get_package("root/another", "1.0.0");
    // Set as a metapackage so that we can do the whole post-remove update & install process without
    // Composer trying to download them (DownloadManager::getDownloaderForPackage).
    root_req_package.__set_type(BString::from("metapackage"));
    another_package.__set_type(BString::from("metapackage"));

    create_composer_lock(&[root_req_package], &[another_package]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("install")),
                (BStr::new("--no-progress"), InputValue::from(true)),
                (BStr::new("--no-dev"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(
        "Installing dependencies from lock file
Verifying lock file contents can be installed on current platform.
Package operations: 1 install, 0 updates, 0 removals
  - Installing root/req (1.0.0)
Generating autoload files",
        trim(app_tester.get_display())
    );
}

#[test]
#[serial_test::serial]
fn test_install_new_packages_with_existing_partial_vendor() {
    let composer_json = serde_json::json!({
        "repositories": [],
        "require": {
            "root/req": "1.*",
            "root/another": "1.*",
        },
    });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let root_req_package = get_package("root/req", "1.0.0");
    let another_package = get_package("root/another", "1.0.0");
    // Set as a metapackage so that we can do the whole post-remove update & install process without
    // Composer trying to download them (DownloadManager::getDownloaderForPackage).
    root_req_package.__set_type(BString::from("metapackage"));
    another_package.__set_type(BString::from("metapackage"));

    create_composer_lock(&[root_req_package.clone(), another_package], &[]);
    create_installed_json(&[root_req_package], &[], true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("install")),
                (BStr::new("--no-progress"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(
        "Installing dependencies from lock file (including require-dev)
Verifying lock file contents can be installed on current platform.
Package operations: 1 install, 0 updates, 0 removals
  - Installing root/another (1.0.0)
Generating autoload files",
        trim(app_tester.get_display())
    );
}

#[test]
#[serial_test::serial]
fn test_abandoned_replacement_is_printed_literally() {
    let composer_json =
        serde_json::json!({ "repositories": [], "require": { "vendor/pkg": "1.*" } });
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let package = get_complete_package("vendor/pkg", "1.0.0");
    package.__set_type(BString::from("metapackage"));
    package.set_abandoned(PhpMixed::string(BString::from("<fg=foo>new/pkg</>")));
    create_composer_lock(&[package.into()], &[]);

    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("install")),
                (BStr::new("--no-progress"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!(0, status_code, "assertCommandIsSuccessful");
    let display = app_tester.get_display();
    assert!(
        display.contains_str("Package vendor/pkg is abandoned, you should avoid using it. Use <fg=foo>new/pkg</> instead."),
        "{display:?}"
    );
    assert!(
        display.contains_str("Generating autoload files"),
        "{display:?}"
    );
}
