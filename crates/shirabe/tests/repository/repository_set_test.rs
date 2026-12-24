//! ref: composer/tests/Composer/Test/Repository/RepositorySetTest.php sha1:522b7896b160792a9a48640a890ef6944dcbeab3

use crate::test_case::get_package;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::package::{BasePackageHandle, PackageInterfaceHandle};
use shirabe::repository::{
    ArrayRepository, CompositeRepository, FindPackageConstraint, LoadPackagesResult, ProviderInfo,
    RepositoryInterface, RepositoryInterfaceHandle, RepositoryInterfaceWeakHandle, RepositorySet,
    SearchResult,
};
use shirabe_php_shim::impl_php_class;
use shirabe_semver::constraint::AnyConstraint;

/// The `ArrayRepository` mocks of this test, which replace `loadPackages()`: it finds nothing and
/// records the names it was asked for.
#[derive(Debug)]
struct LoadPackagesMock {
    inner: ArrayRepository,
    calls: std::rc::Rc<std::cell::RefCell<Vec<IndexMap<BString, Option<AnyConstraint>>>>>,
}

impl_php_class!(
    LoadPackagesMock,
    r"Composer\Repository\ArrayRepository@anonymous"
);

impl RepositoryInterface for LoadPackagesMock {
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
        _acceptable_stabilities: IndexMap<BString, i64>,
        _stability_flags: IndexMap<BString, i64>,
        _already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        self.calls.borrow_mut().push(package_name_map);

        Ok(LoadPackagesResult {
            names_found: vec![],
            packages: IndexMap::new(),
        })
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
        self.inner.get_repo_name()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_self_handle(&self, weak: RepositoryInterfaceWeakHandle) {
        RepositoryInterface::set_self_handle(&self.inner, weak);
    }
}

#[test]
fn test_preload_packages_does_not_query_lower_priority_repositories_for_found_names() {
    let first = ArrayRepository::new(vec![get_package("acme/private", "1.0.0")]).unwrap();

    let second_calls = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let second = LoadPackagesMock {
        inner: ArrayRepository::new(vec![]).unwrap(),
        calls: second_calls.clone(),
    };

    let third = ArrayRepository::new(vec![get_package("foo/bar", "1.0.0")]).unwrap();

    let fourth_calls = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let fourth = LoadPackagesMock {
        inner: ArrayRepository::new(vec![]).unwrap(),
        calls: fourth_calls.clone(),
    };

    let mut repository_set = RepositorySet::new(
        "stable",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    repository_set
        .add_repository(RepositoryInterfaceHandle::new(CompositeRepository::new(
            vec![
                RepositoryInterfaceHandle::new(first),
                RepositoryInterfaceHandle::new(second),
                RepositoryInterfaceHandle::new(third),
                RepositoryInterfaceHandle::new(fourth),
            ],
        )))
        .unwrap();

    repository_set
        .preload_packages(&["acme/private".into(), "foo/bar".into()])
        .unwrap();

    let second_calls = second_calls.borrow();
    assert_eq!(1, second_calls.len());
    assert_eq!(vec!["foo/bar"], second_calls[0].keys().collect::<Vec<_>>());
    assert!(
        second_calls[0]
            .values()
            .all(|constraint| constraint.is_none())
    );
    assert!(fourth_calls.borrow().is_empty());
}
