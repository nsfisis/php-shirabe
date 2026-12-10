//! ref: composer/tests/Composer/Test/FilterList/FilterListEntryBuilderTest.php sha1:8332cd79b04f1d560eda5db69554802482932f5e

use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::filter_list::FilterListEntryBuilder;
use shirabe_php_shim::PhpMixed;
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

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

fn constraint_map(name: &[u8], version: &[u8]) -> IndexMap<BString, AnyConstraint> {
    IndexMap::from([(
        BString::from(name),
        SimpleConstraint::new("=", version, None).into(),
    )])
}

#[test]
fn test_build_filters_by_constraint_match() {
    let builder = FilterListEntryBuilder::new(None);

    let raw_by_list = arr(vec![(
        B("malware"),
        PhpMixed::List(vec![
            arr(vec![
                (B("package"), s(B("vendor/foo"))),
                (B("constraint"), s(B("^1.0"))),
                (B("url"), s(B("https://example.org/foo"))),
                (B("reason"), s(B("bad"))),
                (B("id"), s(B("A"))),
            ]),
            arr(vec![
                (B("package"), s(B("vendor/foo"))),
                (B("constraint"), s(B("^9.0"))),
                (B("url"), PhpMixed::Null),
                (B("reason"), s(B("ignored"))),
                (B("id"), s(B("B"))),
            ]),
            arr(vec![
                (B("package"), s(B("vendor/unknown"))),
                (B("constraint"), s(B("*"))),
                (B("url"), PhpMixed::Null),
                (B("reason"), s(B("ignored"))),
                (B("id"), s(B("C"))),
            ]),
        ]),
    )]);

    let result = builder
        .build(
            &raw_by_list,
            &constraint_map(B("vendor/foo"), B("1.2.3.0")),
            None,
        )
        .unwrap();

    assert!(result.contains_key(B("malware")));
    assert_eq!(1, result[B("malware")].len());
    assert_eq!("vendor/foo", result[B("malware")][0].package_name);
    assert_eq!(Some(BString::from("A")), result[B("malware")][0].id);
}

#[test]
fn test_build_fills_in_default_package_when_missing() {
    let builder = FilterListEntryBuilder::new(None);

    // Per-package metadata files omit the "package" field — the builder uses defaultPackage.
    let raw_by_list = arr(vec![(
        B("malware"),
        PhpMixed::List(vec![arr(vec![
            (B("constraint"), s(B("^1.0"))),
            (B("url"), s(B("https://example.org/foo"))),
            (B("reason"), s(B("bad"))),
            (B("id"), s(B("PKFE-001"))),
        ])]),
    )]);

    let result = builder
        .build(
            &raw_by_list,
            &constraint_map(B("vendor/foo"), B("1.2.3.0")),
            Some(BStr::new("vendor/foo")),
        )
        .unwrap();

    assert_eq!(1, result[B("malware")].len());
    assert_eq!("vendor/foo", result[B("malware")][0].package_name);
}

#[test]
fn test_build_prefers_explicit_package_over_default() {
    let builder = FilterListEntryBuilder::new(None);

    let raw_by_list = arr(vec![(
        B("malware"),
        PhpMixed::List(vec![arr(vec![
            (B("package"), s(B("vendor/foo"))),
            (B("constraint"), s(B("*"))),
            (B("id"), s(B("X"))),
        ])]),
    )]);

    // defaultPackage points at a different package; the explicit package field must win.
    let result = builder
        .build(
            &raw_by_list,
            &constraint_map(B("vendor/foo"), B("1.0.0.0")),
            Some(BStr::new("vendor/bar")),
        )
        .unwrap();

    assert_eq!("vendor/foo", result[B("malware")][0].package_name);
}

#[test]
fn test_build_ignores_malformed_list_shapes() {
    let builder = FilterListEntryBuilder::new(None);

    let raw_by_list = arr(vec![
        (B("malware"), s(B("not-an-array"))),
        (
            B("5"),
            PhpMixed::List(vec![arr(vec![
                (B("package"), s(B("vendor/foo"))),
                (B("constraint"), s(B("*"))),
            ])]),
        ),
        (
            B("typosquatting"),
            PhpMixed::List(vec![
                s(B("not-an-entry")),
                arr(vec![
                    (B("package"), s(B("vendor/foo"))),
                    (B("constraint"), s(B("*"))),
                ]),
            ]),
        ),
    ]);

    let result = builder
        .build(
            &raw_by_list,
            &constraint_map(B("vendor/foo"), B("1.0.0.0")),
            None,
        )
        .unwrap();

    assert_eq!(
        vec![BString::from("typosquatting")],
        result.keys().cloned().collect::<Vec<_>>()
    );
    assert_eq!(1, result[B("typosquatting")].len());
}

#[test]
fn test_build_returns_empty_for_empty_input() {
    let builder = FilterListEntryBuilder::new(None);

    assert!(
        builder
            .build(
                &PhpMixed::List(vec![]),
                &constraint_map(B("vendor/foo"), B("1.0.0.0")),
                None,
            )
            .unwrap()
            .is_empty()
    );
}
