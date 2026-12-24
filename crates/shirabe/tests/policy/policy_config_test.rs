//! ref: composer/tests/Composer/Test/Policy/PolicyConfigTest.php sha1:c48a93d60dbdf0636a69ec3e0741b687b172c3bd

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::policy::PolicyConfig;
use shirabe::policy::list_policy_config::{self, ListPolicyConfig as _};
use shirabe::util::Platform;
use shirabe_php_shim::{Catch as _, PhpMixed, UnexpectedValueException};

fn tear_down() {
    Platform::clear_env("COMPOSER_POLICY").unwrap();
    Platform::clear_env("COMPOSER_NO_BLOCKING").unwrap();
    Platform::clear_env("COMPOSER_NO_SECURITY_BLOCKING").unwrap();
    Platform::clear_env("COMPOSER_POLICY_ADVISORIES_BLOCK").unwrap();
    Platform::clear_env("COMPOSER_POLICY_MALWARE_BLOCK").unwrap();
    Platform::clear_env("COMPOSER_POLICY_ABANDONED_BLOCK").unwrap();
    Platform::clear_env("COMPOSER_SECURITY_BLOCKING_ABANDONED").unwrap();
    Platform::clear_env("COMPOSER_AUDIT_ABANDONED").unwrap();
    Platform::clear_env("COMPOSER_POLICY_COOLDOWN_PERIOD").unwrap();
}

struct TearDown;

impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down();
    }
}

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

fn merge_config(config: &Config, section: PhpMixed) {
    config.merge(
        &IndexMap::from([(BString::from("config"), section)]),
        Config::SOURCE_UNKNOWN,
    );
}

fn provide_reserved_custom_list_names() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        // Future-reserved prefix
        (BStr::new("ignore-foo prefix"), BStr::new("ignore-foo")),
        (
            BStr::new("ignoremalware prefix"),
            BStr::new("ignoremalware"),
        ),
        // Future-reserved exact names
        (BStr::new("package"), BStr::new("package")),
        (BStr::new("packages"), BStr::new("packages")),
        (BStr::new("license"), BStr::new("license")),
        (BStr::new("licence"), BStr::new("licence")),
        (BStr::new("support"), BStr::new("support")),
        (BStr::new("maintenance"), BStr::new("maintenance")),
        (BStr::new("security"), BStr::new("security")),
        (
            BStr::new("minimum-release-age"),
            BStr::new("minimum-release-age"),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_rejects_reserved_custom_list_names() {
    for (name, list_name) in provide_reserved_custom_list_names() {
        let _tear_down = TearDown;
        let config = Config::new(false, None);
        merge_config(
            &config,
            arr(vec![(
                B("policy"),
                arr(vec![(
                    list_name.as_bytes(),
                    arr(vec![(B("block"), PhpMixed::Bool(true))]),
                )]),
            )]),
        );

        let err = match PolicyConfig::from_config(&config) {
            Ok(policy_config) => {
                panic!("data set {name:?}: expected an exception, got {policy_config:?}")
            }
            Err(err) => err,
        };
        let exception = err
            .catch::<UnexpectedValueException>()
            .unwrap_or_else(|| panic!("data set {name:?}: {err}"));
        assert!(
            exception.get_message().contains_str(list_name),
            "data set {name:?}: {:?}",
            exception.get_message()
        );
    }
}

#[test]
#[serial_test::serial]
fn test_allows_ignore_unreachable_sibling_key() {
    let _tear_down = TearDown;
    let config = Config::new(false, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(B("ignore-unreachable"), PhpMixed::Bool(true))]),
        )]),
    );

    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.ignore_unreachable.update);
    assert!(policy_config.custom_lists.is_empty());
}

#[test]
#[serial_test::serial]
fn test_allows_regular_custom_list_name() {
    let _tear_down = TearDown;
    let config = Config::new(false, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(
                B("company-policy"),
                arr(vec![(B("block"), PhpMixed::Bool(true))]),
            )]),
        )]),
    );

    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.custom_lists.contains_key(B("company-policy")));
}

fn advisories_block_provider() -> Vec<(&'static BStr, &'static BStr, bool, bool)> {
    vec![
        (BStr::new("enable"), BStr::new("1"), false, true),
        (BStr::new("disable"), BStr::new("0"), true, false),
    ]
}

#[test]
#[serial_test::serial]
fn test_composer_policy_advisories_block() {
    for (name, env_var, block_config, expected) in advisories_block_provider() {
        let _tear_down = TearDown;
        Platform::put_env("COMPOSER_POLICY_ADVISORIES_BLOCK", env_var).unwrap();

        let config = Config::new(true, None);
        merge_config(
            &config,
            arr(vec![(
                B("policy"),
                arr(vec![(
                    B("advisories"),
                    arr(vec![
                        (B("block"), PhpMixed::Bool(block_config)),
                        (B("audit"), s(B("report"))),
                    ]),
                )]),
            )]),
        );
        let policy_config = PolicyConfig::from_config(&config).unwrap();

        assert_eq!(
            expected,
            policy_config.advisories.block(),
            "data set {name:?}"
        );
        assert_eq!(
            list_policy_config::AUDIT_REPORT,
            policy_config.advisories.audit(),
            "data set {name:?}"
        );
    }
}

fn abandoned_block_provider() -> Vec<(&'static BStr, &'static BStr, bool, bool)> {
    vec![
        (BStr::new("enable"), BStr::new("1"), false, true),
        (BStr::new("disable"), BStr::new("0"), true, false),
    ]
}

#[test]
#[serial_test::serial]
fn test_composer_security_blocking_abandoned() {
    for (name, env_var, block_config, expected) in abandoned_block_provider() {
        let _tear_down = TearDown;
        Platform::put_env("COMPOSER_SECURITY_BLOCKING_ABANDONED", env_var).unwrap();

        let config = Config::new(true, None);
        merge_config(
            &config,
            arr(vec![(
                B("policy"),
                arr(vec![(
                    B("abandoned"),
                    arr(vec![
                        (B("block"), PhpMixed::Bool(block_config)),
                        (B("audit"), s(B("report"))),
                    ]),
                )]),
            )]),
        );
        let policy_config = PolicyConfig::from_config(&config).unwrap();

        assert_eq!(
            expected,
            policy_config.abandoned.block(),
            "data set {name:?}"
        );
        assert_eq!(
            list_policy_config::AUDIT_REPORT,
            policy_config.abandoned.audit(),
            "data set {name:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_composer_policy_abandoned_block() {
    for (name, env_var, block_config, expected) in abandoned_block_provider() {
        let _tear_down = TearDown;
        Platform::put_env("COMPOSER_POLICY_ABANDONED_BLOCK", env_var).unwrap();

        let config = Config::new(true, None);
        merge_config(
            &config,
            arr(vec![(
                B("policy"),
                arr(vec![(
                    B("abandoned"),
                    arr(vec![
                        (B("block"), PhpMixed::Bool(block_config)),
                        (B("audit"), s(B("report"))),
                    ]),
                )]),
            )]),
        );
        let policy_config = PolicyConfig::from_config(&config).unwrap();

        assert_eq!(
            expected,
            policy_config.abandoned.block(),
            "data set {name:?}"
        );
        assert_eq!(
            list_policy_config::AUDIT_REPORT,
            policy_config.abandoned.audit(),
            "data set {name:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_composer_policy_abandoned_block_takes_precedence_over_legacy_alias() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_ABANDONED_BLOCK", "1").unwrap();
    Platform::put_env("COMPOSER_SECURITY_BLOCKING_ABANDONED", "0").unwrap();

    let config = Config::new(true, None);
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.abandoned.block());
}

#[test]
#[serial_test::serial]
fn test_legacy_abandoned_block_env_var_still_works_when_canonical_unset() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_SECURITY_BLOCKING_ABANDONED", "1").unwrap();

    let config = Config::new(true, None);
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.abandoned.block());
}

#[test]
#[serial_test::serial]
fn test_composer_security_blocking_abandoned_with_audit_config() {
    for (name, env_var, block_config, expected) in abandoned_block_provider() {
        let _tear_down = TearDown;
        Platform::put_env("COMPOSER_SECURITY_BLOCKING_ABANDONED", env_var).unwrap();

        let config = Config::new(true, None);
        merge_config(
            &config,
            arr(vec![(
                B("audit"),
                arr(vec![(B("block-abandoned"), PhpMixed::Bool(block_config))]),
            )]),
        );
        let policy_config = PolicyConfig::from_config(&config).unwrap();

        assert_eq!(
            expected,
            policy_config.abandoned.block(),
            "data set {name:?}"
        );
    }
}

fn abandoned_audit_provider() -> Vec<(&'static BStr, &'static BStr, &'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new("report"),
            BStr::new("report"),
            BStr::new("fail"),
            BStr::new("report"),
        ),
        (
            BStr::new("fail"),
            BStr::new("fail"),
            BStr::new("report"),
            BStr::new("fail"),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_composer_audit_abandoned_sets_audit_mode() {
    for (name, env_var, audit_config, expected) in abandoned_audit_provider() {
        let _tear_down = TearDown;
        Platform::put_env("COMPOSER_AUDIT_ABANDONED", env_var).unwrap();

        let config = Config::new(true, None);
        merge_config(
            &config,
            arr(vec![(
                B("policy"),
                arr(vec![(
                    B("abandoned"),
                    arr(vec![(B("audit"), PhpMixed::string(audit_config))]),
                )]),
            )]),
        );
        let policy_config = PolicyConfig::from_config(&config).unwrap();

        assert_eq!(
            expected,
            policy_config.abandoned.audit(),
            "data set {name:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_composer_audit_abandoned_sets_audit_mode_with_audit_config() {
    for (name, env_var, audit_config, expected) in abandoned_audit_provider() {
        let _tear_down = TearDown;
        Platform::put_env("COMPOSER_AUDIT_ABANDONED", env_var).unwrap();

        let config = Config::new(true, None);
        merge_config(
            &config,
            arr(vec![(
                B("audit"),
                arr(vec![(B("abandoned"), PhpMixed::string(audit_config))]),
            )]),
        );
        let policy_config = PolicyConfig::from_config(&config).unwrap();

        assert_eq!(
            expected,
            policy_config.abandoned.audit(),
            "data set {name:?}"
        );
    }
}

fn malware_block_provider() -> Vec<(&'static BStr, &'static BStr, bool, bool)> {
    vec![
        (BStr::new("enable"), BStr::new("1"), false, true),
        (BStr::new("disable"), BStr::new("0"), true, false),
    ]
}

#[test]
#[serial_test::serial]
fn test_composer_policy_malware_block() {
    for (name, env_var, block_config, expected) in malware_block_provider() {
        let _tear_down = TearDown;
        Platform::put_env("COMPOSER_POLICY_MALWARE_BLOCK", env_var).unwrap();

        let config = Config::new(true, None);
        merge_config(
            &config,
            arr(vec![(
                B("policy"),
                arr(vec![(
                    B("malware"),
                    arr(vec![
                        (B("block"), PhpMixed::Bool(block_config)),
                        (B("audit"), s(B("report"))),
                    ]),
                )]),
            )]),
        );
        let policy_config = PolicyConfig::from_config(&config).unwrap();

        assert_eq!(expected, policy_config.malware.block(), "data set {name:?}");
        assert_eq!(
            list_policy_config::AUDIT_REPORT,
            policy_config.malware.audit(),
            "data set {name:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_both_abandoned_env_vars_apply_independently() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_SECURITY_BLOCKING_ABANDONED", "1").unwrap();
    Platform::put_env("COMPOSER_AUDIT_ABANDONED", "report").unwrap();

    let config = Config::new(true, None);
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.abandoned.block());
    assert_eq!(
        list_policy_config::AUDIT_REPORT,
        policy_config.abandoned.audit()
    );
}

#[test]
#[serial_test::serial]
fn test_advisories_env_block_overrides_when_list_explicitly_disabled() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_ADVISORIES_BLOCK", "1").unwrap();

    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(B("advisories"), PhpMixed::Bool(false))]),
        )]),
    );
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.advisories.block());
}

#[test]
#[serial_test::serial]
fn test_malware_env_block_overrides_when_list_explicitly_disabled() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_MALWARE_BLOCK", "1").unwrap();

    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(B("malware"), PhpMixed::Bool(false))]),
        )]),
    );
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.malware.block());
}

#[test]
#[serial_test::serial]
fn test_abandoned_canonical_env_block_overrides_when_list_explicitly_disabled() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_ABANDONED_BLOCK", "1").unwrap();

    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(B("abandoned"), PhpMixed::Bool(false))]),
        )]),
    );
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.abandoned.block());
}

#[test]
#[serial_test::serial]
fn test_cooldown_env_age_ignored_when_policy_disabled() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_COOLDOWN_PERIOD", "2 days").unwrap();

    let config = Config::new(true, None);
    merge_config(&config, arr(vec![(B("policy"), PhpMixed::Bool(false))]));
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(!policy_config.cooldown.has_cooldown());
}

#[test]
#[serial_test::serial]
fn test_abandoned_legacy_env_block_overrides_when_list_explicitly_disabled() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_SECURITY_BLOCKING_ABANDONED", "1").unwrap();

    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(B("abandoned"), PhpMixed::Bool(false))]),
        )]),
    );
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(policy_config.abandoned.block());
}

#[test]
#[serial_test::serial]
fn test_composer_audit_abandoned_overrides_when_abandoned_explicitly_disabled() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_AUDIT_ABANDONED", "fail").unwrap();

    let config = Config::new(true, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(B("abandoned"), PhpMixed::Bool(false))]),
        )]),
    );
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert_eq!(
        list_policy_config::AUDIT_FAIL,
        policy_config.abandoned.audit()
    );
}

#[test]
#[serial_test::serial]
fn test_with_ignore_unreachable_only_affects_requested_scope() {
    let _tear_down = TearDown;
    let config = Config::new(false, None);
    merge_config(
        &config,
        arr(vec![(
            B("policy"),
            arr(vec![(
                B("ignore-unreachable"),
                PhpMixed::List(vec![s(B("update"))]),
            )]),
        )]),
    );
    let policy_config = PolicyConfig::from_config(&config).unwrap();

    assert!(!policy_config.ignore_unreachable.audit);
    assert!(!policy_config.ignore_unreachable.install);
    assert!(policy_config.ignore_unreachable.update);

    let updated = policy_config
        .with_ignore_unreachable(&[BStr::new("audit")])
        .unwrap();

    assert!(updated.ignore_unreachable.audit);
    assert!(!updated.ignore_unreachable.install);
    assert!(updated.ignore_unreachable.update);
}
