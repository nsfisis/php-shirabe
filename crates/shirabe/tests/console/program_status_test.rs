//! ref: composer/tests/Composer/Test/Console/ProgramStatusTest.php sha1:f58d8bed8640de869e383cf400e0fad9e57b6b0c

use bstr::{BStr, BString};
use shirabe::console::ProgramStatus;
use shirabe_php_shim::{Catch as _, InvalidArgumentException, PhpMixed};

#[test]
fn test_from_exit_code() {
    for (data_set, exit_code, state) in provide_exit_codes() {
        assert_eq!(
            state,
            ProgramStatus::from_exit_code(exit_code).get_state(),
            "{data_set:?}"
        );
    }
}

fn provide_exit_codes() -> Vec<(&'static BStr, i64, &'static BStr)> {
    vec![
        (BStr::new("success"), 0, BStr::new("done")),
        (BStr::new("failure"), 1, BStr::new("error")),
        (BStr::new("command not found"), 127, BStr::new("error")),
        (BStr::new("hangup"), 129, BStr::new("idle")),
        (BStr::new("interrupted"), 130, BStr::new("idle")),
        (BStr::new("terminated"), 143, BStr::new("idle")),
        (BStr::new("other signal"), 137, BStr::new("error")),
        (BStr::new("negative exit code"), -1, BStr::new("error")),
    ]
}

#[test]
fn test_progress_returns_clone_and_can_be_cleared() {
    let status = ProgramStatus::working(None);
    let progress = status.with_progress(Some(40));
    assert_eq!(ProgramStatus::STATE_WORKING, status.get_state());
    assert_eq!(None, status.get_progress());
    assert_eq!(Some(40), progress.get_progress());
    assert_eq!(None, progress.with_progress(None).get_progress());
}

#[test]
fn test_rejects_unknown_state() {
    let err = ProgramStatus::new("unknown", None).unwrap_err();
    assert!(err.is_instanceof::<InvalidArgumentException>());
}

#[test]
fn test_protocol_options_return_independent_clones() {
    let original = ProgramStatus::blocked(Some(BString::from("Continue?"))).with_progress(Some(42));
    let first = original.with_protocol_option("osc7501", "kind", PhpMixed::string("foobar"));
    let second = first.with_protocol_option("oscFuture", "kind", PhpMixed::Bool(false));
    let replaced = second.with_protocol_option("osc7501", "kind", PhpMixed::string("permission"));

    assert_eq!(
        PhpMixed::Null,
        original.get_protocol_option("osc7501", "kind")
    );
    assert_eq!(
        PhpMixed::Null,
        first.get_protocol_option("oscFuture", "kind")
    );
    assert_eq!(
        PhpMixed::string("foobar"),
        second.get_protocol_option("osc7501", "kind")
    );
    assert_eq!(
        PhpMixed::Bool(false),
        second.get_protocol_option("oscFuture", "kind")
    );
    assert_eq!(
        PhpMixed::string("permission"),
        replaced.get_protocol_option("osc7501", "kind")
    );
    assert_eq!(Some(BStr::new("Continue?")), replaced.get_message());
    assert_eq!(Some(42), replaced.get_progress());
    assert_eq!(
        PhpMixed::Null,
        replaced
            .with_protocol_option("osc7501", "kind", PhpMixed::Null)
            .get_protocol_option("osc7501", "kind")
    );
    assert_eq!(
        PhpMixed::string("permission"),
        replaced.get_protocol_option("osc7501", "kind")
    );
}

#[test]
#[ignore = "some data sets pass an object, a closure and an object nested in an array as the option value, which PhpMixed does not hold"]
fn test_preserves_protocol_option_values() {
    // TODO(type-model): PhpMixed excludes arbitrary objects and callables, and compares an object
    // by its properties instead of its identity.
    todo!()
}

#[test]
#[ignore = "passes a stream resource as the option value, which PhpMixed does not hold"]
fn test_preserves_resource_protocol_option() {
    // TODO(type-model): PhpMixed excludes resources.
    todo!()
}

#[test]
fn test_ignores_invalid_or_inapplicable_progress() {
    for (data_set, original, progress) in provide_ignored_progress() {
        let status = original.with_progress(Some(progress));

        assert_eq!(original.get_state(), status.get_state(), "{data_set:?}");
        assert_eq!(None, status.get_progress(), "{data_set:?}");
    }
}

fn provide_ignored_progress() -> Vec<(&'static BStr, ProgramStatus, i64)> {
    vec![
        (BStr::new("idle"), ProgramStatus::idle(None), 42),
        (BStr::new("done"), ProgramStatus::done(None), 42),
        (BStr::new("error"), ProgramStatus::error(None), 42),
        (BStr::new("clear"), ProgramStatus::clear(None), 42),
        (
            BStr::new("negative working progress"),
            ProgramStatus::working(None),
            -1,
        ),
        (
            BStr::new("excess working progress"),
            ProgramStatus::working(None),
            101,
        ),
        (
            BStr::new("negative blocked progress"),
            ProgramStatus::blocked(None),
            -1,
        ),
        (
            BStr::new("excess blocked progress"),
            ProgramStatus::blocked(None),
            101,
        ),
    ]
}
