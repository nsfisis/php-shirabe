//! ref: composer/tests/Composer/Test/DependencyResolver/PoolTest.php sha1:917941988cca9ede5b3fab9306d676573f2b9f22

use crate::test_case::{get_package, get_version_constraint};
use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::dependency_resolver::{PolicyRemovalReason, Pool};
use shirabe::package::{Link, PackageInterfaceHandle};
use shirabe_semver::constraint::SimpleConstraint;

// ref: PoolTest::createPool
fn create_pool(packages: Vec<PackageInterfaceHandle>) -> Pool {
    Pool::new(
        packages,
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    )
}

fn same_packages(a: &[PackageInterfaceHandle], b: &[PackageInterfaceHandle]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.ptr_eq(y))
}

#[test]
fn test_pool() {
    let package = get_package("foo", "1");

    let mut pool = create_pool(vec![package.clone()]);

    assert!(same_packages(
        std::slice::from_ref(&package),
        &pool.what_provides(bstr::BStr::new("foo"), None)
    ));
    assert!(same_packages(
        &[package],
        &pool.what_provides(bstr::BStr::new("foo"), None)
    ));
}

#[test]
fn test_what_provides_package_with_constraint() {
    let first_package = get_package("foo", "1");
    let second_package = get_package("foo", "2");

    let mut pool = create_pool(vec![first_package.clone(), second_package.clone()]);

    assert!(same_packages(
        &[first_package, second_package.clone()],
        &pool.what_provides(bstr::BStr::new("foo"), None)
    ));
    assert!(same_packages(
        &[second_package],
        &pool.what_provides(
            bstr::BStr::new("foo"),
            Some(&get_version_constraint("==", "2"))
        )
    ));
}

#[test]
fn test_package_by_id() {
    let package = get_package("foo", "1");

    let pool = create_pool(vec![package.clone()]);

    assert!(package.ptr_eq(&pool.package_by_id(1)));
}

#[test]
fn test_what_provides_when_package_cannot_be_found() {
    let mut pool = create_pool(vec![]);

    assert!(pool.what_provides(bstr::BStr::new("foo"), None).is_empty());
}

#[test]
fn test_get_policy_removed_versions_filters_by_constraint_in_version_order() {
    let abandoned = |pretty_version: &BStr| {
        std::rc::Rc::new(PolicyRemovalReason::abandoned(
            "vendor/pkg".into(),
            pretty_version.to_owned(),
        ))
    };
    let v1 = abandoned("1.0.0".into());
    let v2 = abandoned("2.0.0".into());
    let pool = Pool::new(
        vec![],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::from([(
            BString::from("vendor/pkg"),
            IndexMap::from([
                (BString::from("2.0.0.0"), v2.clone()),
                (BString::from("1.0.0.0"), v1.clone()),
                (BString::from("3.0.0.0"), abandoned("3.0.0".into())),
            ]),
        )]),
    );

    let removed = pool.get_policy_removed_versions(
        BStr::new("vendor/pkg"),
        Some(&SimpleConstraint::new("<", "3.0.0.0", None).into()),
    );
    assert_eq!(
        vec![&BString::from("1.0.0.0"), &BString::from("2.0.0.0")],
        removed.keys().collect::<Vec<_>>()
    );
    assert!(std::rc::Rc::ptr_eq(&v1, &removed[0]));
    assert!(std::rc::Rc::ptr_eq(&v2, &removed[1]));
    assert_eq!(
        3,
        pool.get_policy_removed_versions(BStr::new("vendor/pkg"), None)
            .len()
    );
    assert!(
        pool.get_policy_removed_versions(BStr::new("vendor/other"), None)
            .is_empty()
    );
    assert!(std::rc::Rc::ptr_eq(
        &v2,
        pool.get_policy_removal_reason(BStr::new("vendor/pkg"), BStr::new("2.0.0.0"))
            .unwrap()
    ));
    assert!(
        pool.get_policy_removal_reason(BStr::new("vendor/pkg"), BStr::new("4.0.0.0"))
            .is_none()
    );
}

#[test]
fn test_record_policy_removal_keeps_the_packages_own_reason_over_a_replacers() {
    let abandoned = |package_name: &BStr| {
        std::rc::Rc::new(PolicyRemovalReason::abandoned(
            package_name.to_owned(),
            "2.0.0".into(),
        ))
    };
    let replacer = get_package("vendor/pkg", "2.0.0");
    replacer.__set_replaces(IndexMap::from([(
        BString::from("vendor/replaced"),
        Link::new(
            "vendor/pkg".into(),
            "vendor/replaced".into(),
            SimpleConstraint::new("==", "2.0.0.0", None).into(),
            Some(Link::TYPE_REPLACE.to_owned()),
            Some("self.version".into()),
        ),
    )]));
    let replaced = get_package("vendor/replaced", "2.0.0");

    let mut map = IndexMap::new();
    let replacer_reason = abandoned("vendor/pkg".into());
    let own_reason = abandoned("vendor/replaced".into());
    Pool::record_policy_removal(&mut map, &replacer, replacer_reason.clone());
    Pool::record_policy_removal(&mut map, &replaced, own_reason.clone());
    Pool::record_policy_removal(&mut map, &replacer, abandoned("vendor/pkg".into()));

    assert!(std::rc::Rc::ptr_eq(
        &replacer_reason,
        &map[B("vendor/pkg")][B("2.0.0.0")]
    ));
    assert!(std::rc::Rc::ptr_eq(
        &own_reason,
        &map[B("vendor/replaced")][B("2.0.0.0")]
    ));
}
