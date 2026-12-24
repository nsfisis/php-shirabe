//! ref: composer/tests/Composer/Test/Advisory/CooldownAuditorTest.php sha1:bdaa57152dccad99593ad6489efe49f40529e21d

use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::advisory::CooldownAuditor;
use shirabe::package::{AliasPackageHandle, PackageHandle, RootPackageHandle};
use shirabe::policy::{CooldownPolicyConfig, IgnorePackageRule, list_policy_config};
use shirabe_php_shim::{DATE_ATOM, PhpMixed, bformat, date_create, display_to_bytes, php_str};
use shirabe_semver::constraint::MatchAllConstraint;

const NOW: &BStr = php_str(b"2026-01-15 12:00:00");

fn date(date: impl AsRef<[u8]>) -> chrono::DateTime<chrono::FixedOffset> {
    date_create(date).unwrap()
}

fn package(
    name: impl Into<BString>,
    version: impl Into<BString>,
    release_date: Option<&BStr>,
    published_date: Option<&BStr>,
) -> PackageHandle {
    let version = version.into();
    let package = PackageHandle::new(name.into(), bformat!("{version}.0"), version);
    if let Some(release_date) = release_date {
        package.set_release_date(Some(date(release_date)));
    }
    if let Some(published_date) = published_date {
        package.set_published_date(Some(date(published_date)));
    }

    package
}

fn cooldown(
    period: Option<i64>,
    ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
) -> CooldownPolicyConfig {
    CooldownPolicyConfig::new(
        true,
        list_policy_config::AUDIT_REPORT.to_owned(),
        ignore,
        period,
    )
}

/// 604800 = 7 days
const PERIOD: Option<i64> = Some(604800);

fn auditor() -> CooldownAuditor {
    CooldownAuditor::new(Some(date(NOW)))
}

#[test]
fn test_collects_only_versions_within_cooldown() {
    // 14 days old -> cleared
    let old = package(
        "vendor/old",
        "1.0.0",
        Some(BStr::new("2026-01-01 12:00:00")),
        None,
    );
    // 1 day old -> within
    let recent = package(
        "vendor/recent",
        "2.0.0",
        Some(BStr::new("2026-01-14 12:00:00")),
        None,
    );

    let result = auditor().collect(
        &[old.into(), recent.into()],
        &cooldown(PERIOD, IndexMap::new()),
    );

    assert!(!result.contains_key(B("vendor/old")));
    assert!(result.contains_key(B("vendor/recent")));
    assert_eq!("2.0.0", result[B("vendor/recent")].pretty_version);
    assert_eq!("time", result[B("vendor/recent")].source);
    assert_ne!("", result[B("vendor/recent")].available_in);
}

#[test]
fn test_prefers_published_date_over_release_date() {
    // author-controlled release date is old, but the server publication date is recent
    let package = package(
        "vendor/pkg",
        "1.0.0",
        Some(BStr::new("2025-01-01 12:00:00")),
        Some(BStr::new("2026-01-14 12:00:00")),
    );

    let result = auditor().collect(&[package.into()], &cooldown(PERIOD, IndexMap::new()));

    assert!(result.contains_key(B("vendor/pkg")));
    assert_eq!("published-time", result[B("vendor/pkg")].source);
    assert_eq!(
        display_to_bytes(date("2026-01-14 12:00:00").format(DATE_ATOM)),
        result[B("vendor/pkg")].release_date
    );
}

#[test]
fn test_skips_dev_platform_root_and_dateless_packages() {
    let dev = package("vendor/dev", "dev-main", Some(NOW), None);
    let platform = package("php", "8.3.0", Some(NOW), None);
    let dateless = package("vendor/nodate", "1.0.0", None, None);
    let root = RootPackageHandle::new("vendor/root".into(), "1.0.0.0".into(), "1.0.0".into());
    root.set_release_date(Some(date(NOW)));

    let result = auditor().collect(
        &[dev.into(), platform.into(), dateless.into(), root.into()],
        &cooldown(PERIOD, IndexMap::new()),
    );

    assert!(result.is_empty(), "{result:?}");
}

#[test]
fn test_respects_ignore_rules() {
    let recent = package(
        "vendor/recent",
        "2.0.0",
        Some(BStr::new("2026-01-14 12:00:00")),
        None,
    );
    let ignored = package(
        "vendor/ignored",
        "2.0.0",
        Some(BStr::new("2026-01-14 12:00:00")),
        None,
    );

    let ignore = IgnorePackageRule::parse_ignore_map(
        &PhpMixed::Array(IndexMap::from([(
            BString::from("vendor/ignored"),
            PhpMixed::string("pinned by us"),
        )])),
        None,
    )
    .unwrap();
    let result = auditor().collect(&[recent.into(), ignored.into()], &cooldown(PERIOD, ignore));

    assert!(result.contains_key(B("vendor/recent")));
    assert!(!result.contains_key(B("vendor/ignored")));
}

#[test]
fn test_ignore_rule_scoped_to_block_only_does_not_apply_to_audit() {
    let package = package(
        "vendor/pkg",
        "2.0.0",
        Some(BStr::new("2026-01-14 12:00:00")),
        None,
    );

    // on-audit=false means the rule only suppresses blocking, not auditing
    let ignore = IndexMap::from([(
        BString::from("vendor/pkg"),
        vec![IgnorePackageRule::new(
            "vendor/pkg".into(),
            MatchAllConstraint::new(None).into(),
            None,
            true,
            false,
        )],
    )]);
    let result = auditor().collect(&[package.into()], &cooldown(PERIOD, ignore));

    assert!(result.contains_key(B("vendor/pkg")));
}

#[test]
fn test_resolves_aliases_to_aliased_package() {
    let dev = PackageHandle::new("vendor/dev".into(), "dev-main".into(), "dev-main".into());
    dev.set_release_date(Some(date("2026-01-14 12:00:00")));
    let stable = package(
        "vendor/stable",
        "1.2.0",
        Some(BStr::new("2026-01-14 12:00:00")),
        None,
    );

    let result = auditor().collect(
        &[
            AliasPackageHandle::new(dev, "1.0.0.0".into(), "1.0.0".into())
                .unwrap()
                .into(),
            AliasPackageHandle::new(stable, "1.0.0.0".into(), "1.0.0".into())
                .unwrap()
                .into(),
        ],
        &cooldown(PERIOD, IndexMap::new()),
    );

    assert!(!result.contains_key(B("vendor/dev")));
    assert!(result.contains_key(B("vendor/stable")));
    assert_eq!("1.2.0", result[B("vendor/stable")].pretty_version);
}

#[test]
fn test_returns_empty_when_no_cooldown_configured() {
    let recent = package(
        "vendor/recent",
        "2.0.0",
        Some(BStr::new("2026-01-14 12:00:00")),
        None,
    );

    let result = auditor().collect(&[recent.into()], &cooldown(None, IndexMap::new()));

    assert!(result.is_empty(), "{result:?}");
}
