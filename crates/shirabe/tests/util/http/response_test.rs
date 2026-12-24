//! ref: composer/tests/Composer/Test/Util/Http/ResponseTest.php sha1:879efda503d9a8d64e35155bfd6b308aa659c347

use bstr::{BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::util::http::Response;
use shirabe_php_shim::{Catch as _, PhpMixed, error_message};
use shirabe_seld_json_lint::ParsingException;

#[test]
fn test_decode_json_parses_valid_body() {
    let response = Response::new(
        BString::from("https://example.org/packages.json"),
        Some(200),
        vec![],
        Some(b"{\"foo\":\"bar\"}".to_vec()),
    );

    let mut expected = IndexMap::new();
    expected.insert(BString::from("foo"), PhpMixed::string("bar"));
    assert_eq!(PhpMixed::Array(expected), response.decode_json().unwrap());
}

#[test]
fn test_decode_json_does_not_leak_response_body_on_parse_error() {
    // The response body may contain sensitive information that must not be printed out. JsonLint
    // reports a window of the offending bytes - the tail of the consumed token - so the marker is
    // placed at the end of the string where it lands inside that window and would be echoed by the
    // unpatched decodeJson(). The fix must report only the URL.
    let url = "http://169.254.169.254/latest/meta-data/iam/security-credentials";
    let body = b"{\"k\":\"secret-value-LEAKMARKER\" X}";

    let response = Response::new(BString::from(url), Some(200), vec![], Some(body.to_vec()));

    let error = response
        .decode_json()
        .expect_err("Expected a ParsingException to be thrown for invalid JSON");
    let e = error.catch::<ParsingException>().unwrap();
    let message = error_message(&error);
    assert!(message.contains_str(url));
    assert!(!message.contains_str("LEAKMARKER"));
    let details = e.get_details();
    assert!(
        details.text.is_none()
            && details.token.is_none()
            && details.line.is_none()
            && details.loc.is_none()
            && details.expected.is_none()
    );
}
