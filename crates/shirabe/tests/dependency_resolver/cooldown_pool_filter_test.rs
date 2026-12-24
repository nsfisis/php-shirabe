//! ref: composer/tests/Composer/Test/DependencyResolver/CooldownPoolFilterTest.php sha1:b4f49dcd59db7c90166601966c7efd8ada525419

use crate::http_downloader_mock::get_http_downloader_mock;
use crate::test_case::get_unique_tmp_directory;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::dependency_resolver::{
    CooldownInfo, CooldownPoolFilter, PolicyRemovalReason, Pool, Request,
};
use shirabe::filter_list::FilterListEntry;
use shirabe::io::NullIO;
use shirabe::package::{
    AliasPackageHandle, Link, PackageHandle, PackageInterfaceHandle, RootPackageHandle,
};
use shirabe::policy::{CooldownPolicyConfig, IgnorePackageRule, list_policy_config};
use shirabe::repository::{ArrayRepository, ComposerRepository, RepositoryInterfaceHandle};
use shirabe::util::HttpDownloaderMockHandler;
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, bformat, date_create, date_time_immutable_now,
    path_to_bytes, php_str,
};
use shirabe_semver::constraint::{MatchAllConstraint, SimpleConstraint};

const DAY: i64 = 24 * 3600;
const NOW: &BStr = php_str(b"2026-01-15 12:00:00");
/// One day before `NOW`
const YESTERDAY: &BStr = php_str(b"2026-01-14 12:00:00");

fn date(date: impl AsRef<[u8]>) -> chrono::DateTime<chrono::FixedOffset> {
    date_create(date).unwrap()
}

fn cooldown(
    period: Option<i64>,
    ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
) -> CooldownPolicyConfig {
    CooldownPolicyConfig::new(
        true,
        list_policy_config::AUDIT_IGNORE.to_owned(),
        ignore,
        period,
    )
}

fn filter_at_now(period: i64) -> CooldownPoolFilter {
    CooldownPoolFilter::new(cooldown(Some(period), IndexMap::new()), Some(date(NOW)))
}

fn ignore_internal() -> IndexMap<BString, Vec<IgnorePackageRule>> {
    IndexMap::from([(
        BString::from("internal/*"),
        vec![IgnorePackageRule::new(
            "internal/*".into(),
            MatchAllConstraint::new(None).into(),
            Some("Internal packages".into()),
            true,
            true,
        )],
    )])
}

fn package(
    name: impl Into<BString>,
    pretty_version: impl Into<BString>,
    release_date: Option<&BStr>,
) -> PackageHandle {
    let pretty_version = pretty_version.into();
    let version = if pretty_version.starts_with_str("dev-") {
        pretty_version.clone()
    } else {
        bformat!("{pretty_version}.0")
    };
    let package = PackageHandle::new(name.into(), version, pretty_version);
    if let Some(release_date) = release_date {
        package.set_release_date(Some(date(release_date)));
    }

    package
}

fn pool(packages: Vec<PackageInterfaceHandle>) -> Pool {
    Pool::new(
        packages,
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    )
}

fn filter(filter: &mut CooldownPoolFilter, packages: Vec<PackageInterfaceHandle>) -> Pool {
    filter.filter(pool(packages), &Request::new(None)).unwrap()
}

/// Mirrors PHPUnit `assertSame()` on lists of packages: object identity, not value equality.
fn assert_same_packages(expected: &[PackageInterfaceHandle], pool: &Pool) {
    let actual = pool.get_packages();
    assert!(
        expected.len() == actual.len()
            && expected
                .iter()
                .zip(actual)
                .all(|(expected, actual)| expected.ptr_eq(actual)),
        "expected {expected:?}, got {actual:?}"
    );
}

fn get_cooldown_info(
    pool: &Pool,
    package_name: impl AsRef<[u8]>,
    version: impl AsRef<[u8]>,
) -> Option<&CooldownInfo> {
    pool.get_policy_removal_reason(BStr::new(&package_name), BStr::new(&version))
        .and_then(|reason| reason.get_cooldown_info())
}

fn get_removal_type(
    pool: &Pool,
    package_name: impl AsRef<[u8]>,
    version: impl AsRef<[u8]>,
) -> Option<&'static BStr> {
    pool.get_policy_removal_reason(BStr::new(&package_name), BStr::new(&version))
        .map(|reason| reason.get_type())
}

fn create_composer_repository(require_published_time: bool) -> RepositoryInterfaceHandle {
    let (http_downloader, _guard) =
        get_http_downloader_mock(vec![], true, HttpDownloaderMockHandler::default());
    let (config, _home) = create_config();

    RepositoryInterfaceHandle::new(
        ComposerRepository::new(
            IndexMap::from([
                (
                    BString::from("url"),
                    PhpMixed::string("https://repo.example.org"),
                ),
                (
                    BString::from("require-published-time"),
                    PhpMixed::Bool(require_published_time),
                ),
            ]),
            std::rc::Rc::new(NullIO::new()),
            &config,
            http_downloader,
            None,
        )
        .unwrap(),
    )
}

/// Mirrors `FactoryMock::createConfig()`.
fn create_config() -> (Config, tempfile::TempDir) {
    let home = get_unique_tmp_directory();
    let config = Config::new(true, None);
    config.merge(
        &IndexMap::from([
            (
                BString::from("config"),
                PhpMixed::Array(IndexMap::from([(
                    BString::from("home"),
                    PhpMixed::string(path_to_bytes(home.path())),
                )])),
            ),
            (
                BString::from("repositories"),
                PhpMixed::Array(IndexMap::from([(
                    BString::from("packagist"),
                    PhpMixed::Bool(false),
                )])),
            ),
        ]),
        Config::SOURCE_UNKNOWN,
    );
    (config, home)
}

#[test]
fn test_filter_new_packages() {
    let mut filter = filter_at_now(7 * DAY);

    let old_package = package(
        "vendor/pkg",
        "1.0.0",
        Some(BStr::new("2026-01-01 12:00:00")),
    );
    // 1 day old
    let new_package = package("vendor/pkg", "2.0.0", Some(YESTERDAY));

    let filtered_pool = self::filter(
        &mut filter,
        vec![old_package.clone().into(), new_package.into()],
    );

    assert_same_packages(&[old_package.into()], &filtered_pool);
    assert_eq!(
        Some(PolicyRemovalReason::COOLDOWN),
        get_removal_type(&filtered_pool, "vendor/pkg", "2.0.0.0")
    );
}

#[test]
fn test_available_in_reports_total_days_for_long_waits_spanning_multiple_months() {
    // 60-day cooldown; released 1 day ago -> available in 59 days
    let mut filter = filter_at_now(60 * DAY);

    let package = package("vendor/pkg", "2.0.0", Some(YESTERDAY));

    let filtered_pool = self::filter(&mut filter, vec![package.into()]);

    let info = get_cooldown_info(&filtered_pool, "vendor/pkg", "2.0.0.0").unwrap();
    assert_eq!("59 days", info.available_in);
}

#[test]
fn test_published_date_takes_precedence_over_release_date() {
    let mut filter = filter_at_now(7 * DAY);

    // Author-controlled `time` claims the version is old enough, but the
    // server-set published date shows it is actually brand new -> withheld
    let package = package(
        "vendor/pkg",
        "2.0.0",
        Some(BStr::new("2025-01-01 12:00:00")),
    );
    package.set_published_date(Some(date(YESTERDAY)));

    let filtered_pool = self::filter(&mut filter, vec![package.into()]);

    assert!(filtered_pool.get_packages().is_empty());
    let info = get_cooldown_info(&filtered_pool, "vendor/pkg", "2.0.0.0").unwrap();
    assert_eq!("published-time", info.source);
}

#[test]
fn test_falls_back_to_release_date_when_no_published_date() {
    let mut filter = filter_at_now(7 * DAY);

    // no published date
    let package = package("vendor/pkg", "2.0.0", Some(YESTERDAY));

    let filtered_pool = self::filter(&mut filter, vec![package.into()]);

    assert!(filtered_pool.get_packages().is_empty());
    let info = get_cooldown_info(&filtered_pool, "vendor/pkg", "2.0.0.0").unwrap();
    assert_eq!("time", info.source);
}

#[test]
fn test_ignored_packages_are_not_filtered() {
    let mut filter =
        CooldownPoolFilter::new(cooldown(Some(7 * DAY), ignore_internal()), Some(date(NOW)));

    let new_package: PackageInterfaceHandle =
        package("internal/pkg", "1.0.0", Some(YESTERDAY)).into();

    let filtered_pool = self::filter(&mut filter, vec![new_package.clone()]);

    assert_same_packages(&[new_package], &filtered_pool);
    assert_eq!(
        None,
        get_removal_type(&filtered_pool, "internal/pkg", "1.0.0.0")
    );
}

#[test]
fn test_ignore_rule_does_not_apply_to_packages_replacing_the_ignored_name() {
    let mut filter =
        CooldownPoolFilter::new(cooldown(Some(7 * DAY), ignore_internal()), Some(date(NOW)));

    let replacer = package("evil/pkg", "2.0.0", Some(YESTERDAY));
    replacer.__set_replaces(IndexMap::<_, _>::from([(
        BString::from("internal/pkg"),
        Link::new(
            "evil/pkg".into(),
            "internal/pkg".into(),
            MatchAllConstraint::new(None).into(),
            Some(Link::TYPE_REPLACE.to_owned()),
            Some("*".into()),
        ),
    )]));

    let filtered_pool = self::filter(&mut filter, vec![replacer.into()]);

    assert_same_packages(&[], &filtered_pool);
    assert_eq!(
        Some(PolicyRemovalReason::COOLDOWN),
        get_removal_type(&filtered_pool, "evil/pkg", "2.0.0.0")
    );
}

#[test]
fn test_dev_versions_are_not_filtered() {
    let mut filter = filter_at_now(7 * DAY);

    let dev_package: PackageInterfaceHandle =
        package("vendor/pkg", "dev-main", Some(YESTERDAY)).into();

    let filtered_pool = self::filter(&mut filter, vec![dev_package.clone()]);

    assert_same_packages(&[dev_package], &filtered_pool);
}

#[test]
fn test_packages_without_release_date_are_not_filtered() {
    let mut filter = filter_at_now(7 * DAY);

    // No release date set
    let package: PackageInterfaceHandle = package("vendor/pkg", "1.0.0", None).into();

    let filtered_pool = self::filter(&mut filter, vec![package.clone()]);

    assert_same_packages(&[package], &filtered_pool);
}

#[test]
fn test_disabled_config_does_not_filter() {
    let mut filter = CooldownPoolFilter::new(cooldown(None, IndexMap::new()), None);

    let new_package: PackageHandle = package("vendor/pkg", "1.0.0", None);
    new_package.set_release_date(Some(date_time_immutable_now()));
    let new_package: PackageInterfaceHandle = new_package.into();

    let filtered_pool = self::filter(&mut filter, vec![new_package.clone()]);

    assert_same_packages(&[new_package], &filtered_pool);
}

#[test]
fn test_zero_config_does_not_filter() {
    let mut filter = CooldownPoolFilter::new(cooldown(Some(0), IndexMap::new()), None);

    let new_package: PackageHandle = package("vendor/pkg", "1.0.0", None);
    new_package.set_release_date(Some(date_time_immutable_now()));
    let new_package: PackageInterfaceHandle = new_package.into();

    let filtered_pool = self::filter(&mut filter, vec![new_package.clone()]);

    assert_same_packages(&[new_package], &filtered_pool);
}

#[test]
fn test_cooldown_info_is_stored() {
    let mut filter = filter_at_now(7 * DAY);

    let new_package = package("vendor/pkg", "2.0.0", Some(YESTERDAY));

    let filtered_pool = self::filter(&mut filter, vec![new_package.into()]);

    assert!(filtered_pool.get_packages().is_empty());

    let release_age_info = get_cooldown_info(&filtered_pool, "vendor/pkg", "2.0.0.0").unwrap();
    assert_eq!(
        "2.0.0",
        filtered_pool.get_policy_removed_versions(BStr::new("vendor/pkg"), None)[B("2.0.0.0")]
            .get_pretty_version()
    );
    // The two array keys that PHP looks up are fields of CooldownInfo.
    let CooldownInfo {
        release_date: _,
        available_in: _,
        source: _,
    } = release_age_info;
}

#[test]
fn test_old_enough_packages_are_kept() {
    let mut filter = filter_at_now(DAY);

    // 2 days old
    let old_enough_package: PackageInterfaceHandle = package(
        "vendor/pkg",
        "1.0.0",
        Some(BStr::new("2026-01-13 12:00:00")),
    )
    .into();

    let filtered_pool = self::filter(&mut filter, vec![old_enough_package.clone()]);

    assert_same_packages(&[old_enough_package], &filtered_pool);
}

#[test]
fn test_exactly_at_cutoff_is_not_filtered() {
    let mut filter = filter_at_now(DAY);

    // Package released exactly 24 hours ago is old enough and must be kept
    let exact_cutoff_package: PackageInterfaceHandle =
        package("vendor/pkg", "1.0.0", Some(YESTERDAY)).into();

    let filtered_pool = self::filter(&mut filter, vec![exact_cutoff_package.clone()]);

    // Package at exact cutoff should be kept (it's exactly old enough)
    assert_same_packages(&[exact_cutoff_package], &filtered_pool);
}

#[test]
fn test_root_package_not_filtered() {
    let mut filter = filter_at_now(7 * DAY);

    // Create a root package that would normally be filtered (too new)
    let root_package =
        RootPackageHandle::new("my/project".into(), "1.0.0.0".into(), "1.0.0".into());
    // 1 day old
    root_package.set_release_date(Some(date(YESTERDAY)));
    let root_package: PackageInterfaceHandle = root_package.into();

    let filtered_pool = self::filter(&mut filter, vec![root_package.clone()]);

    // Root packages should never be filtered
    assert_same_packages(&[root_package], &filtered_pool);
}

#[test]
fn test_platform_packages_not_filtered() {
    let mut filter = filter_at_now(7 * DAY);

    // Create platform packages that would normally be filtered
    let packages: Vec<PackageInterfaceHandle> = vec![
        package("php", "8.3.0", Some(YESTERDAY)).into(),
        package("ext-json", "8.3.0", Some(YESTERDAY)).into(),
        package("lib-openssl", "3.0.0", Some(YESTERDAY)).into(),
    ];

    let filtered_pool = self::filter(&mut filter, packages.clone());

    // Platform packages should never be filtered
    assert_eq!(3, filtered_pool.get_packages().len());
    for package in &packages {
        assert!(
            filtered_pool
                .get_packages()
                .iter()
                .any(|kept| kept.ptr_eq(package))
        );
    }
}

#[test]
fn test_locked_packages_not_filtered() {
    let mut filter = filter_at_now(7 * DAY);

    // Create a package that would normally be filtered
    let locked_package: PackageInterfaceHandle =
        package("vendor/pkg", "1.0.0", Some(YESTERDAY)).into();

    // Create request with the package as locked
    let mut request = Request::new(None);
    request.lock_package(locked_package.clone());

    let filtered_pool = filter
        .filter(pool(vec![locked_package.clone()]), &request)
        .unwrap();

    // Locked packages should never be filtered
    assert_same_packages(&[locked_package], &filtered_pool);
}

fn replace_link() -> IndexMap<BString, Link> {
    IndexMap::from([(
        BString::from("vendor/replaced"),
        Link::new(
            "vendor/pkg".into(),
            "vendor/replaced".into(),
            SimpleConstraint::new("==", BString::from("2.0.0.0"), None).into(),
            Some(Link::TYPE_REPLACE.to_owned()),
            Some("2.0.0".into()),
        ),
    )])
}

#[test]
fn test_package_with_multiple_names_tracked_correctly() {
    let mut filter = filter_at_now(7 * DAY);

    let new_package = package("vendor/pkg", "2.0.0", Some(YESTERDAY));
    new_package.__set_replaces(replace_link());

    let filtered_pool = self::filter(&mut filter, vec![new_package.into()]);

    assert!(filtered_pool.get_packages().is_empty());

    // Replaced names are part of getNames(false), so a requirement on either name explains the cooldown
    assert_eq!(
        Some(PolicyRemovalReason::COOLDOWN),
        get_removal_type(&filtered_pool, "vendor/pkg", "2.0.0.0")
    );
    assert_eq!(
        Some(PolicyRemovalReason::COOLDOWN),
        get_removal_type(&filtered_pool, "vendor/replaced", "2.0.0.0")
    );
    // while the primary name is kept so output can list the package once
    assert!(get_cooldown_info(&filtered_pool, "vendor/replaced", "2.0.0.0").is_some());
    assert_eq!(
        "vendor/pkg",
        filtered_pool.get_policy_removed_versions(BStr::new("vendor/replaced"), None)[B("2.0.0.0")]
            .get_package_name()
    );
}

#[test]
fn test_replacer_does_not_hide_the_reason_of_the_package_it_replaces() {
    let mut filter = filter_at_now(7 * DAY);

    let replacer = package("vendor/pkg", "2.0.0", Some(YESTERDAY));
    replacer.__set_replaces(replace_link());

    // an earlier filter removed vendor/replaced 2.0.0 itself
    let pool = Pool::new(
        vec![replacer.into()],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::from([(
            BString::from("vendor/replaced"),
            IndexMap::from([(
                BString::from("2.0.0.0"),
                std::rc::Rc::new(PolicyRemovalReason::filter_list(
                    "vendor/replaced".into(),
                    "2.0.0".into(),
                    vec![std::rc::Rc::new(FilterListEntry::new(
                        "vendor/replaced".into(),
                        MatchAllConstraint::new(None).into(),
                        "malware".into(),
                        None,
                        None,
                        None,
                        None,
                    ))],
                )),
            )]),
        )]),
    );
    let filtered_pool = filter.filter(pool, &Request::new(None)).unwrap();

    assert_eq!(
        Some(PolicyRemovalReason::COOLDOWN),
        get_removal_type(&filtered_pool, "vendor/pkg", "2.0.0.0")
    );
    assert_eq!(
        Some(PolicyRemovalReason::FILTER_LIST),
        get_removal_type(&filtered_pool, "vendor/replaced", "2.0.0.0")
    );
}

#[test]
fn test_dev_alias_is_kept_together_with_its_dev_target() {
    let mut filter = filter_at_now(7 * DAY);

    // "dev-main as 1.0.0": the alias reports a stable version while the branch commit is recent
    let branch = package("vendor/pkg", "dev-main", Some(YESTERDAY));
    let alias: PackageInterfaceHandle =
        AliasPackageHandle::new(branch.clone(), "1.0.0.0".into(), "1.0.0".into())
            .unwrap()
            .into();
    let branch: PackageInterfaceHandle = branch.into();

    let filtered_pool = self::filter(&mut filter, vec![branch.clone(), alias.clone()]);

    assert_same_packages(&[branch, alias], &filtered_pool);
}

#[test]
fn test_alias_of_withheld_version_is_withheld_too() {
    let mut filter = filter_at_now(7 * DAY);

    // "2.0.0 as 2.0.x-dev": the alias is a dev version but requires the withheld base
    let base = package("vendor/pkg", "2.0.0", Some(YESTERDAY));
    let alias = AliasPackageHandle::new(
        base.clone(),
        "2.0.9999999.9999999-dev".into(),
        "2.0.x-dev".into(),
    )
    .unwrap();

    let filtered_pool = self::filter(&mut filter, vec![base.into(), alias.into()]);

    assert_same_packages(&[], &filtered_pool);
    assert_eq!(
        Some(PolicyRemovalReason::COOLDOWN),
        get_removal_type(&filtered_pool, "vendor/pkg", "2.0.0.0")
    );
    assert_eq!(
        Some(PolicyRemovalReason::COOLDOWN),
        get_removal_type(&filtered_pool, "vendor/pkg", "2.0.9999999.9999999-dev")
    );
}

#[test]
fn test_composer_repository_version_without_published_time_is_rejected() {
    let mut filter = filter_at_now(7 * DAY);

    // an old author-supplied time does not help, only the repository can vouch for the age
    let package = package(
        "vendor/pkg",
        "1.0.0",
        Some(BStr::new("2020-01-01 00:00:00")),
    );
    let repository = create_composer_repository(true);
    package.set_repository(repository.clone()).unwrap();

    let err = filter
        .filter(pool(vec![package.into()]), &Request::new(None))
        .unwrap_err();
    let exception = err.catch::<RuntimeException>().unwrap();
    assert!(
        exception.get_message().contains_str(
            "vendor/pkg 1.0.0 from composer repo (https://repo.example.org) has no published-time"
        ),
        "{:?}",
        exception.get_message()
    );
}

#[test]
fn test_composer_repository_can_waive_published_time() {
    let mut filter = filter_at_now(7 * DAY);

    let package = package("vendor/pkg", "1.0.0", Some(YESTERDAY));
    let repository = create_composer_repository(false);
    package.set_repository(repository.clone()).unwrap();

    let filtered_pool = self::filter(&mut filter, vec![package.into()]);

    // falls back to the author-supplied time, and says so
    assert_same_packages(&[], &filtered_pool);
    let info = get_cooldown_info(&filtered_pool, "vendor/pkg", "1.0.0.0").unwrap();
    assert_eq!("time", info.source);
}

#[test]
fn test_other_repositories_need_no_published_time() {
    let mut filter = filter_at_now(7 * DAY);

    let package: PackageInterfaceHandle = package(
        "vendor/pkg",
        "1.0.0",
        Some(BStr::new("2020-01-01 00:00:00")),
    )
    .into();
    let _repository =
        RepositoryInterfaceHandle::new(ArrayRepository::new(vec![package.clone()]).unwrap());

    let filtered_pool = self::filter(&mut filter, vec![package.clone()]);

    assert_same_packages(&[package], &filtered_pool);
}

#[test]
fn test_dev_and_ignored_versions_from_composer_repositories_need_no_published_time() {
    let mut filter =
        CooldownPoolFilter::new(cooldown(Some(7 * DAY), ignore_internal()), Some(date(NOW)));

    let repository = create_composer_repository(true);
    let branch: PackageInterfaceHandle = package("vendor/pkg", "dev-main", None).into();
    branch.set_repository(repository.clone()).unwrap();
    let ignored: PackageInterfaceHandle = package("internal/pkg", "1.0.0", None).into();
    ignored.set_repository(repository.clone()).unwrap();

    let filtered_pool = self::filter(&mut filter, vec![branch.clone(), ignored.clone()]);

    assert_same_packages(&[branch, ignored], &filtered_pool);
}

#[test]
fn test_unverified_versions_are_grouped_by_repository() {
    let mut filter = filter_at_now(7 * DAY);

    let time_only: PackageInterfaceHandle =
        package("vendor/a", "1.0.0", Some(BStr::new("2020-01-01 00:00:00"))).into();
    let repo_a =
        RepositoryInterfaceHandle::new(ArrayRepository::new(vec![time_only.clone()]).unwrap());

    let no_date: PackageInterfaceHandle = package("vendor/b", "1.0.0", None).into();
    let verified = package("vendor/c", "1.0.0", None);
    verified.set_published_date(Some(date("2020-01-01 00:00:00")));
    let verified: PackageInterfaceHandle = verified.into();
    let branch: PackageInterfaceHandle = package("vendor/d", "dev-main", None).into();
    let repo_b = RepositoryInterfaceHandle::new(
        ArrayRepository::new(vec![no_date.clone(), verified.clone(), branch.clone()]).unwrap(),
    );

    self::filter(&mut filter, vec![time_only, no_date, verified, branch]);

    // dev versions and versions with a repository-provided date are not listed
    assert_eq!(
        &IndexMap::from([
            (
                repo_a.get_repo_name().unwrap(),
                vec![BString::from("vendor/a (1.0.0)")]
            ),
            (
                repo_b.get_repo_name().unwrap(),
                vec![BString::from("vendor/b (1.0.0)")]
            ),
        ]),
        filter.get_unverified_versions()
    );
}
