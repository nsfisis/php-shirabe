//! ref: composer/tests/Composer/Test/Policy/IgnoreUnreachableTest.php sha1:e61e5d896906a95a0c77b04a622926319dba7e89

use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::policy::{IgnoreUnreachable, list_policy_config};
use shirabe_php_shim::{Catch as _, InvalidArgumentException, PhpMixed};

#[test]
fn test_from_raw_audit_config() {
    let ignore_unreachable = IgnoreUnreachable::from_raw_audit_config(&PhpMixed::Array(
        IndexMap::from([(BString::from("ignore-unreachable"), PhpMixed::Bool(true))]),
    ));

    assert!(ignore_unreachable.audit);
    assert!(!ignore_unreachable.install);
    assert!(!ignore_unreachable.update);
}

#[test]
fn test_for_block_scope() {
    let ignore_unreachable = IgnoreUnreachable::new(false, true, false);

    assert!(ignore_unreachable.for_block_scope(list_policy_config::BLOCK_SCOPE_INSTALL));
    assert!(!ignore_unreachable.for_block_scope(list_policy_config::BLOCK_SCOPE_UPDATE));

    let ignore_unreachable = IgnoreUnreachable::new(false, false, true);

    assert!(!ignore_unreachable.for_block_scope(list_policy_config::BLOCK_SCOPE_INSTALL));
    assert!(ignore_unreachable.for_block_scope(list_policy_config::BLOCK_SCOPE_UPDATE));
}

#[test]
fn test_with_only_flips_requested_scope() {
    let ignore_unreachable = IgnoreUnreachable::new(false, false, true);

    let updated = ignore_unreachable.with(&[BStr::new("audit")]).unwrap();

    assert!(updated.audit);
    assert!(!updated.install);
    assert!(updated.update);
}

#[test]
fn test_with_accepts_multiple_scopes() {
    let ignore_unreachable = IgnoreUnreachable::none();

    let updated = ignore_unreachable
        .with(&[BStr::new("audit"), BStr::new("install")])
        .unwrap();

    assert!(updated.audit);
    assert!(updated.install);
    assert!(!updated.update);
}

#[test]
fn test_with_rejects_unknown_scope() {
    let err = IgnoreUnreachable::none()
        .with(&[BStr::new("not-a-scope")])
        .unwrap_err();
    assert!(err.is_instanceof::<InvalidArgumentException>(), "{err}");
}

#[test]
fn test_with_requires_at_least_one_scope() {
    let err = IgnoreUnreachable::none().with(&[]).unwrap_err();
    assert!(err.is_instanceof::<InvalidArgumentException>(), "{err}");
}
