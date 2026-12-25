//! ref: composer/tests/Composer/Test/Installer/BinaryInstallerTest.php sha1:26e6aa3f9d117f2d5dbaaae5a0f4a1acae925f24

use crate::test_case::{get_package, get_unique_tmp_directory};
use base64::Engine;
use bstr::{BStr, BString, ByteSlice as _};
use shirabe::installer::BinaryInstaller;
use shirabe::io::{BufferIO, IOInterface, NullIO};
use shirabe::util::{Filesystem, ProcessExecutor};
use shirabe_php_shim::{bformat, chmod, path_from_bytes, path_to_bytes};
use shirabe_symfony_console::output::output_interface;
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
        (
            BStr::new("php file with crlf shebang"),
            b"#!/usr/bin/env php\r\n<?php\n\necho 'success '.$_SERVER['argv'][1];".to_vec(),
        ),
        (
            BStr::new("shell script"),
            b"#!/bin/sh\nprintf 'success %s' \"$1\"\n".to_vec(),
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

#[test]
fn test_install_and_exec_binary_with_full_compat_php_file_with_crlf_shebang() {
    run_install_and_exec_binary_with_full_compat(&executable_binary_provider()[4].1);
}

#[test]
fn test_install_and_exec_binary_with_full_compat_shell_script() {
    run_install_and_exec_binary_with_full_compat(&executable_binary_provider()[5].1);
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

fn create_installer(setup: &SetUp, bin_compat: &'static BStr) -> BinaryInstaller {
    BinaryInstaller::new(
        setup.io.clone(),
        setup.bin_dir.clone(),
        BString::from(bin_compat),
        Some(std::rc::Rc::new(Filesystem::new(None))),
        None,
    )
}

/// Writes `contents` to `bin` below the install path of a package, and returns the install path.
fn write_bin(
    setup: &SetUp,
    package_dir: impl AsRef<std::path::Path>,
    bin: impl AsRef<std::path::Path>,
    contents: impl AsRef<[u8]>,
) -> std::path::PathBuf {
    let install_path = setup.vendor_dir.join(package_dir);
    let bin_path = install_path.join(bin);
    std::fs::create_dir_all(bin_path.parent().unwrap()).unwrap();
    std::fs::write(bin_path, contents).unwrap();
    install_path
}

/// Writes out the unixy proxy the installer would generate, bypassing installBinaries()
fn generate_proxy(setup: &SetUp, bin: &std::path::Path, link: &std::path::Path) -> BString {
    let installer = create_installer(setup, BStr::new("proxy"));
    let proxy = installer.__generate_unixy_proxy_code(bin, link).unwrap();

    std::fs::write(link, &proxy).unwrap();
    chmod(link, 0o755);
    chmod(bin, 0o755);

    proxy
}

fn assert_runs_successfully(bin: &std::path::Path) {
    let proc = ProcessExecutor::new(None);
    let mut output = BString::default();
    proc.execute(
        bformat!("{} arg", ProcessExecutor::escape(path_to_bytes(bin))),
        &mut output,
        None,
    )
    .unwrap();
    assert_eq!("", proc.get_error_output());
    assert_eq!(
        "success arg", output,
        "The proxy must run the bin and nothing else"
    );
}

#[test]
fn test_php_proxy_does_not_run_code_injected_via_the_bin_path() {
    let mut setup = set_up();

    // every segment of a bin path is package controlled, incl. the directory names below.
    // install_binaries() refuses this path outright, so go through the generator directly to
    // keep the escaping itself covered.
    let bin = "a*/ namespace Injected; echo 'PWNED'; /* x/binary";
    let install_path = write_bin(
        &setup,
        "attacker/pkg",
        bin,
        "<?php\n\necho 'success '.$_SERVER['argv'][1];",
    );

    let link = setup.bin_dir.join("binary");
    let proxy = generate_proxy(&setup, &install_path.join(bin), &link);

    // the first comment terminator of the proxy must be the one ending its own docblock
    let docblock_end = proxy.find("*/").unwrap();
    assert!(
        proxy[..docblock_end].contains_str("@generated"),
        "The bin path must not be able to close the docblock"
    );

    assert_runs_successfully(&link);

    tear_down(&mut setup);
}

/// ref: BinaryInstallerTest::injectedBinFilenameProvider
#[test]
fn test_sh_proxy_does_not_run_code_injected_via_the_bin_filename() {
    for bin_file in [
        "pwn$(echo INJECTED >&2)",
        "pwn`echo INJECTED >&2`",
        "pwn\";echo INJECTED >&2;\"",
        "pwn'quote",
    ] {
        let mut setup = set_up();

        // install_binaries() refuses these filenames outright, so go through the generator directly
        // to keep the escaping itself covered
        let install_path = write_bin(
            &setup,
            "attacker/pkg",
            bin_file,
            "#!/bin/sh\nprintf 'success %s' \"$1\"\n",
        );

        let link = setup.bin_dir.join(bin_file);
        generate_proxy(&setup, &install_path.join(bin_file), &link);

        assert_runs_successfully(&link);

        tear_down(&mut setup);
    }
}

/// ref: BinaryInstallerTest::notCarriedOverShebangProvider
#[test]
fn test_php_proxy_only_carries_over_a_plain_php_shebang() {
    for shebang in [
        "#!<?php echo 'PWNED'; ?>",
        "#!/usr/bin/env php\" \" & calc.exe",
        "#!/usr/bin/env php$(id)",
        // a non-php interpreter above a "<?php" body can only be there to get the proxy itself
        // handed to it, the body would not run either way
        "#!/bin/sh",
    ] {
        let mut setup = set_up();

        let package = get_package("foo/bar", "1.0.0");
        package.__set_binaries(vec![BString::from("binary")]);

        let install_path = write_bin(
            &setup,
            "attacker/pkg",
            "binary",
            bformat!("{shebang}\n<?php\n\necho 'success';"),
        );

        create_installer(&setup, BStr::new("proxy"))
            .install_binaries(package, &install_path, true)
            .unwrap();

        let proxy = std::fs::read(setup.bin_dir.join("binary")).unwrap();
        assert!(
            proxy.starts_with(b"#!/usr/bin/env php\n"),
            "An unsafe shebang must not be carried over"
        );
        assert!(!proxy.contains_str(shebang));

        tear_down(&mut setup);
    }
}

/// ref: BinaryInstallerTest::carriedOverShebangProvider
#[test]
fn test_php_proxy_carries_over_a_php_shebang_with_its_arguments() {
    for shebang in [
        "#!/usr/bin/env php",
        "#!/usr/bin/php8.1 -dmemory_limit=-1",
        "#!/usr/bin/env -S php -d x=1",
    ] {
        let mut setup = set_up();

        let package = get_package("foo/bar", "1.0.0");
        package.__set_binaries(vec![BString::from("binary")]);

        let install_path = write_bin(
            &setup,
            "foo/bar",
            "binary",
            bformat!("{shebang}\n<?php\n\necho 'success';"),
        );

        create_installer(&setup, BStr::new("proxy"))
            .install_binaries(package, &install_path, true)
            .unwrap();

        let proxy = std::fs::read(setup.bin_dir.join("binary")).unwrap();
        assert!(proxy.starts_with(&bformat!("{shebang}\n")), "{shebang}");

        tear_down(&mut setup);
    }
}

fn generate_windows_proxy(
    setup: &SetUp,
    install_path: &std::path::Path,
    bin: impl AsRef<[u8]>,
) -> BString {
    let bin = BStr::new(bin.as_ref());
    create_installer(setup, BStr::new("full"))
        .__generate_windows_proxy_code(
            &install_path.join(path_from_bytes(bin)),
            &setup.bin_dir.join(path_from_bytes(&bformat!("{bin}.bat"))),
        )
        .unwrap()
}

#[test]
fn test_windows_proxy_escapes_the_target_path() {
    let mut setup = set_up();
    let install_path = write_bin(&setup, "foo/bar/a&b", "bin%x", "#!/bin/sh\nprintf hi\n");

    let bat = generate_windows_proxy(&setup, &install_path, "bin%x");

    // the quoted SET keeps cmd.exe from acting on the & of the path, and the % is doubled as a
    // batch file collapses %% back to a single %
    assert!(
        bat.contains_str("SET \"BIN_TARGET=%~dp0/../vendor/foo/bar/a&b/bin%%x\"\r\n"),
        "{bat:?}"
    );
    assert!(bat.contains_str("SET \"COMPOSER_RUNTIME_BIN_DIR=%~dp0\"\r\n"));

    tear_down(&mut setup);
}

#[test]
fn test_windows_proxy_falls_back_to_php_for_an_unsafe_shebang() {
    let mut setup = set_up();
    let install_path = write_bin(
        &setup,
        "attacker/pkg",
        "binary",
        "#!/usr/bin/env php\" \" & calc.exe\n<?php\n\necho 'success';",
    );

    let bat = generate_windows_proxy(&setup, &install_path, "binary");

    assert!(!bat.contains_str("calc.exe"));
    assert!(bat.ends_with(b"php \"%BIN_TARGET%\" %*\r\n"));

    tear_down(&mut setup);
}

#[test]
fn test_windows_proxy_runs_an_env_split_shebang_with_its_interpreter() {
    let mut setup = set_up();
    let install_path = write_bin(
        &setup,
        "foo/bar",
        "binary",
        "#!/usr/bin/env -S bash -e\necho 'success'",
    );

    let bat = generate_windows_proxy(&setup, &install_path, "binary");

    assert!(bat.contains_str("SET \"BIN_TARGET=%~dp0/../vendor/foo/bar/binary\"\r\n"));
    assert!(bat.ends_with(b"bash -e \"%BIN_TARGET%\" %*\r\n"));

    tear_down(&mut setup);
}

/// ref: BinaryInstallerTest::phpShebangProvider
#[test]
fn test_windows_proxy_runs_php_bins_through_the_unixy_proxy() {
    for shebang in [
        "",
        "#!/usr/bin/env php\n",
        "#!/usr/bin/php7.4\n",
        "#!/usr/bin/env php -d memory_limit=-1\n",
    ] {
        // the unixy proxy is what defines _composer_autoload_path, so the .bat must point at it
        // rather than at the bin itself, and the % of its own name must still be doubled
        let mut setup = set_up();
        let install_path = write_bin(
            &setup,
            "foo/bar",
            "bin%x",
            bformat!("{shebang}<?php\n\necho 'success';"),
        );

        let bat = generate_windows_proxy(&setup, &install_path, "bin%x");

        assert!(
            bat.contains_str("SET \"BIN_TARGET=%~dp0/bin%%x\"\r\n"),
            "{bat:?}"
        );

        tear_down(&mut setup);
    }
}

#[test]
fn test_php_proxy_docblock_cannot_be_broken_out_of_with_a_line_break() {
    let mut setup = set_up();

    // the bin path embedded in the docblock is the one relative to the proxy, so it carries the
    // user's own project path too, which is not covered by is_safe_bin_path()
    let install_path = write_bin(
        &setup,
        "foo/li\r\nne/pkg",
        "binary",
        "<?php\n\necho 'success';",
    );

    let proxy = generate_proxy(
        &setup,
        &install_path.join("binary"),
        &setup.bin_dir.join("binary"),
    );

    let docblock = &proxy[..proxy.find("*/").unwrap()];
    assert!(docblock.contains_str("@generated"));
    assert!(
        docblock.contains_str(
            "\n * This file includes the referenced bin path (../vendor/foo/li  ne/pkg/binary)\n"
        ),
        "A line break in the bin path must not break out of its docblock line"
    );

    tear_down(&mut setup);
}

/// ref: BinaryInstallerTest::unrepresentableBinDirProvider
#[test]
fn test_full_compat_skips_a_bin_whose_path_cannot_be_represented_in_a_bat_proxy() {
    for dir_name in ["bin\"dir", "bin\ndir", "bin\x1adir"] {
        let mut setup = set_up();

        // these are unrepresentable in the .bat proxy, and the bin dir comes from the user's own
        // config rather than from the package, so is_safe_bin_path() does not cover it
        let bin_dir = setup.root.path().join(dir_name);
        std::fs::create_dir_all(&bin_dir).unwrap();

        let package = get_package("foo/bar", "1.0.0");
        package.__set_binaries(vec![BString::from("binary")]);

        let install_path = write_bin(&setup, "foo/bar", "binary", "#!/bin/sh\nprintf hi\n");

        let io =
            std::rc::Rc::new(BufferIO::new("", output_interface::VERBOSITY_NORMAL, None).unwrap());
        let mut installer = BinaryInstaller::new(
            io.clone(),
            bin_dir.clone(),
            BString::from("full"),
            Some(std::rc::Rc::new(Filesystem::new(None))),
            None,
        );
        installer
            .install_binaries(package, &install_path, true)
            .unwrap();

        assert!(
            io.get_output()
                .contains_str("cannot be used in a Windows bin proxy")
        );
        assert!(!bin_dir.join("binary").exists());
        assert!(!bin_dir.join("binary.bat").exists());

        tear_down(&mut setup);
    }
}

#[test]
fn test_install_binary_rejects_bin_path_with_metacharacters() {
    let mut setup = set_up();

    // bins reach BinaryInstaller from sources ValidatingArrayLoader never sees, e.g. path
    // repositories or the ensure_binaries_presence() loop reading installed.json
    let package = get_package("foo/bar", "1.0.0");
    package.__set_binaries(vec![BString::from("pwn$(id)")]);

    let install_path = write_bin(&setup, "attacker/pkg", "pwn$(id)", "#!/bin/sh\nprintf hi\n");

    create_installer(&setup, BStr::new("proxy"))
        .install_binaries(package, &install_path, true)
        .unwrap();

    assert!(
        !setup.bin_dir.join("pwn$(id)").exists(),
        "No proxy must be created for a bin path with metacharacters"
    );

    tear_down(&mut setup);
}

/// ref: BinaryInstallerTest::safeBinPathProvider
#[test]
fn test_is_safe_bin_path_accepts_paths_published_packages_use() {
    for bin in [
        "bin/console",
        "bin/32 bit/wkhtmltopdf.exe",
        "src\\yii",
        "bin/it's",
        "bin/foo-bar.php",
    ] {
        assert!(BinaryInstaller::is_safe_bin_path(bin), "{bin}");
    }
}

/// ref: BinaryInstallerTest::binaryCallerProvider
#[test]
fn test_determine_binary_caller() {
    let mut setup = set_up();
    let bin = setup.root.path().join("caller-bin");
    for (contents, expected) in [
        ("#!/usr/bin/env php\n<?php", "php"),
        ("#!/bin/sh\n", "sh"),
        ("#!/bin/sh -e\n", "sh -e"),
        (
            "#!/usr/bin/env php -d memory_limit=-1\n",
            "php -d memory_limit=-1",
        ),
        ("#!/usr/bin/php7.4\n", "php7.4"),
        ("#!/usr/bin/env -S php -d x=1\n", "php -d x=1"),
        ("#!/usr/bin/env -Sbash -e\n", "bash -e"),
        ("#!/usr/bin/env -i bash -e\n", "env -i bash -e"),
        ("#!/usr/bin/env\n", "php"),
        ("#!/usr/bin/php -r\n", "php -r"),
        ("#!/bin/sh -c\n", "sh -c"),
        ("#!/bin/sh -e & calc.exe\n", "php"),
        ("#!/usr/bin/env php\r\n<?php", "php"),
        ("#!/usr/bin/env php  \n", "php"),
        // the kernel only honors a "#!" at the very first byte, so this file has no shebang
        ("  #!/bin/sh\n", "php"),
        ("<?php\n", "php"),
        ("#!/usr/bin/env php\" \" & calc.exe\n", "php"),
        ("#!/usr/bin/env php$(id)\n", "php"),
        ("#!<?php echo 'PWNED'; ?>\n<?php", "php"),
    ] {
        std::fs::write(&bin, contents).unwrap();

        assert_eq!(
            expected,
            BinaryInstaller::determine_binary_caller(&bin),
            "{contents}"
        );
    }

    tear_down(&mut setup);
}

#[test]
fn test_determine_binary_caller_for_bat_files() {
    let mut setup = set_up();
    for name in ["does-not-exist.bat", "does-not-exist.exe"] {
        assert_eq!(
            "call",
            BinaryInstaller::determine_binary_caller(&setup.root.path().join(name))
        );
    }

    tear_down(&mut setup);
}

/// ref: BinaryInstallerTest::testInstallBinaryDoesNotChmodFilesOfSymlinkedPackage
#[test]
fn test_install_binary_does_not_chmod_files_of_symlinked_package() {
    for (data_set, bin, contents, expect_warning) in provide_symlinked_package_bins() {
        let mut setup = set_up();
        let bin_name = bin.to_owned();
        let bin = path_from_bytes(bin);

        let package = get_package("foo/bar", "1.0.0");
        package.__set_binaries(vec![bin_name]);

        let source_dir = setup.root.path().join("source");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(source_dir.join(bin), contents).unwrap();
        chmod(source_dir.join(bin), 0o600);
        let mode = || {
            std::fs::metadata(source_dir.join(bin))
                .unwrap()
                .permissions()
                .mode()
        };
        let mode_before = mode();

        std::fs::create_dir_all(setup.vendor_dir.join("foo")).unwrap();
        let install_path = setup.vendor_dir.join("foo/bar");
        std::os::unix::fs::symlink(&source_dir, &install_path).unwrap();

        let io =
            std::rc::Rc::new(BufferIO::new("", output_interface::VERBOSITY_NORMAL, None).unwrap());
        let mut installer = BinaryInstaller::new(
            io.clone(),
            setup.bin_dir.to_path_buf(),
            BString::from("auto"),
            Some(std::rc::Rc::new(Filesystem::new(None))),
            None,
        );
        installer
            .install_binaries(package, &install_path, true)
            .unwrap();

        assert!(setup.bin_dir.join(bin).exists(), "{data_set:?}");
        assert_eq!(mode_before, mode(), "{data_set:?}");
        assert_eq!(
            expect_warning,
            io.get_output().contains_str("is not executable"),
            "{data_set:?}"
        );

        tear_down(&mut setup);
    }
}

/// ref: BinaryInstallerTest::provideSymlinkedPackageBins
fn provide_symlinked_package_bins() -> Vec<(&'static BStr, &'static BStr, &'static BStr, bool)> {
    vec![
        (
            BStr::new("shell script"),
            BStr::new("script.sh"),
            BStr::new("#!/bin/sh\necho foo\n"),
            true,
        ),
        (
            BStr::new("php script"),
            BStr::new("script.php"),
            BStr::new("#!/usr/bin/env php\n<?php echo 'foo';\n"),
            false,
        ),
    ]
}
