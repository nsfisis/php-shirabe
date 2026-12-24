//! ref: composer/tests/Composer/Test/FilterList/ComposerRepositoryFilterInformationTest.php sha1:387c45443a7c5cf9df9babd93dbc5a0916fc95cb

use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::filter_list::ComposerRepositoryFilterInformation;
use shirabe_php_shim::PhpMixed;

fn arr(pairs: Vec<(&[u8], PhpMixed)>) -> PhpMixed {
    PhpMixed::Array(
        pairs
            .into_iter()
            .map(|(k, v)| (BString::from(k), v))
            .collect::<IndexMap<_, _>>(),
    )
}

fn enabled(value: bool) -> PhpMixed {
    arr(vec![(B("enabled"), PhpMixed::Bool(value))])
}

fn lists(expected: &[&[u8]]) -> Vec<BString> {
    expected.iter().map(|name| BString::from(*name)).collect()
}

#[test]
fn test_from_data_passes_through_custom_lists() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![
            (B("metadata"), PhpMixed::Bool(true)),
            (
                B("lists"),
                arr(vec![
                    (B("company-policy"), enabled(true)),
                    (B("aikido"), enabled(true)),
                ]),
            ),
        ]),
        None,
    )
    .unwrap();

    assert!(info.metadata);
    assert_eq!(lists(&[B("company-policy"), B("aikido")]), info.lists);
}

#[test]
fn test_from_data_skips_lists_not_enabled() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![(
            B("lists"),
            arr(vec![
                (B("company-policy"), enabled(true)),
                (B("aikido"), enabled(false)),
            ]),
        )]),
        None,
    )
    .unwrap();

    assert_eq!(lists(&[B("company-policy")]), info.lists);
}

#[test]
fn test_from_data_skips_lists_with_missing_enabled_flag() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![(
            B("lists"),
            arr(vec![
                (B("company-policy"), enabled(true)),
                (B("malware"), PhpMixed::List(vec![])),
            ]),
        )]),
        None,
    )
    .unwrap();

    assert_eq!(lists(&[B("company-policy")]), info.lists);
}

#[test]
fn test_from_data_skips_lists_with_scalar_config() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![(
            B("lists"),
            arr(vec![
                (B("company-policy"), enabled(true)),
                (B("malware"), PhpMixed::Bool(true)),
            ]),
        )]),
        None,
    )
    .unwrap();

    assert_eq!(lists(&[B("company-policy")]), info.lists);
}

#[test]
fn test_from_data_drops_reserved_list_names_advertised_by_repository() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![(
            B("lists"),
            arr(vec![
                (B("advisories"), enabled(true)),
                (B("company-policy"), enabled(true)),
                (B("abandoned"), enabled(true)),
                (B("cooldown"), enabled(true)),
            ]),
        )]),
        None,
    )
    .unwrap();

    assert_eq!(lists(&[B("company-policy")]), info.lists);
}

#[test]
fn test_from_data_drops_list_names_with_reserved_prefix_advertised_by_repository() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![(
            B("lists"),
            arr(vec![
                (B("ignore-foo"), enabled(true)),
                (B("ignoremalware"), enabled(true)),
                (B("company-policy"), enabled(true)),
            ]),
        )]),
        None,
    )
    .unwrap();

    assert_eq!(lists(&[B("company-policy")]), info.lists);
}

#[test]
fn test_from_data_defaults_summary_url_to_null() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![(B("lists"), arr(vec![(B("malware"), enabled(true))]))]),
        None,
    )
    .unwrap();

    assert_eq!(None, info.summary_url);
}

#[test]
fn test_from_data_applies_canonicalizer_to_summary_url() {
    let canonicalize = |url: &BStr| -> anyhow::Result<BString> {
        let mut canonical = BString::from("https://example.org");
        canonical.extend_from_slice(url);
        Ok(canonical)
    };
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![
            (B("lists"), arr(vec![(B("malware"), enabled(true))])),
            (
                B("summary-url"),
                PhpMixed::string("/p2/filter-summary.json"),
            ),
        ]),
        Some(&canonicalize),
    )
    .unwrap();

    assert_eq!(
        Some(BString::from("https://example.org/p2/filter-summary.json")),
        info.summary_url
    );
}

#[test]
fn test_from_data_ignores_non_string_summary_url() {
    let canonicalize = |url: &BStr| -> anyhow::Result<BString> { Ok(url.to_owned()) };
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![
            (B("lists"), arr(vec![(B("malware"), enabled(true))])),
            (
                B("summary-url"),
                PhpMixed::List(vec![PhpMixed::string("oops")]),
            ),
        ]),
        Some(&canonicalize),
    )
    .unwrap();

    assert_eq!(None, info.summary_url);
}

#[test]
fn test_from_data_defaults_api_url_to_null() {
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![(B("lists"), arr(vec![(B("malware"), enabled(true))]))]),
        None,
    )
    .unwrap();

    assert_eq!(None, info.api_url);
}

#[test]
fn test_from_data_applies_canonicalizer_to_api_url() {
    let canonicalize = |url: &BStr| -> anyhow::Result<BString> {
        let mut canonical = BString::from("https://example.org");
        canonical.extend_from_slice(url);
        Ok(canonical)
    };
    let info = ComposerRepositoryFilterInformation::from_data(
        &arr(vec![
            (B("lists"), arr(vec![(B("malware"), enabled(true))])),
            (B("api-url"), PhpMixed::string("/api/filter")),
        ]),
        Some(&canonicalize),
    )
    .unwrap();

    assert_eq!(
        Some(BString::from("https://example.org/api/filter")),
        info.api_url
    );
}
