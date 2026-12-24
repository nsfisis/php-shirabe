//! ref: composer/tests/Composer/Test/DependencyResolver/ProblemTest.php sha1:715d224073a4d43dee50bad46d04b39d798a87ae

use crate::test_case::get_package;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::advisory::{AnySecurityAdvisory, PartialSecurityAdvisory};
use shirabe::dependency_resolver::{
    GenericRule, PolicyRemovalReason, Pool, Problem, RULE_PACKAGE_CONFLICT, RULE_ROOT_REQUIRE,
    ReasonData, Request, Rule,
};
use shirabe::filter_list::FilterListEntry;
use shirabe::package::{Link, PackageInterfaceHandle};
use shirabe::repository::{
    ArrayRepository, PackageRepository, RepositoryInterfaceHandle, RepositorySet,
};
use shirabe_php_shim::{PhpMixed, json_decode_assoc};
use shirabe_semver::constraint::{
    AnyConstraint, MatchAllConstraint, MultiConstraint, SimpleConstraint,
};

#[test]
fn test_get_missing_locked_package_reason_for_filter_list_removed_package() {
    let package = get_package("vendor/malware", "1.0.0");
    let entry = FilterListEntry::new(
        BString::from("vendor/malware"),
        MatchAllConstraint::new(None).into(),
        BString::from("malware"),
        Some(BString::from("https://example.org/malware/vendor-malware")),
        Some(BString::from("looks suspicious")),
        Some(BString::from("PKG-1")),
        Some(BString::from("aikido")),
    );
    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::from([(
            BString::from("vendor/malware"),
            IndexMap::from([(
                BString::from("1.0.0.0"),
                std::rc::Rc::new(PolicyRemovalReason::filter_list(
                    BString::from("vendor/malware"),
                    BString::from("1.0.0"),
                    vec![std::rc::Rc::new(entry)],
                )),
            )]),
        )]),
    );

    let (prefix, suffix) = Problem::get_missing_locked_package_reason(&pool, package);

    assert_eq!("- Package vendor/malware 1.0.0 (in the lock file) ", prefix);

    assert!(
        suffix.contains_str("flagged as malware reported by aikido"),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("https://example.org/malware/vendor-malware"),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("reason: looks suspicious"),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("\"policy.malware.ignore\""),
        "{suffix:?}"
    );
    assert!(
        suffix.contains_str("\"policy.malware.block\""),
        "{suffix:?}"
    );
}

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

fn constraint(operator: impl AsRef<[u8]>, version: impl Into<BString>) -> AnyConstraint {
    SimpleConstraint::new(operator, version.into(), None).into()
}

fn between(from: impl Into<BString>, before: impl Into<BString>) -> AnyConstraint {
    MultiConstraint::new(
        vec![constraint(">=", from), constraint("<", before)],
        true,
        None,
    )
    .into()
}

fn removed_versions<const N: usize>(
    package_name: impl Into<BString>,
    reasons: [(&'static BStr, PolicyRemovalReason); N],
) -> IndexMap<BString, IndexMap<BString, std::rc::Rc<PolicyRemovalReason>>> {
    IndexMap::from([(
        package_name.into(),
        reasons
            .into_iter()
            .map(|(version, reason)| (version.to_owned(), std::rc::Rc::new(reason)))
            .collect(),
    )])
}

fn repository_set(repository: RepositoryInterfaceHandle) -> RepositorySet {
    let mut repository_set = RepositorySet::new(
        "stable",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    repository_set.add_repository(repository).unwrap();
    repository_set
}

/// `implode('', Problem::getMissingPackageReason(...))` for `vendor/pkg`, which a repository provides
/// as `packages`.
fn missing_package_reason(
    packages: Vec<PackageInterfaceHandle>,
    mut pool: Pool,
    constraint: AnyConstraint,
) -> BString {
    let (prefix, suffix) = Problem::get_missing_package_reason(
        &repository_set(RepositoryInterfaceHandle::new(
            ArrayRepository::new(packages).unwrap(),
        )),
        &Request::new(None),
        &mut pool,
        false,
        BStr::new("vendor/pkg"),
        Some(&constraint),
    )
    .unwrap();
    BString::from([prefix, suffix].concat())
}

#[test]
fn test_get_missing_package_reason_for_cooldown_removed_package() {
    let package = get_package("vendor/pkg", "2.0.0");

    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::from([(
            BString::from("vendor/pkg"),
            IndexMap::from([(BString::from("2.0.0.0"), BString::from("2.0.0"))]),
        )]),
        IndexMap::new(),
        removed_versions(
            "vendor/pkg",
            [(
                BStr::new("2.0.0.0"),
                cooldown(
                    "2.0.0",
                    "2026-01-10T12:00:00+00:00",
                    "5 days",
                    "published-time",
                ),
            )],
        ),
    );

    let message = missing_package_reason(vec![package], pool, between("1.0.0.0", "3.0.0.0"));

    for expected in [
        "vendor/pkg[2.0.0]",
        "still in the cooldown period",
        "\"policy.cooldown\"",
        "available in 5 days",
        "\"policy.cooldown.ignore\"",
        "\"policy.cooldown.block\"",
    ] {
        assert!(message.contains_str(expected), "{message:?}");
    }
    // authoritative publication timestamp -> no fallback caveat
    assert!(
        !message.contains_str("package-supplied time field"),
        "{message:?}"
    );
}

#[test]
fn test_get_missing_package_reason_for_cooldown_removed_package_with_time_fallback() {
    let package = get_package("vendor/pkg", "2.0.0");

    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::from([(
            BString::from("vendor/pkg"),
            IndexMap::from([(BString::from("2.0.0.0"), BString::from("2.0.0"))]),
        )]),
        IndexMap::new(),
        removed_versions(
            "vendor/pkg",
            [(
                BStr::new("2.0.0.0"),
                cooldown("2.0.0", "2026-01-10T12:00:00+00:00", "5 days", "time"),
            )],
        ),
    );

    let message = missing_package_reason(vec![package], pool, between("1.0.0.0", "3.0.0.0"));

    assert!(
        message.contains_str("still in the cooldown period"),
        "{message:?}"
    );
    // fell back to the author-controlled `time` field -> caveat is shown
    assert!(
        message.contains_str("package-supplied time field"),
        "{message:?}"
    );
}

#[test]
fn test_get_missing_package_reason_points_at_cooldown_withheld_fix_next_to_advisories() {
    let vulnerable = get_package("vendor/pkg", "1.0.0");
    let fix = get_package("vendor/pkg", "1.0.1");
    let advisory = std::rc::Rc::new(AnySecurityAdvisory::Partial(PartialSecurityAdvisory::new(
        "vendor/pkg".into(),
        "PKSA-1234-abcd-1234".into(),
        constraint("<", "1.0.1.0"),
    )));

    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        removed_versions(
            "vendor/pkg",
            [
                (
                    BStr::new("1.0.0.0"),
                    PolicyRemovalReason::advisories(
                        "vendor/pkg".into(),
                        "1.0.0".into(),
                        vec![advisory],
                    ),
                ),
                (
                    BStr::new("1.0.1.0"),
                    cooldown(
                        "1.0.1",
                        "2026-01-10T12:00:00+00:00",
                        "5 days",
                        "published-time",
                    ),
                ),
            ],
        ),
    );

    let message =
        missing_package_reason(vec![vulnerable, fix], pool, between("1.0.0.0", "2.0.0.0"));

    // each version gets its own line with the policy that removed it, and the remedies follow once
    for expected in [
        "found vendor/pkg[1.0.0, 1.0.1] but these were not loaded, because:\n      - 1.0.0: affected by security advisories (\"",
        "PKSA-1234-abcd-1234",
        "\n      - 1.0.1: still in the cooldown period configured in \"policy.cooldown\" (available in 5 days)\n      Go to https://packagist.org/security-advisories/ to find advisory details. To ignore the advisories, add their IDs to the \"policy.advisories.ignore-id\" config or add the package to \"policy.advisories.ignore\". To exempt the package from the cooldown policy, add it to the \"policy.cooldown.ignore\" config, or run the command with --no-cooldown for a one-off bypass. To turn a policy off entirely, you can set \"policy.advisories.block\" or \"policy.cooldown.block\" to false.",
    ] {
        assert!(message.contains_str(expected), "{message:?}");
    }
}

#[test]
fn test_get_missing_package_reason_keeps_one_sentence_when_only_the_cooldown_withheld_versions() {
    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        removed_versions(
            "vendor/pkg",
            [
                (
                    BStr::new("1.0.1.0"),
                    cooldown(
                        "1.0.1",
                        "2026-01-10T12:00:00+00:00",
                        "1 day",
                        "published-time",
                    ),
                ),
                (
                    BStr::new("1.0.2.0"),
                    cooldown(
                        "1.0.2",
                        "2026-01-12T12:00:00+00:00",
                        "3 days",
                        "published-time",
                    ),
                ),
            ],
        ),
    );

    let message = missing_package_reason(
        vec![
            get_package("vendor/pkg", "1.0.1"),
            get_package("vendor/pkg", "1.0.2"),
        ],
        pool,
        constraint(">=", "1.0.0.0"),
    );

    // the sentence points at the version that becomes available soonest
    assert!(message.contains_str("found vendor/pkg[1.0.1, 1.0.2] but these were not loaded, because they are still in the cooldown period configured in \"policy.cooldown\" (available in 1 day)."), "{message:?}");
    assert!(!message.contains_str("\n      - "), "{message:?}");
}

#[test]
fn test_get_missing_package_reason_lists_filter_list_and_cooldown_removals_separately() {
    let flagged = get_package("vendor/pkg", "1.0.0");
    let withheld = get_package("vendor/pkg", "1.0.1");
    let entry = FilterListEntry::new(
        "vendor/pkg".into(),
        MatchAllConstraint::new(None).into(),
        "malware".into(),
        Some("https://example.org/malware/vendor-pkg".into()),
        Some("looks suspicious".into()),
        Some("PKG-1".into()),
        None,
    );

    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        removed_versions(
            "vendor/pkg",
            [
                (
                    BStr::new("1.0.0.0"),
                    PolicyRemovalReason::filter_list(
                        "vendor/pkg".into(),
                        "1.0.0".into(),
                        vec![std::rc::Rc::new(entry)],
                    ),
                ),
                (
                    BStr::new("1.0.1.0"),
                    cooldown("1.0.1", "2026-01-10T12:00:00+00:00", "5 days", "time"),
                ),
            ],
        ),
    );

    let message =
        missing_package_reason(vec![flagged, withheld], pool, between("1.0.0.0", "2.0.0.0"));

    for expected in [
        "found vendor/pkg[1.0.0, 1.0.1] but these were not loaded, because:\n      - 1.0.0: flagged as malware",
        "reason: looks suspicious",
        "\n      - 1.0.1: still in the cooldown period configured in \"policy.cooldown\" (available in 5 days, based on the package-supplied time field as the repository provides no published-time)\n      To ignore filters for this package, add the package to the \"policy.malware.ignore\" config. To exempt the package from the cooldown policy, add it to the \"policy.cooldown.ignore\" config, or run the command with --no-cooldown for a one-off bypass. To turn a policy off entirely, you can set \"policy.malware.block\" or \"policy.cooldown.block\" to false.",
    ] {
        assert!(message.contains_str(expected), "{message:?}");
    }
}

#[test]
fn test_conflict_alternative_links_complete_advisories() {
    let conflicter = get_package("acme/conflicter", "1.0.0");
    let lib = get_package("acme/lib", "1.0.1");
    let mut pool = Pool::new(
        vec![conflicter.clone(), lib.clone()],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        removed_versions(
            "acme/lib",
            [(
                BStr::new("1.0.0.0"),
                PolicyRemovalReason::advisories(
                    "acme/lib".into(),
                    "1.0.0".into(),
                    vec![std::rc::Rc::new(AnySecurityAdvisory::Partial(
                        PartialSecurityAdvisory::new(
                            "acme/lib".into(),
                            "test-advisory-1".into(),
                            constraint("<", "1.0.1.0"),
                        ),
                    ))],
                ),
            )],
        ),
    );

    let repository = json_decode_assoc(
        serde_json::to_vec(&serde_json::json!({
            "package": [{ "name": "acme/lib", "version": "1.0.0" }],
            "security-advisories": { "acme/lib": [{
                "advisoryId": "test-advisory-1",
                "packageName": "acme/lib",
                "title": "Security Advisory",
                "link": "https://example.org/advisories/1",
                "affectedVersions": "<1.0.1",
                "reportedAt": "2024-04-30 12:37:47",
                "sources": [{ "name": "Security Advisory", "remoteId": "test" }],
            }] },
        }))
        .unwrap(),
    )
    .unwrap();
    let PhpMixed::Array(repository) = repository else {
        unreachable!()
    };
    let repository_set = repository_set(RepositoryInterfaceHandle::new(PackageRepository::new(
        repository,
    )));

    let add_rule = |problem: &mut Problem, literals, reason, reason_data| {
        problem.add_rule(std::rc::Rc::new(std::cell::RefCell::new(Rule::Generic(
            GenericRule::new(literals, reason, reason_data),
        ))));
    };
    let mut problem = Problem::new();
    add_rule(
        &mut problem,
        vec![conflicter.get_id()],
        RULE_ROOT_REQUIRE,
        ReasonData::RootRequire {
            package_name: "acme/conflicter".into(),
            constraint: constraint("==", "1.0.0.0"),
        },
    );
    add_rule(
        &mut problem,
        vec![lib.get_id()],
        RULE_ROOT_REQUIRE,
        ReasonData::RootRequire {
            package_name: "acme/lib".into(),
            constraint: constraint(">=", "1.0.0.0"),
        },
    );
    let conflict = constraint(">=", "1.0.1.0");
    let pretty_conflict = conflict.get_pretty_string();
    add_rule(
        &mut problem,
        vec![-conflicter.get_id(), -lib.get_id()],
        RULE_PACKAGE_CONFLICT,
        ReasonData::Link(Link::new(
            "acme/conflicter".into(),
            "acme/lib".into(),
            conflict,
            Some(Link::TYPE_CONFLICT.to_owned()),
            Some(pretty_conflict),
        )),
    );

    let message = problem
        .get_pretty_string(
            &repository_set,
            &Request::new(None),
            &mut pool,
            false,
            &IndexMap::new(),
            &vec![],
        )
        .unwrap();

    // the pool only knew the advisory ID, the complete advisory provides the link
    assert!(message.contains_str("affected by security advisories (\"<href=https://example.org/advisories/1>test-advisory-1</>\")"), "{message:?}");
}
