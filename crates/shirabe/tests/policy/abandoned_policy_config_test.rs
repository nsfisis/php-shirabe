//! ref: composer/tests/Composer/Test/Policy/AbandonedPolicyConfigTest.php sha1:97a3b06c5317404fa3fcb6acc13d52b3897da758

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::policy::list_policy_config::{self, ListPolicyConfig as _};
use shirabe::policy::{AbandonedPolicyConfig, IgnorePackageRule, PolicyConfig};
use shirabe_php_shim::{PhpMixed, display_to_bytes};
use shirabe_semver::VersionParser;
use shirabe_semver::constraint::MatchAllConstraint;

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

/// assertEquals() on objects compares every property, which Debug prints.
fn dump(value: &impl std::fmt::Debug) -> BString {
    display_to_bytes(format_args!("{value:?}"))
}

/// assertSame() on arrays also compares the order of the entries.
fn assert_same_map(
    expected: Vec<(&[u8], Option<&[u8]>)>,
    actual: IndexMap<BString, Option<BString>>,
) {
    let expected: Vec<(BString, Option<BString>)> = expected
        .into_iter()
        .map(|(k, v)| (BString::from(k), v.map(BString::from)))
        .collect();
    let actual: Vec<(BString, Option<BString>)> = actual.into_iter().collect();
    assert_eq!(expected, actual);
}

fn merge_config(config: &Config, section: PhpMixed) {
    config.merge(
        &IndexMap::from([(BString::from("config"), section)]),
        Config::SOURCE_UNKNOWN,
    );
}

fn default_provider() -> Vec<PhpMixed> {
    vec![
        PhpMixed::List(vec![]),
        arr(vec![(B("abandoned"), PhpMixed::Bool(true))]),
        arr(vec![(B("abandoned"), PhpMixed::List(vec![]))]),
    ]
}

#[test]
fn test_default_config() {
    for (i, policy_config) in default_provider().into_iter().enumerate() {
        assert_eq!(
            dump(&AbandonedPolicyConfig::new(
                false,
                BString::from(list_policy_config::AUDIT_FAIL),
                IndexMap::new(),
            )),
            dump(
                &AbandonedPolicyConfig::from_raw_config(
                    &policy_config,
                    &PhpMixed::List(vec![]),
                    &VersionParser
                )
                .unwrap()
            ),
            "data set {i}"
        );
    }
}

#[test]
fn test_from_raw_config() {
    let raw_config = arr(vec![(
        B("abandoned"),
        arr(vec![
            (B("block"), PhpMixed::Bool(true)),
            (B("audit"), s(B("report"))),
            (
                B("ignore"),
                arr(vec![
                    (B("acme/abandoned"), s(B("flagged by mistake"))),
                    (
                        B("acme/abandoned2"),
                        arr(vec![(B("constraint"), s(B("1.0")))]),
                    ),
                ]),
            ),
        ]),
    )]);
    assert_eq!(
        dump(&AbandonedPolicyConfig::new(
            true,
            BString::from(list_policy_config::AUDIT_REPORT),
            IndexMap::from([
                (
                    BString::from("acme/abandoned"),
                    vec![IgnorePackageRule::new(
                        BString::from("acme/abandoned"),
                        MatchAllConstraint::new(None).into(),
                        Some(BString::from("flagged by mistake")),
                        true,
                        true,
                    )],
                ),
                (
                    BString::from("acme/abandoned2"),
                    vec![IgnorePackageRule::new(
                        BString::from("acme/abandoned2"),
                        VersionParser.parse_constraints("1.0").unwrap(),
                        None,
                        true,
                        true,
                    )],
                ),
            ]),
        )),
        dump(
            &AbandonedPolicyConfig::from_raw_config(
                &raw_config,
                &PhpMixed::List(vec![]),
                &VersionParser
            )
            .unwrap()
        )
    );
}

#[test]
fn test_from_audit_config() {
    let audit_config = arr(vec![
        (B("block-abandoned"), PhpMixed::Bool(true)),
        (B("abandoned"), s(B("report"))),
        (
            B("ignore-abandoned"),
            arr(vec![
                (B("acme/abandoned"), s(B("flagged by mistake"))),
                (B("acme/abandoned2"), arr(vec![(B("apply"), s(B("block")))])),
            ]),
        ),
    ]);
    assert_eq!(
        dump(&AbandonedPolicyConfig::new(
            true,
            BString::from(list_policy_config::AUDIT_REPORT),
            IndexMap::from([
                (
                    BString::from("acme/abandoned"),
                    vec![IgnorePackageRule::new(
                        BString::from("acme/abandoned"),
                        MatchAllConstraint::new(None).into(),
                        Some(BString::from("flagged by mistake")),
                        true,
                        true,
                    )],
                ),
                (
                    BString::from("acme/abandoned2"),
                    vec![IgnorePackageRule::new(
                        BString::from("acme/abandoned2"),
                        MatchAllConstraint::new(None).into(),
                        None,
                        true,
                        false,
                    )],
                ),
            ]),
        )),
        dump(
            &AbandonedPolicyConfig::from_raw_config(
                &PhpMixed::List(vec![]),
                &audit_config,
                &VersionParser
            )
            .unwrap()
        )
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_ignore_abandoned_simple_array() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore-abandoned"),
                PhpMixed::List(vec![s(B("vendor/package1")), s(B("vendor/package2"))]),
            )]),
        )]),
    );

    let abandoned = PolicyConfig::from_config(&config).unwrap().abandoned;

    assert_same_map(
        vec![(B("vendor/package1"), None), (B("vendor/package2"), None)],
        abandoned.get_flat_ignore_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![(B("vendor/package1"), None), (B("vendor/package2"), None)],
        abandoned.get_flat_ignore_for_operation(BStr::new("block")),
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_ignore_abandoned_detailed_format() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore-abandoned"),
                arr(vec![
                    (
                        B("vendor/package1"),
                        arr(vec![
                            (B("apply"), s(B("audit"))),
                            (B("reason"), s(B("Report but do not block"))),
                        ]),
                    ),
                    (
                        B("vendor/package2"),
                        arr(vec![
                            (B("apply"), s(B("block"))),
                            (B("reason"), s(B("Block but do not report"))),
                        ]),
                    ),
                ]),
            )]),
        )]),
    );

    let abandoned = PolicyConfig::from_config(&config).unwrap().abandoned;

    assert_same_map(
        vec![(B("vendor/package1"), Some(B("Report but do not block")))],
        abandoned.get_flat_ignore_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![(B("vendor/package2"), Some(B("Block but do not report")))],
        abandoned.get_flat_ignore_for_operation(BStr::new("block")),
    );
}

#[test]
fn test_policy_abandoned_set_ignores_legacy_audit_abandoned_keys() {
    let policy_config = arr(vec![(
        B("abandoned"),
        arr(vec![
            (B("block"), PhpMixed::Bool(true)),
            (B("audit"), s(B("report"))),
        ]),
    )]);
    let audit_config = arr(vec![
        (B("block-abandoned"), PhpMixed::Bool(false)),
        (B("abandoned"), s(B("ignore"))),
        (
            B("ignore-abandoned"),
            arr(vec![(B("acme/abandoned"), s(B("should be ignored")))]),
        ),
    ]);

    let abandoned =
        AbandonedPolicyConfig::from_raw_config(&policy_config, &audit_config, &VersionParser)
            .unwrap();

    assert!(abandoned.block());
    assert_eq!(list_policy_config::AUDIT_REPORT, abandoned.audit());
    assert!(abandoned.ignore().is_empty());
}

#[test]
fn test_policy_abandoned_false_ignores_legacy_audit_abandoned_keys() {
    let policy_config = arr(vec![(B("abandoned"), PhpMixed::Bool(false))]);
    let audit_config = arr(vec![
        (B("block-abandoned"), PhpMixed::Bool(true)),
        (B("abandoned"), s(B("fail"))),
        (
            B("ignore-abandoned"),
            arr(vec![(B("acme/abandoned"), s(B("should be ignored")))]),
        ),
    ]);

    let abandoned =
        AbandonedPolicyConfig::from_raw_config(&policy_config, &audit_config, &VersionParser)
            .unwrap();

    assert_eq!(dump(&AbandonedPolicyConfig::disabled()), dump(&abandoned));
}

#[test]
#[serial_test::serial]
fn test_get_flat_ignore_for_operation_merges_multi_rule_reasons() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(
                B("abandoned"),
                arr(vec![(
                    B("ignore"),
                    arr(vec![(
                        B("vendor/multi-abandoned"),
                        PhpMixed::List(vec![
                            arr(vec![
                                (B("constraint"), s(B("^1.0"))),
                                (B("reason"), s(B("fork ready"))),
                            ]),
                            arr(vec![
                                (B("constraint"), s(B("^2.0"))),
                                (B("reason"), s(B("maintained downstream"))),
                            ]),
                        ]),
                    )]),
                )]),
            )]),
        )]),
    );

    let abandoned = PolicyConfig::from_config(&config).unwrap().abandoned;

    let reason = abandoned.get_flat_ignore_for_operation(BStr::new("audit"))
        [B("vendor/multi-abandoned")]
    .clone();
    let reason = reason.expect("reason must not be null");
    assert!(reason.contains_str("fork ready"), "{reason:?}");
    assert!(reason.contains_str("maintained downstream"), "{reason:?}");
}
