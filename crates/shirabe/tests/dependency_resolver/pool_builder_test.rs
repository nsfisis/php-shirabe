//! ref: composer/tests/Composer/Test/DependencyResolver/PoolBuilderTest.php sha1:667c8dd349bc8b5257833bb94221ff9eb48e8bd3

use crate::ignored_fixtures::IgnoredFixtures;
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::dependency_resolver::{
    DefaultPolicy, Pool, PoolBuilder, PoolOptimizer, Request, UpdateAllowTransitiveDeps,
};
use shirabe::io::{IOInterface, NullIO};
use shirabe::json::JsonFile;
use shirabe::package::loader::{ArrayLoader, LoaderInterface};
use shirabe::package::version::VersionParser;
use shirabe::package::{BasePackageHandle, PackageInterfaceHandle, STABILITIES};
use shirabe::repository::{
    ArrayRepository, FilterRepository, FindPackageConstraint, LoadPackagesResult,
    LockArrayRepository, LockArrayRepositoryHandle, ProviderInfo, RepositoryFactory,
    RepositoryInterface, RepositoryInterfaceHandle, RepositorySet, RootAliasInput, SearchResult,
};
use shirabe_php_shim::{
    PhpMixed, ToPhpString, bformat, display_to_bytes, file_get_contents, impl_php_class,
    path_from_bytes, path_to_bytes, php_regex, preg_is_match, preg_split_delim_capture,
    str_replace, utf8_text,
};
use shirabe_semver::constraint::AnyConstraint;

/// The anonymous `ArrayRepository` subclass of `testEmptyRepositoryPreservesPackageBatches`.
#[derive(Debug)]
struct BatchRecordingRepository {
    batch_names: std::rc::Rc<std::cell::RefCell<Vec<Vec<BString>>>>,
}

impl_php_class!(
    BatchRecordingRepository,
    r"Composer\Repository\ArrayRepository"
);

impl RepositoryInterface for BatchRecordingRepository {
    fn count(&self) -> anyhow::Result<usize> {
        unimplemented!("not used by PoolBuilder")
    }
    fn has_package(&self, _package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        unimplemented!("not used by PoolBuilder")
    }
    fn find_package(
        &self,
        _name: &BStr,
        _constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        unimplemented!("not used by PoolBuilder")
    }
    fn find_packages(
        &self,
        _name: &BStr,
        _constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        unimplemented!("not used by PoolBuilder")
    }
    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        unimplemented!("not used by PoolBuilder")
    }
    fn load_packages(
        &self,
        package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        _acceptable_stabilities: IndexMap<BString, i64>,
        _stability_flags: IndexMap<BString, i64>,
        _already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        self.batch_names
            .borrow_mut()
            .push(package_name_map.into_keys().collect());

        Ok(LoadPackagesResult {
            names_found: vec![],
            packages: IndexMap::new(),
        })
    }
    fn search(
        &self,
        _query: BString,
        _mode: i64,
        _type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        unimplemented!("not used by PoolBuilder")
    }
    fn get_providers(
        &self,
        _package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        unimplemented!("not used by PoolBuilder")
    }
    fn get_repo_name(&self) -> anyhow::Result<BString> {
        unimplemented!("not used by PoolBuilder")
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[test]
fn test_empty_repository_preserves_package_batches() {
    let mut request = Request::new(None);
    let mut names: Vec<BString> = vec![];
    for i in 0..101 {
        let name = bformat!("vendor/package-{i}");
        names.push(name.clone());
        request.require_name(name.as_bstr(), None).unwrap();
    }

    let batch_names = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let second_repository = RepositoryInterfaceHandle::new(BatchRecordingRepository {
        batch_names: batch_names.clone(),
    });

    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let mut builder = PoolBuilder::new(
        STABILITIES
            .iter()
            .map(|(name, priority)| ((*name).to_owned(), *priority))
            .collect(),
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
        io,
        None,
        None,
        IndexMap::new(),
        None,
        None,
        None,
    );
    builder
        .build_pool(
            vec![
                RepositoryInterfaceHandle::new(ArrayRepository::new(vec![]).unwrap()),
                second_repository,
            ],
            &mut request,
        )
        .unwrap();

    let expected: Vec<Vec<BString>> = names.chunks(50).map(<[BString]>::to_vec).collect();
    assert_eq!(expected, *batch_names.borrow());
}

/// Maps the PHP `$loadPackage` closure: pops the optional `id` from the data, loads the
/// package and records it in `package_ids` keyed by that id (erroring on duplicates).
fn load_package(
    loader: &ArrayLoader,
    package_ids: &mut IndexMap<i64, BasePackageHandle>,
    data: &IndexMap<BString, PhpMixed>,
) -> BasePackageHandle {
    let mut data = data.clone();

    let mut id: Option<i64> = None;
    // PHP: !empty($data['id'])
    if let Some(id_val) = data.get(B("id"))
        && let Some(i) = id_val.as_int()
        && i != 0
    {
        id = Some(i);
        data.shift_remove(B("id"));
    }

    let pkg = loader.load(data, None).unwrap();

    if let Some(id) = id {
        if package_ids.contains_key(&id) {
            panic!("Duplicate package id {} defined", id);
        }
        package_ids.insert(id, pkg.clone());
    }

    pkg
}

fn read_test_file(
    file: &std::path::Path,
    fixtures_dir: &std::path::Path,
) -> IndexMap<BString, BString> {
    let contents = file_get_contents(file).unwrap();
    let tokens = preg_split_delim_capture(php_regex!(r"#(?:^|\n*)--([A-Z-]+)--\n#"), &contents);

    // PHP section_info is a map of name => required flag.
    let section_info: Vec<(&BStr, bool)> = vec![
        (BStr::new("TEST"), true),
        (BStr::new("ROOT"), false),
        (BStr::new("REQUEST"), true),
        (BStr::new("FIXED"), false),
        (BStr::new("PACKAGE-REPOS"), true),
        (BStr::new("EXPECT"), true),
        (BStr::new("EXPECT-OPTIMIZED"), false),
    ];

    let mut section: Option<BString> = None;
    let mut data: IndexMap<BString, BString> = IndexMap::new();
    for token in tokens {
        if section.is_none() && token.is_empty() {
            continue;
        }

        if section.is_none() {
            if !section_info.iter().any(|(name, _)| *name == token) {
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

    for (section, required) in &section_info {
        if *required && !data.contains_key(B(section)) {
            panic!(
                "The test file \"{}\" must have a section named \"{}\".",
                str_replace(bformat!("{fixtures_dir}/"), "", path_to_bytes(file)).display_lossy(),
                section.display_lossy()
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

struct IntegrationTest {
    file: BString,
    message: BString,
    expect: PhpMixed,
    expect_optimized: PhpMixed,
    root: PhpMixed,
    request: PhpMixed,
    package_repos: PhpMixed,
    fixed: PhpMixed,
}

fn get_integration_tests(fixtures_dir: &std::path::Path) -> IndexMap<BString, IntegrationTest> {
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    collect_test_files(fixtures_dir, &mut files);

    let mut tests: IndexMap<BString, IntegrationTest> = IndexMap::new();
    for file in files {
        if !preg_is_match(php_regex!(r"/\.test$/"), path_to_bytes(&file)) {
            continue;
        }

        let test_data = read_test_file(&file, fixtures_dir);

        let message = test_data[B("TEST")].clone();

        let request = JsonFile::parse_json(Some(&test_data[B("REQUEST")]), None).unwrap();
        // PHP: !empty($testData['ROOT']) ? parseJson(...) : []
        let root = match test_data.get(B("ROOT")) {
            Some(s) if !s.is_empty() => JsonFile::parse_json(Some(s), None).unwrap(),
            _ => PhpMixed::List(vec![]),
        };

        let package_repos =
            JsonFile::parse_json(Some(&test_data[B("PACKAGE-REPOS")]), None).unwrap();
        let fixed = match test_data.get(B("FIXED")) {
            Some(s) if !s.is_empty() => JsonFile::parse_json(Some(s), None).unwrap(),
            _ => PhpMixed::List(vec![]),
        };
        let expect = JsonFile::parse_json(Some(&test_data[B("EXPECT")]), None).unwrap();
        let expect_optimized = match test_data.get(B("EXPECT-OPTIMIZED")) {
            Some(s) if !s.is_empty() => JsonFile::parse_json(Some(s), None).unwrap(),
            _ => expect.clone(),
        };

        let basename = BString::from(path_to_bytes(file.file_name().unwrap()));
        tests.insert(
            basename,
            IntegrationTest {
                file: str_replace(bformat!("{fixtures_dir}/"), "", path_to_bytes(&file)),
                message,
                expect,
                expect_optimized,
                root,
                request,
                package_repos,
                fixed,
            },
        );
    }

    tests
}

/// PHP `sort()` with SORT_REGULAR over a mixed int/string list. Mirrors PHP 8 loose
/// comparison: two ints compare numerically; a string and an int that looks numeric
/// compare numerically; otherwise both are compared as strings.
fn php_sort_mixed(values: &mut [PhpMixed]) {
    fn cmp(a: &PhpMixed, b: &PhpMixed) -> std::cmp::Ordering {
        let num = |m: &PhpMixed| -> Option<f64> {
            match m {
                PhpMixed::Int(i) => Some(*i as f64),
                PhpMixed::Float(f) => Some(*f),
                PhpMixed::String(s) => utf8_text(s).and_then(|s| s.trim().parse::<f64>().ok()),
                _ => None,
            }
        };
        let str_of = |m: &PhpMixed| -> BString {
            match m {
                PhpMixed::Int(i) => i.to_php_string(),
                PhpMixed::Float(f) => display_to_bytes(f),
                PhpMixed::String(s) => s.clone(),
                _ => BString::default(),
            }
        };
        match (a, b) {
            (PhpMixed::Int(x), PhpMixed::Int(y)) => x.cmp(y),
            _ => match (num(a), num(b)) {
                (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                _ => str_of(a).cmp(&str_of(b)),
            },
        }
    }
    values.sort_by(cmp);
}

/// ref: PoolBuilderTest::getPackageResultSet
fn get_package_result_set(
    pool: &Pool,
    package_ids: &IndexMap<i64, BasePackageHandle>,
) -> Vec<PhpMixed> {
    let mut result: Vec<BasePackageHandle> = Vec::new();
    let count = pool.__count();
    // PHP: for ($i = 1; $i <= $count; $i++)
    let mut i = 1;
    while i <= count {
        result.push(pool.package_by_id(i));
        i += 1;
    }

    // PHP: array_search($package, $packageIds, true) — identity lookup.
    let find_id = |package: &BasePackageHandle| -> Option<i64> {
        for (id, candidate) in package_ids {
            if candidate.ptr_id() == package.ptr_id() {
                return Some(*id);
            }
        }
        None
    };

    result
        .into_iter()
        .map(|package| {
            // PHP: if ($id = array_search(...)) — id keys start at 1 so always truthy when found.
            if let Some(id) = find_id(&package) {
                return PhpMixed::Int(id);
            }

            let mut suffix = BString::default();
            if let Some(source_reference) = package.get_source_reference() {
                suffix = bformat!("#{source_reference}");
            }
            if let Some(repo) = package.get_repository()
                && repo.is::<LockArrayRepository>()
            {
                suffix.extend_from_slice(b" (locked)");
            }

            if let Some(alias) = package.as_alias() {
                let alias_of = alias.get_alias_of();
                // PHP: array_search($package->getAliasOf(), $packageIds, true)
                let mut matched: Option<i64> = None;
                for (id, candidate) in package_ids {
                    if candidate.ptr_id() == alias_of.ptr_id() {
                        matched = Some(*id);
                        break;
                    }
                }
                if let Some(id) = matched {
                    return PhpMixed::string(bformat!(
                        "{}-{}{suffix} (alias of {id})",
                        package.get_name(),
                        package.get_version()
                    ));
                }

                return PhpMixed::string(bformat!(
                    "{}-{}{suffix} (alias of {})",
                    package.get_name(),
                    package.get_version(),
                    alias_of.get_version()
                ));
            }

            PhpMixed::string(bformat!(
                "{}-{}{suffix}",
                package.get_name(),
                package.get_version()
            ))
        })
        .collect()
}

/// ref: PoolBuilderTest::testPoolBuilder
#[allow(clippy::too_many_arguments)]
fn run_test_pool_builder(
    fixtures_dir: &std::path::Path,
    _file: &BStr,
    message: &BStr,
    expect: &PhpMixed,
    expect_optimized: &PhpMixed,
    root: &PhpMixed,
    request_data: &PhpMixed,
    package_repos: &PhpMixed,
    fixed: &PhpMixed,
) {
    // PHP: $root is array; empty checks against keys.
    let root_map = root.as_array();
    let get_root = |key: &BStr| -> Option<&PhpMixed> { root_map.and_then(|m| m.get(B(key))) };
    let is_empty = |v: Option<&PhpMixed>| -> bool {
        match v {
            None => true,
            Some(PhpMixed::Null) => true,
            Some(PhpMixed::Bool(false)) => true,
            Some(PhpMixed::Int(0)) => true,
            Some(PhpMixed::String(s)) => s.is_empty(),
            Some(PhpMixed::List(l)) => l.is_empty(),
            Some(PhpMixed::Array(a)) => a.is_empty(),
            Some(PhpMixed::Object(a)) => a.is_empty(),
            _ => false,
        }
    };

    // PHP: $rootAliases = !empty($root['aliases']) ? $root['aliases'] : [];
    let root_aliases_data: Vec<IndexMap<BString, PhpMixed>> =
        if !is_empty(get_root(BStr::new("aliases"))) {
            get_root(BStr::new("aliases"))
                .and_then(|v| v.as_list())
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_array().cloned())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        } else {
            vec![]
        };

    let minimum_stability: BString = if !is_empty(get_root(BStr::new("minimum-stability"))) {
        get_root(BStr::new("minimum-stability"))
            .and_then(|v| v.as_string())
            .unwrap_or("stable".into())
            .to_owned()
    } else {
        "stable".into()
    };

    // PHP: $stabilityFlags map of name => stability string.
    let stability_flags_data: IndexMap<BString, BString> =
        if !is_empty(get_root(BStr::new("stability-flags"))) {
            get_root(BStr::new("stability-flags"))
                .and_then(|v| v.as_array())
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| v.as_string().map(|s| (k.clone(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            IndexMap::new()
        };

    let root_references: IndexMap<BString, BString> =
        if !is_empty(get_root(BStr::new("references"))) {
            get_root(BStr::new("references"))
                .and_then(|v| v.as_array())
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| v.as_string().map(|s| (k.clone(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            IndexMap::new()
        };

    // PHP: array_map over stability flags, mapping to BasePackage::STABILITIES[$stability].
    let mut stability_flags: IndexMap<BString, i64> = IndexMap::new();
    for (name, stability) in &stability_flags_data {
        let Some(value) = STABILITIES.get(stability.as_bstr()) else {
            panic!("Invalid stability given: {}", stability.display_lossy());
        };
        stability_flags.insert(name.clone(), *value);
    }

    let parser = VersionParser::new();
    // PHP: foreach ($rootAliases as $index => $alias) { normalize version + alias }
    let mut root_aliases: Vec<RootAliasInput> = Vec::new();
    for alias in &root_aliases_data {
        let package = alias
            .get(B("package"))
            .and_then(|v| v.as_string())
            .unwrap_or_default()
            .to_owned();
        let version = parser
            .normalize(
                alias
                    .get(B("version"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
                None,
            )
            .unwrap();
        let alias_str = alias
            .get(B("alias"))
            .and_then(|v| v.as_string())
            .unwrap_or_default()
            .to_owned();
        let alias_normalized = parser
            .normalize(
                alias
                    .get(B("alias"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
                None,
            )
            .unwrap();
        root_aliases.push(RootAliasInput {
            package,
            version,
            alias: alias_str,
            alias_normalized,
        });
    }

    let loader = ArrayLoader::new(None, true);
    let mut package_ids: IndexMap<i64, BasePackageHandle> = IndexMap::new();

    // PHP: $oldCwd = Platform::getCwd(); chdir(__DIR__.'/Fixtures/poolbuilder/');
    let old_cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir(fixtures_dir).unwrap();

    let mut repository_set = RepositorySet::new(
        &minimum_stability,
        stability_flags,
        root_aliases,
        root_references
            .into_iter()
            .collect::<indexmap::IndexMap<_, _>>(),
        IndexMap::new(),
        IndexMap::new(),
    );
    let config = std::rc::Rc::new(Config::new(false, None));
    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let rm = RepositoryFactory::manager(io.clone(), &config, None, None, None).unwrap();

    // PHP: foreach ($packageRepos as $packages)
    for repo_entry in package_repos.as_list().unwrap() {
        // PHP: isset($packages['type'])
        if let Some(repo_map) = repo_entry.as_array()
            && repo_map.contains_key(B("type"))
        {
            let repo =
                RepositoryFactory::create_repo(io.clone(), &config, repo_map.clone(), Some(&rm))
                    .unwrap();
            repository_set.add_repository(repo).unwrap();
            continue;
        }

        let repo = ArrayRepository::new(vec![]).unwrap();
        let repo_handle = RepositoryInterfaceHandle::new(repo);

        // PHP: isset($packages['canonical']) || isset($packages['only']) || isset($packages['exclude'])
        let packages_list: Vec<IndexMap<BString, PhpMixed>>;
        if let Some(repo_map) = repo_entry.as_array() {
            if repo_map.contains_key(B("canonical"))
                || repo_map.contains_key(B("only"))
                || repo_map.contains_key(B("exclude"))
            {
                let mut options = repo_map.clone();
                let packages = options
                    .shift_remove(B("packages"))
                    .unwrap_or(PhpMixed::List(vec![]));
                repository_set
                    .add_repository(RepositoryInterfaceHandle::new(
                        FilterRepository::new(repo_handle.clone(), options).unwrap(),
                    ))
                    .unwrap();
                packages_list = packages
                    .as_list()
                    .map(|l| l.iter().filter_map(|v| v.as_array().cloned()).collect())
                    .unwrap_or_default();
            } else {
                repository_set.add_repository(repo_handle.clone()).unwrap();
                packages_list = repo_map
                    .values()
                    .filter_map(|v| v.as_array().cloned())
                    .collect();
            }
        } else {
            repository_set.add_repository(repo_handle.clone()).unwrap();
            packages_list = repo_entry
                .as_list()
                .map(|l| l.iter().filter_map(|v| v.as_array().cloned()).collect())
                .unwrap_or_default();
        }

        let array_repo = repo_handle.downcast_rc::<ArrayRepository>().unwrap();
        for package in &packages_list {
            array_repo
                .add_package(load_package(&loader, &mut package_ids, package))
                .unwrap();
        }
    }

    let locked_repo = LockArrayRepositoryHandle::new(LockArrayRepository::new(vec![]).unwrap());
    repository_set
        .add_repository(locked_repo.clone().into())
        .unwrap();

    let request_map = request_data.as_array().unwrap();

    // PHP: if (isset($requestData['locked']))
    if let Some(locked) = request_map.get(B("locked")) {
        for package in locked.as_list().unwrap() {
            locked_repo
                .add_package(load_package(
                    &loader,
                    &mut package_ids,
                    package.as_array().unwrap(),
                ))
                .unwrap();
        }
    }

    let mut request = Request::new(Some(locked_repo));
    for (package, constraint) in request_map[B("require")].as_array().unwrap() {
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

    // PHP: if (isset($requestData['allowList']))
    if let Some(allow_list) = request_map.get(B("allowList")) {
        let mut transitive_deps = UpdateAllowTransitiveDeps::UpdateOnlyListed;
        if request_map
            .get(B("allowTransitiveDepsNoRootRequire"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            transitive_deps =
                UpdateAllowTransitiveDeps::UpdateListedWithTransitiveDepsNoRootRequire;
        }
        if request_map
            .get(B("allowTransitiveDeps"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            transitive_deps = UpdateAllowTransitiveDeps::UpdateListedWithTransitiveDeps;
        }
        let allow_list_names: Vec<BString> = allow_list
            .as_list()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_string().map(|s| s.to_owned()))
            .collect();
        request.set_update_allow_list(allow_list_names, transitive_deps);
    }

    // PHP: foreach ($fixed as $fixedPackage)
    for fixed_package in fixed.as_list().unwrap() {
        request.fix_package(load_package(
            &loader,
            &mut package_ids,
            fixed_package.as_array().unwrap(),
        ));
    }

    let pool = repository_set
        .create_pool(
            &mut request,
            io.clone(),
            None,
            None,
            vec![],
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let mut result = get_package_result_set(&pool, &package_ids);

    let mut expect = expect.as_list().unwrap().clone();
    php_sort_mixed(&mut expect);
    php_sort_mixed(&mut result);
    assert_eq!(
        expect,
        result,
        "Unoptimized pool does not match expected package set ({})",
        message.display_lossy()
    );

    let mut optimizer =
        PoolOptimizer::new(std::rc::Rc::new(DefaultPolicy::new(false, false, None)));
    let optimized = optimizer.optimize(&request, &pool).unwrap();
    let mut result = get_package_result_set(&optimized, &package_ids);
    let mut expect_optimized = expect_optimized.as_list().unwrap().clone();
    php_sort_mixed(&mut expect_optimized);
    php_sort_mixed(&mut result);
    assert_eq!(
        expect_optimized,
        result,
        "Optimized pool does not match expected package set ({})",
        message.display_lossy()
    );

    // PHP: chdir($oldCwd);
    std::env::set_current_dir(&old_cwd).unwrap();
}

#[test]
fn test_pool_builder() {
    let fixtures_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test/DependencyResolver/Fixtures/poolbuilder");
    let fixtures_dir = std::fs::canonicalize(&fixtures_dir).unwrap();

    let ignored_fixtures = IgnoredFixtures::load(BStr::new(file!()));
    let cases = get_integration_tests(&fixtures_dir)
        .into_iter()
        .map(|(_name, test)| (fixtures_dir.join(path_from_bytes(&test.file)), test));
    ignored_fixtures.run(cases, |test| {
        run_test_pool_builder(
            &fixtures_dir,
            test.file.as_bstr(),
            test.message.as_bstr(),
            &test.expect,
            &test.expect_optimized,
            &test.root,
            &test.request,
            &test.package_repos,
            &test.fixed,
        );
    });
}
