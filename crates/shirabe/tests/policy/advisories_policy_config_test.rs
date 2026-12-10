//! ref: composer/tests/Composer/Test/Policy/AdvisoriesPolicyConfigTest.php sha1:b0f1259c2d78c030748939124ce7fd993f1b2ec7

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::policy::list_policy_config::{self, ListPolicyConfig as _};
use shirabe::policy::{
    AdvisoriesPolicyConfig, IgnoreIdRule, IgnorePackageRule, IgnoreSeverityRule, PolicyConfig,
};
use shirabe_php_shim::{Catch as _, InvalidArgumentException, PhpMixed, display_to_bytes};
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
        arr(vec![(B("advisories"), PhpMixed::Bool(true))]),
        arr(vec![(B("advisories"), PhpMixed::List(vec![]))]),
    ]
}

#[test]
fn test_default_config() {
    for (i, policy_config) in default_provider().into_iter().enumerate() {
        assert_eq!(
            dump(&AdvisoriesPolicyConfig::new(
                true,
                BString::from(list_policy_config::AUDIT_FAIL),
                IndexMap::new(),
                IndexMap::new(),
                IndexMap::new(),
            )),
            dump(
                &AdvisoriesPolicyConfig::from_raw_config(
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
        B("advisories"),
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
            (
                B("ignore-severity"),
                arr(vec![
                    (
                        B("low"),
                        arr(vec![
                            (B("reason"), s(B("reason"))),
                            (B("on-block"), PhpMixed::Bool(false)),
                            (B("on-audit"), PhpMixed::Bool(false)),
                        ]),
                    ),
                    (B("high"), s(B("ignore"))),
                ]),
            ),
            (
                B("ignore-id"),
                arr(vec![
                    (B("CVE-2024-1234"), s(B("flagged by mistake"))),
                    (
                        B("CVE-2024-1235"),
                        arr(vec![(B("on-block"), PhpMixed::Bool(false))]),
                    ),
                ]),
            ),
        ]),
    )]);
    assert_eq!(
        dump(&AdvisoriesPolicyConfig::new(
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
            IndexMap::from([
                (
                    BString::from("CVE-2024-1234"),
                    IgnoreIdRule::new(
                        BString::from("CVE-2024-1234"),
                        Some(BString::from("flagged by mistake")),
                        true,
                        true,
                    ),
                ),
                (
                    BString::from("CVE-2024-1235"),
                    IgnoreIdRule::new(BString::from("CVE-2024-1235"), None, false, true),
                ),
            ]),
            IndexMap::from([
                (
                    BString::from("low"),
                    IgnoreSeverityRule::new(
                        BString::from("low"),
                        Some(BString::from("reason")),
                        false,
                        false,
                    ),
                ),
                (
                    BString::from("high"),
                    IgnoreSeverityRule::new(
                        BString::from("high"),
                        Some(BString::from("ignore")),
                        true,
                        true,
                    ),
                ),
            ]),
        )),
        dump(
            &AdvisoriesPolicyConfig::from_raw_config(
                &raw_config,
                &PhpMixed::List(vec![]),
                &VersionParser
            )
            .unwrap()
        )
    );
}

#[test]
fn test_should_block_never_applies_to_install_scope() {
    let advisories = AdvisoriesPolicyConfig::new(
        true,
        BString::from(list_policy_config::AUDIT_FAIL),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );

    assert!(advisories.should_block(list_policy_config::BLOCK_SCOPE_UPDATE));
    assert!(!advisories.should_block(list_policy_config::BLOCK_SCOPE_INSTALL));
}

#[test]
fn test_should_block_returns_false_when_block_is_off() {
    let advisories = AdvisoriesPolicyConfig::new(
        false,
        BString::from(list_policy_config::AUDIT_FAIL),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );

    assert!(!advisories.should_block(list_policy_config::BLOCK_SCOPE_UPDATE));
    assert!(!advisories.should_block(list_policy_config::BLOCK_SCOPE_INSTALL));
}

#[test]
fn test_from_audit_config() {
    let audit_config = arr(vec![
        (B("block"), PhpMixed::Bool(true)),
        (
            B("ignore"),
            arr(vec![
                (B("acme/abandoned"), s(B("flagged by mistake"))),
                (B("acme/abandoned2"), arr(vec![(B("apply"), s(B("block")))])),
                (B("CVE-2024-1234"), s(B("flagged by mistake"))),
                (B("CVE-2024-1235"), arr(vec![(B("apply"), s(B("audit")))])),
            ]),
        ),
        (
            B("ignore-severity"),
            arr(vec![(B("low"), arr(vec![(B("apply"), s(B("block")))]))]),
        ),
    ]);
    assert_eq!(
        dump(&AdvisoriesPolicyConfig::new(
            true,
            BString::from(list_policy_config::AUDIT_FAIL),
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
            IndexMap::from([
                (
                    BString::from("CVE-2024-1234"),
                    IgnoreIdRule::new(
                        BString::from("CVE-2024-1234"),
                        Some(BString::from("flagged by mistake")),
                        true,
                        true,
                    ),
                ),
                (
                    BString::from("CVE-2024-1235"),
                    IgnoreIdRule::new(BString::from("CVE-2024-1235"), None, false, true),
                ),
            ]),
            IndexMap::from([(
                BString::from("low"),
                IgnoreSeverityRule::new(BString::from("low"), None, true, false),
            )]),
        )),
        dump(
            &AdvisoriesPolicyConfig::from_raw_config(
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
fn test_legacy_audit_ignore_simple_array() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore"),
                PhpMixed::List(vec![s(B("CVE-2024-1234")), s(B("CVE-2024-5678"))]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    assert_same_map(
        vec![(B("CVE-2024-1234"), None), (B("CVE-2024-5678"), None)],
        advisories.get_ignore_list_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![(B("CVE-2024-1234"), None), (B("CVE-2024-5678"), None)],
        advisories.get_ignore_list_for_operation(BStr::new("block")),
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_audit_ignore_apply_audit_only() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore"),
                arr(vec![(
                    B("CVE-2024-1234"),
                    arr(vec![
                        (B("apply"), s(B("audit"))),
                        (B("reason"), s(B("Only ignore for auditing"))),
                    ]),
                )]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    assert_same_map(
        vec![(B("CVE-2024-1234"), Some(B("Only ignore for auditing")))],
        advisories.get_ignore_list_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![],
        advisories.get_ignore_list_for_operation(BStr::new("block")),
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_audit_ignore_apply_block_only() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore"),
                arr(vec![(
                    B("CVE-2024-1234"),
                    arr(vec![
                        (B("apply"), s(B("block"))),
                        (B("reason"), s(B("Only ignore for blocking"))),
                    ]),
                )]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    assert_same_map(
        vec![],
        advisories.get_ignore_list_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![(B("CVE-2024-1234"), Some(B("Only ignore for blocking")))],
        advisories.get_ignore_list_for_operation(BStr::new("block")),
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_audit_ignore_mixed_formats() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore"),
                arr(vec![
                    (B("0"), s(B("CVE-2024-1234"))),
                    (B("CVE-2024-5678"), s(B("Simple reason"))),
                    (
                        B("CVE-2024-9999"),
                        arr(vec![
                            (B("apply"), s(B("audit"))),
                            (B("reason"), s(B("Detailed reason"))),
                        ]),
                    ),
                    (B("CVE-2024-8888"), arr(vec![(B("apply"), s(B("block")))])),
                ]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    assert_same_map(
        vec![
            (B("CVE-2024-1234"), None),
            (B("CVE-2024-5678"), Some(B("Simple reason"))),
            (B("CVE-2024-9999"), Some(B("Detailed reason"))),
        ],
        advisories.get_ignore_list_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![
            (B("CVE-2024-1234"), None),
            (B("CVE-2024-5678"), Some(B("Simple reason"))),
            (B("CVE-2024-8888"), None),
        ],
        advisories.get_ignore_list_for_operation(BStr::new("block")),
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_audit_ignore_severity_simple_array() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore-severity"),
                PhpMixed::List(vec![s(B("low")), s(B("medium"))]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    assert_same_map(
        vec![(B("low"), None), (B("medium"), None)],
        advisories.get_ignore_severity_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![(B("low"), None), (B("medium"), None)],
        advisories.get_ignore_severity_for_operation(BStr::new("block")),
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_audit_ignore_severity_detailed_format() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore-severity"),
                arr(vec![
                    (
                        B("low"),
                        arr(vec![
                            (B("apply"), s(B("audit"))),
                            (B("reason"), s(B("We accept low severity issues"))),
                        ]),
                    ),
                    (B("medium"), arr(vec![(B("apply"), s(B("block")))])),
                ]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    assert_same_map(
        vec![(B("low"), Some(B("We accept low severity issues")))],
        advisories.get_ignore_severity_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![(B("medium"), None)],
        advisories.get_ignore_severity_for_operation(BStr::new("block")),
    );
}

#[test]
#[serial_test::serial]
fn test_legacy_audit_ignore_invalid_apply_value() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("audit"),
            arr(vec![(
                B("ignore"),
                arr(vec![(
                    B("CVE-2024-1234"),
                    arr(vec![(B("apply"), s(B("invalid")))]),
                )]),
            )]),
        )]),
    );

    let err = PolicyConfig::from_config(&config).unwrap_err();
    let exception = err
        .catch::<InvalidArgumentException>()
        .unwrap_or_else(|| panic!("{err}"));
    assert!(
        exception.get_message().contains_str(
            "Invalid 'apply' value for 'CVE-2024-1234': invalid. Expected 'audit', 'block', or 'all'."
        ),
        "{:?}",
        exception.get_message()
    );
}

#[test]
#[serial_test::serial]
fn test_get_ignore_list_for_operation_merges_multi_rule_reasons() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(
                B("advisories"),
                arr(vec![(
                    B("ignore"),
                    arr(vec![(
                        B("vendor/multi"),
                        PhpMixed::List(vec![
                            arr(vec![
                                (B("constraint"), s(B("^1.0"))),
                                (B("reason"), s(B("v1 patched"))),
                            ]),
                            arr(vec![
                                (B("constraint"), s(B("^2.0"))),
                                (B("reason"), s(B("v2 mitigated"))),
                            ]),
                        ]),
                    )]),
                )]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    let audit_list = advisories.get_ignore_list_for_operation(BStr::new("audit"));
    assert!(audit_list.contains_key(B("vendor/multi")));
    let reason = audit_list[B("vendor/multi")]
        .as_ref()
        .expect("Reason must not be silently dropped");
    assert!(reason.contains_str("v1 patched"), "{reason:?}");
    assert!(reason.contains_str("v2 mitigated"), "{reason:?}");

    let block_list = advisories.get_ignore_list_for_operation(BStr::new("block"));
    assert!(block_list.contains_key(B("vendor/multi")));
    let block_reason = block_list[B("vendor/multi")]
        .as_ref()
        .expect("block reason must not be null");
    assert!(block_reason.contains_str("v1 patched"), "{block_reason:?}");
    assert!(
        block_reason.contains_str("v2 mitigated"),
        "{block_reason:?}"
    );
}

#[test]
#[serial_test::serial]
fn test_get_ignore_list_for_operation_prefers_concrete_reason_over_null() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(
                B("advisories"),
                arr(vec![(
                    B("ignore"),
                    arr(vec![(
                        B("vendor/mixed"),
                        PhpMixed::List(vec![
                            arr(vec![(B("constraint"), s(B("^1.0")))]),
                            arr(vec![
                                (B("constraint"), s(B("^2.0"))),
                                (B("reason"), s(B("v2 mitigated"))),
                            ]),
                        ]),
                    )]),
                )]),
            )]),
        )]),
    );

    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    assert_eq!(
        Some(BString::from("v2 mitigated")),
        advisories.get_ignore_list_for_operation(BStr::new("audit"))[B("vendor/mixed")]
    );
}

#[test]
fn test_with_ignore_severity_adds_audit_scoped_rules_for_new_severities() {
    let advisories = AdvisoriesPolicyConfig::disabled();

    let updated = advisories.with_ignore_severity(&[BString::from("low"), BString::from("medium")]);

    assert_same_map(
        vec![(B("low"), None), (B("medium"), None)],
        updated.get_ignore_severity_for_operation(BStr::new("audit")),
    );
    assert_same_map(
        vec![],
        updated.get_ignore_severity_for_operation(BStr::new("block")),
    );
}

#[test]
fn test_policy_advisories_set_ignores_legacy_audit_advisories_keys() {
    let policy_config = arr(vec![(
        B("advisories"),
        arr(vec![
            (B("block"), PhpMixed::Bool(false)),
            (B("audit"), s(B("report"))),
        ]),
    )]);
    let audit_config = arr(vec![
        (B("block-insecure"), PhpMixed::Bool(true)),
        (
            B("ignore"),
            arr(vec![(B("CVE-2024-1234"), s(B("should be ignored")))]),
        ),
        (
            B("ignore-severity"),
            arr(vec![(B("low"), s(B("should be ignored")))]),
        ),
    ]);

    let advisories =
        AdvisoriesPolicyConfig::from_raw_config(&policy_config, &audit_config, &VersionParser)
            .unwrap();

    assert!(!advisories.block());
    assert_eq!(list_policy_config::AUDIT_REPORT, advisories.audit());
    assert!(advisories.ignore().is_empty());
    assert!(advisories.ignore_id.is_empty());
    assert!(advisories.ignore_severity.is_empty());
}

#[test]
fn test_policy_advisories_false_ignores_legacy_audit_advisories_keys() {
    let policy_config = arr(vec![(B("advisories"), PhpMixed::Bool(false))]);
    let audit_config = arr(vec![
        (B("block-insecure"), PhpMixed::Bool(true)),
        (
            B("ignore"),
            arr(vec![(B("CVE-2024-1234"), s(B("should be ignored")))]),
        ),
        (
            B("ignore-severity"),
            arr(vec![(B("low"), s(B("should be ignored")))]),
        ),
    ]);

    let advisories =
        AdvisoriesPolicyConfig::from_raw_config(&policy_config, &audit_config, &VersionParser)
            .unwrap();

    assert_eq!(dump(&AdvisoriesPolicyConfig::disabled()), dump(&advisories));
}

#[test]
#[serial_test::serial]
fn test_with_ignore_severity_preserves_existing_rules_and_reasons() {
    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(
                B("advisories"),
                arr(vec![(
                    B("ignore-severity"),
                    arr(vec![(
                        B("low"),
                        arr(vec![
                            (B("reason"), s(B("configured low"))),
                            (B("on-block"), PhpMixed::Bool(false)),
                            (B("on-audit"), PhpMixed::Bool(true)),
                        ]),
                    )]),
                )]),
            )]),
        )]),
    );
    let advisories = PolicyConfig::from_config(&config).unwrap().advisories;

    let updated = advisories.with_ignore_severity(&[BString::from("low"), BString::from("medium")]);

    let audit_rules = updated.get_ignore_severity_for_operation(BStr::new("audit"));
    assert_eq!(Some(BString::from("configured low")), audit_rules[B("low")]);
    assert_eq!(None, audit_rules[B("medium")]);
}
