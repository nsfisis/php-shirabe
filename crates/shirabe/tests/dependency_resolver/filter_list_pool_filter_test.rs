//! ref: composer/tests/Composer/Test/DependencyResolver/FilterListPoolFilterTest.php sha1:80201c3c3745642f9356b1ce4beafe22b34a75c7

use crate::http_downloader_mock::{expect, get_http_downloader_mock};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::dependency_resolver::{FilterListPoolFilter, PolicyRemovalReason, Pool, Request};
use shirabe::downloader::TransportException;
use shirabe::filter_list::{FilterListAuditor, FilterListEntry};
use shirabe::io::{BufferIO, NullIO};
use shirabe::package::{BasePackageHandle, PackageHandle, PackageInterfaceHandle};
use shirabe::policy::PolicyConfig;
use shirabe::policy::list_policy_config::{BLOCK_SCOPE_INSTALL, BLOCK_SCOPE_UPDATE};
use shirabe::repository::{
    AdvisoryProviderInterface, FilterListProviderInterface, FindPackageConstraint,
    LoadPackagesResult, LockArrayRepository, LockArrayRepositoryHandle, PackageRepository,
    ProviderInfo, RepositoryInterface, RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle,
    SearchResult,
};
use shirabe::util::{HttpDownloaderMockExpectation, HttpDownloaderMockHandler};
use shirabe_php_shim::{Catch as _, PhpMixed, bformat, impl_php_class, json_encode};
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

fn arr(pairs: Vec<(&[u8], PhpMixed)>) -> PhpMixed {
    PhpMixed::Array(
        pairs
            .into_iter()
            .map(|(k, v)| (BString::from(k), v))
            .collect(),
    )
}

fn s(v: &[u8]) -> PhpMixed {
    PhpMixed::string(v)
}

/// `$config = new Config(); $config->merge(['config' => ['policy' => $policy]]); PolicyConfig::fromConfig($config)`
fn policy_config(policy: PhpMixed) -> PolicyConfig {
    let config = Config::new(true, None);
    config.merge(
        &IndexMap::from([(BString::from("config"), arr(vec![(B("policy"), policy)]))]),
        Config::SOURCE_UNKNOWN,
    );
    PolicyConfig::from_config(&config).unwrap()
}

fn package(
    name: impl AsRef<[u8]>,
    version: impl AsRef<[u8]>,
    pretty_version: impl AsRef<[u8]>,
) -> PackageInterfaceHandle {
    PackageHandle::new(
        BString::from(name.as_ref()),
        BString::from(version.as_ref()),
        BString::from(pretty_version.as_ref()),
    )
    .into()
}

fn pool(packages: Vec<BasePackageHandle>) -> Pool {
    Pool::new(
        packages,
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    )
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

/// `assertSame($expected, $pool->getPackages())`: same objects in the same order.
fn assert_same_packages(expected: &[&BasePackageHandle], actual: &[BasePackageHandle]) {
    assert_eq!(expected.len(), actual.len());
    for (expected, actual) in expected.iter().zip(actual) {
        assert!(expected.ptr_eq(actual));
    }
}

#[test]
fn test_filter_packages() {
    let (http_downloader_mock, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let policy_config = policy_config(arr(vec![(B("test-list"), PhpMixed::Bool(true))]));

    let repository = generate_package_repository(B("1.0"));
    let filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![repository],
        std::rc::Rc::new(NullIO::new()),
    );

    let expected_package1 = package("acme/package", "2.0.0.0", "2.0");
    let expected_package2 = package("acme/other", "1.0.0.0", "1.0");
    let pool = pool(vec![
        package("acme/package", "1.0.0.0", "1.0"),
        expected_package1.clone(),
        expected_package2.clone(),
    ]);
    let filtered_pool = filter.filter(pool, &Request::new(None)).unwrap();

    assert_same_packages(
        &[&expected_package1, &expected_package2],
        filtered_pool.get_packages(),
    );
    assert_eq!(
        Some(PolicyRemovalReason::FILTER_LIST),
        get_removal_type(&filtered_pool, "acme/package", "1.0.0.0")
    );
    assert_eq!(
        1,
        get_removals(&filtered_pool, PolicyRemovalReason::FILTER_LIST).len()
    );
}

fn unfiltered_provider() -> Vec<(&'static BStr, PhpMixed)> {
    vec![
        (
            BStr::new("ignore-packages"),
            arr(vec![(
                B("ignore"),
                PhpMixed::List(vec![s(B("acme/package"))]),
            )]),
        ),
        (
            BStr::new("ignore-packages-version"),
            arr(vec![(
                B("ignore"),
                arr(vec![(
                    B("acme/package"),
                    arr(vec![(B("constraint"), s(B("*")))]),
                )]),
            )]),
        ),
    ]
}

#[test]
fn test_unfiltered_packages_config() {
    for (name, filter_config) in unfiltered_provider() {
        let (http_downloader_mock, _http_guard) =
            get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

        let policy_config = policy_config(arr(vec![(B("test-list"), filter_config)]));
        let repository = generate_package_repository(B("*"));
        let filter = FilterListPoolFilter::new(
            policy_config,
            FilterListAuditor::new(),
            http_downloader_mock,
            BLOCK_SCOPE_UPDATE,
            vec![repository],
            std::rc::Rc::new(NullIO::new()),
        );

        let expected_package1 = package("acme/package", "1.0.0.0", "1.0");
        let expected_package2 = package("acme/package", "1.1.0.0", "1.1");
        let pool = pool(vec![expected_package1.clone(), expected_package2.clone()]);
        let filtered_pool = filter.filter(pool, &Request::new(None)).unwrap();

        assert_same_packages(
            &[&expected_package1, &expected_package2],
            filtered_pool.get_packages(),
        );
        assert_eq!(
            0,
            get_removals(&filtered_pool, PolicyRemovalReason::FILTER_LIST).len(),
            "{name:?}"
        );
    }
}

#[test]
fn test_unfiltered_packages_config_intersection() {
    let (http_downloader_mock, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let policy_config = policy_config(arr(vec![(
        B("test-list"),
        arr(vec![(
            B("ignore"),
            arr(vec![(
                B("acme/package"),
                arr(vec![(B("constraint"), s(B("<=1.0")))]),
            )]),
        )]),
    )]));

    let repository = generate_package_repository(B(">=1.0"));
    let filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![repository],
        std::rc::Rc::new(NullIO::new()),
    );

    let expected_package = package("acme/package", "1.0.0.0", "1.0");
    let pool = pool(vec![
        expected_package.clone(),
        package("acme/package", "1.1.0.0", "1.1"),
    ]);
    let filtered_pool = filter.filter(pool, &Request::new(None)).unwrap();

    assert_same_packages(&[&expected_package], filtered_pool.get_packages());
    assert_eq!(
        1,
        get_removals(&filtered_pool, PolicyRemovalReason::FILTER_LIST).len()
    );
}

#[test]
fn test_filter_with_additional_sources() {
    let (http_downloader_mock, _http_guard) = get_http_downloader_mock(
        vec![HttpDownloaderMockExpectation {
            body: json_encode(&arr(vec![(
                B("filter"),
                PhpMixed::List(vec![arr(vec![
                    (B("package"), s(B("acme/package"))),
                    (B("constraint"), s(B("3.0.0.0"))),
                    (B("reason"), s(B("malware"))),
                ])]),
            )]))
            .unwrap(),
            ..expect("https://example.org/malware/acme/package")
        }],
        false,
        HttpDownloaderMockHandler::default(),
    );

    let policy_config = policy_config(arr(vec![(
        B("test-list"),
        arr(vec![(
            B("sources"),
            arr(vec![(
                B("source-list"),
                arr(vec![
                    (B("type"), s(B("url"))),
                    (B("url"), s(B("https://example.org/malware/acme/package"))),
                ]),
            )]),
        )]),
    )]));

    let repository = generate_package_repository(B("0.0.1"));
    let filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![repository],
        std::rc::Rc::new(NullIO::new()),
    );

    let expected_package1 = package("acme/package", "2.0.0.0", "2.0");
    let expected_package2 = package("acme/other", "1.0.0.0", "1.0");
    let pool = pool(vec![
        package("acme/package", "3.0.0.0", "3.0"),
        expected_package1.clone(),
        expected_package2.clone(),
    ]);
    let filtered_pool = filter.filter(pool, &Request::new(None)).unwrap();

    assert_same_packages(
        &[&expected_package1, &expected_package2],
        filtered_pool.get_packages(),
    );
    assert_eq!(
        Some(PolicyRemovalReason::FILTER_LIST),
        get_removal_type(&filtered_pool, "acme/package", "3.0.0.0")
    );
    assert_eq!(
        1,
        get_removals(&filtered_pool, PolicyRemovalReason::FILTER_LIST).len()
    );
}

/// `new PackageRepository(['package' => [], 'filter' => [$listName => [$entry]]])`
fn filter_repository(list_name: &[u8], entry: PhpMixed) -> PackageRepository {
    PackageRepository::new(IndexMap::from([
        (BString::from("package"), PhpMixed::List(vec![])),
        (
            BString::from("filter"),
            arr(vec![(list_name, PhpMixed::List(vec![entry]))]),
        ),
    ]))
}

#[test]
fn test_install_scope_filters_locked_packages_against_malware_list() {
    let (http_downloader_mock, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let repository = RepositoryInterfaceHandle::new(filter_repository(
        B("malware"),
        arr(vec![
            (B("package"), s(B("acme/locked"))),
            (B("constraint"), s(B("*"))),
            (B("reason"), s(B("malware"))),
            (B("url"), s(B("https://example.org/malware/acme/locked"))),
        ]),
    ));

    let policy_config = policy_config(arr(vec![(B("malware"), PhpMixed::Bool(true))]));

    let package = package("acme/locked", "1.0.0.0", "1.0");
    let mut request = Request::new(None);
    request.fix_locked_package(package.clone());

    // Install scope: locked package IS checked, gets filter-list-removed.
    let install_filter = FilterListPoolFilter::new(
        policy_config.clone(),
        FilterListAuditor::new(),
        http_downloader_mock.clone(),
        BLOCK_SCOPE_INSTALL,
        vec![repository.clone()],
        std::rc::Rc::new(NullIO::new()),
    );
    let install_pool = install_filter
        .filter(pool(vec![package.clone()]), &request)
        .unwrap();
    assert!(
        install_pool.get_packages().is_empty(),
        "install-scope filter must include locked packages"
    );
    assert_eq!(
        Some(PolicyRemovalReason::FILTER_LIST),
        get_removal_type(&install_pool, "acme/locked", "1.0.0.0")
    );

    // Update scope: locked packages are checked against install-scope filter lists too,
    // so a malware-flagged locked package is still removed from the pool.
    let update_filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![repository],
        std::rc::Rc::new(NullIO::new()),
    );
    let update_pool = update_filter
        .filter(pool(vec![package.clone()]), &request)
        .unwrap();
    assert!(
        update_pool.get_packages().is_empty(),
        "update-scope filter must apply install-scope rules to locked packages"
    );
    assert_eq!(
        Some(PolicyRemovalReason::FILTER_LIST),
        get_removal_type(&update_pool, "acme/locked", "1.0.0.0")
    );
}

#[test]
fn test_update_scope_applies_install_scope_to_packages_in_locked_repository() {
    let (http_downloader_mock, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let repository = RepositoryInterfaceHandle::new(filter_repository(
        B("malware"),
        arr(vec![
            (B("package"), s(B("acme/mirrored"))),
            (B("constraint"), s(B("*"))),
            (B("reason"), s(B("malware"))),
            (B("url"), s(B("https://example.org/malware/acme/mirrored"))),
        ]),
    ));

    // block-scope: install means the malware list is NOT in getActiveBlockFilterListNames(UPDATE)
    let policy_config = policy_config(arr(vec![(
        B("malware"),
        arr(vec![
            (B("block"), PhpMixed::Bool(true)),
            (B("block-scope"), PhpMixed::string(BLOCK_SCOPE_INSTALL)),
        ]),
    )]));

    // PoolBuilder loads fresh package instances from configured repos for `update mirrors`
    // Use distinct instances to mirror that in this unit test — the locked
    // package and the pool package have the same name+version but are not the same object.
    let locked_package = package("acme/mirrored", "1.0.0.0", "1.0");
    let pool_package = package("acme/mirrored", "1.0.0.0", "1.0");
    let locked_repo = LockArrayRepositoryHandle::new(LockArrayRepository::new(vec![]).unwrap());
    locked_repo.add_package(locked_package).unwrap();
    let mut request = Request::new(Some(locked_repo));
    request
        .require_name(
            BStr::new("acme/mirrored"),
            Some(SimpleConstraint::new("==", BString::from("1.0.0.0"), None).into()),
        )
        .unwrap();

    let update_filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![repository],
        std::rc::Rc::new(NullIO::new()),
    );
    let update_pool = update_filter
        .filter(pool(vec![pool_package]), &request)
        .unwrap();
    assert!(
        update_pool.get_packages().is_empty(),
        "packages from the locked repo must be checked against install-scope filter lists"
    );
    assert_eq!(
        Some(PolicyRemovalReason::FILTER_LIST),
        get_removal_type(&update_pool, "acme/mirrored", "1.0.0.0")
    );
}

#[test]
fn test_update_scope_ignores_install_only_lists_for_non_locked_packages() {
    let (http_downloader_mock, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let repository = RepositoryInterfaceHandle::new(filter_repository(
        B("malware"),
        arr(vec![
            (B("package"), s(B("acme/free"))),
            (B("constraint"), s(B("*"))),
            (B("reason"), s(B("malware"))),
            (B("url"), s(B("https://example.org/malware/acme/free"))),
        ]),
    ));

    // block-scope: install — only locked-equivalent packages should be
    // filtered. A package that is not in the locked repository must pass
    // through the UPDATE-scope filter unmodified.
    let policy_config = policy_config(arr(vec![(
        B("malware"),
        arr(vec![
            (B("block"), PhpMixed::Bool(true)),
            (B("block-scope"), PhpMixed::string(BLOCK_SCOPE_INSTALL)),
        ]),
    )]));

    let package = package("acme/free", "1.0.0.0", "1.0");
    let request = Request::new(None);

    let update_filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![repository],
        std::rc::Rc::new(NullIO::new()),
    );
    let update_pool = update_filter
        .filter(pool(vec![package.clone()]), &request)
        .unwrap();
    assert_eq!(
        1,
        update_pool.get_packages().len(),
        "install-only lists must not block non-locked packages during update scope"
    );
    assert!(
        update_pool.get_packages()[0].ptr_eq(&package),
        "install-only lists must not block non-locked packages during update scope"
    );
    assert_eq!(
        0,
        get_removals(&update_pool, PolicyRemovalReason::FILTER_LIST).len()
    );
}

fn unreachable_filter_list_repository(
    message: impl AsRef<[u8]>,
    code: i64,
) -> RepositoryInterfaceHandle {
    RepositoryInterfaceHandle::new(UnreachableFilterListRepository {
        inner: filter_repository(
            B("test-list"),
            arr(vec![
                (B("package"), s(B("acme/package"))),
                (B("constraint"), s(B("*"))),
                (B("reason"), s(B("malware"))),
            ]),
        ),
        message: BString::from(message.as_ref()),
        code,
    })
}

#[test]
fn test_warns_when_unreachable_sources_are_ignored() {
    let (http_downloader_mock, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let unreachable = unreachable_filter_list_repository(
        "The \"https://example.org/filter.json\" file could not be downloaded: HTTP/1.1 500 Internal Server Error",
        500,
    );

    // ignore-unreachable defaults to ["update", "install"], so the transport error is swallowed.
    let policy_config = policy_config(arr(vec![(B("test-list"), PhpMixed::Bool(true))]));

    let io = std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap());
    let filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![unreachable],
        io.clone(),
    );
    filter
        .filter(
            pool(vec![package("acme/package", "1.0.0.0", "1.0")]),
            &Request::new(None),
        )
        .unwrap();

    let output = io.get_output();
    assert!(
        output.contains_str("Filter list data could not be fetched from some sources"),
        "{output:?}"
    );
    assert!(
        output.contains_str("HTTP/1.1 500 Internal Server Error"),
        "{output:?}"
    );
}

#[test]
fn test_rethrows_transport_error_when_unreachable_is_not_ignored() {
    let (http_downloader_mock, _http_guard) =
        get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

    let unreachable = unreachable_filter_list_repository("boom", 500);

    // ignore-unreachable: false — transport errors bubble up; no warning needed.
    let policy_config = policy_config(arr(vec![
        (B("test-list"), PhpMixed::Bool(true)),
        (B("ignore-unreachable"), PhpMixed::Bool(false)),
    ]));

    let filter = FilterListPoolFilter::new(
        policy_config,
        FilterListAuditor::new(),
        http_downloader_mock,
        BLOCK_SCOPE_UPDATE,
        vec![unreachable],
        std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap()),
    );

    let err = filter
        .filter(
            pool(vec![package("acme/package", "1.0.0.0", "1.0")]),
            &Request::new(None),
        )
        .unwrap_err();
    assert!(err.is_instanceof::<TransportException>(), "{err}");
}

fn generate_package_repository(constraint: &[u8]) -> RepositoryInterfaceHandle {
    RepositoryInterfaceHandle::new(filter_repository(
        B("test-list"),
        arr(vec![
            (B("package"), s(B("acme/package"))),
            (B("constraint"), s(constraint)),
            (B("reason"), s(B("malware"))),
            (B("url"), s(B("https://example.org/malware/acme/package"))),
        ]),
    ))
}

/// The anonymous `PackageRepository` subclass of `testWarnsWhenUnreachableSourcesAreIgnored()`
/// and `testRethrowsTransportErrorWhenUnreachableIsNotIgnored()`, whose `getFilter()` throws a
/// `TransportException`.
#[derive(Debug)]
struct UnreachableFilterListRepository {
    inner: PackageRepository,
    message: BString,
    code: i64,
}

impl_php_class!(
    UnreachableFilterListRepository,
    r"Composer\Repository\PackageRepository@anonymous"
);

impl FilterListProviderInterface for UnreachableFilterListRepository {
    fn has_filter(&self) -> anyhow::Result<bool> {
        self.inner.has_filter()
    }

    fn get_filter(
        &self,
        _package_constraint_map: &IndexMap<BString, AnyConstraint>,
        _configured_lists: &[BString],
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        Err(TransportException::new(self.message.clone(), self.code).into())
    }

    fn get_filter_lists(&self) -> anyhow::Result<Vec<BString>> {
        self.inner.get_filter_lists()
    }
}

impl RepositoryInterface for UnreachableFilterListRepository {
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
        Ok(BString::from("unreachable filter list repo"))
    }

    fn as_advisory_provider(&self) -> Option<&dyn AdvisoryProviderInterface> {
        Some(&self.inner)
    }

    fn as_filter_list_provider(&self) -> Option<&dyn FilterListProviderInterface> {
        Some(self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        RepositoryInterface::set_self_handle(&self.inner, weak);
    }
}
