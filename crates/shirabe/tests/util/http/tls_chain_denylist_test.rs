//! ref: composer/tests/Composer/Test/Util/Http/TlsChainDenylistTest.php sha1:47c7c17fb32cc5f085102e4c63179c3ea2a8fe3d

use bstr::{BStr, ByteSlice as _};
use shirabe::util::http::TlsChainDenylist;
use shirabe_php_shim::error_message;

fn read(path: impl AsRef<std::path::Path>) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../composer");
    std::fs::read(root.join(path)).unwrap()
}

#[test]
fn test_find_distrusted_certificate_in_curl_info() {
    let distrusted = read("tests/Composer/Test/Util/Fixtures/distrusted/em-ev-tls-ca-g3b.pem");
    let trusted = read("vendor/composer/ca-bundle/res/cacert.pem");

    assert_eq!(
        None,
        TlsChainDenylist::find_distrusted_certificate_in_curl_info(Vec::<Option<&[u8]>>::new())
    );
    assert_eq!(
        None,
        TlsChainDenylist::find_distrusted_certificate_in_curl_info([Some(&trusted)])
    );
    assert_eq!(
        Some(BStr::new("EM EV TLS CA - G3B")),
        TlsChainDenylist::find_distrusted_certificate_in_curl_info([
            Some(&trusted),
            Some(&distrusted)
        ])
    );
}

/// ref: TlsChainDenylistTest::provideHostKeys
#[test]
fn test_get_host_key() {
    for (url, expected) in [
        ("https://Example.org/foo", Some("example.org:443")),
        ("https://example.org:8443/foo", Some("example.org:8443")),
        ("http://example.org/foo", None),
        ("file:///tmp/foo", None),
    ] {
        assert_eq!(
            expected.map(BStr::new),
            TlsChainDenylist::get_host_key(url)
                .as_ref()
                .map(|key| key.as_bstr())
        );
    }
}

#[test]
fn test_create_exception() {
    let message = error_message(
        &TlsChainDenylist::create_exception("https://user:pass@example.org/", "Foo CA", true)
            .into(),
    );
    assert!(message.contains_str("\"Foo CA\""));
    assert!(message.contains_str("should be rotated"));
    assert!(!message.contains_str("pass@"));

    assert!(
        error_message(
            &TlsChainDenylist::create_exception("https://example.org/", "Foo CA", false).into()
        )
        .contains_str("aborted before it was sent")
    );
}
