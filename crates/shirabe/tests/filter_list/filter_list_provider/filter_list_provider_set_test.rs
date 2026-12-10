//! ref: composer/tests/Composer/Test/FilterList/FilterListProvider/FilterListProviderSetTest.php sha1:20f4139a0c82ab4e9da0d8b7373f70b2016e6b2c

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::downloader::TransportException;
use shirabe::filter_list::FilterListEntry;
use shirabe::filter_list::filter_list_provider::FilterListProviderSet;
use shirabe::package::{BasePackageHandle, PackageHandle, PackageInterfaceHandle};
use shirabe::repository::{
    ArrayRepository, FilterListProviderInterface, FindPackageConstraint, LoadPackagesResult,
    PackageRepository, ProviderInfo, RepositoryInterface, RepositoryInterfaceHandle,
    RepositoryInterfaceWeakHandle, SearchResult,
};
use shirabe_php_shim::{Catch as _, PhpMixed, impl_php_class};
use shirabe_semver::constraint::AnyConstraint;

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

fn package() -> PackageInterfaceHandle {
    PackageHandle::new(
        BString::from("acme/package"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    )
    .into()
}

#[test]
fn test_get_matching_filter_lists_only_returns_configured_lists() {
    let repository = PackageRepository::new(IndexMap::from([
        (BString::from("package"), PhpMixed::List(vec![])),
        (
            BString::from("filter"),
            arr(vec![
                (
                    B("malware"),
                    PhpMixed::List(vec![arr(vec![
                        (B("package"), s(B("acme/package"))),
                        (B("constraint"), s(B("1.0"))),
                        (B("reason"), s(B("malware"))),
                    ])]),
                ),
                (
                    B("typosquatting"),
                    PhpMixed::List(vec![arr(vec![
                        (B("package"), s(B("acme/package"))),
                        (B("constraint"), s(B("1.0"))),
                        (B("reason"), s(B("typosquatting"))),
                    ])]),
                ),
            ]),
        ),
    ]));

    let set = FilterListProviderSet::new(vec![RepositoryInterfaceHandle::new(repository)], vec![])
        .unwrap();

    let result = set
        .get_matching_filter_lists(&[package()], &[BString::from("malware")], false)
        .unwrap();

    assert!(result.filter.contains_key(B("malware")));
    assert!(!result.filter.contains_key(B("typosquatting")));
    assert_eq!(1, result.filter[B("malware")].len());
    assert_eq!(
        Some(BString::from("malware")),
        result.filter[B("malware")][0].reason
    );
}

#[test]
fn test_unreachable_repository_during_construction_is_reported_when_ignored() {
    let repository =
        create_unreachable_filter_list_provider(BStr::new("repo.example.com could not be reached"));

    let set = FilterListProviderSet::new(vec![repository], vec![]).unwrap();

    let result = set
        .get_matching_filter_lists(&[package()], &[BString::from("malware")], true)
        .unwrap();

    assert!(result.filter.is_empty());
    assert_eq!(
        vec![BString::from("repo.example.com could not be reached")],
        result.unreachable_repos
    );
}

#[test]
fn test_unreachable_repository_during_construction_is_thrown_when_not_ignored() {
    let repository =
        create_unreachable_filter_list_provider(BStr::new("repo.example.com could not be reached"));

    let set = FilterListProviderSet::new(vec![repository], vec![]).unwrap();

    let err = set
        .get_matching_filter_lists(&[package()], &[BString::from("malware")], false)
        .unwrap_err();
    let exception = err
        .catch::<TransportException>()
        .unwrap_or_else(|| panic!("{err}"));
    assert!(
        exception
            .get_message()
            .contains_str("repo.example.com could not be reached"),
        "{:?}",
        exception.get_message()
    );
}

fn create_unreachable_filter_list_provider(message: &BStr) -> RepositoryInterfaceHandle {
    RepositoryInterfaceHandle::new(UnreachableFilterListProvider {
        inner: ArrayRepository::new(vec![]).unwrap(),
        message: message.to_owned(),
    })
}

/// The anonymous `ArrayRepository` subclass of `createUnreachableFilterListProvider()`.
#[derive(Debug)]
struct UnreachableFilterListProvider {
    inner: ArrayRepository,
    message: BString,
}

impl_php_class!(
    UnreachableFilterListProvider,
    r"Composer\Repository\ArrayRepository@anonymous"
);

impl FilterListProviderInterface for UnreachableFilterListProvider {
    fn has_filter(&self) -> anyhow::Result<bool> {
        Err(TransportException::new(self.message.clone(), 0).into())
    }

    fn get_filter(
        &self,
        _package_constraint_map: &IndexMap<BString, AnyConstraint>,
        _configured_lists: &[BString],
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        Ok(IndexMap::new())
    }

    fn get_filter_lists(&self) -> anyhow::Result<Vec<BString>> {
        Ok(Vec::new())
    }
}

impl RepositoryInterface for UnreachableFilterListProvider {
    fn count(&self) -> anyhow::Result<usize> {
        self.inner.count()
    }

    fn has_package(&self, package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        self.inner.has_package(package)
    }

    fn find_package(
        &self,
        name: &BStr,
        constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        self.inner.find_package(name, constraint)
    }

    fn find_packages(
        &self,
        name: &BStr,
        constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.inner.find_packages(name, constraint)
    }

    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        self.inner.get_packages()
    }

    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        acceptable_stabilities: IndexMap<BString, i64>,
        stability_flags: IndexMap<BString, i64>,
        already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        self.inner.load_packages(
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
        self.inner.search(query, mode, r#type)
    }

    fn get_providers(
        &self,
        package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        self.inner.get_providers(package_name)
    }

    fn get_repo_name(&self) -> anyhow::Result<BString> {
        self.inner.get_repo_name()
    }

    fn as_filter_list_provider(&self) -> Option<&dyn FilterListProviderInterface> {
        Some(self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        self.inner.set_self_handle(weak);
    }
}
