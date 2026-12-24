//! ref: composer/tests/Composer/Test/Policy/CustomListPolicyConfigTest.php sha1:1c2c299453db2c20a003859190200bd96c05edad

use bstr::{B, BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::filter_list::source::UrlSource;
use shirabe::policy::list_policy_config::{self, ListPolicyConfig as _};
use shirabe::policy::{CustomListPolicyConfig, IgnorePackageRule};
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, UnexpectedValueException, display_to_bytes,
};
use shirabe_semver::VersionParser;
use shirabe_semver::constraint::MatchAllConstraint;

fn arr(pairs: Vec<(&[u8], PhpMixed)>) -> PhpMixed {
    PhpMixed::Array(
        pairs
            .into_iter()
            .map(|(k, v)| (BString::from(k), v))
            .collect::<IndexMap<_, _>>(),
    )
}

fn s(v: &[u8]) -> PhpMixed {
    PhpMixed::string(v)
}

/// assertEquals() on objects compares every property, which Debug prints.
fn dump(value: &impl std::fmt::Debug) -> BString {
    display_to_bytes(format_args!("{value:?}"))
}

fn default_provider() -> Vec<PhpMixed> {
    vec![PhpMixed::List(vec![]), PhpMixed::Bool(true)]
}

#[test]
fn test_default_config() {
    for (i, list_config) in default_provider().into_iter().enumerate() {
        assert_eq!(
            dump(&CustomListPolicyConfig::new(
                BString::from("test"),
                true,
                BString::from(list_policy_config::AUDIT_FAIL),
                BString::from(list_policy_config::BLOCK_SCOPE_UPDATE),
                IndexMap::new(),
                vec![],
            )),
            dump(
                &CustomListPolicyConfig::from_raw_config(
                    BStr::new("test"),
                    &list_config,
                    &VersionParser
                )
                .unwrap()
            ),
            "data set {i}"
        );
    }
}

/// [configured block-scope, query scope, expected]
fn should_block_matrix_provider() -> Vec<(&'static BStr, &'static BStr, &'static BStr, bool)> {
    let all = list_policy_config::BLOCK_SCOPE_ALL;
    let update = list_policy_config::BLOCK_SCOPE_UPDATE;
    let install = list_policy_config::BLOCK_SCOPE_INSTALL;
    vec![
        (BStr::new("all + update"), all, update, true),
        (BStr::new("all + install"), all, install, true),
        (BStr::new("update + update"), update, update, true),
        (BStr::new("update + install"), update, install, false),
        (BStr::new("install + update"), install, update, false),
        (BStr::new("install + install"), install, install, true),
    ]
}

#[test]
fn test_should_block_honours_configured_block_scope() {
    for (name, configured_scope, query_scope, expected) in should_block_matrix_provider() {
        let custom = CustomListPolicyConfig::new(
            BString::from("company-policy"),
            true,
            BString::from(list_policy_config::AUDIT_FAIL),
            BString::from(configured_scope),
            IndexMap::new(),
            vec![],
        );

        assert_eq!(
            expected,
            custom.should_block(query_scope),
            "data set {name:?}"
        );
    }
}

#[test]
fn test_from_raw_config() {
    let raw_list_config = arr(vec![
        (B("block"), PhpMixed::Bool(false)),
        (B("block-scope"), s(B("install"))),
        (B("audit"), s(B("report"))),
        (
            B("ignore"),
            arr(vec![
                (B("acme/test"), s(B("flagged by mistake"))),
                (B("acme/test2"), arr(vec![(B("constraint"), s(B("1.0")))])),
            ]),
        ),
        (
            B("sources"),
            PhpMixed::List(vec![arr(vec![
                (B("type"), s(B("url"))),
                (B("url"), s(B("https://example.com"))),
            ])]),
        ),
    ]);
    assert_eq!(
        dump(&CustomListPolicyConfig::new(
            BString::from("test"),
            false,
            BString::from(list_policy_config::AUDIT_REPORT),
            BString::from(list_policy_config::BLOCK_SCOPE_INSTALL),
            IndexMap::from([
                (
                    BString::from("acme/test"),
                    vec![IgnorePackageRule::new(
                        BString::from("acme/test"),
                        MatchAllConstraint::new(None).into(),
                        Some(BString::from("flagged by mistake")),
                        true,
                        true,
                    )],
                ),
                (
                    BString::from("acme/test2"),
                    vec![IgnorePackageRule::new(
                        BString::from("acme/test2"),
                        VersionParser.parse_constraints("1.0").unwrap(),
                        None,
                        true,
                        true,
                    )],
                ),
            ]),
            vec![UrlSource::new(
                BString::from("test"),
                BString::from("https://example.com")
            )],
        )),
        dump(
            &CustomListPolicyConfig::from_raw_config(
                BStr::new("test"),
                &raw_list_config,
                &VersionParser
            )
            .unwrap()
        )
    );
}

fn non_https_url_provider() -> Vec<(&'static BStr, &'static BStr)> {
    vec![
        (
            BStr::new("http"),
            BStr::new("http://insecure.example.org/list.json"),
        ),
        (BStr::new("ftp"), BStr::new("ftp://example.org/list.json")),
        (BStr::new("file"), BStr::new("file:///etc/list.json")),
        (
            BStr::new("protocol-relative"),
            BStr::new("//example.org/list.json"),
        ),
    ]
}

#[test]
fn test_from_raw_config_rejects_non_https_source_url() {
    for (name, url) in non_https_url_provider() {
        let result = CustomListPolicyConfig::from_raw_config(
            BStr::new("company-policy"),
            &arr(vec![(
                B("sources"),
                PhpMixed::List(vec![arr(vec![
                    (B("type"), s(B("url"))),
                    (B("url"), PhpMixed::string(url)),
                ])]),
            )]),
            &VersionParser,
        );
        let err = match result {
            Ok(config) => panic!("data set {name:?}: expected an exception, got {config:?}"),
            Err(err) => err,
        };
        let exception = err
            .catch::<RuntimeException>()
            .unwrap_or_else(|| panic!("data set {name:?}: {err}"));
        assert!(
            exception
                .get_message()
                .contains_str("must start with \"https://\""),
            "data set {name:?}: {:?}",
            exception.get_message()
        );
    }
}

fn invalid_block_scope_provider() -> Vec<(&'static BStr, PhpMixed)> {
    vec![
        (BStr::new("typo"), s(B("installs"))),
        (BStr::new("bool"), PhpMixed::Bool(true)),
    ]
}

#[test]
fn test_from_raw_config_rejects_invalid_block_scope() {
    for (name, block_scope) in invalid_block_scope_provider() {
        let err = CustomListPolicyConfig::from_raw_config(
            BStr::new("company-policy"),
            &arr(vec![(B("block-scope"), block_scope)]),
            &VersionParser,
        )
        .expect_err("an invalid block-scope is rejected");
        let exception = err
            .catch::<UnexpectedValueException>()
            .unwrap_or_else(|| panic!("data set {name:?}: {err}"));
        assert!(
            exception
                .get_message()
                .contains_str("Invalid block-scope for policy list \"company-policy\""),
            "data set {name:?}: {:?}",
            exception.get_message()
        );
    }
}
