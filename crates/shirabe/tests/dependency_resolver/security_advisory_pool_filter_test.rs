//! ref: composer/tests/Composer/Test/DependencyResolver/SecurityAdvisoryPoolFilterTest.php sha1:f0bc0a659bef6a9e0cf7a6e99e3a2823f6bbace1

// The filter parses each advisory's affectedVersions (e.g. ">=1.0.0,<1.1.0") into a
// constraint, which goes through the version parser's look-around regex that the regex
// crate cannot compile. The fixtures also build PackageRepository security-advisory data
// and run the Auditor.

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::advisory::Auditor;
use shirabe::dependency_resolver::{Pool, Request, SecurityAdvisoryPoolFilter};
use shirabe::downloader::TransportException;
use shirabe::io::{BufferIO, NullIO};
use shirabe::package::{
    BasePackageHandle, CompletePackageHandle, PackageHandle, PackageInterfaceHandle,
};
use shirabe::policy::list_policy_config::AUDIT_FAIL;
use shirabe::policy::{
    AbandonedPolicyConfig, AdvisoriesPolicyConfig, IgnoreIdRule, IgnorePackageRule,
    IgnoreUnreachable, MalwarePolicyConfig, PolicyConfig,
};
use shirabe::repository::{
    AdvisoryProviderInterface, FilterListProviderInterface, FindPackageConstraint,
    LoadPackagesResult, PackageRepository, ProviderInfo, RepositoryInterface,
    RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle, SearchResult, SecurityAdvisoryResult,
};
use shirabe_php_shim::{Catch as _, PhpMixed, ToPhpString, impl_php_class, uniqid};
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint, SimpleConstraint};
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
        IndexMap::new(),
        IgnoreUnreachable::default(),
    )
}

#[test]
fn test_filter_packages_by_advisories() {
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor,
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

    let constraint: AnyConstraint =
        SimpleConstraint::new("==", BString::from("1.0.0.0"), None).into();
    assert!(
        filtered_pool.is_security_removed_package_version(
            bstr::BStr::new("acme/package"),
            Some(&constraint)
        )
    );
    assert_eq!(
        filtered_pool
            .get_all_abandoned_removed_package_versions()
            .len(),
        0
    );

    let advisory_map = filtered_pool.get_all_security_removed_package_versions();
    assert!(advisory_map.contains_key(bstr::B("acme/package")));
    assert!(advisory_map[bstr::B("acme/package")].contains_key(bstr::B("1.0.0.0")));
    assert_eq!(
        vec![
            advisory1[B("advisoryId")].as_string().unwrap().to_owned(),
            advisory2[B("advisoryId")].as_string().unwrap().to_owned(),
        ],
        filtered_pool.get_security_advisory_identifiers_for_package_version(
            bstr::BStr::new("acme/package"),
            Some(&constraint)
        ),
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
        IndexMap::new(),
        IgnoreUnreachable::default(),
    );
    let filter =
        SecurityAdvisoryPoolFilter::new(Auditor, policy_config, std::rc::Rc::new(NullIO::new()));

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
        filtered_pool
            .get_all_abandoned_removed_package_versions()
            .len(),
        0
    );
    assert_eq!(
        filtered_pool
            .get_all_security_removed_package_versions()
            .len(),
        0
    );
}

#[test]
fn test_dont_filter_packages_with_block_insecure_disabled() {
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor,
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
        filtered_pool
            .get_all_abandoned_removed_package_versions()
            .len(),
        0
    );
    assert_eq!(
        filtered_pool
            .get_all_security_removed_package_versions()
            .len(),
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
    let filter =
        SecurityAdvisoryPoolFilter::new(Auditor, policy_config, std::rc::Rc::new(NullIO::new()));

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
        IndexMap::new(),
        IndexMap::new(),
    );
    let filtered_pool = filter.filter(pool, vec![], &Request::new(None)).unwrap();

    let packages = filtered_pool.get_packages();
    assert_eq!(packages.len(), 2);
    assert!(packages[0].ptr_eq(&expected_package));
    assert!(packages[1].ptr_eq(&ignore_abandoned_package));
    assert_eq!(
        filtered_pool
            .get_all_abandoned_removed_package_versions()
            .len(),
        1
    );
    assert_eq!(
        filtered_pool
            .get_all_security_removed_package_versions()
            .len(),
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
    let unreachable = RepositoryInterfaceHandle::new(UnreachableAdvisoryRepository {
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
        message: BString::from(
            "The \"https://example.org/security.json\" file could not be downloaded: HTTP/1.1 502 Bad Gateway",
        ),
        code: 502,
    });

    // ignore-unreachable defaults to ["update", "install"], so the transport error is swallowed.
    let io = std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap());
    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor,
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
    let unreachable = RepositoryInterfaceHandle::new(UnreachableAdvisoryRepository {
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
        message: BString::from("boom"),
        code: 500,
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
        IndexMap::new(),
        IgnoreUnreachable::none(),
    );

    let filter = SecurityAdvisoryPoolFilter::new(
        Auditor,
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
                IndexMap::new(),
                IndexMap::new(),
            ),
            vec![unreachable],
            &Request::new(None),
        )
        .unwrap_err();
    assert!(err.is_instanceof::<TransportException>(), "{err}");
}

/// The anonymous `PackageRepository` subclass of `testWarnsWhenUnreachableRepositoriesAreIgnored()`
/// and `testRethrowsTransportErrorWhenUnreachableIsNotIgnored()`, whose `getSecurityAdvisories()`
/// throws a `TransportException`.
#[derive(Debug)]
struct UnreachableAdvisoryRepository {
    inner: PackageRepository,
    message: BString,
    code: i64,
}

impl_php_class!(
    UnreachableAdvisoryRepository,
    r"Composer\Repository\PackageRepository@anonymous"
);

impl AdvisoryProviderInterface for UnreachableAdvisoryRepository {
    fn has_security_advisories(&self) -> anyhow::Result<bool> {
        self.inner.has_security_advisories()
    }

    fn get_security_advisories(
        &self,
        _package_constraint_map: IndexMap<BString, AnyConstraint>,
        _allow_partial_advisories: bool,
    ) -> anyhow::Result<SecurityAdvisoryResult> {
        Err(TransportException::new(self.message.clone(), self.code).into())
    }
}

impl RepositoryInterface for UnreachableAdvisoryRepository {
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
        Ok(BString::from("unreachable advisory repo"))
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
