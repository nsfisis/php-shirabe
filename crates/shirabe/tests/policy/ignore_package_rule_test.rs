//! ref: composer/tests/Composer/Test/Policy/IgnorePackageRuleTest.php sha1:102104ed7a9991d383906c24c1eda8a81df1fc55

use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::policy::IgnorePackageRule;
use shirabe_php_shim::{Catch as _, PhpMixed, UnexpectedValueException};
use shirabe_semver::constraint::AnyConstraint;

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
fn test_parse_ignore_map_with_empty_config() {
    let rules = IgnorePackageRule::parse_ignore_map(&PhpMixed::List(vec![]), None).unwrap();

    assert!(rules.is_empty());
}

#[test]
fn test_parse_ignore_map_with_integer_key_and_string_value() {
    let rules = IgnorePackageRule::parse_ignore_map(
        &PhpMixed::List(vec![s(B("vendor/foo")), s(B("vendor/bar"))]),
        None,
    )
    .unwrap();

    assert!(rules.contains_key(B("vendor/foo")));
    assert_eq!(1, rules[B("vendor/foo")].len());
    assert_eq!("vendor/foo", rules[B("vendor/foo")][0].package_name);
    assert!(matches!(
        rules[B("vendor/foo")][0].constraint,
        AnyConstraint::MatchAll(_)
    ));
    assert_eq!(None, rules[B("vendor/foo")][0].reason);
    assert!(rules[B("vendor/foo")][0].on_block);
    assert!(rules[B("vendor/foo")][0].on_audit);

    assert!(rules.contains_key(B("vendor/bar")));
    assert_eq!(1, rules[B("vendor/bar")].len());
    assert_eq!("vendor/bar", rules[B("vendor/bar")][0].package_name);
    assert!(matches!(
        rules[B("vendor/bar")][0].constraint,
        AnyConstraint::MatchAll(_)
    ));
    assert_eq!(None, rules[B("vendor/bar")][0].reason);
    assert!(rules[B("vendor/bar")][0].on_block);
    assert!(rules[B("vendor/bar")][0].on_audit);
}

#[test]
fn test_parse_ignore_map_with_multiple_mixed_entries() {
    let rules = IgnorePackageRule::parse_ignore_map(
        &arr(vec![
            (B("vendor/foo"), s(B("reason"))),
            (
                B("vendor/bar"),
                arr(vec![
                    (B("constraint"), s(B("^2.0"))),
                    (B("on-block"), PhpMixed::Bool(false)),
                    (B("reason"), s(B("other reason"))),
                ]),
            ),
            (B("vendor/baz"), PhpMixed::Null),
            (
                B("vendor/qux"),
                arr(vec![(B("on-audit"), PhpMixed::Bool(false))]),
            ),
        ]),
        None,
    )
    .unwrap();

    assert_eq!(4, rules.len());

    assert_eq!("vendor/foo", rules[B("vendor/foo")][0].package_name);
    assert!(matches!(
        rules[B("vendor/foo")][0].constraint,
        AnyConstraint::MatchAll(_)
    ));
    assert_eq!(
        Some(BString::from("reason")),
        rules[B("vendor/foo")][0].reason
    );
    assert!(rules[B("vendor/foo")][0].on_block);
    assert!(rules[B("vendor/foo")][0].on_audit);

    assert_eq!("vendor/bar", rules[B("vendor/bar")][0].package_name);
    assert_eq!(
        "^2.0",
        rules[B("vendor/bar")][0].constraint.get_pretty_string()
    );
    assert_eq!(
        Some(BString::from("other reason")),
        rules[B("vendor/bar")][0].reason
    );
    assert!(!rules[B("vendor/bar")][0].on_block);
    assert!(rules[B("vendor/bar")][0].on_audit);

    assert_eq!("vendor/baz", rules[B("vendor/baz")][0].package_name);
    assert!(matches!(
        rules[B("vendor/baz")][0].constraint,
        AnyConstraint::MatchAll(_)
    ));
    assert_eq!(None, rules[B("vendor/baz")][0].reason);
    assert!(rules[B("vendor/baz")][0].on_block);
    assert!(rules[B("vendor/baz")][0].on_audit);

    assert_eq!("vendor/qux", rules[B("vendor/qux")][0].package_name);
    assert!(matches!(
        rules[B("vendor/qux")][0].constraint,
        AnyConstraint::MatchAll(_)
    ));
    assert_eq!(None, rules[B("vendor/qux")][0].reason);
    assert!(rules[B("vendor/qux")][0].on_block);
    assert!(!rules[B("vendor/qux")][0].on_audit);
}

#[test]
fn test_parse_ignore_map_with_array_of_rule_objects() {
    let rules = IgnorePackageRule::parse_ignore_map(
        &arr(vec![(
            B("vendor/foo"),
            PhpMixed::List(vec![
                arr(vec![
                    (B("constraint"), s(B("^1.0"))),
                    (B("reason"), s(B("old version"))),
                ]),
                arr(vec![
                    (B("constraint"), s(B("^3.0"))),
                    (B("on-block"), PhpMixed::Bool(false)),
                ]),
            ]),
        )]),
        None,
    )
    .unwrap();

    assert!(rules.contains_key(B("vendor/foo")));
    assert_eq!(2, rules[B("vendor/foo")].len());

    assert_eq!("vendor/foo", rules[B("vendor/foo")][0].package_name);
    assert_eq!(
        "^1.0",
        rules[B("vendor/foo")][0].constraint.get_pretty_string()
    );
    assert_eq!(
        Some(BString::from("old version")),
        rules[B("vendor/foo")][0].reason
    );
    assert!(rules[B("vendor/foo")][0].on_block);
    assert!(rules[B("vendor/foo")][0].on_audit);

    assert_eq!("vendor/foo", rules[B("vendor/foo")][1].package_name);
    assert_eq!(
        "^3.0",
        rules[B("vendor/foo")][1].constraint.get_pretty_string()
    );
    assert_eq!(None, rules[B("vendor/foo")][1].reason);
    assert!(!rules[B("vendor/foo")][1].on_block);
    assert!(rules[B("vendor/foo")][1].on_audit);
}

fn provide_unsupported_ignore_map_shapes() -> Vec<(&'static BStr, PhpMixed)> {
    vec![
        (
            BStr::new("integer key with array value"),
            PhpMixed::List(vec![arr(vec![
                (B("package"), s(B("vendor/foo"))),
                (B("constraint"), s(B("^1.0"))),
            ])]),
        ),
        (
            BStr::new("integer key with bool value"),
            PhpMixed::List(vec![PhpMixed::Bool(true)]),
        ),
        (
            BStr::new("string key with bool value"),
            arr(vec![(B("vendor/foo"), PhpMixed::Bool(true))]),
        ),
        (
            BStr::new("integer key with integer value"),
            PhpMixed::List(vec![PhpMixed::Int(42)]),
        ),
    ]
}

#[test]
fn test_parse_ignore_map_rejects_unsupported_shapes() {
    for (name, config) in provide_unsupported_ignore_map_shapes() {
        let err = match IgnorePackageRule::parse_ignore_map(&config, None) {
            Ok(rules) => panic!("data set {name:?}: expected an exception, got {rules:?}"),
            Err(err) => err,
        };
        assert!(
            err.is_instanceof::<UnexpectedValueException>(),
            "data set {name:?}: {err}"
        );
    }
}
