//! ref: composer/tests/Composer/Test/Package/PackageTest.php sha1:276370b573a516c5ef07c1bc5de97f1529980410

use bstr::{BStr, BString};
use shirabe::package::Package;
use shirabe_php_shim::{bformat, php_str};

const OLD_REF: &BStr = php_str(b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
const NEW_REF: &BStr = php_str(b"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");

#[test]
fn test_set_source_dist_references() {
    for (name, dist_url, dist_reference, expected_url, expected_dist_reference) in [
        (
            "github api zipball",
            bformat!("https://api.github.com/repos/foo/bar/zipball/{OLD_REF}"),
            Some(OLD_REF),
            bformat!("https://api.github.com/repos/foo/bar/zipball/{NEW_REF}"),
            Some(NEW_REF),
        ),
        (
            "gitlab sha query",
            bformat!(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha={OLD_REF}"
            ),
            Some(OLD_REF),
            bformat!(
                "https://gitlab.com/api/v4/projects/foo%2Fbar/repository/archive.zip?sha={NEW_REF}"
            ),
            Some(NEW_REF),
        ),
        (
            "bitbucket zip archive",
            bformat!("https://bitbucket.org/foo/bar/get/{OLD_REF}.zip"),
            Some(OLD_REF),
            bformat!("https://bitbucket.org/foo/bar/get/{NEW_REF}.zip"),
            Some(NEW_REF),
        ),
        (
            "codeberg zip archive",
            bformat!("https://codeberg.org/foo/bar/archive/{OLD_REF}.zip"),
            Some(OLD_REF),
            bformat!("https://codeberg.org/foo/bar/archive/{NEW_REF}.zip"),
            Some(NEW_REF),
        ),
        (
            "codeberg uppercase host",
            bformat!("https://CODEBERG.ORG/foo/bar/archive/{OLD_REF}.zip"),
            Some(OLD_REF),
            bformat!("https://CODEBERG.ORG/foo/bar/archive/{NEW_REF}.zip"),
            Some(NEW_REF),
        ),
        (
            "codeberg api archive",
            bformat!("https://codeberg.org/api/v1/repos/foo/bar/archive/{OLD_REF}.zip"),
            Some(OLD_REF),
            bformat!("https://codeberg.org/api/v1/repos/foo/bar/archive/{NEW_REF}.zip"),
            Some(NEW_REF),
        ),
        (
            "codeberg zip archive with query",
            bformat!("https://codeberg.org/api/v1/repos/foo/bar/archive/{OLD_REF}.zip?token=x"),
            Some(OLD_REF),
            bformat!("https://codeberg.org/api/v1/repos/foo/bar/archive/{NEW_REF}.zip?token=x"),
            Some(NEW_REF),
        ),
        (
            "codeberg without prior dist reference",
            bformat!("https://codeberg.org/foo/bar/archive/{OLD_REF}.zip"),
            None,
            bformat!("https://codeberg.org/foo/bar/archive/{NEW_REF}.zip"),
            Some(NEW_REF),
        ),
        (
            "codeberg tar.gz is not rewritten",
            bformat!("https://codeberg.org/foo/bar/archive/{OLD_REF}.tar.gz"),
            None,
            bformat!("https://codeberg.org/foo/bar/archive/{OLD_REF}.tar.gz"),
            Some(NEW_REF),
        ),
        (
            "unknown host keeps url",
            bformat!("https://example.org/foo/bar/archive/{OLD_REF}.zip"),
            Some(OLD_REF),
            bformat!("https://example.org/foo/bar/archive/{OLD_REF}.zip"),
            Some(NEW_REF),
        ),
        (
            "codeberg lookalike host is not matched",
            bformat!("https://notcodeberg.org/foo/bar/archive/{OLD_REF}.zip"),
            None,
            bformat!("https://notcodeberg.org/foo/bar/archive/{OLD_REF}.zip"),
            None,
        ),
    ] {
        let package = Package::new("foo/bar".into(), "1.0.0.0".into(), "1.0".into());
        package.set_source_reference(Some(OLD_REF.into()));
        package.set_dist_type(Some("zip".into()));
        package.set_dist_url(Some(dist_url));
        package.set_dist_reference(dist_reference.map(BString::from));

        package.set_source_dist_references(NEW_REF.into());

        assert_eq!(
            Some(BString::from(NEW_REF)),
            package.get_source_reference(),
            "{name}"
        );
        assert_eq!(
            expected_dist_reference.map(BString::from),
            package.get_dist_reference(),
            "{name}"
        );
        assert_eq!(Some(expected_url), package.get_dist_url(), "{name}");
    }
}
