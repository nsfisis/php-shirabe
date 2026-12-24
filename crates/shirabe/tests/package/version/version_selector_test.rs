//! ref: composer/tests/Composer/Test/Package/Version/VersionSelectorTest.php sha1:3ce80594c90e70363178abb52a31028883e2d635

use crate::config_stub::ConfigStubBuilder;
use crate::http_downloader_mock::get_http_downloader_mock;
use crate::test_case::{get_package, get_unique_tmp_directory};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::filter::platform_requirement_filter::PlatformRequirementFilterFactory;
use shirabe::io::{BufferIO, IOInterface, NullIO};
use shirabe::package::version::{VersionParser, VersionSelector};
use shirabe::package::{
    BasePackageHandle, CompleteAliasPackageHandle, CompletePackageHandle, Link, PackageHandle,
    PackageInterfaceHandle,
};
use shirabe::policy::{CooldownPolicyConfig, IgnorePackageRule, list_policy_config};
use shirabe::repository::{
    ComposerRepository, PlatformRepository, RepositoryInterfaceHandle, RepositorySetInterface,
};
use shirabe::util::HttpDownloaderMockHandler;
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, ToPhpString, bformat, date_time_immutable_now,
    path_to_bytes,
};
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint};
use shirabe_symfony_console::output::output_interface;

#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_repository_set {
    use super::*;

    mockall::mock! {
        pub RepositorySet {}
        impl RepositorySetInterface for RepositorySet {
            fn find_packages(
                &self,
                name: &BStr,
                constraint: Option<AnyConstraint>,
                flags: i64,
            ) -> anyhow::Result<Vec<BasePackageHandle>>;
        }
    }
}
use mock_repository_set::MockRepositorySet;

// `RepositorySetInterface` requires `Debug`; mockall does not generate it.
impl std::fmt::Debug for MockRepositorySet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MockRepositorySet")
    }
}

fn into_seam(
    mock: MockRepositorySet,
) -> std::rc::Rc<std::cell::RefCell<dyn RepositorySetInterface>> {
    std::rc::Rc::new(std::cell::RefCell::new(mock))
}

/// Mirrors PHPUnit `assertSame($expected, $best)`: object identity, not value equality.
fn assert_same(
    best: &Option<PackageInterfaceHandle>,
    expected: &PackageInterfaceHandle,
    msg: &BStr,
) {
    let best = best.as_ref().unwrap_or_else(|| {
        panic!(
            "{msg}: expected Some(_), got None",
            msg = msg.display_lossy()
        )
    });
    assert!(best.ptr_eq(expected), "{msg}", msg = msg.display_lossy());
}

/// Mirrors PHPUnit `assertSame()` on lists of packages: object identity, not value equality.
fn assert_same_packages(expected: &[PackageInterfaceHandle], actual: &[PackageInterfaceHandle]) {
    assert!(
        expected.len() == actual.len()
            && expected
                .iter()
                .zip(actual)
                .all(|(expected, actual)| expected.ptr_eq(actual)),
        "expected {expected:?}, got {actual:?}"
    );
}

fn require_link(package_name: &BStr, target: &BStr, pretty_constraint: &BStr) -> Link {
    let parser = VersionParser::new();
    Link::new(
        package_name.to_php_string(),
        target.to_php_string(),
        parser.parse_constraints(pretty_constraint).unwrap(),
        Some(Link::TYPE_REQUIRE.to_owned()),
        Some(pretty_constraint.to_php_string()),
    )
}

fn find_best(
    version_selector: &mut VersionSelector,
    package_name: &BStr,
    preferred_stability: &BStr,
    platform_requirement_filter: Option<
        std::rc::Rc<
            dyn shirabe::filter::platform_requirement_filter::PlatformRequirementFilterInterface,
        >,
    >,
    io: Option<std::rc::Rc<dyn IOInterface>>,
) -> Option<PackageInterfaceHandle> {
    version_selector
        .find_best_candidate(
            bstr::BStr::new(package_name),
            None,
            bstr::BStr::new(preferred_stability),
            platform_requirement_filter,
            0,
            io,
            shirabe::package::version::version_selector::ShowWarnings::Always,
        )
        .unwrap()
}

#[test]
fn test_latest_version_is_returned() {
    let package_name = BStr::new("foo/bar");

    let package1 = get_package("foo/bar", "1.2.1");
    let package2 = get_package("foo/bar", "1.2.2");
    let package3 = get_package("foo/bar", "1.2.0");
    let packages = vec![package1, package2.clone(), package3];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );

    // 1.2.2 should be returned because it's the latest of the returned versions
    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be 1.2.2"),
    );
}

#[test]
fn test_latest_version_is_returned_that_matches_php_requirements() {
    shirabe::php_worker::install();
    let package_name = BStr::new("foo/bar");

    let mut overrides: IndexMap<BString, PhpMixed> = IndexMap::new();
    overrides.insert("php".into(), PhpMixed::string(BString::from("5.5.0")));
    let platform = PlatformRepository::new(vec![], overrides, None, None).unwrap();

    let package0 = get_package("foo/bar", "0.9.0");
    package0.__set_requires(
        IndexMap::from([(
            BString::from("php"),
            require_link(package_name, BStr::new("php"), BStr::new(">=5.6")),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let package1 = get_package("foo/bar", "1.0.0");
    package1.__set_requires(
        IndexMap::from([(
            BString::from("php"),
            require_link(package_name, BStr::new("php"), BStr::new(">=5.4")),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let package2 = get_package("foo/bar", "2.0.0");
    package2.__set_requires(
        IndexMap::from([(
            BString::from("php"),
            require_link(package_name, BStr::new("php"), BStr::new(">=5.6")),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let package3 = get_package("foo/bar", "2.1.0");
    package3.__set_requires(
        IndexMap::from([(
            BString::from("php"),
            require_link(package_name, BStr::new("php"), BStr::new(">=5.6")),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let packages = vec![
        package0,
        package1.clone(),
        package2.clone(),
        package3.clone(),
    ];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(3)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector =
        VersionSelector::new(into_seam(repository_set), Some(&platform), None).unwrap();

    let io = std::rc::Rc::new(
        BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
    );
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        Some(io_dyn),
    );
    assert_same(
        &best,
        &package1,
        BStr::new("Latest version supporting php 5.5 should be returned (1.0.0)"),
    );
    assert_eq!(
        "<warning>Cannot use foo/bar's latest version 2.1.0 as it requires php >=5.6 which is not satisfied by your platform.\n",
        io.get_output()
    );

    let io = std::rc::Rc::new(
        BufferIO::new(
            BString::default(),
            output_interface::VERBOSITY_VERBOSE,
            None,
        )
        .unwrap(),
    );
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        Some(io_dyn),
    );
    assert_same(
        &best,
        &package1,
        BStr::new("Latest version supporting php 5.5 should be returned (1.0.0)"),
    );
    assert_eq!(
        "<warning>Cannot use foo/bar's latest version 2.1.0 as it requires php >=5.6 which is not satisfied by your platform.\n\
         <warning>Cannot use foo/bar 2.0.0 as it requires php >=5.6 which is not satisfied by your platform.\n",
        io.get_output()
    );

    assert_same_packages(
        &[package3.clone(), package2],
        version_selector.get_platform_rejected_candidates(),
    );

    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        Some(PlatformRequirementFilterFactory::ignore_all()),
        None,
    );
    assert_same(
        &best,
        &package3,
        BStr::new("Latest version should be returned when ignoring platform reqs (2.1.0)"),
    );
    assert_same_packages(&[], version_selector.get_platform_rejected_candidates());
}

#[test]
fn test_latest_version_is_returned_that_matches_ext_requirements() {
    shirabe::php_worker::install();
    let package_name = BStr::new("foo/bar");

    let mut overrides: IndexMap<BString, PhpMixed> = IndexMap::new();
    overrides.insert("ext-zip".into(), PhpMixed::string(BString::from("5.3.0")));
    let platform = PlatformRepository::new(vec![], overrides, None, None).unwrap();

    let package1 = get_package("foo/bar", "1.0.0");
    package1.__set_requires(
        IndexMap::from([(
            BString::from("ext-zip"),
            require_link(package_name, BStr::new("ext-zip"), BStr::new("^5.2")),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let package2 = get_package("foo/bar", "2.0.0");
    package2.__set_requires(
        IndexMap::from([(
            BString::from("ext-zip"),
            require_link(package_name, BStr::new("ext-zip"), BStr::new("^5.4")),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let packages = vec![package1.clone(), package2.clone()];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(2)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector =
        VersionSelector::new(into_seam(repository_set), Some(&platform), None).unwrap();

    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(
        &best,
        &package1,
        BStr::new("Latest version supporting ext-zip 5.3.0 should be returned (1.0.0)"),
    );
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        Some(PlatformRequirementFilterFactory::ignore_all()),
        None,
    );
    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be returned when ignoring platform reqs (2.0.0)"),
    );
}

#[test]
fn test_latest_version_is_returned_that_matches_platform_ext() {
    shirabe::php_worker::install();
    let package_name = BStr::new("foo/bar");

    let platform = PlatformRepository::new(vec![], IndexMap::new(), None, None).unwrap();

    let package1 = get_package("foo/bar", "1.0.0");
    let package2 = get_package("foo/bar", "2.0.0");
    package2.__set_requires(
        IndexMap::from([(
            BString::from("ext-barfoo"),
            require_link(package_name, BStr::new("ext-barfoo"), BStr::new("*")),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let packages = vec![package1.clone(), package2.clone()];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(2)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector =
        VersionSelector::new(into_seam(repository_set), Some(&platform), None).unwrap();

    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(
        &best,
        &package1,
        BStr::new("Latest version not requiring ext-barfoo should be returned (1.0.0)"),
    );
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        Some(PlatformRequirementFilterFactory::ignore_all()),
        None,
    );
    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be returned when ignoring platform reqs (2.0.0)"),
    );
}

#[test]
fn test_latest_version_is_returned_that_matches_composer_requirements() {
    shirabe::php_worker::install();
    let package_name = BStr::new("foo/bar");

    let mut overrides: IndexMap<BString, PhpMixed> = IndexMap::new();
    overrides.insert(
        "composer-runtime-api".into(),
        PhpMixed::string(BString::from("1.0.0")),
    );
    let platform = PlatformRepository::new(vec![], overrides, None, None).unwrap();

    let package1 = get_package("foo/bar", "1.0.0");
    package1.__set_requires(
        IndexMap::from([(
            BString::from("composer-runtime-api"),
            require_link(
                package_name,
                BStr::new("composer-runtime-api"),
                BStr::new("^1.0"),
            ),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let package2 = get_package("foo/bar", "1.1.0");
    package2.__set_requires(
        IndexMap::from([(
            BString::from("composer-runtime-api"),
            require_link(
                package_name,
                BStr::new("composer-runtime-api"),
                BStr::new("^2.0"),
            ),
        )])
        .into_iter()
        .collect::<indexmap::IndexMap<_, _>>(),
    );
    let packages = vec![package1.clone(), package2.clone()];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(2)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector =
        VersionSelector::new(into_seam(repository_set), Some(&platform), None).unwrap();

    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(
        &best,
        &package1,
        BStr::new("Latest version supporting composer 1 should be returned (1.0.0)"),
    );
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        Some(PlatformRequirementFilterFactory::ignore_all()),
        None,
    );
    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be returned when ignoring platform reqs (1.1.0)"),
    );
}

#[test]
fn test_most_stable_version_is_returned() {
    let package_name = BStr::new("foo/bar");

    let package1 = get_package("foo/bar", "1.0.0");
    let package2 = get_package("foo/bar", "1.1.0-beta");
    let packages = vec![package1.clone(), package2];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );

    assert_same(
        &best,
        &package1,
        BStr::new("Latest most stable version should be returned (1.0.0)"),
    );
}

#[test]
fn test_most_stable_version_is_returned_regardless_of_order() {
    let package_name = BStr::new("foo/bar");

    let package1 = get_package("foo/bar", "2.x-dev");
    let package2 = get_package("foo/bar", "2.0.0-beta3");
    let packages = vec![package1, package2.clone()];
    let reversed: Vec<PackageInterfaceHandle> = packages.iter().rev().cloned().collect();

    let mut repository_set = MockRepositorySet::new();
    let mut seq = mockall::Sequence::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .in_sequence(&mut seq)
        .returning_st(move |_, _, _| Ok(packages.clone()));
    repository_set
        .expect_find_packages()
        .times(1)
        .in_sequence(&mut seq)
        .returning_st(move |_, _, _| Ok(reversed.clone()));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(
        &best,
        &package2,
        BStr::new("Expecting 2.0.0-beta3, cause beta is more stable than dev"),
    );

    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(
        &best,
        &package2,
        BStr::new("Expecting 2.0.0-beta3, cause beta is more stable than dev"),
    );
}

#[test]
fn test_highest_version_is_returned() {
    let package_name = BStr::new("foo/bar");

    let package1 = get_package("foo/bar", "1.0.0");
    let package2 = get_package("foo/bar", "1.1.0-beta");
    let packages = vec![package1, package2.clone()];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("dev"),
        None,
        None,
    );

    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be returned (1.1.0-beta)"),
    );
}

#[test]
fn test_highest_version_matching_stability_is_returned() {
    let package_name = BStr::new("foo/bar");

    let package1 = get_package("foo/bar", "1.0.0");
    let package2 = get_package("foo/bar", "1.1.0-beta");
    let package3 = get_package("foo/bar", "1.2.0-alpha");
    let packages = vec![package1, package2.clone(), package3];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("beta"),
        None,
        None,
    );

    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be returned (1.1.0-beta)"),
    );
}

#[test]
fn test_most_stable_unstable_version_is_returned() {
    let package_name = BStr::new("foo/bar");

    let package2 = get_package("foo/bar", "1.1.0-beta");
    let package3 = get_package("foo/bar", "1.2.0-alpha");
    let packages = vec![package2.clone(), package3];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("stable"),
        None,
        None,
    );

    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be returned (1.1.0-beta)"),
    );
}

#[test]
fn test_default_branch_alias_is_never_returned() {
    let package_name = BStr::new("foo/bar");

    let package = get_package("foo/bar", "1.1.0-beta");
    let package2 = get_package("foo/bar", "dev-main");
    let package2_complete = CompletePackageHandle::from_rc_unchecked(package2.as_rc().clone());
    let package2_alias: PackageInterfaceHandle = CompleteAliasPackageHandle::new(
        package2_complete,
        VersionParser::DEFAULT_BRANCH_ALIAS.to_owned(),
        VersionParser::DEFAULT_BRANCH_ALIAS.to_owned(),
    )
    .unwrap()
    .into();
    let packages = vec![package, package2_alias];

    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        package_name,
        BStr::new("dev"),
        None,
        None,
    );

    assert_same(
        &best,
        &package2,
        BStr::new("Latest version should be returned (dev-main)"),
    );
}

#[test]
fn test_false_returned_on_no_packages() {
    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .times(1)
        .returning_st(|_, _, _| Ok(vec![]));

    let mut version_selector = VersionSelector::new(into_seam(repository_set), None, None).unwrap();
    let best = find_best(
        &mut version_selector,
        BStr::new("foobaz"),
        BStr::new("stable"),
        None,
        None,
    );
    assert!(best.is_none(), "No versions are available returns false");
}

#[test]
fn test_find_recommended_require_version() {
    shirabe::php_worker::install();
    let php = shirabe_php_rpc::get_php_version().unwrap();
    let php_version = bformat!("{}.{}.{}", php.major, php.minor, php.release);
    // real version, expected recommendation, [branch-alias], [pkg name]
    let cases: Vec<(BString, &BStr, Option<&BStr>, &BStr)> = vec![
        (
            BString::from("1.2.1"),
            BStr::new("^1.2"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("1.2"),
            BStr::new("^1.2"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("v1.2.1"),
            BStr::new("^1.2"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("3.1.2-pl2"),
            BStr::new("^3.1"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("3.1.2-patch"),
            BStr::new("^3.1"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("2.0-beta.1"),
            BStr::new("^2.0@beta"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("3.1.2-alpha5"),
            BStr::new("^3.1@alpha"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("3.0-RC2"),
            BStr::new("^3.0@RC"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("0.1.0"),
            BStr::new("^0.1.0"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("0.1.3"),
            BStr::new("^0.1.3"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("0.0.3"),
            BStr::new("^0.0.3"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("0.0.3-alpha"),
            BStr::new("^0.0.3@alpha"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("0.0.3.4-alpha"),
            BStr::new("^0.0.3@alpha"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("3.0.0.2-RC2"),
            BStr::new("^3.0@RC"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("1.2.1.1020402"),
            BStr::new("^1.2"),
            None,
            BStr::new("foo/bar"),
        ),
        // date-based versions are not touched at all
        (
            BString::from("v20121020"),
            BStr::new("v20121020"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("v20121020.2"),
            BStr::new("v20121020.2"),
            None,
            BStr::new("foo/bar"),
        ),
        // dev packages without alias are not touched at all
        (
            BString::from("dev-master"),
            BStr::new("dev-master"),
            None,
            BStr::new("foo/bar"),
        ),
        (
            BString::from("3.1.2-dev"),
            BStr::new("3.1.2-dev"),
            None,
            BStr::new("foo/bar"),
        ),
        // dev packages with alias inherit the alias
        (
            BString::from("dev-master"),
            BStr::new("^2.1@dev"),
            Some(BStr::new("2.1.x-dev")),
            BStr::new("foo/bar"),
        ),
        (
            BString::from("dev-master"),
            BStr::new("^2.1@dev"),
            Some(BStr::new("2.1-dev")),
            BStr::new("foo/bar"),
        ),
        (
            BString::from("dev-master"),
            BStr::new("^2.1@dev"),
            Some(BStr::new("2.1.3.x-dev")),
            BStr::new("foo/bar"),
        ),
        (
            BString::from("dev-master"),
            BStr::new("^2.0@dev"),
            Some(BStr::new("2.x-dev")),
            BStr::new("foo/bar"),
        ),
        (
            BString::from("dev-master"),
            BStr::new("^0.3.0@dev"),
            Some(BStr::new("0.3.x-dev")),
            BStr::new("foo/bar"),
        ),
        (
            BString::from("dev-master"),
            BStr::new("^0.0.3@dev"),
            Some(BStr::new("0.0.3.x-dev")),
            BStr::new("foo/bar"),
        ),
        (
            BString::from("dev-master"),
            BStr::new("dev-master"),
            Some(VersionParser::DEFAULT_BRANCH_ALIAS),
            BStr::new("foo/bar"),
        ),
        // numeric alias
        (
            BString::from("3.x-dev"),
            BStr::new("^3.0@dev"),
            Some(BStr::new("3.0.x-dev")),
            BStr::new("foo/bar"),
        ),
        (
            BString::from("3.x-dev"),
            BStr::new("^3.0@dev"),
            Some(BStr::new("3.0-dev")),
            BStr::new("foo/bar"),
        ),
        // ext in sync with php
        (php_version, BStr::new("*"), None, BStr::new("ext-filter")),
        // ext versioned individually
        (
            BString::from("3.0.5"),
            BStr::new("^3.0"),
            None,
            BStr::new("ext-xdebug"),
        ),
    ];

    let version_parser = VersionParser::new();
    for (pretty_version, expected_version, branch_alias, package_name) in &cases {
        let repository_set = MockRepositorySet::new();
        let mut version_selector =
            VersionSelector::new(into_seam(repository_set), None, None).unwrap();

        let package = PackageHandle::new(
            package_name.to_php_string(),
            version_parser.normalize(pretty_version, None).unwrap(),
            pretty_version.clone(),
        );

        if let Some(branch_alias) = branch_alias {
            let mut alias_map: IndexMap<BString, PhpMixed> = IndexMap::new();
            alias_map.insert(
                pretty_version.as_bstr().into(),
                PhpMixed::string(branch_alias.to_php_string()),
            );
            let mut extra: IndexMap<BString, PhpMixed> = IndexMap::new();
            extra.insert("branch-alias".into(), PhpMixed::Array(alias_map));
            package.__set_extra(extra);
        }

        let recommended = version_selector
            .find_recommended_require_version(package.into())
            .unwrap();

        // assert that the recommended version is what we expect
        assert_eq!(
            *expected_version, recommended,
            "pretty_version {pretty_version:?}"
        );
    }
}

fn dated_package(
    name: impl AsRef<[u8]>,
    version: impl AsRef<[u8]>,
    release_age: Option<chrono::Duration>,
    published_age: Option<chrono::Duration>,
) -> PackageInterfaceHandle {
    let package = get_package(name, version)
        .as_complete_package()
        .expect("getPackage() creates a CompletePackage");
    if let Some(release_age) = release_age {
        package.set_release_date(Some(date_time_immutable_now() - release_age));
    }
    if let Some(published_age) = published_age {
        package.set_published_date(Some(date_time_immutable_now() - published_age));
    }

    package.into()
}

fn published(version: impl AsRef<[u8]>, published_age: chrono::Duration) -> PackageInterfaceHandle {
    dated_package("foo/bar", version, None, Some(published_age))
}

fn repository_set_returning(packages: Vec<PackageInterfaceHandle>) -> MockRepositorySet {
    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .returning_st(move |_, _, _| Ok(packages.clone()));
    repository_set
}

fn cooldown(
    period: i64,
    block: bool,
    ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
) -> CooldownPolicyConfig {
    CooldownPolicyConfig::new(
        block,
        list_policy_config::AUDIT_IGNORE.to_owned(),
        ignore,
        Some(period),
    )
}

fn seven_days() -> CooldownPolicyConfig {
    cooldown(7 * 24 * 3600, true, IndexMap::new())
}

#[test]
fn test_latest_version_within_cooldown_is_skipped() {
    let old = dated_package("foo/bar", "1.2.1", Some(chrono::Duration::days(30)), None);
    let new = published("1.2.2", chrono::Duration::hours(23));

    let packages = vec![old.clone(), new];
    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .withf(|name, constraint, _| name == "foo/bar" && constraint.is_none())
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let io = std::rc::Rc::new(
        BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
    );
    let mut version_selector =
        VersionSelector::new(into_seam(repository_set), None, Some(seven_days())).unwrap();
    let best = find_best(
        &mut version_selector,
        BStr::new("foo/bar"),
        BStr::new("stable"),
        None,
        Some(io.clone()),
    );

    assert_same(&best, &old, BStr::new(""));
    let output = io.get_output();
    assert!(
        output.contains_str("Cannot use foo/bar's latest version 1.2.2 as it is still in the cooldown period configured in \"policy.cooldown\" (available in 6 days)."),
        "{output:?}"
    );
}

#[test]
fn test_withheld_version_below_the_selected_one_is_not_reported() {
    let major = dated_package("foo/bar", "2.0.0", Some(chrono::Duration::days(30)), None);
    let backport = published("1.9.5", chrono::Duration::hours(23));

    let packages = vec![backport, major.clone()];
    let mut repository_set = MockRepositorySet::new();
    repository_set
        .expect_find_packages()
        .withf(|name, constraint, _| name == "foo/bar" && constraint.is_none())
        .times(1)
        .returning_st(move |_, _, _| Ok(packages.clone()));

    let io = std::rc::Rc::new(
        BufferIO::new(
            BString::default(),
            output_interface::VERBOSITY_VERBOSE,
            None,
        )
        .unwrap(),
    );
    let mut version_selector =
        VersionSelector::new(into_seam(repository_set), None, Some(seven_days())).unwrap();
    let best = find_best(
        &mut version_selector,
        BStr::new("foo/bar"),
        BStr::new("stable"),
        None,
        Some(io.clone()),
    );

    assert_same(&best, &major, BStr::new(""));
    assert_eq!("", io.get_output());
}

#[test]
fn test_dev_and_ignored_versions_are_not_subject_to_cooldown() {
    let dev = dated_package(
        "foo/bar",
        "dev-main",
        Some(chrono::Duration::hours(1)),
        None,
    );
    let ignored = dated_package("foo/baz", "2.0.0", None, Some(chrono::Duration::hours(1)));

    let mut repository_set = MockRepositorySet::new();
    for (package_name, package) in [("foo/bar", &dev), ("foo/baz", &ignored)] {
        let packages = vec![package.clone()];
        repository_set
            .expect_find_packages()
            .withf(move |name, constraint, flags| {
                name == package_name && constraint.is_none() && *flags == 0
            })
            .returning_st(move |_, _, _| Ok(packages.clone()));
    }

    let cooldown = cooldown(
        7 * 24 * 3600,
        true,
        IndexMap::from([(
            BString::from("foo/baz"),
            vec![IgnorePackageRule::new(
                "foo/baz".into(),
                MatchAllConstraint::new(None).into(),
                Some("trusted".into()),
                true,
                true,
            )],
        )]),
    );
    let mut version_selector =
        VersionSelector::new(into_seam(repository_set), None, Some(cooldown)).unwrap();

    let best = find_best(
        &mut version_selector,
        BStr::new("foo/bar"),
        BStr::new("dev"),
        None,
        None,
    );
    assert_same(&best, &dev, BStr::new(""));
    let best = find_best(
        &mut version_selector,
        BStr::new("foo/baz"),
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(&best, &ignored, BStr::new(""));
}

#[test]
fn test_all_versions_within_cooldown_yield_no_candidate() {
    let new = published("1.2.2", chrono::Duration::hours(1));

    let mut version_selector = VersionSelector::new(
        into_seam(repository_set_returning(vec![new])),
        None,
        Some(seven_days()),
    )
    .unwrap();

    let best = find_best(
        &mut version_selector,
        BStr::new("foo/bar"),
        BStr::new("stable"),
        None,
        None,
    );
    assert!(best.is_none(), "{best:?}");
}

#[test]
fn test_first_clearing_withheld_candidate_is_the_oldest() {
    let older = published("1.2.1", chrono::Duration::days(5));
    let newer = published("1.2.2", chrono::Duration::hours(1));

    let mut version_selector = VersionSelector::new(
        into_seam(repository_set_returning(vec![older.clone(), newer])),
        None,
        Some(seven_days()),
    )
    .unwrap();

    let best = find_best(
        &mut version_selector,
        BStr::new("foo/bar"),
        BStr::new("stable"),
        None,
        None,
    );
    assert!(best.is_none(), "{best:?}");
    let withheld = version_selector
        .get_first_clearing_withheld_candidate()
        .unwrap();
    assert!(older.ptr_eq(&withheld.package));
}

#[test]
fn test_cooldown_is_not_applied_when_blocking_is_disabled() {
    let new = published("1.2.2", chrono::Duration::hours(1));

    let mut version_selector = VersionSelector::new(
        into_seam(repository_set_returning(vec![new.clone()])),
        None,
        Some(cooldown(7 * 24 * 3600, false, IndexMap::new())),
    )
    .unwrap();

    let best = find_best(
        &mut version_selector,
        BStr::new("foo/bar"),
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(&best, &new, BStr::new(""));
}

#[test]
fn test_every_withheld_candidate_is_reported() {
    let old = published("1.2.1", chrono::Duration::days(30));
    let recent = published("1.2.2", chrono::Duration::days(2));
    let newest = published("1.3.0", chrono::Duration::days(1));

    let mut version_selector = VersionSelector::new(
        into_seam(repository_set_returning(vec![
            old.clone(),
            recent.clone(),
            newest.clone(),
        ])),
        None,
        Some(seven_days()),
    )
    .unwrap();

    let best = find_best(
        &mut version_selector,
        BStr::new("foo/bar"),
        BStr::new("stable"),
        None,
        None,
    );
    assert_same(&best, &old, BStr::new(""));
    assert_same_packages(
        &[newest, recent.clone()],
        &version_selector
            .get_withheld_candidates()
            .iter()
            .map(|withheld| withheld.package.clone())
            .collect::<Vec<_>>(),
    );
    assert_same_packages(
        &[recent],
        &version_selector
            .get_first_clearing_withheld_candidate()
            .map(|withheld| withheld.package.clone())
            .into_iter()
            .collect::<Vec<_>>(),
    );
}

#[test]
fn test_composer_repository_version_without_published_time_is_rejected() {
    let pkg = dated_package("foo/bar", "1.2.2", Some(chrono::Duration::days(30)), None);
    let home = get_unique_tmp_directory();
    let config = ConfigStubBuilder::new()
        .with("home", PhpMixed::string(path_to_bytes(home.path())))
        .build();
    let (http_downloader, _guard) =
        get_http_downloader_mock(vec![], true, HttpDownloaderMockHandler::default());
    let repository = RepositoryInterfaceHandle::new(
        ComposerRepository::new(
            IndexMap::from([(
                BString::from("url"),
                PhpMixed::string("https://repo.example.org"),
            )]),
            std::rc::Rc::new(NullIO::new()),
            &config,
            http_downloader,
            None,
        )
        .unwrap(),
    );
    pkg.set_repository(repository.clone()).unwrap();

    let mut version_selector = VersionSelector::new(
        into_seam(repository_set_returning(vec![pkg])),
        None,
        Some(seven_days()),
    )
    .unwrap();

    let err = version_selector
        .find_best_candidate(
            BStr::new("foo/bar"),
            None,
            BStr::new("stable"),
            None,
            0,
            None,
            shirabe::package::version::version_selector::ShowWarnings::Always,
        )
        .unwrap_err();
    let exception = err.catch::<RuntimeException>().unwrap();
    assert!(
        exception.get_message().contains_str(
            "foo/bar 1.2.2 from composer repo (https://repo.example.org) has no published-time"
        ),
        "{:?}",
        exception.get_message()
    );
}
