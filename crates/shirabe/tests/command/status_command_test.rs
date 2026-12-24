//! ref: composer/tests/Composer/Test/Command/StatusCommandTest.php sha1:5236eb5ffef400509662c5771b24e0fd8c02842d

use crate::test_case::{
    RunOptions, TearDown, create_composer_lock, create_installed_json, get_application_tester,
    get_complete_package, get_package, init_temp_composer,
};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::package::PackageInterfaceHandle;
use shirabe::util::ProcessExecutor;
use shirabe_php_shim::{
    ToPhpString, bformat, display_to_bytes, implode, path_from_bytes, path_to_bytes, trim,
    utf8_text,
};
use shirabe_symfony_console::input::{InputValue, ParameterName};

fn input(pairs: Vec<(&BStr, InputValue)>) -> Vec<(ParameterName, InputValue)> {
    pairs
        .into_iter()
        .map(|(k, v)| (ParameterName::of(k), v))
        .collect()
}

#[test]
#[serial_test::serial]
fn test_status_for_installed_dist_files() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "require": {"root/req": "1.*"},
            "repositories": [],
        })),
        None,
        None,
        true,
    );
    let directory = tear_down.working_dir();
    std::fs::write("package.txt", "original content").unwrap();
    let package = get_package("root/req", "1.0.0");
    package.set_dist_type(Some("file".into()));
    package.set_dist_url(Some(bformat!(
        "file://{}/package.txt",
        path_to_bytes(&directory)
    )));
    package.set_installation_source(Some("dist".into()));
    create_composer_lock(&[package], &[]);
    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            input(vec![(BStr::new("command"), InputValue::from("install"))]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code, "assertCommandIsSuccessful");

    let status = || {
        let mut app_tester = get_application_tester();
        let status_code = app_tester
            .run(
                input(vec![
                    (BStr::new("command"), InputValue::from("status")),
                    (BStr::new("--verbose"), InputValue::from(true)),
                ]),
                RunOptions::default(),
            )
            .unwrap();
        (status_code, app_tester.get_display())
    };
    let (status_code, display) = status();
    assert_eq!(0, status_code, "assertCommandIsSuccessful");
    assert_eq!("No local changes", trim(&display).as_bstr());

    std::fs::write("vendor/root/req/package.txt", "modified content").unwrap();
    let (status_code, display) = status();
    assert_eq!(1, status_code);
    assert!(display.contains_str("package.txt"));
    assert!(!display.contains_str("Failed to detect changes:"));
}

#[test]
#[serial_test::serial]
fn test_no_local_changes() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({ "require": { "root/req": "1.*" } })),
        None,
        None,
        true,
    );

    let package = get_complete_package("root/req", "1.0.0");
    package.__set_type(BString::from("metapackage"));

    let packages: Vec<PackageInterfaceHandle> = vec![package.into()];

    create_composer_lock(&packages, &[]);
    create_installed_json(&packages, &[], true);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            vec![(ParameterName::of("command"), InputValue::from("status"))],
            RunOptions::default(),
        )
        .unwrap();

    assert_eq!("No local changes", trim(app_tester.get_display()));

    drop(tear_down);
}

/// ref: StatusCommandTest::locallyModifiedPackagesUseCaseProvider entry.
struct LocallyModifiedPackageData {
    name: &'static BStr,
    version: &'static BStr,
    installation_source: &'static BStr,
    r#type: &'static BStr,
    url: &'static BStr,
    reference: Option<&'static BStr>,
}

/// ref: StatusCommandTest::testLocallyModifiedPackages (data provider rolled into a helper).
fn run_locally_modified_packages_case(
    composer_json: serde_json::Value,
    command_flags: Vec<(&BStr, InputValue)>,
    package_data: LocallyModifiedPackageData,
) {
    let _tear_down = init_temp_composer(Some(&composer_json), None, None, true);

    let package = get_package(package_data.name, package_data.version);
    package.set_installation_source(Some(package_data.installation_source.to_php_string()));

    if package_data.installation_source == "source" {
        package.__set_source_type(Some(package_data.r#type.to_php_string()));
        package.set_source_url(Some(package_data.url.to_php_string()));
        package.set_source_reference(package_data.reference.map(|reference| reference.to_owned()));
    }

    if package_data.installation_source == "dist" {
        package.set_dist_type(Some(package_data.r#type.to_php_string()));
        package.set_dist_url(Some(package_data.url.to_php_string()));
        package.set_dist_reference(package_data.reference.map(|reference| reference.to_owned()));
    }

    create_composer_lock(&[package], &[]);

    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![(BStr::new("command"), InputValue::from("install"))]),
            RunOptions::default(),
        )
        .unwrap();

    std::fs::write(
        std::env::current_dir()
            .unwrap()
            .join("vendor")
            .join(path_from_bytes(&package_data.name))
            .join("composer.json"),
        "{}",
    )
    .unwrap();

    let mut status_input = vec![(BStr::new("command"), InputValue::from("status"))];
    status_input.extend(command_flags);
    app_tester
        .run(input(status_input), RunOptions::default())
        .unwrap();

    let expected = "You have changes in the following dependencies:";
    let actual = app_tester.get_display();
    let actual = trim(&actual);

    assert!(actual.contains_str(expected));
    assert!(actual.contains_str(package_data.name));
}

#[test]
#[serial_test::serial]
fn test_locally_modified_packages_from_source() {
    run_locally_modified_packages_case(
        serde_json::json!({ "require": { "composer/class-map-generator": "^1.0" } }),
        vec![],
        LocallyModifiedPackageData {
            name: BStr::new("composer/class-map-generator"),
            version: BStr::new("1.1"),
            installation_source: BStr::new("source"),
            r#type: BStr::new("git"),
            url: BStr::new("https://github.com/composer/class-map-generator.git"),
            reference: Some(BStr::new("953cc4ea32e0c31f2185549c7d216d7921f03da9")),
        },
    );
}

#[test]
#[serial_test::serial]
fn test_locally_modified_packages_from_dist() {
    run_locally_modified_packages_case(
        serde_json::json!({ "require": { "composer/ca-bundle": "^1.5" } }),
        vec![(BStr::new("--verbose"), InputValue::from(true))],
        LocallyModifiedPackageData {
            name: BStr::new("composer/ca-bundle"),
            version: BStr::new("1.5.12"),
            installation_source: BStr::new("dist"),
            r#type: BStr::new("zip"),
            url: BStr::new(
                "https://api.github.com/repos/composer/ca-bundle/zipball/00a2f4201641d5c53f7fc0195e6c8d9fcc321a78",
            ),
            reference: Some(BStr::new("00a2f4201641d5c53f7fc0195e6c8d9fcc321a78")),
        },
    );
}

fn run_install() {
    let mut app_tester = get_application_tester();
    let status_code = app_tester
        .run(
            input(vec![(BStr::new("command"), InputValue::from("install"))]),
            RunOptions::default(),
        )
        .unwrap();
    assert_eq!(0, status_code, "{:?}", app_tester.get_display());
}

fn run_verbose_status() -> (i32, BString) {
    let mut app_tester = get_application_tester();
    app_tester
        .run(
            input(vec![
                (BStr::new("command"), InputValue::from("status")),
                (BStr::new("--verbose"), InputValue::from(true)),
            ]),
            RunOptions::default(),
        )
        .unwrap();
    (app_tester.get_status_code(), app_tester.get_display())
}

fn git(args: &[&BStr], cwd: &std::path::Path) {
    let process = ProcessExecutor::new(None);
    let mut command: Vec<BString> = [
        "git",
        "-c",
        "user.name=Composer",
        "-c",
        "user.email=composer@example.org",
        "-c",
        "commit.gpgsign=false",
    ]
    .into_iter()
    .map(BString::from)
    .collect();
    command.extend(args.iter().map(|arg| BString::from(*arg)));
    let mut output = BString::default();
    assert_eq!(
        0,
        process.execute(&command, &mut output, Some(cwd)).unwrap(),
        "Failed to execute {:?}: {:?}",
        implode(" ", &command),
        process.get_error_output()
    );
}

/// Installs test/bar from a path repository inside a git repository, the layout of a project with local packages
fn init_path_repository_project(
    symlink: bool,
    package_has_own_git_repository: bool,
) -> (TearDown, std::path::PathBuf) {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [
                { "type": "path", "url": "packages/*", "options": { "symlink": symlink } },
            ],
            "require": { "test/bar": "^1.0" },
        })),
        None,
        None,
        true,
    );
    let dir = tear_down.working_dir();
    let package_dir = dir.join("packages/bar");
    std::fs::create_dir_all(&package_dir).unwrap();
    std::fs::write(
        package_dir.join("composer.json"),
        r#"{"name": "test/bar", "version": "1.0.0"}"#,
    )
    .unwrap();
    if package_has_own_git_repository {
        git(&[BStr::new("init"), BStr::new("-q")], &package_dir);
        git(&[BStr::new("add"), BStr::new("-A")], &package_dir);
        git(
            &[BStr::new("commit"), BStr::new("-m"), BStr::new("init")],
            &package_dir,
        );
    }

    std::fs::write(dir.join(".gitignore"), "/vendor/\n/composer-home/\n").unwrap();
    git(&[BStr::new("init"), BStr::new("-q")], &dir);
    git(&[BStr::new("add"), BStr::new("-A")], &dir);
    git(
        &[BStr::new("commit"), BStr::new("-m"), BStr::new("init")],
        &dir,
    );

    run_install();

    (tear_down, dir)
}

/// ref: StatusCommandTest::testNoLocalChangesForPathRepositoryPackages (unmodifiedPathRepositoryPackageProvider).
#[test]
#[serial_test::serial]
fn test_no_local_changes_for_path_repository_packages() {
    for (name, symlink, package_has_own_git_repository) in [
        ("symlinked", true, false),
        ("mirrored", false, false),
        ("symlinked with its own git repository", true, true),
    ] {
        let _project = init_path_repository_project(symlink, package_has_own_git_repository);

        let (status_code, display) = run_verbose_status();

        assert_eq!("No local changes", trim(display), "{name}");
        assert_eq!(0, status_code, "{name}");
    }
}

/// ref: StatusCommandTest::testVersionVariationOfPathRepositoryPackageWithOwnGitRepository (shallowCloneProvider).
#[test]
#[serial_test::serial]
fn test_version_variation_of_path_repository_package_with_own_git_repository() {
    for (name, replace_with_shallow_clone) in [
        ("new commit", false),
        ("shallow clone of a new commit", true),
    ] {
        let (_tear_down, dir) = init_path_repository_project(true, true);
        let package_dir = dir.join("packages/bar");
        git(
            &[
                BStr::new("commit"),
                BStr::new("--allow-empty"),
                BStr::new("-m"),
                BStr::new("new commit after locking"),
            ],
            &package_dir,
        );
        if replace_with_shallow_clone {
            // the locked commit is then missing from the package's repository
            let origin = dir.join("bar-origin");
            std::fs::rename(&package_dir, &origin).unwrap();
            git(
                &[
                    BStr::new("clone"),
                    BStr::new("-q"),
                    BStr::new("--no-local"),
                    BStr::new("--depth"),
                    BStr::new("1"),
                    BStr::new(path_to_bytes(&origin)),
                    BStr::new(path_to_bytes(&package_dir)),
                ],
                &dir,
            );
        }

        let (_, display) = run_verbose_status();

        assert!(
            display.contains_str("You have version variations in the following dependencies:"),
            "{name}: {display:?}"
        );
        assert!(
            display.contains_str("vendor/test/bar"),
            "{name}: {display:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_version_variation_of_path_package_in_git_worktree() {
    let tear_down = init_temp_composer(None, None, None, true);
    let dir = tear_down.working_dir();
    let repository = dir.join("bar-repository");
    let worktree = dir.join("bar");
    std::fs::create_dir(&repository).unwrap();
    std::fs::write(repository.join("composer.json"), r#"{"name": "test/bar"}"#).unwrap();
    git(&[BStr::new("init"), BStr::new("-q")], &repository);
    git(&[BStr::new("add"), BStr::new("-A")], &repository);
    git(
        &[BStr::new("commit"), BStr::new("-m"), BStr::new("init")],
        &repository,
    );
    // a linked worktree has a .git file instead of a .git directory
    git(
        &[
            BStr::new("worktree"),
            BStr::new("add"),
            BStr::new("-b"),
            BStr::new("feature"),
            BStr::new(path_to_bytes(&worktree)),
        ],
        &repository,
    );
    let mut commit = BString::default();
    ProcessExecutor::new(None)
        .execute(&["git", "rev-parse", "HEAD"], &mut commit, Some(&worktree))
        .unwrap();
    let commit = trim(&commit);

    std::fs::write(
        dir.join("composer.json"),
        display_to_bytes(serde_json::json!({
            "repositories": [
                {
                    "type": "package",
                    "package": {
                        "name": "test/bar",
                        "version": "1.0.0",
                        "dist": { "type": "path", "url": "bar", "reference": utf8_text(&commit).unwrap() },
                    },
                },
                { "packagist.org": false },
            ],
            "require": { "test/bar": "1.0.0" },
        })),
    )
    .unwrap();

    run_install();

    git(
        &[
            BStr::new("commit"),
            BStr::new("--allow-empty"),
            BStr::new("-m"),
            BStr::new("new commit after locking"),
        ],
        &worktree,
    );
    let (_, display) = run_verbose_status();

    assert!(
        display.contains_str("You have version variations in the following dependencies:"),
        "{display:?}"
    );
    assert!(display.contains_str("vendor/test/bar"), "{display:?}");
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn test_symlink_replacing_mirrored_path_repository_package_is_reported() {
    let (_tear_down, dir) = init_path_repository_project(false, false);

    std::fs::remove_dir_all(dir.join("vendor/test/bar")).unwrap();
    std::os::unix::fs::symlink(dir.join("packages/bar"), dir.join("vendor/test/bar")).unwrap();

    let (status_code, display) = run_verbose_status();

    assert!(
        display.contains_str("vendor/test/bar is a symbolic link."),
        "{display:?}"
    );
    assert_eq!(1, status_code);
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn test_symlinked_dist_package_is_reported() {
    let tear_down = init_temp_composer(
        Some(&serde_json::json!({
            "repositories": [{ "type": "artifact", "url": "artifacts/" }],
            "require": { "vendor0/package0": "0.0.1" },
        })),
        None,
        None,
        true,
    );
    let dir = tear_down.working_dir();
    std::fs::create_dir(dir.join("artifacts")).unwrap();
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../composer/tests/Composer/Test/Repository/Fixtures/artifacts/package0.zip"),
        dir.join("artifacts/package0.zip"),
    )
    .unwrap();

    run_install();

    std::fs::rename(dir.join("vendor/vendor0/package0"), dir.join("package0")).unwrap();
    std::os::unix::fs::symlink(dir.join("package0"), dir.join("vendor/vendor0/package0")).unwrap();

    let (status_code, display) = run_verbose_status();

    assert!(
        display.contains_str("vendor/vendor0/package0 is a symbolic link."),
        "{display:?}"
    );
    assert_eq!(1, status_code);
}
