//! ref: composer/tests/Composer/Test/Policy/CooldownPolicyConfigTest.php sha1:fdd80b68b44052e516a72ba963d9c2d5e86b5bb4

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::policy::list_policy_config::{self, ListPolicyConfig as _};
use shirabe::policy::{CooldownPolicyConfig, IgnorePackageRule};
use shirabe::util::Platform;
use shirabe_php_shim::{Catch as _, PhpMixed, RuntimeException, date_create, display_to_bytes};
use shirabe_semver::VersionParser;
use shirabe_semver::constraint::MatchAllConstraint;

struct TearDown;

impl Drop for TearDown {
    fn drop(&mut self) {
        Platform::clear_env("COMPOSER_POLICY_COOLDOWN_PERIOD").unwrap();
    }
}

fn arr(pairs: Vec<(&[u8], PhpMixed)>) -> PhpMixed {
    PhpMixed::Array(
        pairs
            .into_iter()
            .map(|(k, v)| (BString::from(k), v))
            .collect(),
    )
}

fn s(v: impl AsRef<[u8]>) -> PhpMixed {
    PhpMixed::string(v.as_ref())
}

/// assertEquals() on objects compares every property, which Debug prints.
fn dump(value: &impl std::fmt::Debug) -> BString {
    display_to_bytes(format_args!("{value:?}"))
}

fn date(date: impl AsRef<[u8]>) -> chrono::DateTime<chrono::FixedOffset> {
    date_create(date).unwrap()
}

fn parse_duration(duration: &PhpMixed) -> Option<i64> {
    CooldownPolicyConfig::parse_duration(duration).unwrap()
}

fn assert_runtime_exception<T: std::fmt::Debug>(
    result: anyhow::Result<T>,
    message: &BStr,
    data_set: &BStr,
) {
    let err = match result {
        Ok(value) => panic!("data set {data_set:?}: expected an exception, got {value:?}"),
        Err(err) => err,
    };
    let exception = err
        .catch::<RuntimeException>()
        .unwrap_or_else(|| panic!("data set {data_set:?}: {err}"));
    assert!(
        exception.get_message().contains_str(message),
        "data set {data_set:?}: {:?}",
        exception.get_message()
    );
}

#[test]
fn test_parse_duration_null() {
    assert_eq!(None, parse_duration(&PhpMixed::Null));
    assert_eq!(None, parse_duration(&s("")));
    assert_eq!(None, parse_duration(&PhpMixed::Int(0)));
    assert_eq!(None, parse_duration(&s("0")));
}

#[test]
fn test_parse_duration_integer() {
    assert_eq!(Some(3600), parse_duration(&PhpMixed::Int(3600)));
    assert_eq!(Some(86400), parse_duration(&s("86400")));
}

#[test]
fn test_parse_duration_human_readable() {
    assert_eq!(Some(90), parse_duration(&s("90 seconds")));
    assert_eq!(Some(60), parse_duration(&s("1 minute")));
    assert_eq!(Some(1800), parse_duration(&s("30 minutes")));
    assert_eq!(Some(3600), parse_duration(&s("1 hour")));
    assert_eq!(Some(86400), parse_duration(&s("1 day")));
    assert_eq!(Some(604800), parse_duration(&s("7 days")));
    assert_eq!(Some(604800), parse_duration(&s("1 week")));
    assert_eq!(Some(1209600), parse_duration(&s("2 weeks")));
    assert_eq!(Some(604800), parse_duration(&s("1week")));
}

#[test]
fn test_parse_duration_invalid_format_throws() {
    assert_runtime_exception(
        CooldownPolicyConfig::parse_duration(&s("not a duration")),
        BStr::new("Invalid policy.cooldown.period format"),
        BStr::new(""),
    );
}

/// Relative phrases and unsupported units must throw rather than silently
/// resolving to a surprising (or zero, i.e. disabled) cooldown.
fn invalid_format_provider() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (BStr::new("relative tomorrow"), BStr::new("tomorrow")),
        (BStr::new("relative next week"), BStr::new("next week")),
        (BStr::new("relative next month"), BStr::new("next month")),
        (BStr::new("relative today"), BStr::new("today")),
        (BStr::new("relative midnight"), BStr::new("midnight")),
        (BStr::new("unsupported unit month"), BStr::new("1 month")),
        (BStr::new("unsupported unit year"), BStr::new("1 year")),
        (BStr::new("past relative"), BStr::new("2 days ago")),
        (BStr::new("trailing words"), BStr::new("7 days extra")),
        (BStr::new("fractional seconds"), BStr::new("1.5")),
        (BStr::new("capitalized unit"), BStr::new("7 Days")),
        (BStr::new("uppercase unit"), BStr::new("1 WEEK")),
        (
            BStr::new("surrounding whitespace"),
            BStr::new("  2 hours  "),
        ),
        (BStr::new("whitespace only"), BStr::new("   ")),
        (BStr::new("trailing newline"), BStr::new("7 days\n")),
    ]
}

#[test]
fn test_parse_duration_invalid_format_provider_throws() {
    for (name, duration) in invalid_format_provider() {
        assert_runtime_exception(
            CooldownPolicyConfig::parse_duration(&s(duration)),
            BStr::new("Invalid policy.cooldown.period format"),
            name,
        );
    }
}

fn negative_duration_provider() -> Vec<(&'static BStr, PhpMixed)> {
    vec![
        (BStr::new("negative int"), PhpMixed::Int(-3600)),
        (BStr::new("negative numeric string"), s("-3600")),
    ]
}

#[test]
fn test_parse_duration_negative_throws() {
    for (name, duration) in negative_duration_provider() {
        assert_runtime_exception(
            CooldownPolicyConfig::parse_duration(&duration),
            BStr::new("cannot be negative"),
            name,
        );
    }
}

fn disabled_provider() -> Vec<(&'static BStr, PhpMixed)> {
    vec![
        (BStr::new("no cooldown key"), arr(vec![])),
        (
            BStr::new("cooldown false"),
            arr(vec![(B("cooldown"), PhpMixed::Bool(false))]),
        ),
        (
            BStr::new("cooldown empty"),
            arr(vec![(B("cooldown"), PhpMixed::List(vec![]))]),
        ),
        (
            BStr::new("cooldown true"),
            arr(vec![(B("cooldown"), PhpMixed::Bool(true))]),
        ),
    ]
}

#[test]
#[serial_test::serial]
fn test_default_is_inactive_without_age() {
    for (name, policy_config) in disabled_provider() {
        let cooldown =
            CooldownPolicyConfig::from_raw_config(&policy_config, &VersionParser).unwrap();

        assert_eq!(None, cooldown.period, "data set {name:?}");
        assert!(!cooldown.has_cooldown(), "data set {name:?}");
        // block defaults to true, but with no period configured the policy is inert
        assert!(
            !cooldown.should_block(list_policy_config::BLOCK_SCOPE_UPDATE),
            "data set {name:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn test_from_raw_config() {
    let raw_config = arr(vec![(
        B("cooldown"),
        arr(vec![
            (B("period"), s("7 days")),
            (B("block"), PhpMixed::Bool(true)),
            (B("audit"), s("report")),
            (
                B("ignore"),
                arr(vec![
                    (B("acme/pkg"), s("pinned by us")),
                    (B("acme/pkg2"), arr(vec![(B("constraint"), s("1.0"))])),
                ]),
            ),
        ]),
    )]);

    assert_eq!(
        dump(&CooldownPolicyConfig::new(
            true,
            list_policy_config::AUDIT_REPORT.to_owned(),
            IndexMap::from([
                (
                    BString::from("acme/pkg"),
                    vec![IgnorePackageRule::new(
                        "acme/pkg".into(),
                        MatchAllConstraint::new(None).into(),
                        Some("pinned by us".into()),
                        true,
                        true,
                    )],
                ),
                (
                    BString::from("acme/pkg2"),
                    vec![IgnorePackageRule::new(
                        "acme/pkg2".into(),
                        VersionParser.parse_constraints("1.0").unwrap(),
                        None,
                        true,
                        true,
                    )],
                ),
            ]),
            Some(604800),
        )),
        dump(&CooldownPolicyConfig::from_raw_config(&raw_config, &VersionParser).unwrap())
    );
}

#[test]
#[serial_test::serial]
fn test_integer_age() {
    let cooldown = CooldownPolicyConfig::from_raw_config(
        &arr(vec![(
            B("cooldown"),
            arr(vec![(B("period"), PhpMixed::Int(3600))]),
        )]),
        &VersionParser,
    )
    .unwrap();

    assert_eq!(Some(3600), cooldown.period);
    assert!(cooldown.has_cooldown());
}

fn cooldown(block: bool, period: Option<i64>) -> CooldownPolicyConfig {
    CooldownPolicyConfig::new(
        block,
        list_policy_config::AUDIT_IGNORE.to_owned(),
        IndexMap::new(),
        period,
    )
}

#[test]
fn test_should_block() {
    let active = cooldown(true, Some(604800));
    assert!(active.should_block(list_policy_config::BLOCK_SCOPE_UPDATE));
    // cooldown is update/require-only — never blocks at install scope
    assert!(!active.should_block(list_policy_config::BLOCK_SCOPE_INSTALL));

    let block_off = cooldown(false, Some(604800));
    assert!(!block_off.should_block(list_policy_config::BLOCK_SCOPE_UPDATE));

    let no_age = cooldown(true, None);
    assert!(!no_age.should_block(list_policy_config::BLOCK_SCOPE_UPDATE));
}

#[test]
fn test_format_time_until_available() {
    let cooldown = cooldown(true, Some(604800));
    let now = date("2026-01-10T00:00:00+00:00");
    let format = |release_date: BString, short: bool| {
        cooldown.format_time_until_available(&date(release_date), &now, short)
    };

    assert_eq!(
        "3 days 4 hours",
        format("2026-01-06T04:00:00+00:00".into(), false)
    );
    assert_eq!("3d 4h", format("2026-01-06T04:00:00+00:00".into(), true));
    assert_eq!("1 day", format("2026-01-04T00:00:00+00:00".into(), false));
    assert_eq!("1d", format("2026-01-04T00:00:00+00:00".into(), true));
    assert_eq!("5m", format("2026-01-03T00:05:00+00:00".into(), true));
    assert_eq!("<1m", format("2026-01-03T00:00:30+00:00".into(), true));
    assert_eq!(
        "less than a minute",
        format("2026-01-03T00:00:30+00:00".into(), false)
    );
}

#[test]
#[serial_test::serial]
fn test_env_overrides_age() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_COOLDOWN_PERIOD", "2 days").unwrap();

    let cooldown = CooldownPolicyConfig::from_raw_config(
        &arr(vec![(
            B("cooldown"),
            arr(vec![
                (B("period"), s("7 days")),
                (B("ignore"), arr(vec![(B("acme/pkg"), s("reason"))])),
            ]),
        )]),
        &VersionParser,
    )
    .unwrap();

    assert_eq!(Some(172800), cooldown.period);
    // env overrides the duration but preserves the configured ignore rules
    assert!(cooldown.ignore().contains_key(B("acme/pkg")));
}

#[test]
#[serial_test::serial]
fn test_env_disables_cooldown() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_COOLDOWN_PERIOD", "0").unwrap();

    let cooldown = CooldownPolicyConfig::from_raw_config(
        &arr(vec![(B("cooldown"), arr(vec![(B("period"), s("7 days"))]))]),
        &VersionParser,
    )
    .unwrap();

    assert_eq!(None, cooldown.period);
    assert!(!cooldown.has_cooldown());
}

#[test]
#[serial_test::serial]
fn test_invalid_env_value_throws_with_env_name() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_COOLDOWN_PERIOD", "not a duration").unwrap();

    // the error must name the env var the user set, not the config key
    assert_runtime_exception(
        CooldownPolicyConfig::from_raw_config(&arr(vec![]), &VersionParser),
        BStr::new("Invalid value for COMPOSER_POLICY_COOLDOWN_PERIOD"),
        BStr::new(""),
    );
}

#[test]
#[serial_test::serial]
fn test_env_age_enables_explicitly_disabled_cooldown() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_COOLDOWN_PERIOD", "2 days").unwrap();

    let cooldown = CooldownPolicyConfig::from_raw_config(
        &arr(vec![(B("cooldown"), PhpMixed::Bool(false))]),
        &VersionParser,
    )
    .unwrap();

    assert_eq!(Some(172800), cooldown.period);
    assert!(cooldown.block());
}

#[test]
#[serial_test::serial]
fn test_zero_env_age_is_allowed_when_cooldown_disabled() {
    let _tear_down = TearDown;
    Platform::put_env("COMPOSER_POLICY_COOLDOWN_PERIOD", "0").unwrap();

    let cooldown = CooldownPolicyConfig::from_raw_config(
        &arr(vec![(B("cooldown"), PhpMixed::Bool(false))]),
        &VersionParser,
    )
    .unwrap();

    assert!(!cooldown.has_cooldown());
}

#[test]
fn test_with_blocking_disabled() {
    let cooldown = cooldown(true, Some(604800));
    let disabled = cooldown.with_blocking_disabled();

    assert!(!disabled.block());
    assert_eq!(Some(604800), disabled.period);
}
