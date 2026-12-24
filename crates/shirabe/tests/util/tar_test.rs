//! ref: composer/tests/Composer/Test/Util/TarTest.php sha1:ded1a89a04967587c5aeee7953823c3ebfc0ee16

use crate::test_case::get_unique_tmp_directory;
use bstr::ByteSlice as _;
use shirabe::util::{Platform, Tar};
use shirabe_php_shim::{Catch as _, PharData, RuntimeException, error_message};

/// Reuses the PHP fixtures under composer/tests/Composer/Test/Util/Fixtures/Tar.
fn fixture(name: impl AsRef<std::path::Path>) -> std::path::PathBuf {
    // What `main` registers before anything can spawn the PHP worker.
    shirabe::php_worker::install();

    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test/Util/Fixtures/Tar")
        .join(name)
}

#[test]
fn test_returns_nullif_the_tar_is_not_found() {
    let result = Tar::get_composer_json(&fixture("invalid.zip")).unwrap();

    assert_eq!(None, result);
}

#[test]
fn test_returns_null_if_the_tar_is_empty() {
    let result = Tar::get_composer_json(&fixture("empty.tar.gz")).unwrap();
    assert_eq!(None, result);
}

#[test]
fn test_throws_exception_if_the_tar_has_no_composer_json() {
    assert!(Tar::get_composer_json(&fixture("nojson.tar.gz")).is_err());
}

#[test]
fn test_throws_exception_if_the_composer_json_is_in_a_sub_subfolder() {
    assert!(Tar::get_composer_json(&fixture("subfolders.tar.gz")).is_err());
}

#[test]
fn test_returns_composer_json_in_tar_root() {
    let result = Tar::get_composer_json(&fixture("root.tar.gz")).unwrap();
    assert_eq!(Some("{\n    \"name\": \"foo/bar\"\n}\n".into()), result);
}

#[test]
fn test_returns_composer_json_in_first_folder() {
    let result = Tar::get_composer_json(&fixture("folder.tar.gz")).unwrap();
    assert_eq!(Some("{\n    \"name\": \"foo/bar\"\n}\n".into()), result);
}

#[test]
fn test_returns_composer_json_ignoring_os_metadata_entries() {
    let result = Tar::get_composer_json(&fixture("metadata.tar.gz")).unwrap();
    assert_eq!(Some("{\n    \"name\": \"foo/bar\"\n}\n".into()), result);
}

#[test]
fn test_multiple_top_level_dirs_is_invalid() {
    assert!(Tar::get_composer_json(&fixture("multiple.tar.gz")).is_err());
}

#[test]
fn test_top_level_dir_with_top_level_file_is_invalid() {
    // What `main` registers before anything can spawn the PHP worker.
    shirabe::php_worker::install();

    let test_dir = get_unique_tmp_directory();
    let tar_path = test_dir.path().join("mixed.tar");
    let phar = PharData::new(&tar_path).unwrap();
    phar.add_empty_dir("folder").unwrap();
    phar.add_from_string("folder/composer.json", r#"{"name": "foo/bar"}"#)
        .unwrap();
    phar.add_from_string("README.md", "# Hello").unwrap();
    drop(phar);

    let error = Tar::get_composer_json(&tar_path).unwrap_err();
    assert!(error.is_instanceof::<RuntimeException>());
    assert!(error_message(&error).contains_str("Archive has more than one top level entry, and no composer.json was found on the top level, so it's an invalid archive. Top level paths found were: README.md,folder"));
}

#[test]
fn test_throws_if_root_composer_json_is_directory() {
    // What `main` registers before anything can spawn the PHP worker.
    shirabe::php_worker::install();

    let test_dir = get_unique_tmp_directory();
    let tar_path = test_dir.path().join("dir_as_composer_json.tar");
    let phar = PharData::new(&tar_path).unwrap();
    phar.add_empty_dir("composer.json").unwrap();
    phar.add_from_string("composer.json/foo.txt", "bar")
        .unwrap();
    drop(phar);

    let error = Tar::get_composer_json(&tar_path).unwrap_err();
    assert!(error.is_instanceof::<RuntimeException>());
    assert!(error_message(&error).contains_str(
        "No composer.json found either at the top level or within the topmost directory"
    ));
}

#[test]
#[serial_test::serial(composer_test_bool_env)]
fn test_throws_on_unsafe_php_version_without_opt_in() {
    let root = fixture("root.tar.gz");
    if shirabe_php_rpc::get_php_version().unwrap().version_id >= 80000 {
        eprintln!("skipping: Parsing phar/tar metadata is only unsafe on PHP < 8.0");
        return;
    }

    let original = Platform::get_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA");
    Platform::clear_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA").unwrap();
    let result = Tar::get_composer_json(&root);
    match original {
        None => Platform::clear_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA").unwrap(),
        Some(original) => {
            Platform::put_env("COMPOSER_ALLOW_UNSAFE_PHAR_METADATA", original).unwrap()
        }
    }

    let error = result.unwrap_err();
    assert!(error.is_instanceof::<RuntimeException>());
    assert!(
        error_message(&error).contains_str("Refusing to parse a tar/phar archive on PHP < 8.0")
    );
}
