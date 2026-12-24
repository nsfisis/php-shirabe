//! ref: composer/tests/Composer/Test/Installer/BinaryInstallerTest.php sha1:b3063a6077f7ce010f1fb37c160d80f77eaf9c1c

use crate::test_case::{get_package, get_unique_tmp_directory};
use base64::Engine;
use bstr::{BStr, BString};
use shirabe::installer::BinaryInstaller;
use shirabe::io::{IOInterface, NullIO};
use shirabe::util::{Filesystem, ProcessExecutor};
use shirabe_php_shim::{bformat, chmod};
use std::os::unix::fs::PermissionsExt as _;

/// Mirror of setUp(): builds temp root/vendor/bin dirs plus a mocked IO. PHP uses a
/// PHPUnit IOInterface mock with no expectations; a NullIO is the closest analogue.
struct SetUp {
    root: tempfile::TempDir,
    vendor_dir: std::path::PathBuf,
    bin_dir: std::path::PathBuf,
    io: std::rc::Rc<dyn IOInterface>,
    fs: Filesystem,
}

fn set_up() -> SetUp {
    let fs = Filesystem::new(None);

    let root = get_unique_tmp_directory();
    let root_dir = root.path().to_path_buf();

    let vendor_dir = root_dir.join("vendor");
    std::fs::create_dir_all(&vendor_dir).unwrap();

    let bin_dir = root_dir.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();

    let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(NullIO::new());

    SetUp {
        root,
        vendor_dir,
        bin_dir,
        io,
        fs,
    }
}

fn tear_down(setup: &mut SetUp) {
    let root = setup.root.path().to_path_buf();
    setup.fs.remove_directory(&root).ok();
}

/// ref: BinaryInstallerTest::executableBinaryProvider
fn executable_binary_provider() -> Vec<(&'static BStr, Vec<u8>)> {
    vec![
        (
            BStr::new("simple php file"),
            b"<?php\n\necho 'success '.$_SERVER['argv'][1];".to_vec(),
        ),
        (
            BStr::new("php file with shebang"),
            b"#!/usr/bin/env php\n<?php\n\necho 'success '.$_SERVER['argv'][1];".to_vec(),
        ),
        (
            BStr::new("phar file"),
            base64::engine::general_purpose::STANDARD
                .decode("IyEvdXNyL2Jpbi9lbnYgcGhwCjw/cGhwCgpQaGFyOjptYXBQaGFyKCd0ZXN0LnBoYXInKTsKCnJlcXVpcmUgJ3BoYXI6Ly90ZXN0LnBoYXIvcnVuLnBocCc7CgpfX0hBTFRfQ09NUElMRVIoKTsgPz4NCj4AAAABAAAAEQAAAAEACQAAAHRlc3QucGhhcgAAAAAHAAAAcnVuLnBocCoAAADb9n9hKgAAAMUDDWGkAQAAAAAAADw/cGhwIGVjaG8gInN1Y2Nlc3MgIi4kX1NFUlZFUlsiYXJndiJdWzFdO1SOC0IE3+UN0yzrHIwyspp9slhmAgAAAEdCTUI=")
                .unwrap(),
        ),
        (
            BStr::new("shebang with strict types declare"),
            b"#!/usr/bin/env php\n<?php declare(strict_types=1);\n\necho 'success '.$_SERVER['argv'][1];".to_vec(),
        ),
    ]
}

/// ref: BinaryInstallerTest::testInstallAndExecBinaryWithFullCompat
fn run_install_and_exec_binary_with_full_compat(contents: &[u8]) {
    let mut setup = set_up();

    // PHP mocks Package::getBinaries() to return ['binary']; here a real package is
    // configured via the __set_binaries test helper.
    let package = get_package("foo/bar", "1.0.0");
    package.__set_binaries(vec![BString::from("binary")]);

    let pkg_dir = setup.vendor_dir.join("foo/bar");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(pkg_dir.join("binary"), contents).unwrap();

    let mut installer = BinaryInstaller::new(
        setup.io.clone(),
        setup.bin_dir.to_path_buf(),
        BString::from("full"),
        Some(std::rc::Rc::new(Filesystem::new(None))),
        None,
    );
    installer.install_binaries(package, std::path::Path::new(&pkg_dir), true);

    let proc = ProcessExecutor::new(None);
    let mut output = bstr::BString::default();
    proc.execute(
        bformat!("{} arg", setup.bin_dir.join("binary")),
        &mut output,
        None,
    )
    .unwrap();
    assert_eq!("", proc.get_error_output());
    assert_eq!("success arg", output);

    tear_down(&mut setup);
}

#[test]
fn test_install_and_exec_binary_with_full_compat_simple_php_file() {
    run_install_and_exec_binary_with_full_compat(&executable_binary_provider()[0].1);
}

#[test]
fn test_install_and_exec_binary_with_full_compat_php_file_with_shebang() {
    run_install_and_exec_binary_with_full_compat(&executable_binary_provider()[1].1);
}

#[test]
fn test_install_and_exec_binary_with_full_compat_phar_file() {
    run_install_and_exec_binary_with_full_compat(&executable_binary_provider()[2].1);
}

#[test]
fn test_install_and_exec_binary_with_full_compat_shebang_with_strict_types_declare() {
    run_install_and_exec_binary_with_full_compat(&executable_binary_provider()[3].1);
}

/// ref: BinaryInstallerTest::testInstallBinaryRejectsSymlinkEscapingPackageDir
#[test]
fn test_install_binary_rejects_symlink_escaping_package_dir() {
    let mut setup = set_up();

    let package = get_package("foo/bar", "1.0.0");
    package.__set_binaries(vec![BString::from("bin/pwn")]);

    // A file outside the package install directory that must not be touched.
    let victim = setup.root.path().join("victim.sh");
    std::fs::write(&victim, "#!/bin/sh\necho pwned\n").unwrap();
    chmod(&victim, 0o644);
    let mode_before = std::fs::metadata(&victim).unwrap().permissions().mode();

    let install_path = setup.vendor_dir.join("attacker/pkg");
    std::fs::create_dir_all(install_path.join("bin")).unwrap();
    // bin/pwn is a symlink escaping the package to the victim file (GHSA-96h3-5x6v-m776).
    std::os::unix::fs::symlink("../../../../victim.sh", install_path.join("bin/pwn")).unwrap();

    let mut installer = BinaryInstaller::new(
        setup.io.clone(),
        setup.bin_dir.to_path_buf(),
        BString::from("full"),
        Some(std::rc::Rc::new(Filesystem::new(None))),
        None,
    );
    installer
        .install_binaries(package, &install_path, true)
        .unwrap();

    assert!(
        !setup.bin_dir.join("pwn").exists(),
        "No vendor/bin proxy must be created for an escaping symlink bin"
    );
    assert_eq!(
        mode_before,
        std::fs::metadata(&victim).unwrap().permissions().mode(),
        "A bin symlink escaping the package dir must not be chmod'd"
    );

    tear_down(&mut setup);
}

/// ref: BinaryInstallerTest::testInstallBinaryRejectsTraversingBinPath
#[test]
fn test_install_binary_rejects_traversing_bin_path() {
    let mut setup = set_up();

    // ".." bin metadata can reach BinaryInstaller without passing through the solver-time
    // ValidatingArrayLoader::validate_package() check, e.g. via the ensure_binaries_presence()
    // re-generation loop which reads packages straight from installed.json.
    let package = get_package("foo/bar", "1.0.0");
    package.__set_binaries(vec![BString::from("../../../victim.sh")]);

    let victim = setup.root.path().join("victim.sh");
    std::fs::write(&victim, "#!/bin/sh\necho pwned\n").unwrap();
    chmod(&victim, 0o600);
    let mode_before = std::fs::metadata(&victim).unwrap().permissions().mode();

    let install_path = setup.vendor_dir.join("attacker/pkg");
    std::fs::create_dir_all(&install_path).unwrap();

    let mut installer = BinaryInstaller::new(
        setup.io.clone(),
        setup.bin_dir.to_path_buf(),
        BString::from("full"),
        Some(std::rc::Rc::new(Filesystem::new(None))),
        None,
    );
    installer
        .install_binaries(package, &install_path, true)
        .unwrap();

    assert!(
        !setup.bin_dir.join("victim.sh").exists(),
        "No vendor/bin proxy must be created for a traversing bin"
    );
    assert_eq!(
        mode_before,
        std::fs::metadata(&victim).unwrap().permissions().mode(),
        "A bin escaping the package dir via \"..\" must not be chmod'd"
    );

    tear_down(&mut setup);
}
