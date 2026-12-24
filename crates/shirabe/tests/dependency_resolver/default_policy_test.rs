//! ref: composer/tests/Composer/Test/DependencyResolver/DefaultPolicyTest.php sha1:bb46866d47c045668c2eb9c69638eb4fb7e223d3

use crate::test_case::get_package;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::dependency_resolver::{DefaultPolicy, PolicyInterface, Pool};
use shirabe::package::{
    CompleteAliasPackageHandle, CompletePackageHandle, Link, PackageInterfaceHandle,
};
use shirabe::repository::{
    ArrayRepository, LockArrayRepository, LockArrayRepositoryHandle, RepositoryInterfaceHandle,
    RepositorySet,
};
use shirabe::util::Platform;
use shirabe_php_shim::{ToPhpString, bformat};
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

#[allow(dead_code)]
struct Fixtures {
    repository_set: RepositorySet,
    repo: ArrayRepository,
    repo_locked: LockArrayRepositoryHandle,
    policy: DefaultPolicy,
}

fn set_up() -> Fixtures {
    let repository_set = RepositorySet::new(
        "dev",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let repo = ArrayRepository::new(vec![]).unwrap();
    let repo_locked = LockArrayRepositoryHandle::new(LockArrayRepository::new(vec![]).unwrap());

    let policy = DefaultPolicy::new(false, false, None);

    Fixtures {
        repository_set,
        repo,
        repo_locked,
        policy,
    }
}

fn tear_down() {
    Platform::clear_env("COMPOSER_PREFER_DEV_OVER_PRERELEASE").unwrap();
}

struct TearDown;
impl Drop for TearDown {
    fn drop(&mut self) {
        tear_down();
    }
}

#[test]
#[serial_test::serial]
fn test_select_single() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a = get_package("A", "1.0");
    fixtures.repo.add_package(package_a.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a.get_id()];
    let expected = vec![package_a.get_id()];

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_newest() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a1 = get_package("A", "1.0");
    let package_a2 = get_package("A", "2.0");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a1.get_id(), package_a2.get_id()];
    let expected = vec![package_a2.get_id()];

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_newest_picks_latest() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a1 = get_package("A", "1.0.0");
    let package_a2 = get_package("A", "1.0.1-alpha");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a1.get_id(), package_a2.get_id()];
    let expected = vec![package_a2.get_id()];

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_newest_picks_latest_stable_with_prefer_stable() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a1 = get_package("A", "1.0.0");
    let package_a2 = get_package("A", "1.0.1-alpha");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a1.get_id(), package_a2.get_id()];
    let expected = vec![package_a1.get_id()];

    let policy = DefaultPolicy::new(true, false, None);
    let selected = policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_lowest_with_prefer_dev_over_prerelease() {
    let _tear_down = TearDown;

    for stability in ["alpha1", "beta1", "RC1"] {
        let mut fixtures = set_up();

        Platform::put_env("COMPOSER_PREFER_DEV_OVER_PRERELEASE", "1").unwrap();
        let dev_package = get_package("A", "dev-master");
        let prerelease_package = get_package("A", bformat!("1.0.0-{stability}"));
        fixtures.repo.add_package(dev_package.clone()).unwrap();
        fixtures
            .repo
            .add_package(prerelease_package.clone())
            .unwrap();
        fixtures
            .repository_set
            .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
            .unwrap();

        let pool = fixtures
            .repository_set
            .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
            .unwrap();

        let literals = vec![dev_package.get_id(), prerelease_package.get_id()];
        let expected = vec![dev_package.get_id()];

        let policy = DefaultPolicy::new(true, true, None);
        let selected = policy
            .select_preferred_packages(&pool, literals, None)
            .unwrap();

        assert_eq!(expected, selected);
    }
}

#[test]
#[serial_test::serial]
fn test_select_lowest_prefers_prerelease_over_dev() {
    let _tear_down = TearDown;

    for stability in ["alpha1", "beta1", "RC1"] {
        let mut fixtures = set_up();

        let dev_package = get_package("A", "dev-master");
        let prerelease_package = get_package("A", bformat!("1.0.0-{stability}"));
        fixtures.repo.add_package(dev_package.clone()).unwrap();
        fixtures
            .repo
            .add_package(prerelease_package.clone())
            .unwrap();
        fixtures
            .repository_set
            .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
            .unwrap();

        let pool = fixtures
            .repository_set
            .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
            .unwrap();

        let literals = vec![prerelease_package.get_id(), dev_package.get_id()];
        let expected = vec![prerelease_package.get_id()];

        let policy = DefaultPolicy::new(true, true, None);
        let selected = policy
            .select_preferred_packages(&pool, literals, None)
            .unwrap();

        assert_eq!(expected, selected);
    }
}

#[test]
#[serial_test::serial]
fn test_select_lowest_with_prefer_stable_still_prefers_stable() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    Platform::put_env("COMPOSER_PREFER_DEV_OVER_PRERELEASE", "1").unwrap();
    let stable_package = get_package("A", "1.0.0");
    let dev_package = get_package("A", "dev-master");
    fixtures.repo.add_package(stable_package.clone()).unwrap();
    fixtures.repo.add_package(dev_package.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![stable_package.get_id(), dev_package.get_id()];
    let expected = vec![stable_package.get_id()];

    let policy = DefaultPolicy::new(true, true, None);
    let selected = policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_newest_with_dev_picks_non_dev() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a1 = get_package("A", "dev-foo");
    let package_a2 = get_package("A", "1.0.0");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a1.get_id(), package_a2.get_id()];
    let expected = vec![package_a2.get_id()];

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_newest_with_preferred_version_picks_preferred_version_if_available() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a1 = get_package("A", "1.0.0");
    let package_a2 = get_package("A", "1.1.0");
    let package_a2b = get_package("A", "1.1.0");
    let package_a3 = get_package("A", "1.2.0");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures.repo.add_package(package_a2b.clone()).unwrap();
    fixtures.repo.add_package(package_a3.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![
        package_a1.get_id(),
        package_a2.get_id(),
        package_a2b.get_id(),
        package_a3.get_id(),
    ];
    let expected = vec![package_a2.get_id(), package_a2b.get_id()];

    let mut preferred = IndexMap::new();
    preferred.insert(BString::from("a"), BString::from("1.1.0.0"));
    let policy = DefaultPolicy::new(
        false,
        false,
        Some(preferred.into_iter().collect::<indexmap::IndexMap<_, _>>()),
    );
    let selected = policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_newest_with_preferred_version_picks_newest_otherwise() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a1 = get_package("A", "1.0.0");
    let package_a2 = get_package("A", "1.2.0");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a1.get_id(), package_a2.get_id()];
    let expected = vec![package_a2.get_id()];

    let mut preferred = IndexMap::new();
    preferred.insert(BString::from("a"), BString::from("1.1.0.0"));
    let policy = DefaultPolicy::new(
        false,
        false,
        Some(preferred.into_iter().collect::<indexmap::IndexMap<_, _>>()),
    );
    let selected = policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_newest_with_preferred_version_picks_lowest_if_prefer_lowest() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a1 = get_package("A", "1.0.0");
    let package_a2 = get_package("A", "1.2.0");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a1.get_id(), package_a2.get_id()];
    let expected = vec![package_a1.get_id()];

    let mut preferred = IndexMap::new();
    preferred.insert(BString::from("a"), BString::from("1.1.0.0"));
    let policy = DefaultPolicy::new(
        false,
        true,
        Some(preferred.into_iter().collect::<indexmap::IndexMap<_, _>>()),
    );
    let selected = policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_repository_ordering_affects_priority() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let repo1 = ArrayRepository::new(vec![]).unwrap();
    let repo2 = ArrayRepository::new(vec![]).unwrap();

    let package1 = get_package("A", "1.0");
    let package2 = get_package("A", "1.1");
    let package3 = get_package("A", "1.1");
    let package4 = get_package("A", "1.2");
    repo1.add_package(package1.clone()).unwrap();
    repo1.add_package(package2.clone()).unwrap();
    repo2.add_package(package3.clone()).unwrap();
    repo2.add_package(package4.clone()).unwrap();

    let repo1_handle = RepositoryInterfaceHandle::new(repo1);
    let repo2_handle = RepositoryInterfaceHandle::new(repo2);

    fixtures
        .repository_set
        .add_repository(repo1_handle.clone())
        .unwrap();
    fixtures
        .repository_set
        .add_repository(repo2_handle.clone())
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![
        package1.get_id(),
        package2.get_id(),
        package3.get_id(),
        package4.get_id(),
    ];
    let expected = vec![package2.get_id()];
    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals.clone(), None)
        .unwrap();

    assert_eq!(expected, selected);

    let mut repository_set = RepositorySet::new(
        "dev",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    repository_set.add_repository(repo2_handle).unwrap();
    repository_set.add_repository(repo1_handle).unwrap();

    let pool = repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let expected = vec![package4.get_id()];
    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_local_repos_first() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let repo_important = ArrayRepository::new(vec![]).unwrap();

    let package_a = get_package("A", "dev-master");
    let package_a_alias = CompleteAliasPackageHandle::new(
        CompletePackageHandle::from_rc_unchecked(package_a.as_rc().clone()),
        BString::from("2.1.9999999.9999999-dev"),
        BString::from("2.1.x-dev"),
    )
    .unwrap();
    let package_a_important = get_package("A", "dev-feature-a");
    let package_a_alias_important = CompleteAliasPackageHandle::new(
        CompletePackageHandle::from_rc_unchecked(package_a_important.as_rc().clone()),
        BString::from("2.1.9999999.9999999-dev"),
        BString::from("2.1.x-dev"),
    )
    .unwrap();
    let package_a2_important = get_package("A", "dev-master");
    let package_a2_alias_important = CompleteAliasPackageHandle::new(
        CompletePackageHandle::from_rc_unchecked(package_a2_important.as_rc().clone()),
        BString::from("2.1.9999999.9999999-dev"),
        BString::from("2.1.x-dev"),
    )
    .unwrap();
    package_a_alias_important.set_root_package_alias(true);

    fixtures.repo.add_package(package_a).unwrap();
    fixtures.repo.add_package(package_a_alias.into()).unwrap();
    repo_important.add_package(package_a_important).unwrap();
    repo_important
        .add_package(package_a_alias_important.clone().into())
        .unwrap();
    repo_important.add_package(package_a2_important).unwrap();
    repo_important
        .add_package(package_a2_alias_important.into())
        .unwrap();

    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(repo_important))
        .unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();
    fixtures
        .repository_set
        .add_repository(fixtures.repo_locked.clone().into())
        .unwrap();

    let mut pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let constraint = AnyConstraint::Simple(SimpleConstraint::new(
        "=",
        BString::from("2.1.9999999.9999999-dev"),
        None,
    ));
    let packages = pool.what_provides(bstr::BStr::new("a"), Some(&constraint));
    assert!(!packages.is_empty());
    let mut literals = vec![];
    for package in &packages {
        literals.push(package.get_id());
    }

    let expected = vec![package_a_alias_important.get_id()];

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

/// PHP `new Link($source, $target, $constraint, $type)`: prettyConstraint defaults to
/// `(string) $constraint`.
fn link(source: &BStr, target: &BStr, constraint: AnyConstraint, r#type: &bstr::BStr) -> Link {
    let pretty = constraint.get_pretty_string();
    Link::new(
        source.to_php_string(),
        target.to_php_string(),
        constraint,
        Some(r#type.to_owned()),
        Some(pretty),
    )
}

fn as_complete(
    package: &shirabe::package::handle::PackageInterfaceHandle,
) -> CompletePackageHandle {
    CompletePackageHandle::from_rc_unchecked(package.as_rc().clone())
}

fn constraint(operator: &BStr, version: &BStr) -> AnyConstraint {
    SimpleConstraint::new(operator, version.to_php_string(), None).into()
}

#[test]
#[serial_test::serial]
fn test_select_all_providers() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a = get_package("A", "1.0");
    fixtures.repo.add_package(package_a.clone()).unwrap();
    let package_b = get_package("B", "2.0");
    fixtures.repo.add_package(package_b.clone()).unwrap();

    let mut provides_a: IndexMap<BString, Link> = IndexMap::new();
    provides_a.insert(
        BString::from("x"),
        link(
            BStr::new("A"),
            BStr::new("X"),
            constraint(BStr::new("=="), BStr::new("1.0")),
            Link::TYPE_PROVIDE,
        ),
    );
    as_complete(&package_a)
        .__set_provides(provides_a.into_iter().collect::<indexmap::IndexMap<_, _>>());
    let mut provides_b: IndexMap<BString, Link> = IndexMap::new();
    provides_b.insert(
        BString::from("x"),
        link(
            BStr::new("B"),
            BStr::new("X"),
            constraint(BStr::new("=="), BStr::new("1.0")),
            Link::TYPE_PROVIDE,
        ),
    );
    as_complete(&package_b)
        .__set_provides(provides_b.into_iter().collect::<indexmap::IndexMap<_, _>>());

    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_packages(
            vec![BString::from("A"), BString::from("B")],
            Some(fixtures.repo_locked.clone()),
        )
        .unwrap();

    let literals = vec![package_a.get_id(), package_b.get_id()];
    let expected = literals.clone();

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_prefer_non_replacing_from_same_repo() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let package_a = get_package("A", "1.0");
    fixtures.repo.add_package(package_a.clone()).unwrap();
    let package_b = get_package("B", "2.0");
    fixtures.repo.add_package(package_b.clone()).unwrap();

    let mut replaces_b: IndexMap<BString, Link> = IndexMap::new();
    replaces_b.insert(
        BString::from("a"),
        link(
            BStr::new("B"),
            BStr::new("A"),
            constraint(BStr::new("=="), BStr::new("1.0")),
            Link::TYPE_REPLACE,
        ),
    );
    as_complete(&package_b)
        .__set_replaces(replaces_b.into_iter().collect::<indexmap::IndexMap<_, _>>());

    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_packages(
            vec![BString::from("A"), BString::from("B")],
            Some(fixtures.repo_locked.clone()),
        )
        .unwrap();

    let literals = vec![package_a.get_id(), package_b.get_id()];
    let expected = literals.clone();

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_prefer_replacing_package_from_same_vendor() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    // test with default order
    let package_b = get_package("vendor-b/replacer", "1.0");
    fixtures.repo.add_package(package_b.clone()).unwrap();
    let package_a = get_package("vendor-a/replacer", "1.0");
    fixtures.repo.add_package(package_a.clone()).unwrap();

    let mut replaces_a: IndexMap<BString, Link> = IndexMap::new();
    replaces_a.insert(
        BString::from("vendor-a/package"),
        link(
            BStr::new("vendor-a/replacer"),
            BStr::new("vendor-a/package"),
            constraint(BStr::new("=="), BStr::new("1.0")),
            Link::TYPE_REPLACE,
        ),
    );
    as_complete(&package_a)
        .__set_replaces(replaces_a.into_iter().collect::<indexmap::IndexMap<_, _>>());
    let mut replaces_b: IndexMap<BString, Link> = IndexMap::new();
    replaces_b.insert(
        BString::from("vendor-a/package"),
        link(
            BStr::new("vendor-b/replacer"),
            BStr::new("vendor-a/package"),
            constraint(BStr::new("=="), BStr::new("1.0")),
            Link::TYPE_REPLACE,
        ),
    );
    as_complete(&package_b)
        .__set_replaces(replaces_b.into_iter().collect::<indexmap::IndexMap<_, _>>());

    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_packages(
            vec![
                BString::from("vendor-a/replacer"),
                BString::from("vendor-b/replacer"),
            ],
            Some(fixtures.repo_locked.clone()),
        )
        .unwrap();

    let literals = vec![package_a.get_id(), package_b.get_id()];
    let expected = literals.clone();

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, Some(BString::from("vendor-a/package")))
        .unwrap();
    assert_eq!(expected, selected);

    // test with reversed order in repo
    let repo = ArrayRepository::new(vec![]).unwrap();
    let package_a = CompletePackageHandle::dup(&as_complete(&package_a));
    repo.add_package(package_a.clone().into()).unwrap();
    let package_b = CompletePackageHandle::dup(&as_complete(&package_b));
    repo.add_package(package_b.clone().into()).unwrap();

    let mut repository_set = RepositorySet::new(
        "dev",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    repository_set
        .add_repository(RepositoryInterfaceHandle::new(repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_packages(
            vec![
                BString::from("vendor-a/replacer"),
                BString::from("vendor-b/replacer"),
            ],
            Some(fixtures.repo_locked.clone()),
        )
        .unwrap();

    let literals = vec![package_a.get_id(), package_b.get_id()];
    let expected = literals.clone();

    let selected = fixtures
        .policy
        .select_preferred_packages(&pool, literals, Some(BString::from("vendor-a/package")))
        .unwrap();
    assert_eq!(expected, selected);
}

#[test]
#[serial_test::serial]
fn test_select_lowest() {
    let _tear_down = TearDown;
    let mut fixtures = set_up();

    let policy = DefaultPolicy::new(false, true, None);

    let package_a1 = get_package("A", "1.0");
    let package_a2 = get_package("A", "2.0");
    fixtures.repo.add_package(package_a1.clone()).unwrap();
    fixtures.repo.add_package(package_a2.clone()).unwrap();
    fixtures
        .repository_set
        .add_repository(RepositoryInterfaceHandle::new(fixtures.repo))
        .unwrap();

    let pool = fixtures
        .repository_set
        .create_pool_for_package(bstr::BStr::new("A"), Some(fixtures.repo_locked.clone()))
        .unwrap();

    let literals = vec![package_a1.get_id(), package_a2.get_id()];
    let expected = vec![package_a1.get_id()];

    let selected = policy
        .select_preferred_packages(&pool, literals, None)
        .unwrap();

    assert_eq!(expected, selected);
}

/// Builds a package replacing `replaces` in version 1.0.
fn get_replacer(
    name: &'static [u8],
    version: &'static [u8],
    replaces: &[&'static [u8]],
) -> PackageInterfaceHandle {
    let package = get_package(name, version);
    as_complete(&package).__set_replaces(
        replaces
            .iter()
            .map(|target| {
                (
                    BString::from(*target),
                    link(
                        BStr::new(name),
                        BStr::new(*target),
                        constraint(BStr::new("=="), BStr::new("1.0")),
                        Link::TYPE_REPLACE,
                    ),
                )
            })
            .collect(),
    );
    package
}

/// Appends filler packages up to id 209, and `last` as id 210.
fn create_pool_with_fillers(
    mut packages: Vec<PackageInterfaceHandle>,
    last: PackageInterfaceHandle,
) -> Pool {
    for i in packages.len() + 1..=209 {
        packages.push(get_package(bformat!("filler/pkg-{}", i as i64), "1.0"));
    }
    packages.push(last);

    Pool::new(
        packages,
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    )
}

#[test]
#[serial_test::serial]
fn test_result_cache_key_does_not_collide_with_numeric_prefixed_vendor_name() {
    let _tear_down = TearDown;
    let policy = set_up().policy;

    let pool = create_pool_with_fillers(
        vec![
            get_replacer(b"other/replacer", b"1.0", &[b"10up/pkg", b"up/pkg"]),
            get_replacer(b"10up/replacer", b"1.0", &[b"10up/pkg"]),
        ],
        get_replacer(b"zzz/replacer", b"1.0", &[b"up/pkg"]),
    );

    assert_eq!(
        vec![2, 1],
        policy
            .select_preferred_packages(&pool, vec![1, 2], Some("10up/pkg".into()))
            .unwrap()
    );
    assert_eq!(
        vec![1, 210],
        policy
            .select_preferred_packages(&pool, vec![1, 210], Some("up/pkg".into()))
            .unwrap()
    );
}

#[test]
#[serial_test::serial]
fn test_sorting_cache_key_does_not_collide_with_numeric_prefixed_vendor_name() {
    let _tear_down = TearDown;
    let policy = set_up().policy;

    let pool = create_pool_with_fillers(
        vec![
            get_replacer(b"other/replacer", b"2.0", &[b"10up/pkg", b"up/pkg"]),
            get_replacer(b"10up/replacer", b"1.0", &[b"10up/pkg"]),
            get_replacer(b"other/replacer", b"1.0", &[b"10up/pkg", b"up/pkg"]),
        ],
        get_replacer(b"zzz/replacer", b"1.0", &[b"up/pkg"]),
    );

    // Result cache keys differ ('1,2,3...' vs '1,210...'), isolating the sorting cache key ('1.2' + '10up/pkg' vs '1.210' + 'up/pkg')
    assert_eq!(
        vec![2, 1],
        policy
            .select_preferred_packages(&pool, vec![1, 2, 3], Some("10up/pkg".into()))
            .unwrap()
    );
    assert_eq!(
        vec![1, 210],
        policy
            .select_preferred_packages(&pool, vec![1, 210], Some("up/pkg".into()))
            .unwrap()
    );
}

#[test]
#[serial_test::serial]
fn test_within_group_sorting_cache_key_does_not_collide_with_numeric_prefixed_vendor_name() {
    let _tear_down = TearDown;
    let policy = set_up().policy;

    let pool = create_pool_with_fillers(
        vec![
            get_package("pkg/foo", "dev-a"),
            CompleteAliasPackageHandle::new(
                as_complete(&get_package("pkg/foo", "dev-origin")),
                "dev-b".into(),
                "dev-b".into(),
            )
            .unwrap()
            .into(),
            get_package("extra/pkg", "1.0"),
        ],
        get_package("pkg/foo", "dev-c"),
    );

    // Distinct dev branches preserve within-group usort order through pruneToBestVersion;
    // 'i1.2' + '10up/pkg' (AliasPackage id 2 beats id 1) must not collide with 'i1.210' + 'up/pkg' (id 1 beats id 210).
    assert_eq!(
        vec![2, 3],
        policy
            .select_preferred_packages(&pool, vec![1, 2, 3], Some("10up/pkg".into()))
            .unwrap()
    );
    assert_eq!(
        vec![1],
        policy
            .select_preferred_packages(&pool, vec![1, 210], Some("up/pkg".into()))
            .unwrap()
    );
}
