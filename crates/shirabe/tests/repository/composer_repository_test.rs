//! ref: composer/tests/Composer/Test/Repository/ComposerRepositoryTest.php sha1:496b1e9eae4d2c5a925b15d3d9c7361cb6cf345f

use crate::http_downloader_mock::{HttpDownloaderMockGuard, expect_full, get_http_downloader_mock};
use crate::test_case::get_unique_tmp_directory;
use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::filter_list::FilterListEntry;
use shirabe::io::{IOInterface, NullIO};
use shirabe::repository::{
    ComposerRepository, ProviderListingEntry, RepositoryInterface, SEARCH_FULLTEXT,
};
use shirabe::util::HttpDownloaderMockHandler;
use shirabe_php_shim::{
    PhpMixed, ToPhpString, bformat, display_to_bytes, hash, json_encode, path_to_bytes, uniqid,
};
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint, SimpleConstraint};

// Mirrors PHP's `['url' => .., 'body' => ..]` mock entry (status defaults to 200,
// options match any executed options).
fn http_body(
    url: &BStr,
    body: impl Into<BString>,
) -> shirabe::util::http_downloader::HttpDownloaderMockExpectation {
    expect_full(url, None, 200, body, vec![BString::default()])
}

// Equivalent to FactoryMock::createConfig(): a real Config with a writable, unique
// home directory.
fn create_config() -> (Config, tempfile::TempDir) {
    let home = get_unique_tmp_directory();
    let config = Config::new(true, None);
    let mut top: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut config_section: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_section.insert("home".into(), PhpMixed::string(path_to_bytes(&home.path())));
    top.insert("config".into(), PhpMixed::Array(config_section));
    let mut repositories: IndexMap<BString, PhpMixed> = IndexMap::new();
    repositories.insert("packagist".into(), PhpMixed::Bool(false));
    top.insert("repositories".into(), PhpMixed::Array(repositories));
    config.merge(&top, Config::SOURCE_UNKNOWN);
    (config, home)
}

fn create_config_read_only() -> (Config, tempfile::TempDir) {
    let (config, home) = create_config();
    let mut top: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut config_section: IndexMap<BString, PhpMixed> = IndexMap::new();
    config_section.insert("cache-read-only".into(), PhpMixed::Bool(true));
    top.insert("config".into(), PhpMixed::Array(config_section));
    config.merge(&top, Config::SOURCE_UNKNOWN);
    (config, home)
}

fn null_io() -> std::rc::Rc<dyn IOInterface> {
    std::rc::Rc::new(NullIO::new())
}

fn repo_config(url: &BStr) -> IndexMap<BString, PhpMixed> {
    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert("url".into(), PhpMixed::string(url.to_php_string()));
    repo_config
}

fn json_file_encode(value: &PhpMixed) -> BString {
    shirabe::json::json_file::JsonFile::encode(value)
        .unwrap()
        .to_owned()
}

fn str_kv(pairs: &[(&BStr, PhpMixed)]) -> PhpMixed {
    let mut m: IndexMap<BString, PhpMixed> = IndexMap::new();
    for (k, v) in pairs {
        m.insert(k.to_php_string(), v.clone());
    }
    PhpMixed::Array(m)
}

// loadDataProvider cases: (expected name/version pairs, repoPackages body).
fn load_data_provider() -> Vec<(Vec<(&'static BStr, &'static BStr)>, PhpMixed)> {
    vec![
        // Old repository format
        (
            vec![(BStr::new("foo/bar"), BStr::new("1.0.0"))],
            str_kv(&[(
                BStr::new("foo/bar"),
                str_kv(&[
                    (
                        BStr::new("name"),
                        PhpMixed::string(BString::from("foo/bar")),
                    ),
                    (
                        BStr::new("versions"),
                        str_kv(&[(
                            BStr::new("1.0.0"),
                            str_kv(&[
                                (
                                    BStr::new("name"),
                                    PhpMixed::string(BString::from("foo/bar")),
                                ),
                                (
                                    BStr::new("version"),
                                    PhpMixed::string(BString::from("1.0.0")),
                                ),
                            ]),
                        )]),
                    ),
                ]),
            )]),
        ),
        // New repository format
        (
            vec![
                (BStr::new("bar/foo"), BStr::new("3.14")),
                (BStr::new("bar/foo"), BStr::new("3.145")),
            ],
            str_kv(&[(
                BStr::new("packages"),
                str_kv(&[(
                    BStr::new("bar/foo"),
                    str_kv(&[
                        (
                            BStr::new("3.14"),
                            str_kv(&[
                                (
                                    BStr::new("name"),
                                    PhpMixed::string(BString::from("bar/foo")),
                                ),
                                (
                                    BStr::new("version"),
                                    PhpMixed::string(BString::from("3.14")),
                                ),
                            ]),
                        ),
                        (
                            BStr::new("3.145"),
                            str_kv(&[
                                (
                                    BStr::new("name"),
                                    PhpMixed::string(BString::from("bar/foo")),
                                ),
                                (
                                    BStr::new("version"),
                                    PhpMixed::string(BString::from("3.145")),
                                ),
                            ]),
                        ),
                    ]),
                )]),
            )]),
        ),
        // New repository format but without versions as keys should also be supported
        (
            vec![
                (BStr::new("bar/foo"), BStr::new("3.14")),
                (BStr::new("bar/foo"), BStr::new("3.145")),
            ],
            str_kv(&[(
                BStr::new("packages"),
                str_kv(&[(
                    BStr::new("bar/foo"),
                    PhpMixed::List(vec![
                        str_kv(&[
                            (
                                BStr::new("name"),
                                PhpMixed::string(BString::from("bar/foo")),
                            ),
                            (
                                BStr::new("version"),
                                PhpMixed::string(BString::from("3.14")),
                            ),
                        ]),
                        str_kv(&[
                            (
                                BStr::new("name"),
                                PhpMixed::string(BString::from("bar/foo")),
                            ),
                            (
                                BStr::new("version"),
                                PhpMixed::string(BString::from("3.145")),
                            ),
                        ]),
                    ]),
                )]),
            )]),
        ),
    ]
}

#[test]
fn test_load_data() {
    for (expected, repo_packages) in load_data_provider() {
        let (config, _home) = create_config();

        let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
            vec![http_body(
                BStr::new("http://example.org/packages.json"),
                json_file_encode(&repo_packages),
            )],
            true,
            HttpDownloaderMockHandler::default(),
        );

        let repository = ComposerRepository::new(
            repo_config(BStr::new("http://example.org")),
            null_io(),
            &config,
            http_downloader,
            None,
        )
        .unwrap();

        let packages = repository.get_packages().unwrap();

        assert_eq!(expected.len(), packages.len());
        for (index, (name, version)) in expected.iter().enumerate() {
            assert_eq!(
                bformat!("{name} {version}"),
                bformat!(
                    "{} {}",
                    packages[index].get_name(),
                    packages[index].get_pretty_version()
                )
            );
        }
    }
}

#[test]
fn test_what_provides() {
    let (config, _home) = create_config();

    // The fetchFile response that PHP stubs via a method mock; here we serve it over
    // HTTP and let the real fetchFile path parse it. fetchFile verifies the body's
    // sha256 against the providerListing hash, so the listing hash is the actual hash
    // of this body.
    let body = json_file_encode(&str_kv(&[(
        BStr::new("packages"),
        PhpMixed::List(vec![
            PhpMixed::List(vec![str_kv(&[
                (BStr::new("uid"), PhpMixed::Int(1)),
                (BStr::new("name"), PhpMixed::string(BString::from("a"))),
                (
                    BStr::new("version"),
                    PhpMixed::string(BString::from("dev-master")),
                ),
                (
                    BStr::new("extra"),
                    str_kv(&[(
                        BStr::new("branch-alias"),
                        str_kv(&[(
                            BStr::new("dev-master"),
                            PhpMixed::string(BString::from("1.0.x-dev")),
                        )]),
                    )]),
                ),
            ])]),
            PhpMixed::List(vec![str_kv(&[
                (BStr::new("uid"), PhpMixed::Int(2)),
                (BStr::new("name"), PhpMixed::string(BString::from("a"))),
                (
                    BStr::new("version"),
                    PhpMixed::string(BString::from("dev-develop")),
                ),
                (
                    BStr::new("extra"),
                    str_kv(&[(
                        BStr::new("branch-alias"),
                        str_kv(&[(
                            BStr::new("dev-develop"),
                            PhpMixed::string(BString::from("1.1.x-dev")),
                        )]),
                    )]),
                ),
            ])]),
            PhpMixed::List(vec![str_kv(&[
                (BStr::new("uid"), PhpMixed::Int(3)),
                (BStr::new("name"), PhpMixed::string(BString::from("a"))),
                (BStr::new("version"), PhpMixed::string(BString::from("0.6"))),
            ])]),
        ]),
    )]));

    let sha256 = hash("sha256", &body);

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![http_body(
            BStr::new("https://dummy.test.link/to/a/file"),
            body,
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repo = ComposerRepository::new(
        repo_config(BStr::new("https://dummy.test.link")),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let rc = std::rc::Rc::new(repo);
    let rc_dyn: std::rc::Rc<dyn RepositoryInterface> = rc.clone();
    rc.set_self_handle(std::rc::Rc::downgrade(&rc_dyn));

    let mut provider_listing: IndexMap<BString, ProviderListingEntry> = IndexMap::new();
    provider_listing.insert("a".into(), ProviderListingEntry { sha256 });
    rc.__set_provider_listing(provider_listing);
    rc.__set_providers_url("https://dummy.test.link/to/%package%/file");

    let packages = rc.__what_provides("a".into()).unwrap();

    assert_eq!(5, packages.len());
    assert_eq!(
        vec!["1", "1-alias", "2", "2-alias", "3"],
        packages.keys().cloned().collect::<Vec<_>>()
    );
    let alias = packages[B("2-alias")].as_alias().unwrap();
    let aliased: shirabe::package::handle::PackageInterfaceHandle = alias.get_alias_of().into();
    assert!(packages[B("2")].ptr_eq(&aliased));
}

#[test]
fn test_search_with_type() {
    let (config, _home) = create_config_read_only();

    let result = str_kv(&[(
        BStr::new("results"),
        PhpMixed::List(vec![str_kv(&[
            (BStr::new("name"), PhpMixed::string(BString::from("foo"))),
            (BStr::new("description"), PhpMixed::Null),
        ])]),
    )]);

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![
            http_body(
                BStr::new("http://example.org/packages.json"),
                json_file_encode(&str_kv(&[(
                    BStr::new("search"),
                    PhpMixed::string(BString::from("/search.json?q=%query%&type=%type%")),
                )])),
            ),
            http_body(
                BStr::new("http://example.org/search.json?q=foo&type=composer-plugin"),
                json_file_encode(&result),
            ),
            http_body(
                BStr::new("http://example.org/search.json?q=foo&type=library"),
                json_file_encode(&PhpMixed::List(vec![])),
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        repo_config(BStr::new("http://example.org")),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let plugin_results = repository
        .search(
            "foo".into(),
            SEARCH_FULLTEXT,
            Some("composer-plugin".into()),
        )
        .unwrap();
    assert_eq!(1, plugin_results.len());
    assert_eq!(
        Some("foo".into()),
        plugin_results[0].get(B("name")).and_then(|v| v.as_string())
    );
    assert!(matches!(
        plugin_results[0].get(B("description")),
        Some(PhpMixed::Null)
    ));

    let library_results = repository
        .search("foo".into(), SEARCH_FULLTEXT, Some("library".into()))
        .unwrap();
    assert!(library_results.is_empty());
}

#[test]
fn test_search_with_special_chars() {
    let (config, _home) = create_config_read_only();

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![
            http_body(
                BStr::new("http://example.org/packages.json"),
                json_file_encode(&str_kv(&[(
                    BStr::new("search"),
                    PhpMixed::string(BString::from("/search.json?q=%query%&type=%type%")),
                )])),
            ),
            http_body(
                BStr::new("http://example.org/search.json?q=foo+bar&type="),
                json_file_encode(&PhpMixed::List(vec![])),
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        repo_config(BStr::new("http://example.org")),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let results = repository
        .search("foo bar".into(), SEARCH_FULLTEXT, None)
        .unwrap();
    assert!(results.is_empty());
}

#[test]
fn test_search_with_abandoned_packages() {
    let (config, _home) = create_config_read_only();

    let result = str_kv(&[(
        BStr::new("results"),
        PhpMixed::List(vec![
            str_kv(&[
                (BStr::new("name"), PhpMixed::string(BString::from("foo1"))),
                (BStr::new("description"), PhpMixed::Null),
                (BStr::new("abandoned"), PhpMixed::Bool(true)),
            ]),
            str_kv(&[
                (BStr::new("name"), PhpMixed::string(BString::from("foo2"))),
                (BStr::new("description"), PhpMixed::Null),
                (
                    BStr::new("abandoned"),
                    PhpMixed::string(BString::from("bar")),
                ),
            ]),
        ]),
    )]);

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![
            http_body(
                BStr::new("http://example.org/packages.json"),
                json_file_encode(&str_kv(&[(
                    BStr::new("search"),
                    PhpMixed::string(BString::from("/search.json?q=%query%")),
                )])),
            ),
            http_body(
                BStr::new("http://example.org/search.json?q=foo"),
                json_file_encode(&result),
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        repo_config(BStr::new("http://example.org")),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let results = repository
        .search("foo".into(), SEARCH_FULLTEXT, None)
        .unwrap();

    assert_eq!(2, results.len());
    assert_eq!(
        Some("foo1".into()),
        results[0].get(B("name")).and_then(|v| v.as_string())
    );
    assert!(matches!(
        results[0].get(B("description")),
        Some(PhpMixed::Null)
    ));
    assert!(matches!(
        results[0].get(B("abandoned")),
        Some(PhpMixed::Bool(true))
    ));
    assert_eq!(
        Some("foo2".into()),
        results[1].get(B("name")).and_then(|v| v.as_string())
    );
    assert!(matches!(
        results[1].get(B("description")),
        Some(PhpMixed::Null)
    ));
    assert_eq!(
        Some("bar".into()),
        results[1].get(B("abandoned")).and_then(|v| v.as_string())
    );
}

fn canonicalize_url_test_cases() -> Vec<(&'static BStr, &'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new("https://example.org/path/to/file"),
            BStr::new("/path/to/file"),
            BStr::new("https://example.org"),
        ),
        (
            BStr::new("https://example.org/canonic_url"),
            BStr::new("https://example.org/canonic_url"),
            BStr::new("https://should-not-see-me.test"),
        ),
        (
            BStr::new("file:///path/to/repository/file"),
            BStr::new("/path/to/repository/file"),
            BStr::new("file:///path/to/repository"),
        ),
        // Repository URL returned unchanged if it is not a URL (BC test).
        (
            BStr::new("invalid_repo_url"),
            BStr::new("/path/to/file"),
            BStr::new("invalid_repo_url"),
        ),
        // URLs may contain sequences resembling preg_replace() pattern references
        // without messing up the result (regression test).
        (
            BStr::new("https://example.org/path/to/unusual_$0_filename"),
            BStr::new("/path/to/unusual_$0_filename"),
            BStr::new("https://example.org"),
        ),
    ]
}

#[test]
fn test_canonicalize_url() {
    for (expected, url, repository_url) in canonicalize_url_test_cases() {
        let (config, _home) = create_config();

        let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) =
            get_http_downloader_mock(vec![], false, HttpDownloaderMockHandler::default());

        let repository = ComposerRepository::new(
            repo_config(repository_url),
            null_io(),
            &config,
            http_downloader,
            None,
        )
        .unwrap();

        // __construct ensures the repository URL has a protocol, so reset it here in
        // order to test all cases.
        repository.__set_url(repository_url);

        assert_eq!(expected, repository.__canonicalize_url(url).unwrap());
    }
}

#[test]
fn test_get_provider_names_will_return_partial_package_names() {
    let (config, _home) = create_config();

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![http_body(
            BStr::new("http://example.org/packages.json"),
            json_file_encode(&str_kv(&[
                (
                    BStr::new("providers-lazy-url"),
                    PhpMixed::string(BString::from("/foo/p/%package%.json")),
                ),
                (
                    BStr::new("packages"),
                    str_kv(&[(
                        BStr::new("foo/bar"),
                        str_kv(&[
                            (
                                BStr::new("dev-branch"),
                                str_kv(&[(
                                    BStr::new("name"),
                                    PhpMixed::string(BString::from("foo/bar")),
                                )]),
                            ),
                            (
                                BStr::new("v1.0.0"),
                                str_kv(&[(
                                    BStr::new("name"),
                                    PhpMixed::string(BString::from("foo/bar")),
                                )]),
                            ),
                        ]),
                    )]),
                ),
            ])),
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        repo_config(BStr::new("http://example.org/packages.json")),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    assert_eq!(vec!["foo/bar"], repository.get_package_names(None).unwrap());
}

#[test]
fn test_get_security_advisories_assert_repository_http_options_are_used() {
    let (config, _home) = create_config();

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![
            http_body(
                BStr::new("https://example.org/packages.json"),
                json_file_encode(&str_kv(&[
                    (
                        BStr::new("packages"),
                        str_kv(&[(
                            BStr::new("foo/bar"),
                            str_kv(&[
                                (
                                    BStr::new("dev-branch"),
                                    str_kv(&[(
                                        BStr::new("name"),
                                        PhpMixed::string(BString::from("foo/bar")),
                                    )]),
                                ),
                                (
                                    BStr::new("v1.0.0"),
                                    str_kv(&[(
                                        BStr::new("name"),
                                        PhpMixed::string(BString::from("foo/bar")),
                                    )]),
                                ),
                            ]),
                        )]),
                    ),
                    (
                        BStr::new("metadata-url"),
                        PhpMixed::string(BString::from("https://example.org/p2/%package%.json")),
                    ),
                    (
                        BStr::new("security-advisories"),
                        str_kv(&[(
                            BStr::new("api-url"),
                            PhpMixed::string(BString::from(
                                "https://example.org/security-advisories",
                            )),
                        )]),
                    ),
                ])),
            ),
            http_body(
                BStr::new("https://example.org/security-advisories"),
                json_file_encode(&str_kv(&[(
                    BStr::new("advisories"),
                    PhpMixed::List(vec![]),
                )])),
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/packages.json")),
    );
    repo_config.insert(
        "options".into(),
        str_kv(&[(
            BStr::new("http"),
            str_kv(&[(BStr::new("verify_peer"), PhpMixed::Bool(false))]),
        )]),
    );

    let repository =
        ComposerRepository::new(repo_config, null_io(), &config, http_downloader, None).unwrap();

    let constraint: AnyConstraint =
        SimpleConstraint::new("=", BString::from("1.0.0.0"), None).into();
    let mut map: IndexMap<BString, AnyConstraint> = IndexMap::new();
    map.insert("foo/bar".into(), constraint);

    let result = repository.get_security_advisories(map, false).unwrap();
    assert!(result.names_found.is_empty());
    assert!(result.advisories.is_empty());
}

fn generate_security_advisory(
    package_name: &BStr,
    cve: Option<&BStr>,
    affected_versions: &BStr,
) -> (bstr::BString, PhpMixed) {
    let advisory_id = uniqid("PKSA-");
    let advisory = str_kv(&[
        (
            BStr::new("advisoryId"),
            PhpMixed::string(advisory_id.clone()),
        ),
        (
            BStr::new("packageName"),
            PhpMixed::string(package_name.to_php_string()),
        ),
        (
            BStr::new("remoteId"),
            PhpMixed::string(BString::from("test")),
        ),
        (
            BStr::new("title"),
            PhpMixed::string(BString::from("Security Advisory")),
        ),
        (BStr::new("link"), PhpMixed::Null),
        (
            BStr::new("cve"),
            match cve {
                Some(c) => PhpMixed::string(c.to_php_string()),
                None => PhpMixed::Null,
            },
        ),
        (
            BStr::new("affectedVersions"),
            PhpMixed::string(affected_versions.to_php_string()),
        ),
        (
            BStr::new("source"),
            PhpMixed::string(BString::from("Tests")),
        ),
        (
            BStr::new("reportedAt"),
            PhpMixed::string(BString::from("2024-04-31 12:37:47")),
        ),
        (
            BStr::new("composerRepository"),
            PhpMixed::string(BString::from("Package Repository")),
        ),
        (
            BStr::new("severity"),
            PhpMixed::string(BString::from("high")),
        ),
        (
            BStr::new("sources"),
            PhpMixed::List(vec![str_kv(&[
                (
                    BStr::new("name"),
                    PhpMixed::string(BString::from("Security Advisory")),
                ),
                (
                    BStr::new("remoteId"),
                    PhpMixed::string(BString::from("test")),
                ),
            ])]),
        ),
    ]);
    (advisory_id, advisory)
}

// Ported and exercising the real getSecurityAdvisories path, but blocked by an unimplemented
// production shim: constructing a full SecurityAdvisory parses `reportedAt` via
// shirabe_php_shim::date_create (todo!(): needs the strtotime grammar parser).
#[test]
fn test_get_security_advisories_assert_repository_advisories_is_zero_indexed_array_with_consecutive_keys()
 {
    let (config, _home) = create_config();

    let package_name = BStr::new("foo/bar");
    let (advisory1_id, advisory1) = generate_security_advisory(
        package_name,
        Some(BStr::new("CVE-1999-1000")),
        BStr::new(">=1.0.0,<1.1.0"),
    );
    let (_advisory2_id, advisory2) = generate_security_advisory(
        package_name,
        Some(BStr::new("CVE-1999-1000")),
        BStr::new(">=2.0.0"),
    );
    let (advisory3_id, advisory3) = generate_security_advisory(
        package_name,
        Some(BStr::new("CVE-1999-1000")),
        BStr::new(">=1.0.0,<1.1.0"),
    );

    let expected_advisory_ids = [advisory1_id, advisory3_id];

    let (http_downloader, _http_guard): (_, HttpDownloaderMockGuard) = get_http_downloader_mock(
        vec![
            http_body(
                BStr::new("https://example.org/packages.json"),
                json_file_encode(&str_kv(&[
                    (
                        BStr::new("packages"),
                        str_kv(&[(
                            package_name,
                            str_kv(&[
                                (
                                    BStr::new("dev-branch"),
                                    str_kv(&[(
                                        BStr::new("name"),
                                        PhpMixed::string(package_name.to_php_string()),
                                    )]),
                                ),
                                (
                                    BStr::new("v1.0.0"),
                                    str_kv(&[(
                                        BStr::new("name"),
                                        PhpMixed::string(package_name.to_php_string()),
                                    )]),
                                ),
                            ]),
                        )]),
                    ),
                    (
                        BStr::new("metadata-url"),
                        PhpMixed::string(BString::from("https://example.org/p2/%package%.json")),
                    ),
                    (
                        BStr::new("security-advisories"),
                        str_kv(&[(
                            BStr::new("api-url"),
                            PhpMixed::string(BString::from(
                                "https://example.org/security-advisories",
                            )),
                        )]),
                    ),
                ])),
            ),
            http_body(
                BStr::new("https://example.org/security-advisories"),
                json_file_encode(&str_kv(&[(
                    BStr::new("advisories"),
                    str_kv(&[(
                        package_name,
                        PhpMixed::List(vec![advisory1, advisory2, advisory3]),
                    )]),
                )])),
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut repo_config: IndexMap<BString, PhpMixed> = IndexMap::new();
    repo_config.insert(
        "url".into(),
        PhpMixed::string(BString::from("https://example.org/packages.json")),
    );
    repo_config.insert(
        "options".into(),
        str_kv(&[(
            BStr::new("http"),
            str_kv(&[(BStr::new("verify_peer"), PhpMixed::Bool(false))]),
        )]),
    );

    let repository =
        ComposerRepository::new(repo_config, null_io(), &config, http_downloader, None).unwrap();

    let constraint: AnyConstraint =
        SimpleConstraint::new("=", BString::from("1.0.0.0"), None).into();
    let mut map: IndexMap<BString, AnyConstraint> = IndexMap::new();
    map.insert(package_name.into(), constraint);

    let result = repository.get_security_advisories(map, false).unwrap();

    let actual = result.advisories.get(bstr::B(package_name)).unwrap();
    assert_eq!(expected_advisory_ids.len(), actual.len());
    for (i, expected_id) in expected_advisory_ids.iter().enumerate() {
        assert_eq!(expected_id, actual[i].advisory_id());
    }
}

fn s(v: &[u8]) -> PhpMixed {
    PhpMixed::string(v)
}

fn verify_peer_false() -> IndexMap<BString, PhpMixed> {
    IndexMap::from([(
        BString::from("http"),
        str_kv(&[(BStr::new("verify_peer"), PhpMixed::Bool(false))]),
    )])
}

// ['url' => 'https://example.org/packages.json', 'options' => ['http' => ['verify_peer' => false]]]
fn verify_peer_repo_config() -> IndexMap<BString, PhpMixed> {
    IndexMap::from([
        (
            BString::from("url"),
            s(B("https://example.org/packages.json")),
        ),
        (
            BString::from("options"),
            PhpMixed::Array(verify_peer_false()),
        ),
    ])
}

fn exact_constraint_map(pairs: &[(&[u8], &[u8])]) -> IndexMap<BString, AnyConstraint> {
    pairs
        .iter()
        .map(|(name, version)| {
            (
                BString::from(*name),
                SimpleConstraint::new("=", BString::from(*version), None).into(),
            )
        })
        .collect()
}

#[test]
fn test_get_filter_with_matching_lists() {
    let (config, _home) = create_config();

    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            expect_full(
                "https://example.org/packages.json",
                Some(verify_peer_false()),
                200,
                json_file_encode(&str_kv(&[
                    (
                        BStr::new("metadata-url"),
                        s(B("https://example.org/p2/%package%.json")),
                    ),
                    (
                        BStr::new("filter"),
                        str_kv(&[
                            (BStr::new("metadata"), PhpMixed::Bool(true)),
                            (
                                BStr::new("lists"),
                                str_kv(&[(
                                    BStr::new("test"),
                                    str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                )]),
                            ),
                        ]),
                    ),
                ])),
                vec![],
            ),
            expect_full(
                "https://example.org/p2/acme/package.json",
                Some(verify_peer_false()),
                200,
                json_file_encode(&str_kv(&[(
                    BStr::new("filter"),
                    str_kv(&[(
                        BStr::new("test"),
                        PhpMixed::List(vec![str_kv(&[
                            (BStr::new("constraint"), s(B("*"))),
                            (
                                BStr::new("url"),
                                s(B("https://example.org/acme/package/filters.json")),
                            ),
                            (BStr::new("reason"), s(B("Malicious code detected"))),
                            (BStr::new("id"), s(B("ID-test"))),
                        ])]),
                    )]),
                )])),
                vec![],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("acme/package"), B("1.0.0.0"))]),
            &[BString::from("test")],
        )
        .unwrap();

    let constraint: AnyConstraint = MatchAllConstraint::new(Some(BString::from("*"))).into();
    let expected: IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>> = IndexMap::from([(
        BString::from("test"),
        vec![std::rc::Rc::new(FilterListEntry::new(
            BString::from("acme/package"),
            constraint,
            BString::from("test"),
            Some(BString::from(
                "https://example.org/acme/package/filters.json",
            )),
            Some(BString::from("Malicious code detected")),
            Some(BString::from("ID-test")),
            None,
        ))],
    )]);
    // assertEquals() on objects compares every property, which Debug prints.
    assert_eq!(
        display_to_bytes(format_args!("{expected:?}")),
        display_to_bytes(format_args!("{filter:?}"))
    );
}

#[test]
fn test_user_filter_disabled_false_short_circuits_has_filter_and_get_filter_lists() {
    let (config, _home) = create_config();

    // No HTTP requests should be issued when the user has set `filter: false`,
    // so we configure the mock with no expectations.
    let (http_downloader, _http_guard) =
        get_http_downloader_mock(vec![], true, HttpDownloaderMockHandler::default());

    let repository = ComposerRepository::new(
        IndexMap::from([
            (
                BString::from("url"),
                s(B("https://example.org/packages.json")),
            ),
            (BString::from("filter"), PhpMixed::Bool(false)),
        ]),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    assert!(!repository.has_filter().unwrap());
    assert!(repository.get_filter_lists().unwrap().is_empty());
}

#[test]
fn test_user_filter_per_list_opt_out() {
    let (config, _home) = create_config();

    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![expect_full(
            "https://example.org/packages.json",
            Some(verify_peer_false()),
            200,
            json_file_encode(&str_kv(&[
                (
                    BStr::new("metadata-url"),
                    s(B("https://example.org/p2/%package%.json")),
                ),
                (
                    BStr::new("filter"),
                    str_kv(&[
                        (BStr::new("metadata"), PhpMixed::Bool(true)),
                        (
                            BStr::new("lists"),
                            str_kv(&[
                                (
                                    BStr::new("malware"),
                                    str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                ),
                                (
                                    BStr::new("typosquatting"),
                                    str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                ),
                                (
                                    BStr::new("deprecated"),
                                    str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                ),
                            ]),
                        ),
                    ]),
                ),
            ])),
            vec![],
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut repo_config = verify_peer_repo_config();
    repo_config.insert(
        "filter".into(),
        str_kv(&[
            (BStr::new("typosquatting"), PhpMixed::Bool(false)),
            // Opting out of a list this repo doesn't advertise is harmless.
            (BStr::new("unknown-list"), PhpMixed::Bool(false)),
        ]),
    );
    let repository =
        ComposerRepository::new(repo_config, null_io(), &config, http_downloader, None).unwrap();

    assert!(repository.has_filter().unwrap());
    assert_eq!(
        vec![BString::from("malware"), BString::from("deprecated")],
        repository.get_filter_lists().unwrap()
    );
}

#[test]
fn test_user_filter_accepts_true_as_no_op() {
    let (config, _home) = create_config();

    // `true` is undocumented but accepted silently so layered configs can
    // round-trip a key without losing data; it has no effect because
    // unmentioned lists are already enabled.
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![expect_full(
            "https://example.org/packages.json",
            Some(verify_peer_false()),
            200,
            json_file_encode(&str_kv(&[
                (
                    BStr::new("metadata-url"),
                    s(B("https://example.org/p2/%package%.json")),
                ),
                (
                    BStr::new("filter"),
                    str_kv(&[
                        (BStr::new("metadata"), PhpMixed::Bool(true)),
                        (
                            BStr::new("lists"),
                            str_kv(&[
                                (
                                    BStr::new("malware"),
                                    str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                ),
                                (
                                    BStr::new("typosquatting"),
                                    str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                ),
                            ]),
                        ),
                    ]),
                ),
            ])),
            vec![],
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let mut repo_config = verify_peer_repo_config();
    repo_config.insert(
        "filter".into(),
        str_kv(&[
            (BStr::new("malware"), PhpMixed::Bool(true)),
            (BStr::new("typosquatting"), PhpMixed::Bool(false)),
        ]),
    );
    let repository =
        ComposerRepository::new(repo_config, null_io(), &config, http_downloader, None).unwrap();

    assert!(repository.has_filter().unwrap());
    assert_eq!(
        vec![BString::from("malware")],
        repository.get_filter_lists().unwrap()
    );
}

// packages.json advertising a malware list with the given extra filter key
// (`summary-url` or `api-url`).
fn malware_packages_json(extra_key: &BStr, extra_value: &[u8]) -> BString {
    json_file_encode(&str_kv(&[
        (
            BStr::new("metadata-url"),
            s(B("https://example.org/p2/%package%.json")),
        ),
        (
            BStr::new("filter"),
            str_kv(&[
                (BStr::new("metadata"), PhpMixed::Bool(true)),
                (
                    BStr::new("lists"),
                    str_kv(&[(
                        BStr::new("malware"),
                        str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                    )]),
                ),
                (extra_key, s(extra_value)),
            ]),
        ),
    ]))
}

// A per-package metadata file holding one malware entry without a "package" field.
fn malware_metadata_json(reason: &[u8], id: &[u8]) -> BString {
    json_file_encode(&str_kv(&[(
        BStr::new("filter"),
        str_kv(&[(
            BStr::new("malware"),
            PhpMixed::List(vec![str_kv(&[
                (BStr::new("constraint"), s(B("*"))),
                (
                    BStr::new("url"),
                    s(B("https://example.org/evil/pkg/filters.json")),
                ),
                (BStr::new("reason"), s(reason)),
                (BStr::new("id"), s(id)),
            ])]),
        )]),
    )]))
}

#[test]
fn test_get_filter_skips_metadata_fetches_for_packages_not_in_summary() {
    let (config, _home) = create_config();

    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            expect_full(
                "https://example.org/packages.json",
                Some(verify_peer_false()),
                200,
                malware_packages_json(BStr::new("summary-url"), B("/lists/all/summary.json")),
                vec![],
            ),
            expect_full(
                "https://example.org/lists/all/summary.json",
                Some(verify_peer_false()),
                200,
                json_file_encode(&str_kv(&[(
                    BStr::new("filter"),
                    str_kv(&[(
                        BStr::new("malware"),
                        str_kv(&[(BStr::new("evil/pkg"), s(B("^1.0")))]),
                    )]),
                )])),
                vec![],
            ),
            expect_full(
                "https://example.org/p2/evil/pkg.json",
                Some(verify_peer_false()),
                200,
                malware_metadata_json(B("Confirmed malware"), B("ID-test")),
                vec![],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("1.0.0.0")), (B("safe/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();

    assert!(filter.contains_key(B("malware")));
    assert_eq!(1, filter[B("malware")].len());
    assert_eq!("evil/pkg", filter[B("malware")][0].package_name);
}

#[test]
fn test_get_filter_skips_summary_lists_not_in_configured_lists() {
    let (config, _home) = create_config();

    // typosquatting list is in the summary but not in configuredLists; no metadata fetch should happen.
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            expect_full(
                "https://example.org/packages.json",
                Some(verify_peer_false()),
                200,
                json_file_encode(&str_kv(&[
                    (
                        BStr::new("metadata-url"),
                        s(B("https://example.org/p2/%package%.json")),
                    ),
                    (
                        BStr::new("filter"),
                        str_kv(&[
                            (BStr::new("metadata"), PhpMixed::Bool(true)),
                            (
                                BStr::new("lists"),
                                str_kv(&[
                                    (
                                        BStr::new("malware"),
                                        str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                    ),
                                    (
                                        BStr::new("typosquatting"),
                                        str_kv(&[(BStr::new("enabled"), PhpMixed::Bool(true))]),
                                    ),
                                ]),
                            ),
                            (BStr::new("summary-url"), s(B("/lists/all/summary.json"))),
                        ]),
                    ),
                ])),
                vec![],
            ),
            expect_full(
                "https://example.org/lists/all/summary.json",
                Some(verify_peer_false()),
                200,
                json_file_encode(&str_kv(&[(
                    BStr::new("filter"),
                    str_kv(&[(
                        BStr::new("typosquatting"),
                        str_kv(&[(BStr::new("lookalike/pkg"), s(B("*")))]),
                    )]),
                )])),
                vec![],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("lookalike/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();

    assert!(filter.is_empty());
}

#[test]
fn test_get_filter_skips_packages_with_non_intersecting_summary_constraint() {
    let (config, _home) = create_config();

    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            expect_full(
                "https://example.org/packages.json",
                Some(verify_peer_false()),
                200,
                malware_packages_json(BStr::new("summary-url"), B("/lists/all/summary.json")),
                vec![],
            ),
            expect_full(
                "https://example.org/lists/all/summary.json",
                Some(verify_peer_false()),
                200,
                json_file_encode(&str_kv(&[(
                    BStr::new("filter"),
                    str_kv(&[(
                        BStr::new("malware"),
                        str_kv(&[(BStr::new("evil/pkg"), s(B("^1.0")))]),
                    )]),
                )])),
                vec![],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    // Requested constraint =2.5.0 does not intersect summary constraint ^1.0; no metadata fetch.
    let filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("2.5.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();

    assert!(filter.is_empty());
}

#[test]
fn test_get_filter_skips_summary_when_metadata_already_fetched() {
    let (config, _home) = create_config();

    // Only one fetch of each URL is expected: the second getFilter() call must skip the
    // summary entirely (freshMetadataUrls is non-empty) and short-circuit the metadata fetch.
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            expect_full(
                "https://example.org/packages.json",
                None,
                200,
                malware_packages_json(BStr::new("summary-url"), B("/lists/all/summary.json")),
                vec![BString::from(
                    "Last-Modified: Tue, 01 Jan 2099 00:00:00 GMT",
                )],
            ),
            expect_full(
                "https://example.org/lists/all/summary.json",
                None,
                200,
                json_file_encode(&str_kv(&[(
                    BStr::new("filter"),
                    str_kv(&[(
                        BStr::new("malware"),
                        str_kv(&[(BStr::new("evil/pkg"), s(B("*")))]),
                    )]),
                )])),
                vec![BString::from(
                    "Last-Modified: Tue, 01 Jan 2099 00:00:00 GMT",
                )],
            ),
            expect_full(
                "https://example.org/p2/evil/pkg.json",
                None,
                200,
                malware_metadata_json(B("Confirmed malware"), B("ID-test")),
                vec![BString::from(
                    "Last-Modified: Tue, 01 Jan 2030 00:00:00 GMT",
                )],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let first_filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();
    assert_eq!(1, first_filter[B("malware")].len());

    // Second call on the same instance: freshMetadataUrls is populated, so no further HTTP requests should be issued.
    let second_filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();
    assert_eq!(1, second_filter[B("malware")].len());
    assert_eq!("evil/pkg", second_filter[B("malware")][0].package_name);
}

#[test]
fn test_get_filter_reuses_cached_summary_on304() {
    let (config, _home) = create_config();

    let packages_json_body =
        malware_packages_json(BStr::new("summary-url"), B("/lists/all/summary.json"));
    let summary_body = json_file_encode(&str_kv(&[(
        BStr::new("filter"),
        str_kv(&[(
            BStr::new("malware"),
            str_kv(&[(BStr::new("evil/pkg"), s(B("*")))]),
        )]),
    )]));
    let metadata_body = malware_metadata_json(B("Confirmed malware"), B("ID-test"));

    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            // First call: fresh fetches, populating the on-disk cache.
            expect_full(
                "https://example.org/packages.json",
                None,
                200,
                packages_json_body,
                vec![BString::from(
                    "Last-Modified: Tue, 01 Jan 2030 00:00:00 GMT",
                )],
            ),
            expect_full(
                "https://example.org/lists/all/summary.json",
                None,
                200,
                summary_body,
                vec![BString::from(
                    "Last-Modified: Tue, 01 Jan 2030 00:00:00 GMT",
                )],
            ),
            expect_full(
                "https://example.org/p2/evil/pkg.json",
                None,
                200,
                metadata_body,
                vec![BString::from(
                    "Last-Modified: Tue, 01 Jan 2030 00:00:00 GMT",
                )],
            ),
            // Second call: cache age on packages.json keeps it cache-fresh; summary + metadata revalidate via 304.
            expect_full(
                "https://example.org/lists/all/summary.json",
                None,
                304,
                "",
                vec![],
            ),
            expect_full(
                "https://example.org/p2/evil/pkg.json",
                None,
                304,
                "",
                vec![],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let first_repo = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader.clone(),
        None,
    )
    .unwrap();
    let first_filter = first_repo
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();
    assert_eq!(1, first_filter[B("malware")].len());

    let second_repo = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();
    let second_filter = second_repo
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();

    assert_eq!(1, second_filter[B("malware")].len());
    assert_eq!("evil/pkg", second_filter[B("malware")][0].package_name);
}

#[test]
fn test_get_filter_uses_api_url_instead_of_summary() {
    let (config, _home) = create_config();

    let expected_api_request_body = json_encode(&str_kv(&[
        (
            BStr::new("packages"),
            PhpMixed::List(vec![
                s(B("pkg://composer/evil/pkg")),
                s(B("pkg://composer/safe/pkg")),
            ]),
        ),
        (BStr::new("lists"), PhpMixed::List(vec![s(B("malware"))])),
    ]))
    .unwrap();

    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            expect_full(
                "https://example.org/packages.json",
                Some(verify_peer_false()),
                200,
                malware_packages_json(BStr::new("api-url"), B("/api/filter")),
                vec![],
            ),
            expect_full(
                "https://example.org/api/filter",
                Some(IndexMap::from([(
                    BString::from("http"),
                    str_kv(&[
                        (BStr::new("verify_peer"), PhpMixed::Bool(false)),
                        (BStr::new("method"), s(B("POST"))),
                        (
                            BStr::new("header"),
                            PhpMixed::List(vec![s(B("Content-type: application/json"))]),
                        ),
                        (BStr::new("timeout"), PhpMixed::Int(10)),
                        (
                            BStr::new("content"),
                            PhpMixed::String(expected_api_request_body),
                        ),
                    ]),
                )])),
                200,
                json_file_encode(&str_kv(&[(
                    BStr::new("filter"),
                    str_kv(&[(
                        BStr::new("malware"),
                        PhpMixed::List(vec![str_kv(&[
                            (BStr::new("package"), s(B("evil/pkg"))),
                            (BStr::new("constraint"), s(B("*"))),
                            (
                                BStr::new("url"),
                                s(B("https://example.org/evil/pkg/filters.json")),
                            ),
                            (BStr::new("reason"), s(B("Confirmed malware"))),
                            (BStr::new("id"), s(B("ID-api"))),
                        ])]),
                    )]),
                )])),
                vec![],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    let filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("1.0.0.0")), (B("safe/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();

    assert!(filter.contains_key(B("malware")));
    assert_eq!(1, filter[B("malware")].len());
    assert_eq!("evil/pkg", filter[B("malware")][0].package_name);
    assert_eq!(Some(BString::from("ID-api")), filter[B("malware")][0].id);
}

#[test]
fn test_get_filter_skips_api_url_when_metadata_already_fetched() {
    let (config, _home) = create_config();

    // When per-package metadata has already been fetched in this run, api-url must be
    // skipped: the existing per-package metadata loop will short-circuit on the cache and
    // surface the filter entries from there. We simulate that prior fetch by seeding
    // freshMetadataUrls via reflection.
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![
            expect_full(
                "https://example.org/packages.json",
                Some(verify_peer_false()),
                200,
                malware_packages_json(BStr::new("api-url"), B("/api/filter")),
                vec![],
            ),
            expect_full(
                "https://example.org/p2/evil/pkg.json",
                Some(verify_peer_false()),
                200,
                malware_metadata_json(B("From metadata"), B("ID-meta")),
                vec![],
            ),
        ],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let repository = ComposerRepository::new(
        verify_peer_repo_config(),
        null_io(),
        &config,
        http_downloader,
        None,
    )
    .unwrap();

    // Pretend a previous metadata fetch has already happened in this run.
    repository.__set_fresh_metadata_urls(IndexMap::from([(
        BString::from("https://example.org/p2/some-other/pkg.json"),
        true,
    )]));

    let filter = repository
        .get_filter(
            &exact_constraint_map(&[(B("evil/pkg"), B("1.0.0.0"))]),
            &[BString::from("malware")],
        )
        .unwrap();

    // api-url POST is not in the expectations list — strict mode would fail if it was hit.
    // The filter entry comes from the per-package metadata file, not from api-url.
    assert_eq!(1, filter[B("malware")].len());
    assert_eq!(Some(BString::from("ID-meta")), filter[B("malware")][0].id);
}
