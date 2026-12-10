//! ref: composer/tests/Composer/Test/Policy/IgnoreIdRuleTest.php sha1:e5d2db8a83a10e9af1f58bf70bc20e1cc40bb639

use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::policy::IgnoreIdRule;
use shirabe_php_shim::{Catch as _, PhpMixed, UnexpectedValueException};

fn arr(pairs: Vec<(&[u8], PhpMixed)>) -> PhpMixed {
    PhpMixed::Array(
        pairs
            .into_iter()
            .map(|(k, v)| (BString::from(k), v))
            .collect::<IndexMap<_, _>>(),
    )
}

fn s(v: &[u8]) -> PhpMixed {
    PhpMixed::string(v)
}

#[test]
fn test_parse_ignore_id_map_with_empty_config() {
    let rules = IgnoreIdRule::parse_ignore_id_map(&PhpMixed::List(vec![])).unwrap();

    assert!(rules.is_empty());
}

#[test]
fn test_parse_ignore_id_map_with_integer_key_and_string_value() {
    let rules =
        IgnoreIdRule::parse_ignore_id_map(&PhpMixed::List(vec![s(B("CVE-123")), s(B("GHSA-456"))]))
            .unwrap();

    assert!(rules.contains_key(B("CVE-123")));
    assert_eq!("CVE-123", rules[B("CVE-123")].id);
    assert_eq!(None, rules[B("CVE-123")].reason);
    assert!(rules[B("CVE-123")].on_block);
    assert!(rules[B("CVE-123")].on_audit);

    assert!(rules.contains_key(B("GHSA-456")));
    assert_eq!("GHSA-456", rules[B("GHSA-456")].id);
    assert_eq!(None, rules[B("GHSA-456")].reason);
    assert!(rules[B("GHSA-456")].on_block);
    assert!(rules[B("GHSA-456")].on_audit);
}

#[test]
fn test_parse_ignore_id_map_with_multiple_mixed_entries() {
    let rules = IgnoreIdRule::parse_ignore_id_map(&arr(vec![
        (B("CVE-123"), s(B("reason"))),
        (
            B("CVE-456"),
            arr(vec![
                (B("on-block"), PhpMixed::Bool(false)),
                (B("reason"), s(B("other reason"))),
            ]),
        ),
        (B("CVE-789"), PhpMixed::Null),
        (
            B("CVE-012"),
            arr(vec![(B("on-audit"), PhpMixed::Bool(false))]),
        ),
    ]))
    .unwrap();

    assert_eq!(4, rules.len());

    assert_eq!(Some(BString::from("reason")), rules[B("CVE-123")].reason);
    assert_eq!("CVE-123", rules[B("CVE-123")].id);
    assert!(rules[B("CVE-123")].on_block);
    assert!(rules[B("CVE-123")].on_audit);

    assert_eq!(
        Some(BString::from("other reason")),
        rules[B("CVE-456")].reason
    );
    assert_eq!("CVE-456", rules[B("CVE-456")].id);
    assert!(!rules[B("CVE-456")].on_block);
    assert!(rules[B("CVE-456")].on_audit);

    assert_eq!("CVE-789", rules[B("CVE-789")].id);
    assert_eq!(None, rules[B("CVE-789")].reason);
    assert!(rules[B("CVE-789")].on_block);
    assert!(rules[B("CVE-789")].on_audit);

    assert_eq!("CVE-012", rules[B("CVE-012")].id);
    assert_eq!(None, rules[B("CVE-012")].reason);
    assert!(rules[B("CVE-012")].on_block);
    assert!(!rules[B("CVE-012")].on_audit);
}

fn provide_unsupported_ignore_id_map_shapes() -> Vec<(&'static BStr, PhpMixed)> {
    vec![
        (
            BStr::new("integer key with null value"),
            PhpMixed::List(vec![PhpMixed::Null]),
        ),
        (
            BStr::new("integer key with array value"),
            PhpMixed::List(vec![arr(vec![(B("id"), s(B("CVE-1")))])]),
        ),
        (
            BStr::new("integer key with bool value"),
            PhpMixed::List(vec![PhpMixed::Bool(true)]),
        ),
        (
            BStr::new("integer key with integer value"),
            PhpMixed::List(vec![PhpMixed::Int(42)]),
        ),
        (
            BStr::new("string key with bool value"),
            arr(vec![(B("CVE-1"), PhpMixed::Bool(true))]),
        ),
        (
            BStr::new("string key with integer value"),
            arr(vec![(B("CVE-1"), PhpMixed::Int(42))]),
        ),
    ]
}

#[test]
fn test_parse_ignore_id_map_rejects_unsupported_shapes() {
    for (name, config) in provide_unsupported_ignore_id_map_shapes() {
        let err = match IgnoreIdRule::parse_ignore_id_map(&config) {
            Ok(rules) => panic!("data set {name:?}: expected an exception, got {rules:?}"),
            Err(err) => err,
        };
        assert!(
            err.is_instanceof::<UnexpectedValueException>(),
            "data set {name:?}: {err}"
        );
    }
}
