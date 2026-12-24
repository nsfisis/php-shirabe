//! ref: composer/tests/Composer/Test/DependencyResolver/PolicyRemovalReasonTest.php sha1:9020cbbff76476eb7fc6dcaf0dda6ff5acaca16d

use bstr::{BStr, BString, ByteSlice as _};
use shirabe::advisory::{AnySecurityAdvisory, PartialSecurityAdvisory};
use shirabe::dependency_resolver::PolicyRemovalReason;
use shirabe::filter_list::FilterListEntry;
use shirabe_semver::constraint::{MatchAllConstraint, SimpleConstraint};

fn cooldown(
    pretty_version: impl Into<BString>,
    release_date: impl Into<BString>,
    available_in: impl Into<BString>,
    source: impl Into<BString>,
) -> PolicyRemovalReason {
    PolicyRemovalReason::cooldown(
        "vendor/pkg".into(),
        pretty_version.into(),
        release_date.into(),
        available_in.into(),
        source.into(),
    )
}

fn partial_advisory(
    advisory_id: impl Into<BString>,
    before_version: impl Into<BString>,
) -> std::rc::Rc<AnySecurityAdvisory> {
    std::rc::Rc::new(AnySecurityAdvisory::Partial(PartialSecurityAdvisory::new(
        "vendor/pkg".into(),
        advisory_id.into(),
        SimpleConstraint::new("<", before_version.into(), None).into(),
    )))
}

#[test]
fn test_combine_picks_chronologically_earliest_cooldown_across_offsets() {
    // Lexically "2026-01-12T00:30..." < "2026-01-12T01:00...", but 1.0.0's instant (23:00Z the day before)
    // is the earlier one, so a string compare would wrongly pick 2.0.0 as the soonest-available version
    let combined = PolicyRemovalReason::combine(&[
        cooldown("1.0.0", "2026-01-12T01:00:00+02:00", "5 days", "time"),
        cooldown("2.0.0", "2026-01-12T00:30:00+00:00", "6 days", "time"),
    ]);

    assert_eq!("1.0.0", combined.get_pretty_version());
    assert_eq!("5 days", combined.get_cooldown_info().unwrap().available_in);
}

#[test]
fn test_combine_merges_advisories_of_all_versions() {
    let shared = partial_advisory("PKSA-aaaa-aaaa-aaaa", "2.0.0.0");
    let combined = PolicyRemovalReason::combine(&[
        PolicyRemovalReason::advisories(
            "vendor/pkg".into(),
            "1.0.0".into(),
            vec![shared.clone(), partial_advisory("CVE-2026-1", "1.1.0.0")],
        ),
        PolicyRemovalReason::advisories("vendor/pkg".into(), "1.5.0".into(), vec![shared]),
    ]);

    assert_eq!(
        vec![BStr::new("PKSA-aaaa-aaaa-aaaa"), BStr::new("CVE-2026-1")],
        combined
            .get_advisories()
            .iter()
            .map(|advisory| advisory.advisory_id())
            .collect::<Vec<_>>()
    );
    assert!(
        combined
            .get_remedy()
            .contains_str("Review the advisory details above")
    );
}

#[test]
#[should_panic(expected = "Cannot combine reasons of different policies")]
fn test_combine_rejects_mixed_policies() {
    PolicyRemovalReason::combine(&[
        PolicyRemovalReason::abandoned("vendor/pkg".into(), "1.0.0".into()),
        cooldown("2.0.0", "2026-01-12T00:30:00+00:00", "6 days", "time"),
    ]);
}

#[test]
fn test_filter_list_renders_each_list() {
    let entry = |list_name: &BStr, details: [Option<BString>; 4]| {
        let [url, reason, id, source] = details;
        std::rc::Rc::new(FilterListEntry::new(
            "vendor/pkg".into(),
            MatchAllConstraint::new(None).into(),
            list_name.into(),
            url,
            reason,
            id,
            source,
        ))
    };
    let reason = PolicyRemovalReason::filter_list(
        "vendor/pkg".into(),
        "1.0.0".into(),
        vec![
            entry(
                "malware".into(),
                [
                    Some("https://example.org/m".into()),
                    Some("looks suspicious".into()),
                    Some("PKG-1".into()),
                    Some("aikido".into()),
                ],
            ),
            entry("internal".into(), [None, None, None, None]),
        ],
    );

    assert_eq!("were", reason.get_verb(true));
    assert_eq!(
        "flagged as malware reported by aikido (see https://example.org/m) reason: looks suspicious, filtered by internal",
        reason.get_description()
    );
    assert_eq!(
        "To ignore filters for this package, add the package to the \"policy.malware.ignore\" and \"policy.internal.ignore\" config.",
        reason.get_remedy()
    );
    assert_eq!(
        "\"policy.malware.block\" and \"policy.internal.block\"",
        reason.get_off_switch()
    );
}

#[test]
fn test_cooldown_mentions_weaker_time_source() {
    let verified = cooldown(
        "1.0.0",
        "2026-01-12T00:30:00+00:00",
        "5 days",
        "published-time",
    );
    let unverified = cooldown("1.0.0", "2026-01-12T00:30:00+00:00", "5 days", "time");

    assert_eq!(
        "still in the cooldown period configured in \"policy.cooldown\" (available in 5 days)",
        verified.get_description()
    );
    assert!(
        unverified
            .get_description()
            .contains_str("based on the package-supplied time field")
    );
    assert_eq!("\"policy.cooldown.block\"", verified.get_off_switch());
}
