//! ref: composer/tests/Composer/Test/Util/ZipTest.php sha1:2fd4f8c10be841a0ccdaabc84e73f02ab7c9ce40

use shirabe::util::Zip;

/// Reuses the PHP fixtures under composer/tests/Composer/Test/Util/Fixtures/Zip.
fn fixture(name: impl AsRef<std::path::Path>) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test/Util/Fixtures/Zip")
        .join(name)
}

// TODO(php-runtime): PHP runs this test only when the zip extension is NOT loaded (it is
// markTestSkipped otherwise). The Rust port links zip support unconditionally, so the
// "extension not loaded" precondition cannot exist and the expected RuntimeException
// ("The Zip Util requires PHP's zip extension") is unreachable by design.
#[test]
#[ignore = "requires a PHP runtime without the zip extension; the Rust port has unconditional zip support, so this precondition is impossible to reproduce"]
fn test_throws_exception_if_zip_extension_is_not_loaded() {
    assert!(Zip::get_composer_json(std::path::Path::new("")).is_err());
}

#[test]
fn test_returns_nullif_the_zip_is_not_found() {
    let result = Zip::get_composer_json(&fixture("invalid.zip")).unwrap();

    assert_eq!(None, result);
}

#[test]
fn test_returns_null_if_the_zip_is_empty() {
    let result = Zip::get_composer_json(&fixture("empty.zip")).unwrap();

    assert_eq!(None, result);
}

#[test]
fn test_throws_exception_if_the_zip_has_no_composer_json() {
    assert!(Zip::get_composer_json(&fixture("nojson.zip")).is_err());
}

#[test]
fn test_throws_exception_if_the_composer_json_is_in_a_sub_subfolder() {
    assert!(Zip::get_composer_json(&fixture("subfolders.zip")).is_err());
}

#[test]
fn test_returns_composer_json_in_zip_root() {
    let result = Zip::get_composer_json(&fixture("root.zip")).unwrap();

    assert_eq!(Some("{\n    \"name\": \"foo/bar\"\n}\n".into()), result);
}

#[test]
fn test_returns_composer_json_in_first_folder() {
    let result = Zip::get_composer_json(&fixture("folder.zip")).unwrap();

    assert_eq!(Some("{\n    \"name\": \"foo/bar\"\n}\n".into()), result);
}

#[test]
fn test_multiple_top_level_dirs_is_invalid() {
    assert!(Zip::get_composer_json(&fixture("multiple.zip")).is_err());
}

#[test]
fn test_returns_composer_json_from_first_subfolder() {
    let result = Zip::get_composer_json(&fixture("single-sub.zip")).unwrap();

    assert_eq!(Some("{\n    \"name\": \"foo/bar\"\n}\n".into()), result);
}

#[test]
fn test_returns_composer_json_ignoring_os_metadata_entries() {
    // Archive with a single real package folder shipped alongside incidental
    // OS metadata at the top level (Thumbs.db, AppleDouble ._folder, __MACOSX).
    // These must not be mistaken for additional top-level directories.
    let result = Zip::get_composer_json(&fixture("metadata.zip")).unwrap();

    assert_eq!(Some("{\n    \"name\": \"foo/bar\"\n}\n".into()), result);
}
