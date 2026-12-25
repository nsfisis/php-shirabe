//! ref: composer/tests/Composer/Test/Package/LockerTest.php sha1:c5b43fbbae5d7c92777c3e3b206b5e3185465721

use crate::config_stub::ConfigStubBuilder;
use crate::process_executor_mock::{cmd_full, get_process_executor_mock};
use crate::test_case::{get_package, installation_manager};
use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::installer::{InstallationManager, InstallerInterface};
use shirabe::io::{BufferIO, IOInterface, NullIO};
use shirabe::json::{JsonEncodeOptions, JsonFile};
use shirabe::package::{CompletePackageHandle, Locker, PackageHandle, PackageInterfaceHandle};
use shirabe::plugin::plugin_interface;
use shirabe::repository::{
    ComposerRepository, FilterRepository, FindPackageConstraint,
    InstalledRepositoryInterfaceHandle, RepositoryInterfaceHandle, RepositoryManager,
};
use shirabe::util::r#loop::Loop;
use shirabe::util::{HttpDownloader, MockHandler, ProcessExecutor};
use shirabe_php_shim::{
    Catch as _, LogicException, PhpMixed, ToPhpString, bformat, date_create, filemtime, hash,
    json_decode_assoc, path_to_bytes, time, touch_with_mtime, trim, utf8_text,
};
use shirabe_symfony_console::output::VERBOSITY_NORMAL;

fn null_io() -> std::rc::Rc<dyn IOInterface> {
    std::rc::Rc::new(NullIO::new())
}

/// ref: LockerTest::getJsonContent — `JsonFile::encode(ksort([minimum-stability, name]), 0).unwrap()`.
fn get_json_content(custom_data: &[(&BStr, &BStr)]) -> BString {
    let mut data: IndexMap<BString, PhpMixed> = IndexMap::new();
    data.insert(
        "minimum-stability".into(),
        PhpMixed::string(BString::from("beta")),
    );
    data.insert("name".into(), PhpMixed::string(BString::from("test")));
    for (k, v) in custom_data {
        data.insert(k.to_php_string(), PhpMixed::string(v.to_php_string()));
    }
    data.sort_keys();

    JsonFile::encode_with_options(&PhpMixed::Array(data), JsonEncodeOptions::none())
        .unwrap()
        .to_owned()
}

/// Builds a `Locker` backed by a real `composer.lock` `JsonFile` inside a fresh temp dir,
/// replacing PHP's `getMockBuilder(JsonFile)`. When `lock_contents` is `Some`, the lock file is
/// created with the given raw JSON; otherwise no lock file exists (so `exists()` is false).
fn make_locker(
    json_content: &BStr,
    lock_contents: Option<&BStr>,
) -> (Locker, tempfile::TempDir, std::rc::Rc<dyn IOInterface>) {
    make_locker_with_io(null_io(), json_content, lock_contents)
}

fn make_locker_with_io(
    io: std::rc::Rc<dyn IOInterface>,
    json_content: &BStr,
    lock_contents: Option<&BStr>,
) -> (Locker, tempfile::TempDir, std::rc::Rc<dyn IOInterface>) {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let lock_path = temp_dir.path().join("composer.lock");
    if let Some(contents) = lock_contents {
        std::fs::write(&lock_path, contents).unwrap();
    }

    let json_file = JsonFile::new(&lock_path, None, None).unwrap();
    let process = std::rc::Rc::new(ProcessExecutor::new(Some(io.clone())));
    let locker = Locker::new(
        io.clone(),
        json_file,
        installation_manager(&io),
        json_content,
        process,
    );
    (locker, temp_dir, io)
}

#[test]
fn test_is_locked() {
    let json_content = get_json_content(&[]);
    let (locker, _temp_dir, _io) = make_locker(
        json_content.as_bstr(),
        Some(BStr::new(r#"{"packages": []}"#)),
    );

    assert!(locker.is_locked());
}

#[test]
fn test_get_not_locked_packages() {
    let json_content = get_json_content(&[]);
    // No lock file written => JsonFile::exists() is false.
    let (locker, _temp_dir, _io) = make_locker(json_content.as_bstr(), None);

    let err = locker
        .get_locked_repository(false)
        .expect_err("getLockedRepository should fail when no lock file exists");
    assert!(
        err.is_instanceof::<LogicException>(),
        "expected LogicException, got: {err}"
    );
}

#[test]
fn test_get_locked_packages() {
    let json_content = get_json_content(&[]);
    let lock = BStr::new(
        r#"{"packages": [
        {"name": "pkg1", "version": "1.0.0-beta"},
        {"name": "pkg2", "version": "0.1.10"}
    ]}"#,
    );
    let (locker, _temp_dir, _io) = make_locker(json_content.as_bstr(), Some(lock));

    let repo: RepositoryInterfaceHandle = locker.get_locked_repository(false).unwrap().into();

    assert!(
        repo.find_package(
            bstr::BStr::new("pkg1"),
            FindPackageConstraint::String(BString::from("1.0.0-beta"))
        )
        .unwrap()
        .is_some()
    );
    assert!(
        repo.find_package(
            bstr::BStr::new("pkg2"),
            FindPackageConstraint::String(BString::from("0.1.10"))
        )
        .unwrap()
        .is_some()
    );
}

#[test]
fn test_set_lock_data() {
    let json_content = bformat!("{}  ", get_json_content(&[]));
    let (locker, temp_dir, _io) = make_locker(json_content.as_bstr(), None);

    let package1: PackageInterfaceHandle = CompletePackageHandle::new(
        BString::from("pkg1"),
        BString::from("1.0.0.0"),
        BString::from("1.0.0-beta"),
    )
    .into();
    let package2: PackageInterfaceHandle = CompletePackageHandle::new(
        BString::from("pkg2"),
        BString::from("0.1.10.0"),
        BString::from("0.1.10"),
    )
    .into();

    let content_hash = hash("md5", trim(&json_content));

    let mut platform_overrides: IndexMap<BString, PhpMixed> = IndexMap::new();
    platform_overrides.insert("foo/bar".into(), PhpMixed::string(BString::from("1.0")));

    locker
        .set_lock_data(
            vec![package1, package2],
            Some(vec![]),
            IndexMap::new(),
            IndexMap::new(),
            vec![],
            bstr::BStr::new("dev"),
            IndexMap::new(),
            false,
            false,
            platform_overrides,
            true,
        )
        .unwrap();

    // The real JsonFile writes composer.lock; read it back and assert on the persisted structure,
    // standing in for PHPUnit's `->method('write')->with([...])` expectation.
    let written =
        bstr::BString::from(std::fs::read(temp_dir.path().join("composer.lock")).unwrap());
    let value: serde_json::Value = serde_json::from_slice(&written).unwrap();

    assert_eq!(
        value["content-hash"],
        serde_json::json!(utf8_text(&content_hash).unwrap())
    );
    assert_eq!(
        value["packages"],
        serde_json::json!([
            {"name": "pkg1", "version": "1.0.0-beta", "type": "library"},
            {"name": "pkg2", "version": "0.1.10", "type": "library"},
        ])
    );
    assert_eq!(value["packages-dev"], serde_json::json!([]));
    assert_eq!(value["aliases"], serde_json::json!([]));
    assert_eq!(value["minimum-stability"], serde_json::json!("dev"));
    assert_eq!(value["stability-flags"], serde_json::json!({}));
    assert_eq!(value["platform"], serde_json::json!({}));
    assert_eq!(value["platform-dev"], serde_json::json!({}));
    assert_eq!(
        value["platform-overrides"],
        serde_json::json!({"foo/bar": "1.0"})
    );
    assert_eq!(value["prefer-stable"], serde_json::json!(false));
    assert_eq!(value["prefer-lowest"], serde_json::json!(false));
    assert_eq!(
        value["plugin-api-version"],
        serde_json::json!(utf8_text(plugin_interface::PLUGIN_API_VERSION).unwrap())
    );
    assert_eq!(
        value["_readme"],
        serde_json::json!([
            "This file locks the dependencies of your project to a known state",
            "Read more about it at https://getcomposer.org/doc/01-basic-usage.md#installing-dependencies",
            "This file is @generated automatically",
        ])
    );
}

#[test]
fn test_lock_bad_packages() {
    let json_content = get_json_content(&[]);
    let (locker, _temp_dir, _io) = make_locker(json_content.as_bstr(), None);

    // PHP mocks a PackageInterface with only getPrettyName()='pkg1' (and an empty pretty version),
    // which makes lockPackages throw a LogicException. A real package with an empty pretty version
    // reproduces that branch.
    let package1: PackageInterfaceHandle = CompletePackageHandle::new(
        BString::from("pkg1"),
        BString::default(),
        BString::default(),
    )
    .into();

    let err = locker
        .set_lock_data(
            vec![package1],
            Some(vec![]),
            IndexMap::new(),
            IndexMap::new(),
            vec![],
            bstr::BStr::new("dev"),
            IndexMap::new(),
            false,
            false,
            IndexMap::new(),
            true,
        )
        .expect_err("setLockData should fail for a package with no version");
    assert!(
        err.is_instanceof::<LogicException>(),
        "expected LogicException, got: {err}"
    );
}

#[test]
fn test_is_fresh() {
    let json_content = get_json_content(&[]);
    let lock = bformat!("{{\"hash\": \"{}\"}}", hash("md5", &json_content));
    let (locker, _temp_dir, _io) = make_locker(json_content.as_bstr(), Some(lock.as_bstr()));

    assert!(locker.is_fresh().unwrap());
}

#[test]
fn test_is_fresh_false() {
    let json_content = get_json_content(&[]);
    // PHP stores the *content string* of a different composer.json in the hash field (an obviously
    // non-matching value), so isFresh() is false.
    let other = get_json_content(&[(BStr::new("name"), BStr::new("test2"))]);
    let lock = JsonFile::encode_with_options(
        &PhpMixed::Array({
            let mut m: IndexMap<BString, PhpMixed> = IndexMap::new();
            m.insert("hash".into(), PhpMixed::string(other));
            m
        }),
        JsonEncodeOptions::none(),
    )
    .unwrap();
    let (locker, _temp_dir, _io) =
        make_locker(json_content.as_bstr(), Some(lock.to_owned().as_bstr()));

    assert!(!locker.is_fresh().unwrap());
}

#[test]
fn test_is_fresh_with_content_hash() {
    let json_content = get_json_content(&[]);
    let lock = bformat!(
        "{{\"hash\": \"{}\", \"content-hash\": \"{}\"}}",
        hash("md5", bformat!("{json_content}  ")),
        hash("md5", &json_content)
    );
    let (locker, _temp_dir, _io) = make_locker(json_content.as_bstr(), Some(lock.as_bstr()));

    assert!(locker.is_fresh().unwrap());
}

#[test]
fn test_is_fresh_with_content_hash_and_no_hash() {
    let json_content = get_json_content(&[]);
    let lock = bformat!("{{\"content-hash\": \"{}\"}}", hash("md5", &json_content));
    let (locker, _temp_dir, _io) = make_locker(json_content.as_bstr(), Some(lock.as_bstr()));

    assert!(locker.is_fresh().unwrap());
}

#[test]
fn test_is_fresh_false_with_content_hash() {
    let json_content = get_json_content(&[]);
    let different_hash = hash(
        "md5",
        get_json_content(&[(BStr::new("name"), BStr::new("test2"))]),
    );
    let lock =
        bformat!("{{\"hash\": \"{different_hash}\", \"content-hash\": \"{different_hash}\"}}");
    let (locker, _temp_dir, _io) = make_locker(json_content.as_bstr(), Some(lock.as_bstr()));

    assert!(!locker.is_fresh().unwrap());
}

#[test]
fn test_content_hash_includes_policy_config() {
    let content_hash =
        |json: serde_json::Value| Locker::get_content_hash(serde_json::to_vec(&json).unwrap());
    let base = content_hash(
        serde_json::json!({ "name": "test", "config": { "platform": { "php": "8.1.0" } } }),
    )
    .unwrap();
    let with_policy = content_hash(serde_json::json!({
        "name": "test",
        "config": {
            "platform": { "php": "8.1.0" },
            "policy": { "cooldown": { "period": "7days" } },
        },
    }))
    .unwrap();
    let with_other_config = content_hash(serde_json::json!({
        "name": "test",
        "config": { "platform": { "php": "8.1.0" }, "sort-packages": true },
    }))
    .unwrap();

    assert_ne!(base, with_policy);
    assert_eq!(base, with_other_config);
}

#[test]
fn test_update_hash_keeps_the_new_lock_mtime_and_touches_an_up_to_date_vendor_dir() {
    let (locker, dir, composer_json) = set_up_hash_update(time() - 30, time() - 20);
    let lock_path = dir.path().join("composer.lock");
    let vendor_dir = dir.path().join("vendor");

    locker
        .update_hash(
            &JsonFile::new(dir.path().join("composer.json"), None, None).unwrap(),
            None,
            Some(&vendor_dir),
        )
        .unwrap();

    let lock = JsonFile::parse_json(Some(&std::fs::read(&lock_path).unwrap()), None).unwrap();
    assert_eq!(
        Some(Locker::get_content_hash(&composer_json).unwrap().as_bstr()),
        lock.as_array().unwrap()[B("content-hash")].as_string()
    );
    assert!(filemtime(&lock_path).unwrap() > time() - 20);
    assert!(filemtime(&vendor_dir).unwrap() >= filemtime(&lock_path).unwrap());
}

#[test]
fn test_update_hash_leaves_an_outdated_vendor_dir_alone() {
    let vendor_mtime = time() - 30;
    let (locker, dir, _composer_json) = set_up_hash_update(time() - 20, vendor_mtime);
    let vendor_dir = dir.path().join("vendor");

    locker
        .update_hash(
            &JsonFile::new(dir.path().join("composer.json"), None, None).unwrap(),
            None,
            Some(&vendor_dir),
        )
        .unwrap();

    assert_eq!(Some(vendor_mtime), filemtime(&vendor_dir));
}

/// Returns the locker, the directory with its files and the new composer.json contents
fn set_up_hash_update(lock_mtime: i64, vendor_mtime: i64) -> (Locker, tempfile::TempDir, BString) {
    let composer_json = bformat!(
        "{}\n",
        JsonFile::encode(&PhpMixed::Array(from_json(
            serde_json::json!({"require": {"acme/foo": "^2.0"}})
        )))
        .unwrap()
    );
    let lock = JsonFile::encode(&PhpMixed::Array(from_json(serde_json::json!({
        "content-hash": "stale",
        "packages": [],
        "packages-dev": [],
        "stability-flags": {},
        "platform": {},
        "platform-dev": {},
    }))))
    .unwrap();
    let (locker, dir, _io) = make_locker(composer_json.as_bstr(), Some(lock.as_bstr()));
    std::fs::write(dir.path().join("composer.json"), &composer_json).unwrap();
    std::fs::create_dir(dir.path().join("vendor")).unwrap();
    assert!(touch_with_mtime(
        dir.path().join("composer.lock"),
        lock_mtime
    ));
    assert!(touch_with_mtime(dir.path().join("vendor"), vendor_mtime));

    (locker, dir, composer_json)
}

fn from_json(json: serde_json::Value) -> IndexMap<BString, PhpMixed> {
    match json_decode_assoc(serde_json::to_vec(&json).unwrap()).unwrap() {
        PhpMixed::Array(array) => array,
        PhpMixed::List(list) if list.is_empty() => IndexMap::new(),
        _ => unreachable!(),
    }
}

fn create_repository_manager_with_headers() -> (std::rc::Rc<RepositoryManager>, tempfile::TempDir) {
    let io = null_io();
    let home = tempfile::tempdir().unwrap();
    let config = ConfigStubBuilder::new()
        .with("home", PhpMixed::string(path_to_bytes(home.path())))
        .build_shared();
    let http_downloader = std::rc::Rc::new(HttpDownloader::__new_mock(io.clone(), config.clone()));

    let composer_repository = |repo_config: serde_json::Value| {
        RepositoryInterfaceHandle::new(
            ComposerRepository::new(
                from_json(repo_config),
                io.clone(),
                &config,
                http_downloader.clone(),
                None,
            )
            .unwrap(),
        )
    };

    let rm = RepositoryManager::new(
        io.clone(),
        config.clone(),
        http_downloader.clone(),
        None,
        None,
    );
    rm.add_repository(composer_repository(serde_json::json!({
        "url": "https://example.org",
        "options": { "http": { "header": ["API-TOKEN: base"] } },
    })));
    // added after its parent URL so the longest match has to win, and filtered as only/exclude/canonical would do
    rm.add_repository(RepositoryInterfaceHandle::new(
        FilterRepository::new(
            composer_repository(serde_json::json!({
                "url": "https://example.org/team",
                "options": { "http": { "header": ["API-TOKEN: team"] } },
            })),
            from_json(serde_json::json!({ "canonical": false })),
        )
        .unwrap(),
    ));
    rm.add_repository(composer_repository(
        serde_json::json!({ "url": "https://no-header.example.org" }),
    ));

    (std::rc::Rc::new(rm), home)
}

fn get_package_with_dist(
    name: impl Into<BString>,
    dist_url: impl Into<BString>,
    transport_options: serde_json::Value,
) -> PackageInterfaceHandle {
    let package = PackageHandle::new(name.into(), "1.0.0.0".into(), "1.0.0".into());
    package.set_dist_type(Some("zip".into()));
    package.set_dist_url(Some(dist_url.into()));
    let package: PackageInterfaceHandle = package.into();
    package.set_transport_options(from_json(transport_options));

    package
}

#[test]
fn test_set_lock_data_writes_published_time_after_time() {
    let (locker, temp_dir, _io) = make_locker(get_json_content(&[]).as_bstr(), None);

    let package = CompletePackageHandle::new("pkg1".into(), "1.0.0.0".into(), "1.0.0".into());
    package.set_release_date(Some(date_create("2026-01-01T00:00:00+00:00").unwrap()));
    package.set_published_date(Some(date_create("2026-01-02T00:00:00+00:00").unwrap()));

    locker
        .set_lock_data(
            vec![package.into()],
            Some(vec![]),
            IndexMap::new(),
            IndexMap::new(),
            vec![],
            BStr::new("dev"),
            IndexMap::new(),
            false,
            false,
            IndexMap::new(),
            true,
        )
        .unwrap();

    let written = JsonFile::parse_json(
        Some(&std::fs::read(temp_dir.path().join("composer.lock")).unwrap()),
        None,
    )
    .unwrap();
    let package = written.as_array().unwrap()[B("packages")]
        .as_list()
        .unwrap()[0]
        .as_array()
        .unwrap();
    assert_eq!(
        vec!["name", "version", "type", "time", "published-time"],
        package.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        Some(BStr::new("2026-01-02T00:00:00+00:00")),
        package[B("published-time")].as_string()
    );
}

/// Stands in for the InstallationManager mock whose getInstallPath() returns a fixed path.
#[derive(Debug)]
struct FixedPathInstaller(std::path::PathBuf);

#[async_trait::async_trait(?Send)]
impl InstallerInterface for FixedPathInstaller {
    fn supports(&self, _package_type: &BStr) -> anyhow::Result<bool> {
        Ok(true)
    }

    fn is_installed(
        &self,
        _repo: &InstalledRepositoryInterfaceHandle,
        _package: PackageInterfaceHandle,
    ) -> anyhow::Result<bool> {
        unreachable!()
    }

    async fn download(
        &self,
        _package: PackageInterfaceHandle,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn prepare(
        &self,
        _type: &BStr,
        _package: PackageInterfaceHandle,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn install(
        &self,
        _repo: &InstalledRepositoryInterfaceHandle,
        _package: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn update(
        &self,
        _repo: &InstalledRepositoryInterfaceHandle,
        _initial: PackageInterfaceHandle,
        _target: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn uninstall(
        &self,
        _repo: &InstalledRepositoryInterfaceHandle,
        _package: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    async fn cleanup(
        &self,
        _type: &BStr,
        _package: PackageInterfaceHandle,
        _prev_package: Option<PackageInterfaceHandle>,
    ) -> anyhow::Result<Option<PhpMixed>> {
        unreachable!()
    }

    fn get_install_path(
        &self,
        _package: PackageInterfaceHandle,
    ) -> anyhow::Result<Option<std::path::PathBuf>> {
        Ok(Some(self.0.clone()))
    }
}

/// `installation_manager()` is the counterpart of PHP's InstallationManagerMock, which does not ask
/// the installers for the path.
fn fixed_path_installation_manager(
    io: &std::rc::Rc<dyn IOInterface>,
    path: &std::path::Path,
) -> std::rc::Rc<InstallationManager> {
    let config = std::rc::Rc::new(Config::new(false, None));
    let http_downloader = std::rc::Rc::new(HttpDownloader::__new_mock(io.clone(), config));
    let r#loop = std::rc::Rc::new(Loop::new(http_downloader, None));
    let manager = InstallationManager::new(r#loop, io.clone(), None);
    manager.add_installer(std::rc::Rc::new(FixedPathInstaller(path.to_path_buf())));
    std::rc::Rc::new(manager)
}

#[test]
fn test_set_lock_data_does_not_look_up_time_for_reference_starting_with_dash() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let lock_path = temp_dir.path().join("composer.lock");
    let io = null_io();
    let installation_manager = fixed_path_installation_manager(&io, temp_dir.path());
    let (process, _guard) = get_process_executor_mock(vec![], true, MockHandler::default());
    let locker = Locker::new(
        io,
        JsonFile::new(&lock_path, None, None).unwrap(),
        installation_manager,
        get_json_content(&[]).as_bstr(),
        process,
    );

    let package = get_package("pkg1", "dev-main");
    package.__set_source_type(Some("git".into()));
    package.set_source_url(Some("https://example.com/vendor/package".into()));
    package.set_source_reference(Some("--foo=bar".into()));
    package.set_installation_source(Some("source".into()));

    locker
        .set_lock_data(
            vec![package],
            Some(vec![]),
            IndexMap::new(),
            IndexMap::new(),
            vec![],
            BStr::new("dev"),
            IndexMap::new(),
            false,
            false,
            IndexMap::new(),
            true,
        )
        .unwrap();

    let written = JsonFile::parse_json(Some(&std::fs::read(&lock_path).unwrap()), None).unwrap();
    let package = &written.as_array().unwrap()[B("packages")]
        .as_list()
        .unwrap()[0];
    assert!(!package.as_array().unwrap().contains_key(B("time")));
}

// Not in Composer's test suite.
#[test]
fn test_set_lock_data_looks_up_time_for_dist_reference_if_source_reference_is_empty() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let lock_path = temp_dir.path().join("composer.lock");
    let io = null_io();
    let installation_manager = fixed_path_installation_manager(&io, temp_dir.path());
    let (process, _guard) = get_process_executor_mock(
        vec![cmd_full(
            ["hg", "log", "--template", "{date|hgdate}", "-r", "distref"],
            0,
            "1700000000 0",
            "",
        )],
        true,
        MockHandler::default(),
    );
    let locker = Locker::new(
        io,
        JsonFile::new(&lock_path, None, None).unwrap(),
        installation_manager,
        get_json_content(&[]).as_bstr(),
        process,
    );

    let package = get_package("pkg1", "dev-main");
    package.__set_source_type(Some("hg".into()));
    package.set_source_url(Some("https://example.com/vendor/package".into()));
    package.set_source_reference(Some("".into()));
    package.set_dist_reference(Some("distref".into()));
    package.set_installation_source(Some("source".into()));

    locker
        .set_lock_data(
            vec![package],
            Some(vec![]),
            IndexMap::new(),
            IndexMap::new(),
            vec![],
            BStr::new("dev"),
            IndexMap::new(),
            false,
            false,
            IndexMap::new(),
            true,
        )
        .unwrap();

    let written = JsonFile::parse_json(Some(&std::fs::read(&lock_path).unwrap()), None).unwrap();
    let package = &written.as_array().unwrap()[B("packages")]
        .as_list()
        .unwrap()[0];
    assert_eq!(
        package.as_array().unwrap()[B("time")].as_string(),
        Some("2023-11-14T22:13:20+00:00".into())
    );
}

#[test]
fn test_set_lock_data_removes_restorable_http_headers() {
    let io = std::rc::Rc::new(BufferIO::new(BString::default(), VERBOSITY_NORMAL, None).unwrap());
    let (locker, temp_dir, _io) =
        make_locker_with_io(io.clone(), get_json_content(&[]).as_bstr(), None);
    let (rm, _home) = create_repository_manager_with_headers();
    locker.set_repository_manager(rm);

    let packages = vec![
        get_package_with_dist(
            "a/base",
            "https://example.org/dists/a.zip",
            serde_json::json!({ "http": { "header": ["API-TOKEN: base"] } }),
        ),
        get_package_with_dist(
            "b/team",
            "https://example.org/team/dists/b.zip",
            serde_json::json!({ "http": { "header": ["API-TOKEN: team"], "timeout": 10 }, "ssl": { "verify_peer": false } }),
        ),
        get_package_with_dist(
            "c/other-header",
            "https://example.org/dists/c.zip",
            serde_json::json!({ "http": { "header": ["API-TOKEN: other"] } }),
        ),
        get_package_with_dist(
            "d/inline",
            "https://inline.example.net/d.zip",
            serde_json::json!({ "http": { "header": ["API-TOKEN: inline"] } }),
        ),
    ];

    locker
        .set_lock_data(
            packages.clone(),
            Some(vec![]),
            IndexMap::new(),
            IndexMap::new(),
            vec![],
            BStr::new("dev"),
            IndexMap::new(),
            false,
            false,
            IndexMap::new(),
            true,
        )
        .unwrap();

    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(temp_dir.path().join("composer.lock")).unwrap())
            .unwrap();
    let transport_options: Vec<(&serde_json::Value, Option<&serde_json::Value>)> =
        written["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|package| (&package["name"], package.get("transport-options")))
            .collect();
    assert_eq!(
        vec![
            (&serde_json::json!("a/base"), None),
            (
                &serde_json::json!("b/team"),
                Some(
                    &serde_json::json!({ "http": { "timeout": 10 }, "ssl": { "verify_peer": false } })
                )
            ),
            (
                &serde_json::json!("c/other-header"),
                Some(&serde_json::json!({ "http": { "header": ["API-TOKEN: other"] } }))
            ),
            (
                &serde_json::json!("d/inline"),
                Some(&serde_json::json!({ "http": { "header": ["API-TOKEN: inline"] } }))
            ),
        ],
        transport_options
    );
    let output = io.get_output();
    assert!(output.contains_str("The transport options of c/other-header, d/inline contain http headers which will be stored in composer.lock"), "{output:?}");
    // the packages themselves keep their options for the install that follows
    assert_eq!(
        from_json(serde_json::json!({ "http": { "header": ["API-TOKEN: base"] } })),
        *packages[0].get_transport_options()
    );
}

#[test]
fn test_get_locked_repository_restores_http_headers() {
    let lock = serde_json::json!({
        "packages": [
            { "name": "a/base", "version": "1.0.0", "dist": { "type": "zip", "url": "https://example.org/dists/a.zip" } },
            { "name": "b/team", "version": "1.0.0", "dist": { "type": "zip", "url": "https://example.org/team/dists/b.zip" }, "transport-options": { "ssl": { "verify_peer": false } } },
            { "name": "c/stored-header", "version": "1.0.0", "dist": { "type": "zip", "url": "https://example.org/dists/c.zip" }, "transport-options": { "http": { "header": ["API-TOKEN: stored"] } } },
            { "name": "d/no-header-repo", "version": "1.0.0", "dist": { "type": "zip", "url": "https://no-header.example.org/dists/d.zip" }, "transport-options": { "ssl": { "verify_peer": false } } },
            { "name": "e/elsewhere", "version": "1.0.0", "dist": { "type": "zip", "url": "https://elsewhere.example.net/e.zip" } },
        ],
    });
    let (locker, _temp_dir, _io) = make_locker(
        get_json_content(&[]).as_bstr(),
        Some(BStr::new(&serde_json::to_vec(&lock).unwrap())),
    );
    let (rm, _home) = create_repository_manager_with_headers();
    locker.set_repository_manager(rm);

    let locked_repository: RepositoryInterfaceHandle =
        locker.get_locked_repository(false).unwrap().into();
    let packages = locked_repository.get_packages().unwrap();
    let transport_options: Vec<(BString, IndexMap<BString, PhpMixed>)> = packages
        .iter()
        .map(|package| {
            (
                package.get_name(),
                (*package.get_transport_options()).clone(),
            )
        })
        .collect();
    assert_eq!(
        vec![
            (
                "a/base".into(),
                from_json(serde_json::json!({ "http": { "header": ["API-TOKEN: base"] } }))
            ),
            (
                "b/team".into(),
                from_json(
                    serde_json::json!({ "ssl": { "verify_peer": false }, "http": { "header": ["API-TOKEN: team"] } })
                )
            ),
            (
                "c/stored-header".into(),
                from_json(serde_json::json!({ "http": { "header": ["API-TOKEN: stored"] } }))
            ),
            (
                "d/no-header-repo".into(),
                from_json(serde_json::json!({ "ssl": { "verify_peer": false } }))
            ),
            ("e/elsewhere".into(), IndexMap::new()),
        ],
        transport_options
    );
}
