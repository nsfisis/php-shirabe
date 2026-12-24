//! ref: composer/tests/Composer/Test/Console/OscHelperTest.php sha1:379c76c1c789022648d14fa22ff4d4bdeca33f1c

use bstr::{BStr, ByteSlice as _};
use shirabe::console::OscHelper;
use shirabe::util::Platform;
use shirabe_php_shim::{
    Catch as _, InvalidArgumentException, php_fopen_resource, rewind, stream_get_contents,
};
use shirabe_symfony_console::output::{BufferedOutput, StreamOutput, output_interface};

#[test]
fn test_writes_raw_sequence_without_newline() {
    let output = BufferedOutput::new(Some(output_interface::VERBOSITY_NORMAL), true, None);
    OscHelper::default()
        .write(&output, BStr::new("2"), BStr::new("<info>Title</info>"))
        .unwrap();

    assert_eq!("\x1b]2;<info>Title</info>\x1b\\", output.fetch());
}

#[test]
fn test_suppresses_undecorated_and_quiet_output() {
    for output in [
        BufferedOutput::new(None, false, None),
        BufferedOutput::new(Some(output_interface::VERBOSITY_QUIET), true, None),
    ] {
        OscHelper::default()
            .write(&output, BStr::new("7501"), BStr::new("state=working"))
            .unwrap();
        assert_eq!("", output.fetch());
    }
}

#[test]
fn test_forced_ansi_does_not_write_to_redirected_stream() {
    let stream = php_fopen_resource("php://memory", "w+");
    let output = StreamOutput::new(
        stream.clone(),
        Some(output_interface::VERBOSITY_NORMAL),
        Some(true),
        None,
    )
    .unwrap()
    .unwrap();
    OscHelper::default()
        .write(&output, BStr::new("7501"), BStr::new("state=working"))
        .unwrap();
    rewind(&stream);
    assert_eq!(b"".as_bstr(), stream_get_contents(&stream).unwrap());
}

#[test]
#[serial_test::serial]
fn test_msys_does_not_enable_redirected_output() {
    for environment in ["MINGW32", "MINGW64"] {
        let original = Platform::get_env("MSYSTEM");
        Platform::put_env("MSYSTEM", environment).unwrap();
        test_forced_ansi_does_not_write_to_redirected_stream();
        match original {
            None => Platform::clear_env("MSYSTEM").unwrap(),
            Some(original) => Platform::put_env("MSYSTEM", original).unwrap(),
        }
    }
}

#[test]
fn test_rejects_control_characters() {
    for payload in invalid_payload_provider() {
        let err = OscHelper::default()
            .write(
                &BufferedOutput::new(None, false, None),
                BStr::new("2"),
                payload,
            )
            .unwrap_err();
        assert!(err.is_instanceof::<InvalidArgumentException>());
    }
}

fn invalid_payload_provider() -> Vec<&'static BStr> {
    vec![
        BStr::new(b"title\x1b\\"),
        BStr::new(b"title\x07"),
        BStr::new(b"title\n"),
        BStr::new(b"title\xc2\x9c"),
    ]
}

#[test]
fn test_writes_text_command() {
    let output = BufferedOutput::new(Some(output_interface::VERBOSITY_NORMAL), true, None);
    OscHelper::default()
        .write(
            &output,
            BStr::new("future-command"),
            BStr::new("status=working"),
        )
        .unwrap();

    assert_eq!("\x1b]future-command;status=working\x1b\\", output.fetch());
}

#[test]
fn test_rejects_control_characters_in_command() {
    for command in invalid_payload_provider() {
        let err = OscHelper::default()
            .write(
                &BufferedOutput::new(None, false, None),
                command,
                BStr::new("title"),
            )
            .unwrap_err();
        assert!(err.is_instanceof::<InvalidArgumentException>());
    }
}
