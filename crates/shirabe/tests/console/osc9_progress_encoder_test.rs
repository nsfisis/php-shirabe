//! ref: composer/tests/Composer/Test/Console/Osc9ProgressEncoderTest.php sha1:173d55227af1bee95fd35c7ac0ab7eb4439e0b66

use bstr::{BStr, BString};
use shirabe::console::{AbstractOscProgramStatusEncoder as _, Osc9ProgressEncoder, ProgramStatus};
use shirabe_php_shim::PhpMixed;

#[test]
fn test_command_start_does_not_activate_progress() {
    assert_eq!(None, Osc9ProgressEncoder.encode_start());
}

#[test]
fn test_encodes_progress() {
    for (data_set, status, expected) in provide_statuses() {
        let encoder = Osc9ProgressEncoder;
        assert_eq!("9;4", encoder.get_command());
        assert_eq!(expected, encoder.encode(&status), "{data_set:?}");
    }
}

#[test]
fn test_ignores_other_protocol_options() {
    let status = ProgramStatus::blocked(None)
        .with_protocol_option("osc7501", "kind", PhpMixed::string("foobar"))
        .with_protocol_option("oscFuture", "whatnot", PhpMixed::Bool(false));
    assert_eq!("4", Osc9ProgressEncoder.encode(&status));
}

fn provide_statuses() -> Vec<(&'static BStr, ProgramStatus, &'static BStr)> {
    let working = || ProgramStatus::working(None);
    vec![
        ("unknown progress", working(), "3"),
        ("zero progress", working().with_progress(Some(0)), "1;0"),
        (
            "percentage",
            ProgramStatus::working(Some(BString::from("Installing"))).with_progress(Some(42)),
            "1;42",
        ),
        ("full progress", working().with_progress(Some(100)), "1;100"),
        (
            "blocked",
            ProgramStatus::blocked(Some(BString::from("Password?"))).with_protocol_option(
                "osc7501",
                "kind",
                PhpMixed::string("auth"),
            ),
            "4",
        ),
        (
            "blocked with progress",
            ProgramStatus::blocked(None).with_progress(Some(42)),
            "4;42",
        ),
        (
            "error",
            ProgramStatus::error(Some(BString::from("Failed"))),
            "2",
        ),
        ("done", ProgramStatus::done(None), "0"),
        ("idle", ProgramStatus::idle(None), "0"),
        ("clear", ProgramStatus::clear(None), "0"),
        ("cancelled", ProgramStatus::from_exit_code(130), "0"),
    ]
    .into_iter()
    .map(|(data_set, status, expected)| (BStr::new(data_set), status, BStr::new(expected)))
    .collect()
}
