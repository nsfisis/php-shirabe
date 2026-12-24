//! ref: composer/tests/Composer/Test/FilterList/FilterListApiClientTest.php sha1:4fa008f5cb2c0d9578495afeb56a8c9e2d859a26

use crate::http_downloader_mock::{expect_full, get_http_downloader_mock};
use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::filter_list::FilterListApiClient;
use shirabe::json::JsonFile;
use shirabe::util::{HttpDownloaderMockHandler, StreamContextOptions};
use shirabe_php_shim::{PhpMixed, json_decode_obj, json_encode};
use shirabe_semver::constraint::SimpleConstraint;

fn arr(pairs: Vec<(&[u8], PhpMixed)>) -> PhpMixed {
    PhpMixed::Array(
        pairs
            .into_iter()
            .map(|(k, v)| (BString::from(k), v))
            .collect::<IndexMap<_, _>>(),
    )
}

#[test]
fn test_post_purls_sends_packages_and_lists_as_body() {
    let expected_api_request_body = json_encode(&arr(vec![
        (
            B("packages"),
            PhpMixed::List(vec![
                PhpMixed::string("pkg://composer/vendor/foo"),
                PhpMixed::string("pkg://composer/vendor/bar"),
            ]),
        ),
        (
            B("lists"),
            PhpMixed::List(vec![
                PhpMixed::string("malware"),
                PhpMixed::string("typosquatting"),
            ]),
        ),
    ]))
    .unwrap();
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        vec![expect_full(
            "https://example.org/api/filter",
            Some(IndexMap::from([
                (
                    BString::from("http"),
                    arr(vec![
                        (B("method"), PhpMixed::string("POST")),
                        (
                            B("header"),
                            PhpMixed::List(vec![PhpMixed::string(
                                "Content-type: application/json",
                            )]),
                        ),
                        (B("timeout"), PhpMixed::Int(10)),
                        (B("content"), PhpMixed::String(expected_api_request_body)),
                    ]),
                ),
                (BString::from("idempotent"), PhpMixed::Bool(true)),
            ])),
            200,
            JsonFile::encode(&arr(vec![(B("filter"), PhpMixed::List(vec![]))])).unwrap(),
            vec![],
        )],
        true,
        HttpDownloaderMockHandler::default(),
    );

    let client = FilterListApiClient::new(http_downloader, StreamContextOptions::default());
    let response = client
        .post_purls(
            BStr::new("https://example.org/api/filter"),
            &IndexMap::from([
                (
                    BString::from("vendor/foo"),
                    SimpleConstraint::new("=", "1.0.0.0", None).into(),
                ),
                (
                    BString::from("vendor/bar"),
                    SimpleConstraint::new("=", "2.0.0.0", None).into(),
                ),
            ]),
            &[BString::from("malware"), BString::from("typosquatting")],
        )
        .unwrap();

    assert_eq!(
        arr(vec![(B("filter"), PhpMixed::List(vec![]))]),
        response.decode_json().unwrap()
    );
}

#[test]
fn test_post_purls_sends_repository_transport_options() {
    let expected_api_request_body = json_encode(&arr(vec![
        (
            B("packages"),
            PhpMixed::List(vec![PhpMixed::string("pkg://composer/vendor/foo")]),
        ),
        (
            B("lists"),
            PhpMixed::List(vec![PhpMixed::string("malware")]),
        ),
    ]))
    .unwrap();

    let header_of = |json: &[u8]| {
        json_decode_obj(json)
            .unwrap()
            .as_object()
            .unwrap()
            .get(B("header"))
            .unwrap()
            .clone()
    };
    let variations_that_should_work = vec![
        PhpMixed::Object(IndexMap::from([(
            BString::from("0"),
            PhpMixed::string("X-Cops: S07E12"),
        )])),
        PhpMixed::string("X-Cops: S07E12"),
        PhpMixed::List(vec![PhpMixed::string("X-Cops: S07E12")]),
        header_of(br#"{"header": "X-Cops: S07E12"}"#),
        header_of(br#"{"header": {"0": "X-Cops: S07E12"}}"#),
        json_decode_obj(br#"["X-Cops: S07E12"]"#).unwrap(),
    ];
    let (http_downloader, _http_guard) = get_http_downloader_mock(
        variations_that_should_work
            .iter()
            .map(|_| {
                expect_full(
                    "https://example.org/api/filter",
                    Some(IndexMap::from([
                        (
                            BString::from("ssl"),
                            arr(vec![(B("verify_peer"), PhpMixed::Bool(false))]),
                        ),
                        (
                            BString::from("http"),
                            arr(vec![
                                (
                                    B("header"),
                                    PhpMixed::List(vec![
                                        PhpMixed::string("X-Cops: S07E12"),
                                        PhpMixed::string("Content-type: application/json"),
                                    ]),
                                ),
                                (B("method"), PhpMixed::string("POST")),
                                (B("timeout"), PhpMixed::Int(10)),
                                (
                                    B("content"),
                                    PhpMixed::String(expected_api_request_body.clone()),
                                ),
                            ]),
                        ),
                        (BString::from("idempotent"), PhpMixed::Bool(true)),
                    ])),
                    200,
                    JsonFile::encode(&arr(vec![(B("filter"), PhpMixed::List(vec![]))])).unwrap(),
                    vec![],
                )
            })
            .collect(),
        true,
        HttpDownloaderMockHandler::default(),
    );

    for variation in variations_that_should_work {
        let client = FilterListApiClient::new(
            http_downloader.clone(),
            StreamContextOptions::from_array(IndexMap::from([
                (
                    BString::from("ssl"),
                    arr(vec![(B("verify_peer"), PhpMixed::Bool(false))]),
                ),
                (BString::from("http"), arr(vec![(B("header"), variation)])),
            ]))
            .unwrap(),
        );
        let response = client
            .post_purls(
                BStr::new("https://example.org/api/filter"),
                &IndexMap::from([(
                    BString::from("vendor/foo"),
                    SimpleConstraint::new("=", "1.0.0.0", None).into(),
                )]),
                &[BString::from("malware")],
            )
            .unwrap();

        assert_eq!(
            arr(vec![(B("filter"), PhpMixed::List(vec![]))]),
            response.decode_json().unwrap()
        );
    }
}
