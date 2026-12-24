//! ref: composer/tests/Composer/Test/Package/CompletePackageTest.php sha1:9a1b5e6ff535b7740ed970e144c62850090ea5cc

use bstr::{BStr, BString};
use shirabe::package::{Package, PackageInterface};
use shirabe_php_shim::{ToPhpString, bformat, date_create, display_to_bytes};
use shirabe_semver::VersionParser;

/// Memory package naming, versioning, and marshalling semantics provider
/// demonstrates several versioning schemes
fn provider_versioning_schemes() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (BStr::new("foo"), BStr::new("1-beta")),
        (BStr::new("node"), BStr::new("0.5.6")),
        (BStr::new("li3"), BStr::new("0.10")),
        (BStr::new("mongodb_odm"), BStr::new("1.0.0BETA3")),
        (BStr::new("DoctrineCommon"), BStr::new("2.2.0-DEV")),
    ]
}

#[test]
fn test_package_has_expected_naming_semantics() {
    for (name, version) in provider_versioning_schemes() {
        let version_parser = VersionParser;
        let norm_version = version_parser.normalize(version, None).unwrap();
        let package = Package::new(name.to_php_string(), norm_version, version.to_php_string());
        assert_eq!(name.to_ascii_lowercase(), package.get_name());
    }
}

#[test]
fn test_package_has_expected_versioning_semantics() {
    for (name, version) in provider_versioning_schemes() {
        let version_parser = VersionParser;
        let norm_version = version_parser.normalize(version, None).unwrap();
        let package = Package::new(
            name.to_php_string(),
            norm_version.clone(),
            version.to_php_string(),
        );
        assert_eq!(version, package.get_pretty_version());
        assert_eq!(norm_version, package.get_version());
    }
}

#[test]
fn test_package_has_expected_marshalling_semantics() {
    for (name, version) in provider_versioning_schemes() {
        let version_parser = VersionParser;
        let norm_version = version_parser.normalize(version, None).unwrap();
        let package = Package::new(
            name.to_php_string(),
            norm_version.clone(),
            version.to_php_string(),
        );
        assert_eq!(
            bformat!("{}-{norm_version}", name.to_ascii_lowercase()),
            package.to_php_string()
        );
    }
}

#[test]
fn test_get_target_dir() {
    let package = Package::new(
        BString::from("a"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    );

    assert_eq!(None, package.get_target_dir());

    package.set_target_dir(Some(BString::from("./../foo/")));
    assert_eq!(Some("foo/".into()), package.get_target_dir());

    package.set_target_dir(Some(BString::from("foo/../../../bar/")));
    assert_eq!(Some("foo/bar/".into()), package.get_target_dir());

    package.set_target_dir(Some(BString::from("../..")));
    assert_eq!(Some("".into()), package.get_target_dir());

    package.set_target_dir(Some(BString::from("..")));
    assert_eq!(Some("".into()), package.get_target_dir());

    package.set_target_dir(Some(BString::from("/..")));
    assert_eq!(Some("".into()), package.get_target_dir());

    package.set_target_dir(Some(BString::from("/foo/..")));
    assert_eq!(Some("foo/".into()), package.get_target_dir());

    package.set_target_dir(Some(BString::from("/foo/..//bar")));
    assert_eq!(Some("foo/bar".into()), package.get_target_dir());
}

#[test]
fn test_target_directory_preserves_separators() {
    for (target, expected) in [
        (None, None),
        (Some(""), Some("")),
        (Some("src"), Some("src")),
        (Some("//vendor/pkg"), Some("vendor/pkg")),
        (Some("vendor/pkg/"), Some("vendor/pkg/")),
        (Some(r"\Foo\Bar"), Some(r"\Foo\Bar")),
        (Some("a.b/c"), Some("a.b/c")),
        (Some("foo/../bar"), Some("foo/bar")),
    ] {
        let package = Package::new(
            BString::from("a"),
            BString::from("1.0.0.0"),
            BString::from("1.0"),
        );
        package.set_target_dir(target.map(BString::from));

        assert_eq!(expected.map(BString::from), package.get_target_dir());
    }
}

#[test]
fn test_last_date_setter_wins() {
    let package = Package::new(
        BString::from("foo"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    );
    let year_2020 = Some(date_create("2020-01-01T00:00:00+00:00").unwrap());

    package.set_release_date_string("2025-01-15T10:00:00+00:00".into());
    package.set_release_date(year_2020);
    let date = package.get_release_date().unwrap();
    assert_eq!("2020-01-01", display_to_bytes(date.format("%Y-%m-%d")));

    package.set_release_date(year_2020);
    package.set_release_date_string("2025-01-15T10:00:00+00:00".into());
    let date = package.get_release_date().unwrap();
    assert_eq!("2025-01-15", display_to_bytes(date.format("%Y-%m-%d")));

    package.set_published_date_string("2025-01-15T10:00:00+00:00".into());
    package.set_published_date(None);
    assert_eq!(None, package.get_published_date());

    package.set_published_date(year_2020);
    package.set_published_date_string("1747685025".into());
    let published_date = package.get_published_date().unwrap();
    assert_eq!(1747685025, published_date.timestamp());
}
