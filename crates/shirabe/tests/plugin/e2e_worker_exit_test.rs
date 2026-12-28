//! PHP process death E2E compatibility check: a fixture plugin ends the PHP process from a
//! listener, by `exit()`, by a fatal error and by a signal. Under Composer that process is
//! Composer itself; under Shirabe it is the PHP worker, and Shirabe has to end the same way. The
//! whole fixture is Shirabe-authored (`fixtures/e2e-worker-exit/`), so nothing has to be fetched;
//! the test skips only while the PHP runtime or the Composer checkout is missing.

use crate::e2e_extension_installer_test::{copy_dir, upstream_composer_bin};
use bstr::BStr;
use shirabe_php_shim::os_str_from_bytes;
use std::os::unix::process::ExitStatusExt as _;

fn fixture_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plugin/fixtures/e2e-worker-exit")
}

/// Runs `install` in a fresh copy of the fixture with the plugin ending the process as `how`
/// names, and returns how the process ended: its exit code, or the signal that killed it.
fn install(
    program: &BStr,
    prefix_args: &[&std::ffi::OsStr],
    how: &BStr,
) -> (Option<i32>, Option<i32>) {
    let work = tempfile::TempDir::new().unwrap();
    copy_dir(&fixture_dir(), work.path());
    let temp_dir = work.path().join("tmp");
    std::fs::create_dir(&temp_dir).unwrap();
    let output = std::process::Command::new(os_str_from_bytes(&program))
        .args(prefix_args)
        .arg("install")
        .current_dir(work.path().join("project"))
        .env("COMPOSER_HOME", work.path().join("home"))
        .env("COMPOSER_CACHE_DIR", work.path().join("cache"))
        .env("COMPOSER_NO_INTERACTION", "1")
        .env("TMPDIR", &temp_dir)
        .env("SHIRABE_E2E_WORKER_EXIT", os_str_from_bytes(&how))
        .output()
        .unwrap();
    (output.status.code(), output.status.signal())
}

#[test]
fn test_shirabe_ends_the_way_the_php_process_does() {
    let Some(composer_bin) = upstream_composer_bin() else {
        return;
    };
    shirabe::php_worker::install();

    let ended = |how: &BStr| {
        (
            install(BStr::new("php"), &[composer_bin.as_os_str()], how),
            install(BStr::new(env!("CARGO_BIN_EXE_shirabe")), &[], how),
        )
    };

    let (upstream, shirabe) = ended(BStr::new("exit"));
    assert_eq!((Some(3), None), upstream);
    assert_eq!(upstream, shirabe);

    let (upstream, shirabe) = ended(BStr::new("fatal"));
    assert_eq!((Some(255), None), upstream);
    assert_eq!(upstream, shirabe);

    let (upstream, shirabe) = ended(BStr::new("kill"));
    assert_eq!((None, Some(9)), upstream);
    assert_eq!(upstream, shirabe);
}
