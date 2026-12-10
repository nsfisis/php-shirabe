//! ref: composer/tests/Composer/Test/DependencyResolver/PoolOptimizerTest.php sha1:700d003e0794325c4cf3f2646207ba186d6b6576

use crate::ignored_fixtures::IgnoredFixtures;
use crate::test_case::{get_alias_package, get_package};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::dependency_resolver::{DefaultPolicy, Pool, PoolOptimizer, Request};
use shirabe::json::JsonFile;
use shirabe::package::loader::{ArrayLoader, LoaderInterface};
use shirabe::package::version::VersionParser;
use shirabe::package::{BasePackageHandle, Link};
use shirabe::repository::{LockArrayRepository, LockArrayRepositoryHandle};
use shirabe_php_shim::{
    PhpMixed, ToPhpString, bformat, file_get_contents, path_from_bytes, path_to_bytes, php_regex,
    preg_is_match, preg_split_delim_capture, str_replace,
};

fn load_package(package_data: &PhpMixed) -> BasePackageHandle {
    let loader = ArrayLoader::new(None, false);
    loader
        .load(package_data.as_array().unwrap().clone(), None)
        .unwrap()
}

fn load_packages(packages_data: &[PhpMixed]) -> Vec<BasePackageHandle> {
    let mut packages: Vec<BasePackageHandle> = Vec::new();

    for package_data in packages_data {
        let package = load_package(package_data);
        packages.push(package.clone());
        if let Some(alias) = package.as_alias() {
            packages.push(alias.get_alias_of().into());
        }
    }

    packages
}

fn reduce_packages_info_for_comparison(packages: &[BasePackageHandle]) -> Vec<BString> {
    let mut packages_info: Vec<BString> = Vec::new();

    for package in packages {
        let suffix = if let Some(alias) = package.as_alias() {
            bformat!(" (alias of {})", alias.get_alias_of().get_version())
        } else {
            BString::default()
        };
        packages_info.push(bformat!(
            "{}@{}{suffix}",
            package.get_name(),
            package.get_version()
        ));
    }

    packages_info.sort();

    packages_info
}

fn read_test_file(
    file: &std::path::Path,
    fixtures_dir: &std::path::Path,
) -> IndexMap<BString, BString> {
    let contents = file_get_contents(file).unwrap();
    let tokens = preg_split_delim_capture(php_regex!(r"#(?:^|\n*)--([A-Z-]+)--\n#"), &contents);

    let section_info: Vec<&BStr> = vec![
        BStr::new("TEST"),
        BStr::new("REQUEST"),
        BStr::new("POOL-BEFORE"),
        BStr::new("POOL-AFTER"),
    ];

    let mut section: Option<BString> = None;
    let mut data: IndexMap<BString, BString> = IndexMap::new();
    for token in tokens {
        if section.is_none() && token.is_empty() {
            continue;
        }

        if section.is_none() {
            if !section_info.iter().any(|name| *name == token) {
                panic!(
                    "The test file \"{}\" must not contain a section named \"{}\".",
                    str_replace(bformat!("{fixtures_dir}/"), "", path_to_bytes(file))
                        .display_lossy(),
                    token.display_lossy()
                );
            }
            section = Some(token);
            continue;
        }

        data.insert(section.take().unwrap(), token);
    }

    for required_section in &section_info {
        if !data.contains_key(B(required_section)) {
            panic!(
                "The test file \"{}\" must have a section named \"{}\".",
                str_replace(bformat!("{fixtures_dir}/"), "", path_to_bytes(file)).display_lossy(),
                required_section.display_lossy()
            );
        }
    }

    data
}

fn collect_test_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            collect_test_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn fixtures_dir() -> std::path::PathBuf {
    let fixtures_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test/DependencyResolver/Fixtures/pooloptimizer");
    std::fs::canonicalize(&fixtures_dir).unwrap()
}

fn provide_integration_tests() -> IndexMap<
    BString,
    (
        PhpMixed,
        Vec<BasePackageHandle>,
        Vec<BasePackageHandle>,
        BString,
    ),
> {
    let fixtures_dir = fixtures_dir();

    let mut files: Vec<std::path::PathBuf> = Vec::new();
    collect_test_files(&fixtures_dir, &mut files);

    let mut tests: IndexMap<
        BString,
        (
            PhpMixed,
            Vec<BasePackageHandle>,
            Vec<BasePackageHandle>,
            BString,
        ),
    > = IndexMap::new();
    for file in files {
        if !preg_is_match(php_regex!(r"/\.test$/"), path_to_bytes(&file)) {
            continue;
        }

        let test_data = read_test_file(&file, &fixtures_dir);
        let message = test_data[B("TEST")].clone();
        let request_data = JsonFile::parse_json(Some(&test_data[B("REQUEST")]), None).unwrap();
        let packages_before = load_packages(
            JsonFile::parse_json(Some(&test_data[B("POOL-BEFORE")]), None)
                .unwrap()
                .as_list()
                .unwrap(),
        );
        let expected_packages = load_packages(
            JsonFile::parse_json(Some(&test_data[B("POOL-AFTER")]), None)
                .unwrap()
                .as_list()
                .unwrap(),
        );

        let basename = BString::from(path_to_bytes(file.file_name().unwrap()));
        tests.insert(
            basename,
            (request_data, packages_before, expected_packages, message),
        );
    }

    tests
}

fn run_test_pool_optimizer(
    request_data: &PhpMixed,
    packages_before: Vec<BasePackageHandle>,
    expected_packages: &[BasePackageHandle],
    message: &[u8],
) {
    let request_data = request_data.as_array().unwrap();

    let locked_repo = LockArrayRepositoryHandle::new(LockArrayRepository::new(vec![]).unwrap());

    let mut request = Request::new(Some(locked_repo));
    let parser = VersionParser::new();

    if let Some(locked) = request_data.get(B("locked")) {
        for package in locked.as_list().unwrap() {
            request.lock_package(load_package(package));
        }
    }
    if let Some(fixed) = request_data.get(B("fixed")) {
        for package in fixed.as_list().unwrap() {
            request.fix_package(load_package(package));
        }
    }

    for (package, constraint) in request_data[B("require")].as_array().unwrap() {
        request
            .require_name(
                package.as_bstr(),
                Some(
                    parser
                        .parse_constraints(constraint.as_string().unwrap())
                        .unwrap(),
                ),
            )
            .unwrap();
    }

    let prefer_stable = request_data
        .get(B("preferStable"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let prefer_lowest = request_data
        .get(B("preferLowest"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let pool = Pool::new(
        packages_before,
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let mut pool_optimizer = PoolOptimizer::new(std::rc::Rc::new(DefaultPolicy::new(
        prefer_stable,
        prefer_lowest,
        None,
    )));

    let pool = pool_optimizer.optimize(&request, &pool).unwrap();

    assert_eq!(
        reduce_packages_info_for_comparison(expected_packages),
        reduce_packages_info_for_comparison(pool.get_packages()),
        "{}",
        message.as_bstr().display_lossy()
    );
}

/// When a package replaces another name, it appears in identical-dependency groups for both
/// its own name and the replacement name. The kept package's removedVersionsByPackage should
/// contain versions from all name groups it participates in.
///
/// Setup: package/a and package/c both replace package/b with the same constraint.
/// This creates two groups:
///   - 'package/a' group: [pkg/a 1.0, pkg/a 1.1]
///   - 'package/b' group: [pkg/a 1.0, pkg/a 1.1, pkg/c 1.5, pkg/c 1.6]
///
/// The kept pkg/a 1.1 should record versions from both groups.
#[test]
fn test_removed_versions_by_package_includes_versions_from_replacement_name_groups() {
    let locked_repo = LockArrayRepositoryHandle::new(LockArrayRepository::new(vec![]).unwrap());
    let mut request = Request::new(Some(locked_repo));
    let parser = VersionParser::new();
    let replace_constraint = parser.parse_constraints("^1.0").unwrap();
    request
        .require_name(
            BStr::new("package/a"),
            Some(parser.parse_constraints("^1.0").unwrap()),
        )
        .unwrap();
    request
        .require_name(
            BStr::new("package/b"),
            Some(parser.parse_constraints("^1.0").unwrap()),
        )
        .unwrap();

    let replaces = |source: &[u8]| {
        IndexMap::from([(
            BString::from("package/b"),
            Link::new(
                BString::from(source),
                BString::from("package/b"),
                replace_constraint.clone(),
                Some(Link::TYPE_REPLACE.to_owned()),
                None,
            ),
        )])
    };

    // package/a 1.0.0 and 1.1.0 both replace package/b
    let package_a100 = get_package("package/a", "1.0.0");
    package_a100.__set_replaces(replaces(b"package/a"));
    let package_a110 = get_package("package/a", "1.1.0");
    package_a110.__set_replaces(replaces(b"package/a"));

    // package/c 1.5.0 and 1.6.0 also replace package/b (same constraint, same deps = same group under 'package/b')
    let package_c150 = get_package("package/c", "1.5.0");
    package_c150.__set_replaces(replaces(b"package/c"));
    let package_c160 = get_package("package/c", "1.6.0");
    package_c160.__set_replaces(replaces(b"package/c"));

    let pool = Pool::new(
        vec![
            package_a100.clone(),
            package_a110.clone(),
            package_c150.clone(),
            package_c160.clone(),
        ],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let mut pool_optimizer =
        PoolOptimizer::new(std::rc::Rc::new(DefaultPolicy::new(false, false, None)));
    let optimized_pool = pool_optimizer.optimize(&request, &pool).unwrap();

    let removed_versions = optimized_pool
        .get_removed_versions_by_package(package_a110.ptr_id().to_php_string().as_bstr());

    // Versions from 'package/a' name group
    assert!(
        removed_versions.contains_key(&package_a100.get_version()),
        "Should contain package/a 1.0.0 from package/a name group"
    );
    assert!(
        removed_versions.contains_key(&package_a110.get_version()),
        "Should contain package/a 1.1.0 from package/a name group"
    );
    // Versions from 'package/b' name group (via replacement — includes package/c versions)
    assert!(
        removed_versions.contains_key(&package_c150.get_version()),
        "Should contain package/c 1.5.0 from package/b name group"
    );
    assert!(
        removed_versions.contains_key(&package_c160.get_version()),
        "Should contain package/c 1.6.0 from package/b name group"
    );
}

#[test]
fn test_keeping_an_alias_records_removed_versions_for_alias_of_and_sibling_aliases() {
    let locked_repo = LockArrayRepositoryHandle::new(LockArrayRepository::new(vec![]).unwrap());

    let mut request = Request::new(Some(locked_repo));
    let parser = VersionParser::new();
    request
        .require_name(
            BStr::new("package/a"),
            Some(parser.parse_constraints("^1.1").unwrap()),
        )
        .unwrap();

    let package110 = get_package("package/a", "1.1.0");
    let package110_alias = get_alias_package(&package110, "1.1.x-dev");
    let package110_sibling_alias = get_alias_package(&package110, "1.1.x-dev");
    let package111 = get_package("package/a", "1.1.1");
    let package111_alias = get_alias_package(&package111, "1.1.x-dev");

    let pool = Pool::new(
        vec![
            package110.clone(),
            package110_alias.clone(),
            package110_sibling_alias.clone(),
            package111.clone(),
            package111_alias,
        ],
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let mut pool_optimizer =
        PoolOptimizer::new(std::rc::Rc::new(DefaultPolicy::new(false, false, None)));
    let optimized_pool = pool_optimizer.optimize(&request, &pool).unwrap();

    let mut expected_versions: IndexMap<BString, BString> = IndexMap::new();
    expected_versions.insert(package110.get_version(), package110.get_pretty_version());
    expected_versions.insert(
        package110_alias.get_version(),
        package110_alias.get_pretty_version(),
    );
    expected_versions.insert(package111.get_version(), package111.get_pretty_version());
    // assertSame() on arrays also compares the key order.
    let expected_versions: Vec<(BString, BString)> = expected_versions.into_iter().collect();

    let removed_versions_by_package = |package: &BasePackageHandle| -> Vec<(BString, BString)> {
        optimized_pool
            .get_removed_versions_by_package(package.ptr_id().to_php_string().as_bstr())
            .into_iter()
            .collect()
    };
    assert_eq!(
        expected_versions,
        removed_versions_by_package(&package110_alias)
    );
    assert_eq!(expected_versions, removed_versions_by_package(&package110));
    assert_eq!(
        expected_versions,
        removed_versions_by_package(&package110_sibling_alias)
    );
}

#[test]
fn test_pool_optimizer() {
    let ignored_fixtures = IgnoredFixtures::load(BStr::new(file!()));
    let cases = provide_integration_tests()
        .into_iter()
        .map(|(name, data)| (fixtures_dir().join(path_from_bytes(&name)), data));
    ignored_fixtures.run(
        cases,
        |(request_data, packages_before, expected_packages, message)| {
            run_test_pool_optimizer(&request_data, packages_before, &expected_packages, &message);
        },
    );
}
