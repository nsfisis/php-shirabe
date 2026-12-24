//! ref: composer/tests/Composer/Test/DependencyResolver/ProblemTest.php sha1:9074fa10120794a0b4749cbf170c4722ac6dcedd

use crate::test_case::get_package;
use bstr::{BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::dependency_resolver::{Pool, Problem};
use shirabe::filter_list::FilterListEntry;
use shirabe_semver::constraint::MatchAllConstraint;

#[test]
fn test_get_missing_locked_package_reason_for_filter_list_removed_package() {
    let package = get_package("vendor/malware", "1.0.0");
    let entry = FilterListEntry::new(
        BString::from("vendor/malware"),
        MatchAllConstraint::new(None).into(),
        BString::from("malware"),
        Some(BString::from("https://example.org/malware/vendor-malware")),
        Some(BString::from("looks suspicious")),
        Some(BString::from("PKG-1")),
        Some(BString::from("aikido")),
    );
    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::from([(
            BString::from("vendor/malware"),
            IndexMap::from([(BString::from("1.0.0.0"), vec![std::rc::Rc::new(entry)])]),
        )]),
    );

    let (prefix, suffix) = Problem::get_missing_locked_package_reason(&pool, package);

    assert_eq!("- Package vendor/malware 1.0.0 (in the lock file) ", prefix);

    assert!(
        suffix.contains_str("flagged as malware reported by aikido"),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("https://example.org/malware/vendor-malware"),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("reason: looks suspicious"),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("\"policy.malware.ignore\""),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("\"policy.malware.block\""),
        "{suffix:?}"
    );
}
