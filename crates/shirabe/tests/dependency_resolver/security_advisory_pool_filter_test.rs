//! ref: composer/tests/Composer/Test/DependencyResolver/SecurityAdvisoryPoolFilterTest.php sha1:165d1f53be0978adc6921ba22a4da15fadb30c9f

// The filter parses each advisory's affectedVersions (e.g. ">=1.0.0,<1.1.0") into a
// constraint, which goes through the version parser's look-around regex that the regex
// crate cannot compile. The fixtures also build PackageRepository security-advisory data
// and run the Auditor.

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::advisory::{AnySecurityAdvisory, Auditor, PartialSecurityAdvisory};
use shirabe::dependency_resolver::{
    PolicyRemovalReason, Pool, Request, SecurityAdvisoryPoolFilter,
};
use shirabe::downloader::TransportException;
use shirabe::io::{BufferIO, NullIO};
use shirabe::package::version::VersionParser;
use shirabe::package::{
    BasePackageHandle, CompleteAliasPackageHandle, CompletePackageHandle, PackageHandle,
    PackageInterfaceHandle,
};
use shirabe::policy::list_policy_config::AUDIT_FAIL;
use shirabe::policy::{
    AbandonedPolicyConfig, AdvisoriesPolicyConfig, CooldownPolicyConfig, IgnoreIdRule,
    IgnorePackageRule, IgnoreSeverityRule, IgnoreUnreachable, MalwarePolicyConfig, PolicyConfig,
};
use shirabe::repository::{
    AdvisoryProviderInterface, FilterListProviderInterface, FindPackageConstraint,
    LoadPackagesResult, PackageRepository, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle, SearchResult, SecurityAdvisoryResult,
};
use shirabe_php_shim::{Catch as _, PhpMixed, ToPhpString, bformat, impl_php_class, uniqid};
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint};
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

fn policy_config(
    advisories_block: bool,
    abandoned_block: bool,
    advisories_ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
    abandoned_ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
) -> PolicyConfig {
    PolicyConfig::new(
        true,
        AdvisoriesPolicyConfig::new(
            advisories_block,
            AUDIT_FAIL.to_owned(),
            advisories_ignore,
            IndexMap::new(),
            IndexMap::new(),
        ),
        MalwarePolicyConfig::disabled(),
        AbandonedPolicyConfig::new(abandoned_block, AUDIT_FAIL.to_owned(), abandoned_ignore),
        CooldownPolicyConfig::disabled(),
        IndexMap::new(),
        IgnoreUnreachable::default(),
    )
}

#[test]
fn test_filter_packages_by_advisories() {
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config(true, true, IndexMap::new(), IndexMap::new()),
        std::rc::Rc::new(NullIO::new()),
    );

    let advisory1 = generate_security_advisory(
        BStr::new("acme/package"),
        Some(BStr::new("CVE-1999-1000")),
        BStr::new(">=1.0.0,<1.1.0"),
    );
    let advisory2 = generate_security_advisory(
        BStr::new("acme/package"),
        Some(BStr::new("CVE-1999-1001")),
        BStr::new(">=1.0.0,<1.1.0"),
    );
    let mut security_advisories: IndexMap<BString, PhpMixed> = IndexMap::new();
    security_advisories.insert(
        "acme/package".into(),
        PhpMixed::List(vec![
            PhpMixed::Array(advisory1.clone()),
            PhpMixed::Array(advisory2.clone()),
        ]),
    );
    let mut config: IndexMap<BString, PhpMixed> = IndexMap::new();
    config.insert("package".into(), PhpMixed::List(vec![]));
    config.insert(
        "security-advisories".into(),
        PhpMixed::Array(security_advisories),
    );
    let repository = RepositoryInterfaceHandle::new(PackageRepository::new(config));

    let package: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    )
    .into();
    let expected_package1: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("2.0.0.0"),
        BString::from("2.0"),
    )
    .into();
    let expected_package2: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/other"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    )
    .into();

    let pool = Pool::new(
        vec![
            package,
            expected_package1.clone(),
            expected_package2.clone(),
        ],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let filtered_pool = filter
        .filter(pool, vec![repository], &Request::new(None))
        .unwrap();

    let packages = filtered_pool.get_packages();
    assert_eq!(packages.len(), 2);
    assert!(packages[0].ptr_eq(&expected_package1));
    assert!(packages[1].ptr_eq(&expected_package2));

    assert_eq!(
        Some(PolicyRemovalReason::ADVISORIES),
        get_removal_type(&filtered_pool, "acme/package", "1.0.0.0")
    );
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ABANDONED).len(),
        0
    );

    let reason = filtered_pool
        .get_policy_removal_reason(BStr::new("acme/package"), BStr::new("1.0.0.0"))
        .unwrap();
    assert_eq!(
        vec![
            advisory1[B("advisoryId")].as_string().unwrap().to_owned(),
            advisory2[B("advisoryId")].as_string().unwrap().to_owned(),
        ],
        reason
            .get_advisories()
            .iter()
            .map(|advisory| advisory.advisory_id().to_owned())
            .collect::<Vec<_>>(),
    );
}

#[test]
fn test_dont_filter_packages_by_ignored_advisories() {
    let policy_config = PolicyConfig::new(
        true,
        AdvisoriesPolicyConfig::new(
            true,
            AUDIT_FAIL.to_owned(),
            IndexMap::new(),
            IndexMap::from([(
                BString::from("CVE-2024-1234"),
                IgnoreIdRule::new(BString::from("CVE-2024-1234"), None, true, true),
            )]),
            IndexMap::new(),
        ),
        MalwarePolicyConfig::disabled(),
        AbandonedPolicyConfig::new(true, AUDIT_FAIL.to_owned(), IndexMap::new()),
        CooldownPolicyConfig::disabled(),
        IndexMap::new(),
        IgnoreUnreachable::default(),
    );
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config,
        std::rc::Rc::new(NullIO::new()),
    );

    let mut security_advisories: IndexMap<BString, PhpMixed> = IndexMap::new();
    security_advisories.insert(
        "acme/package".into(),
        PhpMixed::List(vec![PhpMixed::Array(generate_security_advisory(
            BStr::new("acme/package"),
            Some(BStr::new("CVE-2024-1234")),
            BStr::new(">=1.0.0,<1.1.0"),
        ))]),
    );
    let mut config: IndexMap<BString, PhpMixed> = IndexMap::new();
    config.insert("package".into(), PhpMixed::List(vec![]));
    config.insert(
        "security-advisories".into(),
        PhpMixed::Array(security_advisories),
    );
    let repository = RepositoryInterfaceHandle::new(PackageRepository::new(config));

    let expected_package1: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    )
    .into();
    let expected_package2: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.1.0.0"),
        BString::from("1.1"),
    )
    .into();

    let pool = Pool::new(
        vec![expected_package1.clone(), expected_package2.clone()],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let filtered_pool = filter
        .filter(pool, vec![repository], &Request::new(None))
        .unwrap();

    let packages = filtered_pool.get_packages();
    assert_eq!(packages.len(), 2);
    assert!(packages[0].ptr_eq(&expected_package1));
    assert!(packages[1].ptr_eq(&expected_package2));
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ABANDONED).len(),
        0
    );
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ADVISORIES).len(),
        0
    );
}

#[test]
fn test_dont_filter_packages_by_ignored_severity_with_partial_advisories() {
    let policy_config = PolicyConfig::new(
        true,
        AdvisoriesPolicyConfig::new(
            true,
            AUDIT_FAIL.to_owned(),
            IndexMap::new(),
            IndexMap::new(),
            IndexMap::from([(
                BString::from("high"),
                IgnoreSeverityRule::new(BString::from("high"), None, true, true),
            )]),
        ),
        MalwarePolicyConfig::disabled(),
        AbandonedPolicyConfig::new(true, AUDIT_FAIL.to_owned(), IndexMap::new()),
        CooldownPolicyConfig::disabled(),
        IndexMap::new(),
        IgnoreUnreachable::default(),
    );
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config,
        std::rc::Rc::new(NullIO::new()),
    );

    let mut security_advisories: IndexMap<BString, PhpMixed> = IndexMap::new();
    security_advisories.insert(
        "acme/package".into(),
        PhpMixed::List(vec![PhpMixed::Array(generate_security_advisory(
            BStr::new("acme/package"),
            Some(BStr::new("CVE-2024-1234")),
            BStr::new(">=1.0.0,<1.1.0"),
        ))]),
    );
    let mut config: IndexMap<BString, PhpMixed> = IndexMap::new();
    config.insert("package".into(), PhpMixed::List(vec![]));
    config.insert(
        "security-advisories".into(),
        PhpMixed::Array(security_advisories),
    );
    let repository = RepositoryInterfaceHandle::new(AdvisoryRepository {
        inner: PackageRepository::new(config),
        on_get: AdvisoryBehavior::Partial,
    });

    let expected_package1: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    )
    .into();
    let expected_package2: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.1.0.0"),
        BString::from("1.1"),
    )
    .into();

    let pool = Pool::new(
        vec![expected_package1.clone(), expected_package2.clone()],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let filtered_pool = filter
        .filter(pool, vec![repository], &Request::new(None))
        .unwrap();

    let packages = filtered_pool.get_packages();
    assert_eq!(packages.len(), 2);
    assert!(packages[0].ptr_eq(&expected_package1));
    assert!(packages[1].ptr_eq(&expected_package2));
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ADVISORIES).len(),
        0
    );
}

#[test]
fn test_dont_filter_packages_with_block_insecure_disabled() {
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config(false, true, IndexMap::new(), IndexMap::new()),
        std::rc::Rc::new(NullIO::new()),
    );

    let mut security_advisories: IndexMap<BString, PhpMixed> = IndexMap::new();
    security_advisories.insert(
        "acme/package".into(),
        PhpMixed::List(vec![PhpMixed::Array(generate_security_advisory(
            BStr::new("acme/package"),
            Some(BStr::new("CVE-2024-1234")),
            BStr::new(">=1.0.0,<1.1.0"),
        ))]),
    );
    let mut config: IndexMap<BString, PhpMixed> = IndexMap::new();
    config.insert("package".into(), PhpMixed::List(vec![]));
    config.insert(
        "security-advisories".into(),
        PhpMixed::Array(security_advisories),
    );
    let repository = RepositoryInterfaceHandle::new(PackageRepository::new(config));

    let expected_package1: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    )
    .into();
    let expected_package2: PackageInterfaceHandle = PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.1.0.0"),
        BString::from("1.1"),
    )
    .into();

    let pool = Pool::new(
        vec![expected_package1.clone(), expected_package2.clone()],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let filtered_pool = filter
        .filter(pool, vec![repository], &Request::new(None))
        .unwrap();

    let packages = filtered_pool.get_packages();
    assert_eq!(packages.len(), 2);
    assert!(packages[0].ptr_eq(&expected_package1));
    assert!(packages[1].ptr_eq(&expected_package2));
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ABANDONED).len(),
        0
    );
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ADVISORIES).len(),
        0
    );
}

#[test]
fn test_dont_filter_packages_with_abandoned_package() {
    let package_name_ignore_abandoned = "acme/ignore-abandoned";
    let policy_config = policy_config(
        true,
        true,
        IndexMap::new(),
        IndexMap::from([(
            BString::from(package_name_ignore_abandoned),
            vec![IgnorePackageRule::new(
                BString::from(package_name_ignore_abandoned),
                MatchAllConstraint::new(None).into(),
                None,
                true,
                true,
            )],
        )]),
    );
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config,
        std::rc::Rc::new(NullIO::new()),
    );

    let abandoned_package = CompletePackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    );
    abandoned_package.set_abandoned(PhpMixed::Bool(true));
    let ignore_abandoned_package = CompletePackageHandle::new(
        package_name_ignore_abandoned.to_php_string(),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    );
    ignore_abandoned_package.set_abandoned(PhpMixed::Bool(true));
    let expected_package = PackageHandle::new(
        BString::from("acme/other"),
        BString::from("1.1.0.0"),
        BString::from("1.1"),
    );

    let expected_package: PackageInterfaceHandle = expected_package.into();
    let abandoned_package: PackageInterfaceHandle = abandoned_package.into();
    let ignore_abandoned_package: PackageInterfaceHandle = ignore_abandoned_package.into();

    let pool = Pool::new(
        vec![
            expected_package.clone(),
            abandoned_package,
            ignore_abandoned_package.clone(),
        ],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let filtered_pool = filter.filter(pool, vec![], &Request::new(None)).unwrap();

    let packages = filtered_pool.get_packages();
    assert_eq!(packages.len(), 2);
    assert!(packages[0].ptr_eq(&expected_package));
    assert!(packages[1].ptr_eq(&ignore_abandoned_package));
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ABANDONED).len(),
        1
    );
    assert_eq!(
        get_removals(&filtered_pool, PolicyRemovalReason::ADVISORIES).len(),
        0
    );
}

#[test]
fn test_warns_when_unreachable_repositories_are_ignored() {
    let mut advisory: IndexMap<BString, PhpMixed> = IndexMap::new();
    advisory.insert("advisoryId".into(), PhpMixed::string(B("PKSA-test")));
    advisory.insert("packageName".into(), PhpMixed::string(B("acme/package")));
    advisory.insert("remoteId".into(), PhpMixed::string(B("r")));
    advisory.insert("title".into(), PhpMixed::string(B("Security Advisory")));
    advisory.insert("link".into(), PhpMixed::Null);
    advisory.insert("cve".into(), PhpMixed::string(B("CVE-2024-9999")));
    advisory.insert(
        "affectedVersions".into(),
        PhpMixed::string(B(">=1.0.0,<2.0.0")),
    );
    advisory.insert("source".into(), PhpMixed::string(B("Tests")));
    advisory.insert(
        "reportedAt".into(),
        PhpMixed::string(B("2024-04-31 12:37:47")),
    );
    advisory.insert(
        "composerRepository".into(),
        PhpMixed::string(B("Unreachable Repo")),
    );
    advisory.insert("severity".into(), PhpMixed::string(B("high")));
    advisory.insert(
        "sources".into(),
        PhpMixed::List(vec![PhpMixed::Array(IndexMap::from([
            (BString::from("name"), PhpMixed::string(B("Test"))),
            (BString::from("remoteId"), PhpMixed::string(B("r"))),
        ]))]),
    );
    let unreachable = RepositoryInterfaceHandle::new(AdvisoryRepository {
        inner: PackageRepository::new(IndexMap::from([
            (BString::from("package"), PhpMixed::List(vec![])),
            (
                BString::from("security-advisories"),
                PhpMixed::Array(IndexMap::from([(
                    BString::from("acme/package"),
                    PhpMixed::List(vec![PhpMixed::Array(advisory)]),
                )])),
            ),
        ])),
        on_get: AdvisoryBehavior::Unreachable {
            message: BString::from(
                "The \"https://example.org/security.json\" file could not be downloaded: HTTP/1.1 502 Bad Gateway",
            ),
            code: 502,
        },
    });

    // ignore-unreachable defaults to ["update", "install"], so the transport error is swallowed.
    let io = std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap());
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config(true, true, IndexMap::new(), IndexMap::new()),
        io.clone(),
    );
    filter
        .filter(
            Pool::new(
                vec![
                    PackageHandle::new(
                        BString::from("acme/package"),
                        BString::from("1.0.0.0"),
                        BString::from("1.0"),
                    )
                    .into(),
                ],
                vec![],
                IndexMap::new(),
                IndexMap::new(),
                IndexMap::new(),
            ),
            vec![unreachable],
            &Request::new(None),
        )
        .unwrap();

    let output = io.get_output();
    assert!(
        output.contains_str("Security advisory data could not be fetched from some repositories"),
        "{output:?}"
    );
    assert!(
        output.contains_str("HTTP/1.1 502 Bad Gateway"),
        "{output:?}"
    );
}

#[test]
fn test_rethrows_transport_error_when_unreachable_is_not_ignored() {
    let unreachable = RepositoryInterfaceHandle::new(AdvisoryRepository {
        inner: PackageRepository::new(IndexMap::from([
            (BString::from("package"), PhpMixed::List(vec![])),
            (
                BString::from("security-advisories"),
                PhpMixed::Array(IndexMap::from([(
                    BString::from("acme/package"),
                    PhpMixed::List(vec![]),
                )])),
            ),
        ])),
        on_get: AdvisoryBehavior::Unreachable {
            message: BString::from("boom"),
            code: 500,
        },
    });

    let policy_config = PolicyConfig::new(
        true,
        AdvisoriesPolicyConfig::new(
            true,
            AUDIT_FAIL.to_owned(),
            IndexMap::new(),
            IndexMap::new(),
            IndexMap::new(),
        ),
        MalwarePolicyConfig::disabled(),
        AbandonedPolicyConfig::new(true, AUDIT_FAIL.to_owned(), IndexMap::new()),
        CooldownPolicyConfig::disabled(),
        IndexMap::new(),
        IgnoreUnreachable::none(),
    );

    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config,
        std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap()),
    );

    let err = filter
        .filter(
            Pool::new(
                vec![
                    PackageHandle::new(
                        BString::from("acme/package"),
                        BString::from("1.0.0.0"),
                        BString::from("1.0"),
                    )
                    .into(),
                ],
                vec![],
                IndexMap::new(),
                IndexMap::new(),
                IndexMap::new(),
            ),
            vec![unreachable],
            &Request::new(None),
        )
        .unwrap_err();
    assert!(err.is_instanceof::<TransportException>(), "{err}");
}

/// `new PackageRepository(['package' => [], 'security-advisories' => [$name => [$advisory], ...]])`
fn advisory_repository(
    advisories: impl IntoIterator<Item = (&'static BStr, IndexMap<BString, PhpMixed>)>,
) -> PackageRepository {
    PackageRepository::new(IndexMap::from([
        (BString::from("package"), PhpMixed::List(vec![])),
        (
            BString::from("security-advisories"),
            PhpMixed::Array(
                advisories
                    .into_iter()
                    .map(|(name, advisory)| {
                        (
                            name.to_owned(),
                            PhpMixed::List(vec![PhpMixed::Array(advisory)]),
                        )
                    })
                    .collect(),
            ),
        ),
    ]))
}

fn cve_advisory(
    package_name: &'static BStr,
    cve: &'static BStr,
    affected_versions: &'static BStr,
) -> (&'static BStr, IndexMap<BString, PhpMixed>) {
    (
        package_name,
        generate_security_advisory(package_name, Some(cve), affected_versions),
    )
}

fn package(
    name: impl Into<BString>,
    version: impl Into<BString>,
    pretty_version: impl Into<BString>,
) -> PackageInterfaceHandle {
    PackageHandle::new(name.into(), version.into(), pretty_version.into()).into()
}

fn complete_package(
    name: impl Into<BString>,
    version: impl Into<BString>,
    pretty_version: impl Into<BString>,
) -> CompletePackageHandle {
    CompletePackageHandle::new(name.into(), version.into(), pretty_version.into())
}

fn complete_alias(
    alias_of: &CompletePackageHandle,
    version: impl Into<BString>,
    pretty_version: impl Into<BString>,
    root_package_alias: bool,
) -> PackageInterfaceHandle {
    let alias =
        CompleteAliasPackageHandle::new(alias_of.clone(), version.into(), pretty_version.into())
            .unwrap();
    let alias: PackageInterfaceHandle = alias.into();
    if root_package_alias {
        alias.as_alias().unwrap().set_root_package_alias(true);
    }
    alias
}

fn filter_pool(packages: &[&PackageInterfaceHandle], repository: PackageRepository) -> Pool {
    SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config(true, true, IndexMap::new(), IndexMap::new()),
        std::rc::Rc::new(NullIO::new()),
    )
    .filter(
        Pool::new(
            packages.iter().map(|package| (*package).clone()).collect(),
            vec![],
            IndexMap::new(),
            IndexMap::new(),
            IndexMap::new(),
        ),
        vec![RepositoryInterfaceHandle::new(repository)],
        &Request::new(None),
    )
    .unwrap()
}

fn assert_same_packages(expected: &[&PackageInterfaceHandle], pool: &Pool) {
    let actual = pool.get_packages();
    assert_eq!(expected.len(), actual.len());
    for (expected, actual) in expected.iter().zip(actual) {
        assert!(expected.ptr_eq(actual));
    }
}

#[test]
fn test_does_not_load_advisories_for_dev_packages() {
    let requested_names = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let repository = RepositoryInterfaceHandle::new(AdvisoryRepository {
        inner: advisory_repository([cve_advisory(
            BStr::new("acme/package"),
            BStr::new("CVE-2024-1234"),
            BStr::new(">=2.0.0"),
        )]),
        on_get: AdvisoryBehavior::Record(requested_names.clone()),
    });

    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor::new(None),
        policy_config(true, true, IndexMap::new(), IndexMap::new()),
        std::rc::Rc::new(NullIO::new()),
    );
    filter
        .filter(
            Pool::new(
                vec![
                    package("acme/package", "1.0.0.0", "1.0"),
                    package("acme/path-package", "dev-main", "dev-main"),
                    package(
                        "acme/branch-package",
                        "3.3.9999999.9999999-dev",
                        "3.3.x-dev",
                    ),
                ],
                vec![],
                IndexMap::new(),
                IndexMap::new(),
                IndexMap::new(),
            ),
            vec![repository],
            &Request::new(None),
        )
        .unwrap();

    assert_eq!(
        vec![
            BString::from("acme/package"),
            BString::from("acme/branch-package")
        ],
        *requested_names.borrow()
    );
}

#[test]
fn test_filter_numeric_dev_branch_by_advisories() {
    let filtered_pool = filter_pool(
        &[
            &package("acme/package", "3.3.9999999.9999999-dev", "3.3.x-dev"),
            &package("acme/package", "3.6.9999999.9999999-dev", "3.6.x-dev"),
        ],
        advisory_repository([cve_advisory(
            BStr::new("acme/package"),
            BStr::new("CVE-2024-1234"),
            BStr::new("<3.5"),
        )]),
    );

    assert_eq!(1, filtered_pool.get_packages().len());
    assert_eq!(
        "3.6.x-dev",
        filtered_pool.get_packages()[0].get_pretty_version()
    );
    assert_eq!(
        Some(PolicyRemovalReason::ADVISORIES),
        get_removal_type(&filtered_pool, "acme/package", "3.3.9999999.9999999-dev")
    );
}

#[test]
fn test_filter_branch_alias_of_dev_package_by_advisories() {
    let repository = advisory_repository([cve_advisory(
        BStr::new("acme/package"),
        BStr::new("CVE-2024-1234"),
        BStr::new("<3.5"),
    )]);

    let dev_package = complete_package("acme/package", "dev-main", "dev-main");
    let branch_alias = complete_alias(&dev_package, "3.3.9999999.9999999-dev", "3.3.x-dev", false);
    // requiring the branch explicitly opts out of advisories, even if the root alias version itself would match
    let root_alias = complete_alias(&dev_package, "3.3.0.0", "3.3.0", true);
    let dev_package = dev_package.into();

    let filtered_pool = filter_pool(&[&dev_package, &branch_alias, &root_alias], repository);

    assert_same_packages(&[&dev_package, &root_alias], &filtered_pool);
    assert_eq!(
        Some(PolicyRemovalReason::ADVISORIES),
        get_removal_type(&filtered_pool, "acme/package", "3.3.9999999.9999999-dev")
    );
}

#[test]
fn test_default_branch_alias_is_not_filtered_by_advisories() {
    let repository = advisory_repository([cve_advisory(
        BStr::new("acme/package"),
        BStr::new("CVE-2024-1234"),
        BStr::new(">=2.0"),
    )]);

    let dev_package = complete_package("acme/package", "dev-main", "dev-main");
    let default_branch_alias: PackageInterfaceHandle = CompleteAliasPackageHandle::new(
        dev_package.clone(),
        VersionParser::DEFAULT_BRANCH_ALIAS.into(),
        VersionParser::DEFAULT_BRANCH_ALIAS.into(),
    )
    .unwrap()
    .into();
    let dev_package = dev_package.into();

    let filtered_pool = filter_pool(&[&dev_package, &default_branch_alias], repository);

    assert_same_packages(&[&dev_package, &default_branch_alias], &filtered_pool);
}

#[test]
fn test_root_alias_of_dev_package_is_not_filtered_by_alias_version() {
    let repository = advisory_repository([cve_advisory(
        BStr::new("acme/package"),
        BStr::new("CVE-2024-1234"),
        BStr::new("*"),
    )]);

    let dev_package = complete_package("acme/package", "dev-main", "dev-main");
    let alias_package = complete_alias(&dev_package, "1.0.0.0", "1.0.0", true);
    let dev_package = dev_package.into();

    let filtered_pool = filter_pool(&[&dev_package, &alias_package], repository);

    assert_same_packages(&[&dev_package, &alias_package], &filtered_pool);
}

#[test]
fn test_filter_root_alias_by_aliased_package_version() {
    let repository = advisory_repository([
        cve_advisory(
            BStr::new("acme/package"),
            BStr::new("CVE-2024-1234"),
            BStr::new("<3.5"),
        ),
        cve_advisory(
            BStr::new("acme/other"),
            BStr::new("CVE-2024-1235"),
            BStr::new("<3.5"),
        ),
    ]);

    // vulnerable code aliased to a safe version is still filtered
    let vulnerable = complete_package("acme/package", "3.3.9999999.9999999-dev", "3.3.x-dev");
    let vulnerable_alias = complete_alias(&vulnerable, "3.9.0.0", "3.9.0", true);

    // safe code aliased to a vulnerable version is kept
    let safe = complete_package("acme/other", "3.6.9999999.9999999-dev", "3.6.x-dev");
    let safe_alias = complete_alias(&safe, "3.0.0.0", "3.0.0", true);
    let safe = safe.into();

    let filtered_pool = filter_pool(
        &[&vulnerable.into(), &vulnerable_alias, &safe, &safe_alias],
        repository,
    );

    assert_same_packages(&[&safe, &safe_alias], &filtered_pool);
}

fn get_removal_type(
    pool: &Pool,
    package_name: impl AsRef<[u8]>,
    version: impl AsRef<[u8]>,
) -> Option<&'static BStr> {
    pool.get_policy_removal_reason(BStr::new(&package_name), BStr::new(&version))
        .map(|reason| reason.get_type())
}

/// Returns "name version" of every version the given policy removed
fn get_removals(pool: &Pool, r#type: &BStr) -> Vec<BString> {
    let mut removals = vec![];
    for (package_name, versions) in pool.get_all_policy_removed_versions() {
        for (version, reason) in versions {
            if reason.get_type() == r#type {
                removals.push(bformat!("{package_name} {version}"));
            }
        }
    }

    removals
}

/// The anonymous `PackageRepository` subclasses of this test, which override
/// `getSecurityAdvisories()`.
#[derive(Debug)]
struct AdvisoryRepository {
    inner: PackageRepository,
    on_get: AdvisoryBehavior,
}

#[derive(Debug)]
enum AdvisoryBehavior {
    /// Throws a `TransportException`
    Unreachable { message: BString, code: i64 },
    /// Remembers the requested names
    Record(std::rc::Rc<std::cell::RefCell<Vec<BString>>>),
    /// Turns the advisories into partial ones when those are allowed
    Partial,
}

impl_php_class!(
    AdvisoryRepository,
    r"Composer\Repository\PackageRepository@anonymous"
);

impl AdvisoryProviderInterface for AdvisoryRepository {
    fn has_security_advisories(&self) -> anyhow::Result<bool> {
        self.inner.has_security_advisories()
    }

    fn get_security_advisories(
        &self,
        package_constraint_map: IndexMap<BString, AnyConstraint>,
        allow_partial_advisories: bool,
    ) -> anyhow::Result<SecurityAdvisoryResult> {
        match &self.on_get {
            AdvisoryBehavior::Unreachable { message, code } => {
                Err(TransportException::new(message.clone(), *code).into())
            }
            AdvisoryBehavior::Record(requested_names) => {
                requested_names
                    .borrow_mut()
                    .extend(package_constraint_map.keys().cloned());

                self.inner
                    .get_security_advisories(package_constraint_map, allow_partial_advisories)
            }
            AdvisoryBehavior::Partial => {
                let mut result = self
                    .inner
                    .get_security_advisories(package_constraint_map, allow_partial_advisories)?;
                if allow_partial_advisories {
                    for advisory in result.advisories.values_mut().flatten() {
                        *advisory = std::rc::Rc::new(AnySecurityAdvisory::Partial(
                            PartialSecurityAdvisory::new(
                                advisory.package_name().to_owned(),
                                advisory.advisory_id().to_owned(),
                                advisory.affected_versions().clone(),
                            ),
                        ));
                    }
                }

                Ok(result)
            }
        }
    }
}

impl RepositoryInterface for AdvisoryRepository {
    fn count(&self) -> anyhow::Result<usize> {
        RepositoryInterface::count(&self.inner)
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        RepositoryInterface::has_package(&self.inner, package)
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        RepositoryInterface::find_package(&self.inner, name, constraint)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        RepositoryInterface::find_packages(&self.inner, name, constraint)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        RepositoryInterface::get_packages(&self.inner)
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        RepositoryInterface::load_packages(
            &self.inner,
            package_name_map,
            acceptable_stabilities,
            stability_flags,
            already_loaded,
        )
    }

    fn search(
        &self,
        query: BString,
        mode: i64,
        r#type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        RepositoryInterface::search(&self.inner, query, mode, r#type)
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        RepositoryInterface::get_providers(&self.inner, package_name)
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        match &self.on_get {
            AdvisoryBehavior::Unreachable { .. } => Ok(BString::from("unreachable advisory repo")),
            AdvisoryBehavior::Record(_) | AdvisoryBehavior::Partial => self.inner.get_repo_name(),
        }
    }

    fn as_advisory_provider(&self) -> Option<&dyn AdvisoryProviderInterface> {
        Some(self)
    }

    fn as_filter_list_provider(&self) -> Option<&dyn FilterListProviderInterface> {
        Some(&self.inner)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        RepositoryInterface::set_self_handle(&self.inner, weak);
    }
}

fn generate_security_advisory(
    package_name: &BStr,
    cve: Option<&BStr>,
    affected_versions: &BStr,
) -> IndexMap<BString, PhpMixed> {
    let mut source: IndexMap<BString, PhpMixed> = IndexMap::new();
    source.insert(
        "name".into(),
        PhpMixed::string(BString::from("Security Advisory")),
    );
    source.insert("remoteId".into(), PhpMixed::string(BString::from("test")));

    let mut advisory: IndexMap<BString, PhpMixed> = IndexMap::new();
    advisory.insert("advisoryId".into(), PhpMixed::string(uniqid("PKSA-")));
    advisory.insert(
        "packageName".into(),
        PhpMixed::string(package_name.to_php_string()),
    );
    advisory.insert("remoteId".into(), PhpMixed::string(BString::from("test")));
    advisory.insert(
        "title".into(),
        PhpMixed::string(BString::from("Security Advisory")),
    );
    advisory.insert("link".into(), PhpMixed::Null);
    advisory.insert(
        "cve".into(),
        match cve {
            Some(cve) => PhpMixed::string(cve.to_php_string()),
            None => PhpMixed::Null,
        },
    );
    advisory.insert(
        "affectedVersions".into(),
        PhpMixed::string(affected_versions.to_php_string()),
    );
    advisory.insert("source".into(), PhpMixed::string(BString::from("Tests")));
    advisory.insert(
        "reportedAt".into(),
        PhpMixed::string(BString::from("2024-04-31 12:37:47")),
    );
    advisory.insert(
        "composerRepository".into(),
        PhpMixed::string(BString::from("Package Repository")),
    );
    advisory.insert("severity".into(), PhpMixed::string(BString::from("high")));
    advisory.insert(
        "sources".into(),
        PhpMixed::List(vec![PhpMixed::Array(source)]),
    );
    advisory
}
