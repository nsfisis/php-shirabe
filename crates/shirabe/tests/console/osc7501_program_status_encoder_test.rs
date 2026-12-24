//! ref: composer/tests/Composer/Test/Console/Osc7501ProgramStatusEncoderTest.php sha1:f5c3d401570f1bc6e4f977edadab7eae6096f173

use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe::console::{
    AbstractOscProgramStatusEncoder as _, Osc7501ProgramStatusEncoder, ProgramStatus,
};
use shirabe_php_shim::{PhpMixed, base64_encode, bformat, str_repeat};

#[test]
fn test_command_start_reports_working() {
    assert_eq!(
        Some(BString::from("state=working:app=composer")),
        Osc7501ProgramStatusEncoder.encode_start()
    );
}

#[test]
fn test_encodes_root_record_with_progress() {
    let encoder = Osc7501ProgramStatusEncoder;
    assert_eq!("7501", encoder.get_command());
    assert_eq!(
        "state=working:app=composer:progress=0",
        encoder.encode(&ProgramStatus::working(None).with_progress(Some(0)))
    );
    assert_eq!(
        "state=working:app=composer:progress=100",
        encoder.encode(&ProgramStatus::working(None).with_progress(Some(100)))
    );
    assert_eq!(
        "state=done:app=composer",
        encoder.encode(&ProgramStatus::done(None))
    );
}

#[test]
fn test_encodes_supported_kinds() {
    for kind in ["permission", "question", "auth"] {
        let status = ProgramStatus::blocked(None).with_protocol_option(
            "osc7501",
            "kind",
            PhpMixed::string(kind),
        );
        assert_eq!(
            bformat!("state=blocked:app=composer:kind={kind}"),
            Osc7501ProgramStatusEncoder.encode(&status)
        );
    }
}

#[test]
fn test_ignores_invalid_kinds_when_encoding() {
    for kind in [
        PhpMixed::string("foobar"),
        PhpMixed::string("permission:msg=injected"),
        PhpMixed::Bool(false),
        PhpMixed::Int(42),
        PhpMixed::Float(1.5),
        PhpMixed::string(""),
        PhpMixed::List(vec![]),
        PhpMixed::List(vec![PhpMixed::string("permission")]),
        PhpMixed::Object(IndexMap::new()),
    ] {
        let status = ProgramStatus::blocked(None).with_protocol_option("osc7501", "kind", kind);
        assert_eq!(
            "state=blocked:app=composer",
            Osc7501ProgramStatusEncoder.encode(&status)
        );
    }
}

#[test]
fn test_ignores_kind_for_non_blocked_state_when_encoding() {
    for status in [
        ProgramStatus::idle(None),
        ProgramStatus::working(None),
        ProgramStatus::done(None),
        ProgramStatus::error(None),
        ProgramStatus::clear(None),
    ] {
        let status = status.with_protocol_option("osc7501", "kind", PhpMixed::string("auth"));
        assert_eq!(
            bformat!("state={}:app=composer", status.get_state()),
            Osc7501ProgramStatusEncoder.encode(&status)
        );
    }
}

#[test]
fn test_ignores_other_protocol_options_and_absent_kind() {
    let encoder = Osc7501ProgramStatusEncoder;
    let status = ProgramStatus::blocked(None).with_protocol_option(
        "oscFuture",
        "kind",
        PhpMixed::Array(IndexMap::from([(
            BString::from("nested"),
            PhpMixed::List(vec![PhpMixed::Bool(false)]),
        )])),
    );
    assert_eq!("state=blocked:app=composer", encoder.encode(&status));
    let status = status.with_protocol_option("osc7501", "kind", PhpMixed::Null);
    assert_eq!("state=blocked:app=composer", encoder.encode(&status));
}

#[test]
fn test_sanitizes_and_encodes_message() {
    let status = ProgramStatus::blocked(Some(BString::from(
        b"<info>Approve?</info>\n\0\x7f\xc2\x85\x1b]2;title\x07".as_slice(),
    )))
    .with_protocol_option(
        Osc7501ProgramStatusEncoder::PROTOCOL,
        "kind",
        PhpMixed::string(Osc7501ProgramStatusEncoder::KIND_PERMISSION),
    );
    assert_eq!(
        bformat!(
            "state=blocked:app=composer:kind=permission:msg={}",
            base64_encode("Approve?")
        ),
        Osc7501ProgramStatusEncoder.encode(&status)
    );
}

#[test]
fn test_message_limit_preserves_utf8() {
    for (message, expected) in message_limit_provider() {
        let status = ProgramStatus::working(Some(message));
        let encoded = Osc7501ProgramStatusEncoder.encode(&status);
        assert_eq!(
            bformat!("state=working:app=composer:msg={}", base64_encode(expected)),
            encoded
        );
        assert!(encoded.len() + 9 < 4096);
    }
}

fn message_limit_provider() -> Vec<(BString, BString)> {
    let a = |times: usize, suffix: &BStr| bformat!("{}{suffix}", str_repeat("a", times));
    vec![
        (a(2049, "".into()), a(2048, "".into())),
        (a(2046, "éx".into()), a(2046, "é".into())),
        (a(2047, "é".into()), a(2047, "".into())),
        (a(2046, "€".into()), a(2046, "".into())),
        (a(2045, "😀".into()), a(2045, "".into())),
    ]
}
