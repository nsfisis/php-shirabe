//! ref: composer/tests/Composer/Test/Util/PackageSorterTest.php sha1:3fc89be4f04f63c77e15dc86e085163df9c3e061

use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::package::{Link, PackageHandle, PackageInterfaceHandle};
use shirabe::util::PackageSorter;
use shirabe_php_shim::ToPhpString;
use shirabe_semver::constraint::MatchAllConstraint;

fn create_package(name: &BStr, requires: &[&BStr]) -> PackageInterfaceHandle {
    let package = PackageHandle::new(
        name.to_php_string(),
        BString::from("1.0.0.0"),
        BString::from("1.0.0"),
    );

    let mut links: IndexMap<BString, Link> = IndexMap::new();
    for require_name in requires {
        links.insert(
            require_name.to_php_string(),
            Link::new(
                package.get_name(),
                require_name.to_php_string(),
                MatchAllConstraint::new(None).into(),
                None,
                Some(BString::from("*")),
            ),
        );
    }
    package.__set_requires(links.into_iter().collect::<indexmap::IndexMap<_, _>>());

    package.into()
}

fn names(packages: &[PackageInterfaceHandle]) -> Vec<BString> {
    packages.iter().map(|p| p.get_name()).collect()
}

#[test]
fn test_most_current_version_with_string_keys() {
    let first = PackageHandle::new("foo/bar".into(), "1.0.0.0".into(), "1.0.0".into());
    let latest = PackageHandle::new("foo/bar".into(), "2.0.0.0".into(), "2.0.0".into());
    let packages: Vec<PackageInterfaceHandle> = vec![first.clone().into(), latest.clone().into()];
    let most_current = || PackageSorter::get_most_current_version(packages.clone()).unwrap();

    assert!(packages[1].ptr_eq(&most_current()));

    first.__set_is_default_branch(true);
    assert!(packages[0].ptr_eq(&most_current()));

    latest.__set_is_default_branch(true);
    assert!(packages[0].ptr_eq(&most_current()));
}

#[test]
fn test_most_current_version_with_no_packages() {
    assert!(PackageSorter::get_most_current_version(vec![]).is_none());
}

#[test]
fn test_sorting_does_nothing_with_no_dependencies() {
    let packages = vec![
        create_package(BStr::new("foo/bar1"), &[]),
        create_package(BStr::new("foo/bar2"), &[]),
        create_package(BStr::new("foo/bar3"), &[]),
        create_package(BStr::new("foo/bar4"), &[]),
    ];

    let expected = names(&packages);
    let sorted_packages = PackageSorter::sort_packages(packages, IndexMap::new());

    assert_eq!(expected, names(&sorted_packages));
}

fn sorting_orders_dependencies_higher_than_package_cases() -> Vec<(
    Vec<PackageInterfaceHandle>,
    Vec<&'static BStr>,
    IndexMap<bstr::BString, i64>,
)> {
    vec![
        // one package is dep
        (
            vec![
                create_package(BStr::new("foo/bar1"), &[BStr::new("foo/bar4")]),
                create_package(BStr::new("foo/bar2"), &[BStr::new("foo/bar4")]),
                create_package(BStr::new("foo/bar3"), &[BStr::new("foo/bar4")]),
                create_package(BStr::new("foo/bar4"), &[]),
            ],
            vec![
                BStr::new("foo/bar4"),
                BStr::new("foo/bar1"),
                BStr::new("foo/bar2"),
                BStr::new("foo/bar3"),
            ],
            IndexMap::new(),
        ),
        // one package has more deps
        (
            vec![
                create_package(BStr::new("foo/bar1"), &[BStr::new("foo/bar2")]),
                create_package(BStr::new("foo/bar2"), &[BStr::new("foo/bar4")]),
                create_package(BStr::new("foo/bar3"), &[BStr::new("foo/bar4")]),
                create_package(BStr::new("foo/bar4"), &[]),
            ],
            vec![
                BStr::new("foo/bar4"),
                BStr::new("foo/bar2"),
                BStr::new("foo/bar1"),
                BStr::new("foo/bar3"),
            ],
            IndexMap::new(),
        ),
        // package is required by many, but requires one other
        (
            vec![
                create_package(BStr::new("foo/bar1"), &[BStr::new("foo/bar3")]),
                create_package(BStr::new("foo/bar2"), &[BStr::new("foo/bar3")]),
                create_package(BStr::new("foo/bar3"), &[BStr::new("foo/bar4")]),
                create_package(BStr::new("foo/bar4"), &[]),
                create_package(BStr::new("foo/bar5"), &[BStr::new("foo/bar3")]),
                create_package(BStr::new("foo/bar6"), &[BStr::new("foo/bar3")]),
            ],
            vec![
                BStr::new("foo/bar4"),
                BStr::new("foo/bar3"),
                BStr::new("foo/bar1"),
                BStr::new("foo/bar2"),
                BStr::new("foo/bar5"),
                BStr::new("foo/bar6"),
            ],
            IndexMap::new(),
        ),
        // one package has many requires
        (
            vec![
                create_package(BStr::new("foo/bar1"), &[BStr::new("foo/bar2")]),
                create_package(BStr::new("foo/bar2"), &[]),
                create_package(BStr::new("foo/bar3"), &[BStr::new("foo/bar4")]),
                create_package(BStr::new("foo/bar4"), &[]),
                create_package(BStr::new("foo/bar5"), &[BStr::new("foo/bar2")]),
                create_package(BStr::new("foo/bar6"), &[BStr::new("foo/bar2")]),
            ],
            vec![
                BStr::new("foo/bar2"),
                BStr::new("foo/bar4"),
                BStr::new("foo/bar1"),
                BStr::new("foo/bar3"),
                BStr::new("foo/bar5"),
                BStr::new("foo/bar6"),
            ],
            IndexMap::new(),
        ),
        // circular deps sorted alphabetically if weighted equally
        (
            vec![
                create_package(BStr::new("foo/bar1"), &[BStr::new("circular/part1")]),
                create_package(BStr::new("foo/bar2"), &[BStr::new("circular/part2")]),
                create_package(BStr::new("circular/part1"), &[BStr::new("circular/part2")]),
                create_package(BStr::new("circular/part2"), &[BStr::new("circular/part1")]),
            ],
            vec![
                BStr::new("circular/part1"),
                BStr::new("circular/part2"),
                BStr::new("foo/bar1"),
                BStr::new("foo/bar2"),
            ],
            IndexMap::new(),
        ),
        // equal weight sorted alphabetically
        (
            vec![
                create_package(BStr::new("foo/bar10"), &[BStr::new("foo/dep")]),
                create_package(BStr::new("foo/bar2"), &[BStr::new("foo/dep")]),
                create_package(BStr::new("foo/baz"), &[BStr::new("foo/dep")]),
                create_package(BStr::new("foo/dep"), &[]),
            ],
            vec![
                BStr::new("foo/dep"),
                BStr::new("foo/bar2"),
                BStr::new("foo/bar10"),
                BStr::new("foo/baz"),
            ],
            IndexMap::new(),
        ),
        // pre-weighted packages bumped to top incl their deps
        (
            vec![
                create_package(BStr::new("foo/bar"), &[BStr::new("foo/dep")]),
                create_package(BStr::new("foo/bar2"), &[BStr::new("foo/dep2")]),
                create_package(BStr::new("foo/dep"), &[]),
                create_package(BStr::new("foo/dep2"), &[]),
            ],
            vec![
                BStr::new("foo/dep"),
                BStr::new("foo/bar"),
                BStr::new("foo/dep2"),
                BStr::new("foo/bar2"),
            ],
            IndexMap::from([(bstr::BString::from("foo/bar"), -1000)]),
        ),
    ]
}

#[test]
fn test_sorting_orders_dependencies_higher_than_package() {
    for (packages, expected_ordered_list, weights) in
        sorting_orders_dependencies_higher_than_package_cases()
    {
        let sorted_packages = PackageSorter::sort_packages(packages, weights);
        let sorted_package_names = names(&sorted_packages);

        assert_eq!(expected_ordered_list, sorted_package_names);
    }
}
