//! ref: composer/tests/Composer/Test/Repository/FilesystemRepositoryTest.php sha1:6c0ba55bcac8b6637e54619cc26df711d92187c0

use crate::config_stub::ConfigStubBuilder;
use crate::php_worker::{load_composer_php_runtime, php_call_static, php_eval};
use crate::test_case::{get_alias_package, get_package, get_unique_tmp_directory};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::dependency_resolver::operation::AnyOperation;
use shirabe::installer::{InstallationManagerInterface, InstallerInterface};
use shirabe::io::{IOInterface, NullIO};
use shirabe::json::JsonFile;
use shirabe::package::loader::ArrayLoader;
use shirabe::package::{
    Link, PackageHandle, PackageInterfaceHandle, RootAliasPackageHandle, RootPackageHandle,
};
use shirabe::repository::{
    ComposerRepository, FilesystemRepository, RepositoryInterface, RepositoryInterfaceHandle,
    RepositoryManager,
};
use shirabe::util::HttpDownloader;
use shirabe_php_rpc::{RpcValue, ToRpcValue};
use shirabe_php_shim::{
    Catch as _, PhpMixed, ToPhpString, bformat, path_from_bytes, path_to_bytes, var_export,
};
use shirabe_semver::VersionParser;

/// PHP mocks JsonFile::read()/exists(); without a mocking framework the canned read value is
/// materialized as a real temp file whose decoded JSON reproduces the mock return value exactly.
fn create_temp_json_file(contents: &BStr) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = get_unique_tmp_directory();
    let path = dir.path().join("repository.json");
    std::fs::write(&path, contents.as_bytes()).unwrap();
    (dir, path)
}

#[test]
fn test_repository_read() {
    let (_dir, path) = create_temp_json_file(BStr::new(
        r#"[{"name": "package1", "version": "1.0.0-beta", "type": "vendor"}]"#,
    ));
    let json = JsonFile::new(path, None, None).unwrap();

    let repository = FilesystemRepository::new(json, false, None, None).unwrap();

    let packages = repository.get_packages().unwrap();

    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].get_name(), "package1");
    assert_eq!(packages[0].get_version(), "1.0.0.0-beta");
    assert_eq!(packages[0].get_type(), "vendor");
}

#[test]
fn test_corrupted_repository_file() {
    // PHP mocks read() to return the scalar string 'foo'; a real file containing the JSON string
    // "foo" decodes to the same value, which the repository rejects as a non-array package list.
    let (_dir, path) = create_temp_json_file(BStr::new(r#""foo""#));
    let json = JsonFile::new(path, None, None).unwrap();

    let repository = FilesystemRepository::new(json, false, None, None).unwrap();

    let result = repository.get_packages();
    let err = result.unwrap_err();
    assert!(
        err.is_instanceof::<shirabe::repository::InvalidRepositoryException>(),
        "expected InvalidRepositoryException, got: {err}"
    );
}

#[test]
fn test_unexistent_repository_file() {
    let dir = get_unique_tmp_directory();
    let path = dir.path().join("missing.json");
    let json = JsonFile::new(&path, None, None).unwrap();

    let repository = FilesystemRepository::new(json, false, None, None).unwrap();

    let packages = repository.get_packages().unwrap();
    assert_eq!(packages.len(), 0);
}

#[expect(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "the code mockall generates"
)]
mod mock_installation_manager {
    use super::*;

    mockall::mock! {
        /// Mocks the PHPUnit `InstallationManager` mock built with `disableOriginalConstructor()`. Only
        /// `get_install_path` is reached by `FilesystemRepository::write`.
        #[derive(Debug)]
        pub InstallationManager {}
        #[async_trait::async_trait(?Send)]
        impl InstallationManagerInterface for InstallationManager {
            fn add_installer(&self, installer: std::rc::Rc<dyn InstallerInterface>);
            fn remove_installer(&self, installer: &dyn InstallerInterface);
            fn disable_plugins(&self);
            fn is_package_installed(
                &self,
                repo: &shirabe::repository::InstalledRepositoryInterfaceHandle,
                package: PackageInterfaceHandle,
            ) -> anyhow::Result<bool>;
            fn ensure_binaries_presence(&self, package: PackageInterfaceHandle) -> anyhow::Result<()>;
            async fn execute(
                &self,
                repo: &shirabe::repository::InstalledRepositoryInterfaceHandle,
                operations: Vec<std::rc::Rc<AnyOperation>>,
                dev_mode: bool,
                run_scripts: bool,
                download_only: bool,
            ) -> anyhow::Result<()>;
            fn get_install_path(&self, package: PackageInterfaceHandle) -> anyhow::Result<Option<std::path::PathBuf>>;
            fn set_output_progress(&self, output_progress: bool);
            async fn notify_installs(&self, io: std::rc::Rc<dyn IOInterface>);
        }
    }
}
use mock_installation_manager::MockInstallationManager;

#[test]
fn test_repository_write() {
    // PHP mocks JsonFile::write/read/getPath; here a real JsonFile under a temp repo dir is written
    // and read back. write() never reads the file (it dumps the in-memory packages), so the mocked
    // read()/exists() return values are irrelevant to the result.
    let temp = get_unique_tmp_directory();
    let repo_dir = temp.path().to_path_buf();

    let json_path = repo_dir.join("vendor/composer/installed.json");
    let json = JsonFile::new(&json_path, None, None).unwrap();
    let repository = FilesystemRepository::new(json, false, None, None).unwrap();

    let mut im = MockInstallationManager::new();
    let fixed_path = repo_dir.join("vendor/woop/woop").to_path_buf();
    im.expect_get_install_path()
        .times(2)
        .returning(move |_| Ok(Some(fixed_path.clone())));

    repository.set_dev_package_names(vec![BString::from("mypkg2")]);
    repository
        .add_package(get_package("mypkg2", "1.2.3"))
        .unwrap();
    repository
        .add_package(get_package("mypkg", "0.1.10"))
        .unwrap();
    repository.write(true, &im).unwrap();

    let written = bstr::BString::from(std::fs::read(&json_path).unwrap());
    let actual: serde_json::Value = serde_json::from_slice(&written).unwrap();
    let expected = serde_json::json!({
        "packages": [
            {"name": "mypkg", "type": "library", "version": "0.1.10", "version_normalized": "0.1.10.0", "install-path": "../woop/woop"},
            {"name": "mypkg2", "type": "library", "version": "1.2.3", "version_normalized": "1.2.3.0", "install-path": "../woop/woop"},
        ],
        "dev": true,
        "dev-package-names": ["mypkg2"],
    });
    assert_eq!(actual, expected);
}

#[test]
fn test_repository_write_removes_restorable_http_headers() {
    let temp = get_unique_tmp_directory();
    let dir = temp.path().to_path_buf();
    let file = dir.join("vendor/composer/installed.json");

    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());
    let config = ConfigStubBuilder::new()
        .with("home", PhpMixed::string(path_to_bytes(&dir.join("home"))))
        .build_shared();
    let http_downloader = std::rc::Rc::new(HttpDownloader::__new_mock(io.clone(), config.clone()));
    let rm = std::rc::Rc::new(RepositoryManager::new(
        io.clone(),
        config.clone(),
        http_downloader.clone(),
        None,
        None,
    ));
    let options = IndexMap::from([(
        BString::from("http"),
        PhpMixed::Array(IndexMap::from([(
            BString::from("header"),
            PhpMixed::List(vec![PhpMixed::string("API-TOKEN: secret")]),
        )])),
    )]);
    rm.add_repository(RepositoryInterfaceHandle::new(
        ComposerRepository::new(
            IndexMap::from([
                ("url".into(), PhpMixed::string("https://example.org")),
                ("options".into(), PhpMixed::Array(options.clone())),
            ]),
            io,
            &config,
            http_downloader,
            None,
        )
        .unwrap(),
    ));

    let mut im = MockInstallationManager::new();
    let install_path = dir.join("vendor/a/a");
    im.expect_get_install_path()
        .returning(move |_| Ok(Some(install_path.clone())));

    let package = PackageHandle::new("a/a".into(), "1.0.0.0".into(), "1.0.0".into());
    package.set_dist_type(Some("zip".into()));
    package.set_dist_url(Some("https://example.org/dists/a.zip".into()));
    let package: PackageInterfaceHandle = package.into();
    package.set_transport_options(options.clone());

    let repository =
        FilesystemRepository::new(JsonFile::new(&file, None, None).unwrap(), false, None, None)
            .unwrap();
    repository.set_repository_manager(rm.clone());
    repository.add_package(package).unwrap();
    repository.write(true, &im).unwrap();

    let data: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!("a/a", data["packages"][0]["name"]);
    assert!(data["packages"][0].get("transport-options").is_none());

    // e.g. composer reinstall downloads from the installed packages again so they need their headers
    let repository =
        FilesystemRepository::new(JsonFile::new(&file, None, None).unwrap(), false, None, None)
            .unwrap();
    repository.set_repository_manager(rm);
    assert_eq!(
        options,
        *repository.get_packages().unwrap()[0].get_transport_options()
    );
}

/// chdir()s into a fresh temp dir on construction and restores the previous cwd on drop, mirroring
/// PHP's `getUniqueTmpDirectory()` + `chdir($dir)`. The cwd is restored before the temp tree is
/// removed so the directory (the cwd itself) can be deleted cleanly.
struct CwdGuard {
    temp: tempfile::TempDir,
    prev_cwd: std::path::PathBuf,
}

impl CwdGuard {
    fn new() -> Self {
        let temp = get_unique_tmp_directory();
        let prev_cwd = std::env::current_dir().unwrap();
        std::env::set_current_dir(temp.path()).unwrap();
        Self { temp, prev_cwd }
    }

    fn path(&self) -> std::path::PathBuf {
        self.temp.path().to_path_buf()
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.prev_cwd);
    }
}

/// ref: TestCase::configureLinks, inlined for the single package being configured.
fn configure_links(
    name: &BStr,
    pretty_version: &BStr,
    description: &bstr::BStr,
    links: &[(&BStr, &BStr)],
) -> IndexMap<BString, Link> {
    let mut map: IndexMap<BString, PhpMixed> = IndexMap::new();
    for (target, constraint) in links {
        map.insert(
            (*target).to_php_string(),
            PhpMixed::string((*constraint).to_php_string()),
        );
    }
    ArrayLoader::new(None, false)
        .parse_links(
            bstr::BStr::new(name),
            bstr::BStr::new(pretty_version),
            description,
            map,
        )
        .unwrap()
}

#[test]
// Serialized because CwdGuard changes the process-global cwd, which would race with the
// cwd-sensitive path_repository_test::test_url_remains_relative in this binary.
#[serial_test::serial]
fn test_repository_writes_installed_php() {
    shirabe::php_worker::install();
    let guard = CwdGuard::new();
    let dir = guard.path();

    let json = JsonFile::new(dir.join("installed.json"), None, None).unwrap();

    let root_package = RootPackageHandle::new(
        BString::from("__root__"),
        bstr::BString::from(&VersionParser.normalize("dev-master", None).unwrap()[..]),
        BString::from("dev-master"),
    );
    root_package.set_source_reference(Some(BString::from("sourceref-by-default")));
    root_package.set_dist_reference(Some(BString::from("distref")));
    root_package
        .set_provides(configure_links(
            BStr::new("__root__"),
            BStr::new("dev-master"),
            Link::TYPE_PROVIDE,
            &[(BStr::new("foo/impl"), BStr::new("2.0"))],
        ))
        .unwrap();
    let root_package = RootAliasPackageHandle::new(
        root_package,
        bstr::BString::from(&VersionParser.normalize("1.10.x-dev", None).unwrap()[..]),
        BString::from("1.10.x-dev"),
    )
    .unwrap();

    let repository =
        FilesystemRepository::new(json, true, Some(root_package.into()), None).unwrap();
    repository.set_dev_package_names(vec![BString::from("c/c")]);

    let pkg = get_package("a/provider", "1.1");
    pkg.__set_provides(configure_links(
        BStr::new("a/provider"),
        BStr::new("1.1"),
        Link::TYPE_PROVIDE,
        &[
            (BStr::new("foo/impl"), BStr::new("^1.1")),
            (BStr::new("foo/impl2"), BStr::new("2.0")),
        ],
    ));
    pkg.set_dist_reference(Some(BString::from("distref-as-no-source")));
    repository.add_package(pkg).unwrap();

    let pkg = get_package("a/provider2", "1.2");
    pkg.__set_provides(configure_links(
        BStr::new("a/provider2"),
        BStr::new("1.2"),
        Link::TYPE_PROVIDE,
        &[
            (BStr::new("foo/impl"), BStr::new("self.version")),
            (BStr::new("foo/impl2"), BStr::new("2.0")),
        ],
    ));
    pkg.set_source_reference(Some(BString::from("sourceref")));
    pkg.set_dist_reference(Some(BString::from("distref-as-installed-from-dist")));
    pkg.set_installation_source(Some(BString::from("dist")));
    repository.add_package(pkg.clone()).unwrap();

    repository
        .add_package(get_alias_package(&pkg, "1.4"))
        .unwrap();

    let pkg = get_package("b/replacer", "2.2");
    pkg.__set_replaces(configure_links(
        BStr::new("b/replacer"),
        BStr::new("2.2"),
        Link::TYPE_REPLACE,
        &[
            (BStr::new("foo/impl2"), BStr::new("self.version")),
            (BStr::new("foo/replaced"), BStr::new("^3.0")),
        ],
    ));
    repository.add_package(pkg).unwrap();

    let pkg = get_package("c/c", "3.0");
    pkg.set_dist_reference(Some(BString::from(
        "{${passthru('bash -i')}} Foo\\Bar\n\ttab\u{0b}verticaltab\0",
    )));
    repository.add_package(pkg).unwrap();

    let pkg = get_package("meta/package", "3.0");
    pkg.__set_type(BString::from("metapackage"));
    repository.add_package(pkg).unwrap();

    let mut im = MockInstallationManager::new();
    let cwd = dir.to_path_buf();
    im.expect_get_install_path().returning(move |package| {
        // check for empty paths handling
        if package.get_type() == "metapackage" {
            return Ok(Some(std::path::PathBuf::from("")));
        }
        if package.get_name() == "c/c" {
            // check for absolute paths
            return Ok(Some(std::path::PathBuf::from("/foo/bar/ven\\do{}r/c/c${}")));
        }
        if package.get_name() == "a/provider" {
            return Ok(Some(std::path::PathBuf::from(
                "vendor/{${passthru('bash -i')}}",
            )));
        }
        // check for cwd
        if package.as_root().is_some() {
            return Ok(Some(cwd.clone()));
        }
        // check for relative paths
        Ok(Some(
            path_from_bytes(&bformat!("vendor/{}", package.get_name())).to_path_buf(),
        ))
    });

    repository.write(true, &im).unwrap();

    let expected = bstr::BString::from(
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../composer/tests/Composer/Test/Repository/Fixtures/installed.php"),
        )
        .unwrap(),
    );
    let actual = bstr::BString::from(std::fs::read(dir.join("installed.php")).unwrap());
    assert_eq!(expected, actual);
}

/// Runs in the PHP worker for the reason given at [`test_safely_load_installed_versions`].
#[test]
#[serial_test::serial]
fn test_safely_load_installed_versions_rejects_code_injected_via_vendor_dir() {
    load_composer_php_runtime();

    let dir = get_unique_tmp_directory();
    // a double-quoted string containing the __DIR__ marker must not get the vendor path interpolated into it
    let vendor_dir = dir.path().join("v{${phpversion()}}/composer");
    std::fs::create_dir_all(&vendor_dir).unwrap();
    let installed_php = vendor_dir.join("installed.php");
    std::fs::write(
        &installed_php,
        concat!("<?php return array('a' => \"=> __DIR__ . '\",", ");\n"),
    )
    .unwrap();

    let result = php_call_static(
        "Composer\\Repository\\FilesystemRepository",
        "safelyLoadInstalledVersions",
        vec![RpcValue::string(path_to_bytes(&installed_php))],
    );

    assert_eq!(RpcValue::Bool(false), result);
}

/// Runs in the PHP worker for the reason given at [`test_safely_load_installed_versions`].
#[test]
#[serial_test::serial]
fn test_safely_load_installed_versions_with_backslash_and_dollar_in_path() {
    load_composer_php_runtime();

    let dir = get_unique_tmp_directory();
    let vendor_dir = dir.path().join("a\\b$1/composer");
    std::fs::create_dir_all(&vendor_dir).unwrap();
    let installed_php = vendor_dir.join("installed.php");
    std::fs::write(
        &installed_php,
        concat!(
            "<?php return array('root' => array('install_path' => __DIR__ . '/../',",
            "),'versions' => array(),",
            ");\n"
        ),
    )
    .unwrap();

    let result = php_call_static(
        "Composer\\Repository\\FilesystemRepository",
        "safelyLoadInstalledVersions",
        vec![RpcValue::string(path_to_bytes(&installed_php))],
    );
    let raw_data = php_call_static("Composer\\InstalledVersions", "getAllRawData", vec![]);

    assert_eq!(RpcValue::Bool(true), result);
    let RpcValue::List(datasets) = raw_data else {
        panic!("getAllRawData must return a list, got {raw_data:?}")
    };
    let expected = PhpMixed::Array(IndexMap::from([
        (
            "root".into(),
            PhpMixed::Array(IndexMap::from([(
                "install_path".into(),
                PhpMixed::string(bformat!("{vendor_dir}/../")),
            )])),
        ),
        ("versions".into(), PhpMixed::List(vec![])),
    ]));
    assert_eq!(Some(&expected.to_rpc_value()), datasets.last());
}

/// Runs in the PHP worker for the reason given at [`test_safely_load_installed_versions`]. Each data
/// set runs on a thread of its own, and so in a worker of its own.
#[test]
#[serial_test::serial]
fn test_prime_installed_versions_for_vendor_dir() {
    // providePrimeInstalledVersionsCases
    for (name, prefix, expected_version) in [
        (
            "valid file is used",
            BStr::new("<?php "),
            Some(BStr::new("1.2.3")),
        ),
        (
            "file with code is not included",
            BStr::new("<?php $GLOBALS['installed_php_included'] = true; "),
            None,
        ),
    ] {
        std::thread::scope(|scope| {
            scope
                .spawn(|| prime_installed_versions_for_vendor_dir(prefix, expected_version))
                .join()
        })
        .unwrap_or_else(|_| panic!("{name}: panicked"));
    }
}

fn prime_installed_versions_for_vendor_dir(prefix: &BStr, expected_version: Option<&BStr>) {
    load_composer_php_runtime();

    let dir = get_unique_tmp_directory();
    let vendor_dir = dir.path().join("vendor");
    std::fs::create_dir_all(vendor_dir.join("composer")).unwrap();
    let installed = concat!(
        "return array('root' => array('name' => 'acme/root', 'pretty_version' => '1.0.0', 'version' => '1.0.0.0', 'reference' => null, 'type' => 'library', 'install_path' => __DIR__ . '/../../', 'aliases' => array(), 'dev' => true,",
        "), 'versions' => array('acme/foo' => array('pretty_version' => '1.2.3', 'version' => '1.2.3.0', 'reference' => null, 'type' => 'library', 'install_path' => __DIR__ . '/../acme/foo', 'aliases' => array(), 'dev_requirement' => false,",
        "),",
        "),",
        ");\n"
    );
    std::fs::write(
        vendor_dir.join("composer/installed.php"),
        bformat!("{prefix}{installed}"),
    )
    .unwrap();

    let vendor_dir = var_export(&PhpMixed::string(path_to_bytes(&vendor_dir)), true);
    let result = php_eval(bformat!(
        r#"
        $vendorDir = {vendor_dir};
        \Composer\Repository\FilesystemRepository::primeInstalledVersionsForVendorDir($vendorDir);
        $loader = new \Composer\Autoload\ClassLoader($vendorDir);
        $loader->register();

        try {{
            $installed = \Composer\InstalledVersions::isInstalled('acme/foo');
            return [
                $installed,
                $installed ? \Composer\InstalledVersions::getPrettyVersion('acme/foo') : null,
                array_key_exists('installed_php_included', $GLOBALS),
            ];
        }} finally {{
            $loader->unregister();
        }}
        "#
    ));

    assert_eq!(
        RpcValue::List(vec![
            RpcValue::Bool(expected_version.is_some()),
            expected_version.map_or(RpcValue::Null, RpcValue::string),
            RpcValue::Bool(false),
        ]),
        result
    );
}

/// Runs in the PHP worker for the reason given at [`test_safely_load_installed_versions`].
#[test]
#[serial_test::serial]
fn test_safely_load_installed_versions_accepts_var_export_format() {
    load_composer_php_runtime();

    let dir = get_unique_tmp_directory();
    let data = PhpMixed::Array(IndexMap::from([
        (
            "root".into(),
            PhpMixed::Array(IndexMap::from([
                ("name".into(), PhpMixed::string("acme/root")),
                ("aliases".into(), PhpMixed::List(vec![])),
                ("reference".into(), PhpMixed::Null),
            ])),
        ),
        (
            "versions".into(),
            PhpMixed::Array(IndexMap::from([(
                "acme/foo".into(),
                PhpMixed::Array(IndexMap::from([
                    ("pretty_version".into(), PhpMixed::string("1.2.3")),
                    ("dev_requirement".into(), PhpMixed::Bool(false)),
                ])),
            )])),
        ),
    ]));
    let installed_php = dir.path().join("installed.php");
    std::fs::write(
        &installed_php,
        bformat!("<?php return {};\n", var_export(&data, true)),
    )
    .unwrap();

    let result = php_call_static(
        "Composer\\Repository\\FilesystemRepository",
        "safelyLoadInstalledVersions",
        vec![RpcValue::string(path_to_bytes(&installed_php))],
    );
    let raw_data = php_call_static("Composer\\InstalledVersions", "getAllRawData", vec![]);

    assert_eq!(RpcValue::Bool(true), result);
    let RpcValue::List(datasets) = raw_data else {
        panic!("getAllRawData must return a list, got {raw_data:?}")
    };
    assert_eq!(Some(&data.to_rpc_value()), datasets.last());
}

/// The Rust `FilesystemRepository::safely_load_installed_versions` only defers the call to the PHP
/// worker, and `InstalledVersions` has no Rust port at all; both run in the worker, which is where
/// the upstream assertions are checked. See `crates/shirabe/tests/installed_versions_test.rs`.
#[test]
// Serialized because test_repository_writes_installed_php pushes InstalledVersions::reload into
// the same worker, which would replace the state asserted here.
#[serial_test::serial]
fn test_safely_load_installed_versions() {
    shirabe::php_worker::install();
    load_composer_php_runtime();

    let fixtures_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../composer/tests/Composer/Test/Repository/Fixtures")
        .canonicalize()
        .expect("the Composer checkout must provide the repository fixtures")
        .to_path_buf();

    let result = php_call_static(
        "Composer\\Repository\\FilesystemRepository",
        "safelyLoadInstalledVersions",
        vec![RpcValue::string(path_to_bytes(
            &std::path::Path::new(&fixtures_dir).join("installed_complex.php"),
        ))],
    );
    assert_eq!(
        RpcValue::Bool(true),
        result,
        "The file should be considered valid"
    );

    let raw_data = php_call_static("Composer\\InstalledVersions", "getAllRawData", vec![]);
    let RpcValue::List(datasets) = raw_data else {
        panic!("getAllRawData must return a list, got {raw_data:?}")
    };
    let raw_data = datasets.last().cloned().unwrap();

    let root = PhpMixed::Array(IndexMap::from([
        (
            "install_path".into(),
            PhpMixed::string(bformat!("{fixtures_dir}/./")),
        ),
        (
            "aliases".into(),
            PhpMixed::List(vec![
                PhpMixed::string(BString::from("1.10.x-dev")),
                PhpMixed::string(BString::from("2.10.x-dev")),
            ]),
        ),
        ("name".into(), PhpMixed::string(BString::from("__root__"))),
        ("true".into(), PhpMixed::Bool(true)),
        ("false".into(), PhpMixed::Bool(false)),
        ("null".into(), PhpMixed::Null),
    ]));

    let a_provider = PhpMixed::Array(IndexMap::from([
        (
            "foo".into(),
            PhpMixed::string(BString::from("simple string/no backslash")),
        ),
        (
            "install_path".into(),
            PhpMixed::string(bformat!(
                "{fixtures_dir}/vendor/{{${{passthru('bash -i')}}}}"
            )),
        ),
        ("empty array".into(), PhpMixed::List(vec![])),
    ]));

    let c_c = PhpMixed::Array(IndexMap::from([
        (
            "install_path".into(),
            PhpMixed::string(BString::from("/foo/bar/ven/do{}r/c/c${}")),
        ),
        ("aliases".into(), PhpMixed::List(vec![])),
        (
            "reference".into(),
            PhpMixed::string(BString::from(
                "{${passthru('bash -i')}} Foo\\Bar\n\ttab\u{0b}verticaltab\0",
            )),
        ),
    ]));

    let expected = PhpMixed::Array(IndexMap::from([
        ("root".into(), root),
        (
            "versions".into(),
            PhpMixed::Array(IndexMap::from([
                ("a/provider".into(), a_provider),
                ("c/c".into(), c_c),
            ])),
        ),
    ]));

    assert_eq!(expected.clone().to_rpc_value(), raw_data);
}
