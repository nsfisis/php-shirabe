//! ref: composer/tests/Composer/Test/Util/Http/ResponseTest.php sha1:29464011bb507e11b116ae3c380f1b6cccbc26fc

use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::util::http::Response;
use shirabe_php_shim::{Catch as _, PhpMixed, error_message};
use shirabe_seld_json_lint::ParsingException;

#[test]
fn test_find_header_value() {
    let cases: Vec<(Vec<&BStr>, &BStr, Option<&BStr>)> = vec![
        (vec![], "Content-Type".into(), None),
        (vec!["X-Other: value".into()], "Content-Type".into(), None),
        (
            vec!["content-type: application/json".into()],
            "Content-Type".into(),
            Some("application/json".into()),
        ),
        (
            vec![
                "Content-Type: text/plain".into(),
                "HTTP/1.1 200 OK".into(),
                "CONTENT-TYPE: application/json".into(),
            ],
            "Content-Type".into(),
            Some("application/json".into()),
        ),
        (
            vec!["Content-Type: \tapplication/json \t".into()],
            "Content-Type".into(),
            Some("application/json".into()),
        ),
        (vec!["Content-Type:".into()], "Content-Type".into(), None),
        (vec!["Content-Type: ".into()], "Content-Type".into(), None),
        (
            vec!["Content-Type: \t ".into()],
            "Content-Type".into(),
            None,
        ),
        (
            vec!["Content-Type:  text/html; charset=utf-8 ".into()],
            "Content-Type".into(),
            Some("text/html; charset=utf-8".into()),
        ),
        (
            vec!["X.Foo: value".into(), "X-Foo: other".into()],
            "X.Foo".into(),
            Some("value".into()),
        ),
        (
            vec!["X-Test: old".into(), "X-Test: new".into()],
            "X-Test".into(),
            Some("new".into()),
        ),
    ];
    for (headers, name, expected) in cases {
        let headers: Vec<BString> = headers.into_iter().map(BString::from).collect();
        assert_eq!(
            expected.map(BString::from),
            Response::find_header_value(&headers, name),
            "{headers:?}"
        );
    }
}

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
