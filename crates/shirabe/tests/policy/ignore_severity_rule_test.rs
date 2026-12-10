//! ref: composer/tests/Composer/Test/Policy/IgnoreSeverityRuleTest.php sha1:76b07e8071016e6afef3dd5b0d0c3b0265b9f534

use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::policy::IgnoreSeverityRule;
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
fn test_parse_ignore_severity_map_with_empty_config() {
    let rules = IgnoreSeverityRule::parse_ignore_severity_map(&PhpMixed::List(vec![])).unwrap();

    assert!(rules.is_empty());
}

#[test]
fn test_parse_ignore_severity_map_with_integer_key_and_string_value() {
    let rules = IgnoreSeverityRule::parse_ignore_severity_map(&PhpMixed::List(vec![
        s(B("low")),
        s(B("medium")),
    ]))
    .unwrap();

    assert!(rules.contains_key(B("low")));
    assert_eq!("low", rules[B("low")].severity);
    assert_eq!(None, rules[B("low")].reason);
    assert!(rules[B("low")].on_block);
    assert!(rules[B("low")].on_audit);

    assert!(rules.contains_key(B("medium")));
    assert_eq!("medium", rules[B("medium")].severity);
    assert_eq!(None, rules[B("medium")].reason);
    assert!(rules[B("medium")].on_block);
    assert!(rules[B("medium")].on_audit);
}

#[test]
fn test_parse_ignore_severity_map_with_multiple_mixed_entries() {
    let rules = IgnoreSeverityRule::parse_ignore_severity_map(&arr(vec![
        (B("low"), s(B("reason"))),
        (
            B("medium"),
            arr(vec![
                (B("on-block"), PhpMixed::Bool(false)),
                (B("reason"), s(B("other reason"))),
            ]),
        ),
        (B("high"), PhpMixed::Null),
        (
            B("critical"),
            arr(vec![(B("on-audit"), PhpMixed::Bool(false))]),
        ),
    ]))
    .unwrap();

    assert_eq!(4, rules.len());

    assert_eq!("low", rules[B("low")].severity);
    assert_eq!(Some(BString::from("reason")), rules[B("low")].reason);
    assert!(rules[B("low")].on_block);
    assert!(rules[B("low")].on_audit);

    assert_eq!("medium", rules[B("medium")].severity);
    assert_eq!(
        Some(BString::from("other reason")),
        rules[B("medium")].reason
    );
    assert!(!rules[B("medium")].on_block);
    assert!(rules[B("medium")].on_audit);

    assert_eq!("high", rules[B("high")].severity);
    assert_eq!(None, rules[B("high")].reason);
    assert!(rules[B("high")].on_block);
    assert!(rules[B("high")].on_audit);

    assert_eq!("critical", rules[B("critical")].severity);
    assert_eq!(None, rules[B("critical")].reason);
    assert!(rules[B("critical")].on_block);
    assert!(!rules[B("critical")].on_audit);
}

fn provide_unsupported_ignore_severity_map_shapes() -> Vec<(&'static BStr, PhpMixed)> {
    vec![
        (
            BStr::new("integer key with null value"),
            PhpMixed::List(vec![PhpMixed::Null]),
        ),
        (
            BStr::new("integer key with array value"),
            PhpMixed::List(vec![arr(vec![(B("severity"), s(B("low")))])]),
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
            arr(vec![(B("low"), PhpMixed::Bool(true))]),
        ),
        (
            BStr::new("string key with integer value"),
            arr(vec![(B("low"), PhpMixed::Int(42))]),
        ),
    ]
}

#[test]
fn test_parse_ignore_severity_map_rejects_unsupported_shapes() {
    for (name, config) in provide_unsupported_ignore_severity_map_shapes() {
        let err = match IgnoreSeverityRule::parse_ignore_severity_map(&config) {
            Ok(rules) => panic!("data set {name:?}: expected an exception, got {rules:?}"),
            Err(err) => err,
        };
        assert!(
            err.is_instanceof::<UnexpectedValueException>(),
            "data set {name:?}: {err}"
        );
    }
}
