//! ref: composer/tests/Composer/Test/FilterList/FilterListAuditorTest.php sha1:7602c99447bdcb375b272be73a49efa3637298ea

use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::filter_list::{FilterListAuditor, FilterListEntry};
use shirabe::package::CompletePackage;
use shirabe::package::version::VersionParser;
use shirabe::policy::{PolicyConfig, list_policy_config};
use shirabe_php_shim::{PhpMixed, bformat};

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

fn constraint(version: &[u8]) -> PhpMixed {
    arr(vec![(B("constraint"), s(version))])
}

fn entry(list_name: &[u8], data: PhpMixed) -> std::rc::Rc<FilterListEntry> {
    std::rc::Rc::new(
        FilterListEntry::create(BStr::new(list_name), &data, &VersionParser::new()).unwrap(),
    )
}

fn package() -> CompletePackage {
    CompletePackage::new(
        BString::from("acme/package"),
        BString::from("1.0.0.0"),
        BString::from("1.0"),
    )
}

fn policy_config(policy: PhpMixed) -> PolicyConfig {
    let config = Config::new(true, None);
    config.merge(
        &IndexMap::from([(BString::from("config"), arr(vec![(B("policy"), policy)]))]),
        Config::SOURCE_UNKNOWN,
    );
    PolicyConfig::from_config(&config).unwrap()
}

fn provide_ignored_packages() -> Vec<(&'static BStr, PhpMixed, usize)> {
    vec![
        (
            BStr::new("acme/other fully ignore"),
            PhpMixed::List(vec![s(B("acme/other"))]),
            1,
        ),
        (
            BStr::new("acme/package fully ignore"),
            PhpMixed::List(vec![s(B("acme/package"))]),
            0,
        ),
        (
            BStr::new("acme/package fully ignore but not on-block with block operation"),
            arr(vec![(
                B("acme/package"),
                arr(vec![(B("on-block"), PhpMixed::Bool(false))]),
            )]),
            1,
        ),
        (
            BStr::new("acme/package fully ignore but not on-audit with block operation"),
            arr(vec![(
                B("acme/package"),
                arr(vec![(B("on-audit"), PhpMixed::Bool(false))]),
            )]),
            0,
        ),
        (
            BStr::new("acme/* fully ignore"),
            PhpMixed::List(vec![s(B("acme/*"))]),
            0,
        ),
        (
            BStr::new("acme/package 1.0 ignore"),
            arr(vec![(B("acme/package"), constraint(B("1.0")))]),
            0,
        ),
        (
            BStr::new("acme/* 1.0 ignore"),
            arr(vec![(B("acme/*"), constraint(B("1.0")))]),
            0,
        ),
        (
            BStr::new("acme/package 1.1 ignore"),
            arr(vec![(B("acme/package"), constraint(B("1.1")))]),
            1,
        ),
        (
            BStr::new("acme/* 1.1 ignore"),
            arr(vec![(B("acme/*"), constraint(B("1.1")))]),
            1,
        ),
        (
            BStr::new("multiple acme/package entries, first rule matches"),
            arr(vec![(
                B("acme/package"),
                PhpMixed::List(vec![constraint(B("1.0")), constraint(B("1.1"))]),
            )]),
            0,
        ),
        (
            BStr::new("multiple acme/package entries, second rule matches"),
            arr(vec![(
                B("acme/package"),
                PhpMixed::List(vec![constraint(B("1.1")), constraint(B("1.0"))]),
            )]),
            0,
        ),
        (
            BStr::new("multiple acme/package entries, no rule matches"),
            arr(vec![(
                B("acme/package"),
                PhpMixed::List(vec![constraint(B("1.1")), constraint(B("1.2"))]),
            )]),
            1,
        ),
    ]
}

#[test]
fn test_get_matching_entries_unfiltered_packages() {
    for (name, ignore_package_config, expected_count) in provide_ignored_packages() {
        let filter_list_auditor = FilterListAuditor::new();
        let package = package();
        let filter_list_map: IndexMap<
            BString,
            IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>,
        > = IndexMap::from([
            (
                BString::from("acme/package"),
                IndexMap::from([(
                    BString::from("list"),
                    vec![entry(
                        B("list"),
                        arr(vec![
                            (B("package"), s(B("acme/package"))),
                            (B("constraint"), s(B("*"))),
                        ]),
                    )],
                )]),
            ),
            (
                BString::from("acme/other"),
                IndexMap::from([(
                    BString::from("list"),
                    vec![entry(
                        B("list"),
                        arr(vec![
                            (B("package"), s(B("acme/other"))),
                            (B("constraint"), s(B("*"))),
                        ]),
                    )],
                )]),
            ),
        ]);

        let policy_config = policy_config(arr(vec![(
            B("list"),
            arr(vec![(B("ignore"), ignore_package_config)]),
        )]));

        let entries = filter_list_auditor.get_matching_block_entries(
            &package,
            &filter_list_map,
            &policy_config,
            list_policy_config::BLOCK_SCOPE_UPDATE,
        );
        assert_eq!(expected_count, entries.len(), "data set {name:?}");
    }
}

fn provide_ignore_source() -> Vec<(
    BString,
    &'static BStr,
    Option<&'static BStr>,
    Vec<PhpMixed>,
    usize,
)> {
    let mut cases = Vec::new();
    for operation in [BStr::new("block"), BStr::new("audit")] {
        cases.push((
            bformat!("{}: ignore matching source", operation),
            operation,
            Some(BStr::new("untrusted")),
            vec![s(B("untrusted"))],
            0,
        ));
        cases.push((
            bformat!("{}: do not ignore non-matching source", operation),
            operation,
            Some(BStr::new("trusted")),
            vec![s(B("untrusted"))],
            1,
        ));
        cases.push((
            bformat!("{}: do not ignore null source", operation),
            operation,
            None,
            vec![s(B("untrusted"))],
            1,
        ));
        cases.push((
            bformat!("{}: no ignore-source configured", operation),
            operation,
            Some(BStr::new("untrusted")),
            vec![],
            1,
        ));
    }

    cases
}

#[test]
fn test_get_matching_entries_ignore_source() {
    for (name, operation, entry_source, ignore_source, expected_count) in provide_ignore_source() {
        let filter_list_auditor = FilterListAuditor::new();
        let package = package();
        let filter_list_map: IndexMap<
            BString,
            IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>,
        > = IndexMap::from([(
            BString::from("acme/package"),
            IndexMap::from([(
                BString::from("malware"),
                vec![entry(
                    B("malware"),
                    arr(vec![
                        (B("package"), s(B("acme/package"))),
                        (B("constraint"), s(B("*"))),
                        (
                            B("source"),
                            match entry_source {
                                Some(source) => PhpMixed::string(source),
                                None => PhpMixed::Null,
                            },
                        ),
                    ]),
                )],
            )]),
        )]);

        let policy_config = policy_config(arr(vec![(
            B("malware"),
            arr(vec![(B("ignore-source"), PhpMixed::List(ignore_source))]),
        )]));

        let entries = if operation == "audit" {
            filter_list_auditor.get_matching_audit_entries(
                &package,
                &filter_list_map,
                &policy_config,
            )
        } else if operation == "block" {
            filter_list_auditor.get_matching_block_entries(
                &package,
                &filter_list_map,
                &policy_config,
                list_policy_config::BLOCK_SCOPE_UPDATE,
            )
        } else {
            unreachable!("the provider only yields block and audit")
        };

        assert_eq!(expected_count, entries.len(), "data set {name:?}");
    }
}

#[test]
fn test_get_matching_entries_keeps_non_ignored_sources_and_drops_ignored() {
    let filter_list_auditor = FilterListAuditor::new();
    let package = package();
    let filter_list_map: IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> =
        IndexMap::from([(
            BString::from("acme/package"),
            IndexMap::from([(
                BString::from("malware"),
                vec![
                    entry(
                        B("malware"),
                        arr(vec![
                            (B("package"), s(B("acme/package"))),
                            (B("constraint"), s(B("*"))),
                            (B("source"), s(B("untrusted"))),
                        ]),
                    ),
                    entry(
                        B("malware"),
                        arr(vec![
                            (B("package"), s(B("acme/package"))),
                            (B("constraint"), s(B("*"))),
                            (B("source"), s(B("trusted"))),
                        ]),
                    ),
                ],
            )]),
        )]);

    let policy_config = policy_config(arr(vec![(
        B("malware"),
        arr(vec![(
            B("ignore-source"),
            PhpMixed::List(vec![s(B("untrusted"))]),
        )]),
    )]));

    let entries = filter_list_auditor.get_matching_block_entries(
        &package,
        &filter_list_map,
        &policy_config,
        list_policy_config::BLOCK_SCOPE_UPDATE,
    );

    assert_eq!(1, entries.len());
    assert_eq!(Some(BString::from("trusted")), entries[0].source);
}

#[test]
fn test_get_matching_entries_ignores_unconfigured_lists() {
    let filter_list_auditor = FilterListAuditor::new();
    let package = package();
    let filter_list_map: IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> =
        IndexMap::from([(
            BString::from("acme/package"),
            IndexMap::from([(
                BString::from("unconfigured"),
                vec![entry(
                    B("unconfigured"),
                    arr(vec![
                        (B("package"), s(B("acme/package"))),
                        (B("constraint"), s(B("*"))),
                    ]),
                )],
            )]),
        )]);

    let policy_config = policy_config(arr(vec![(
        B("list"),
        arr(vec![(
            B("ignore"),
            PhpMixed::List(vec![s(B("acme/package"))]),
        )]),
    )]));

    let entries = filter_list_auditor.get_matching_block_entries(
        &package,
        &filter_list_map,
        &policy_config,
        list_policy_config::BLOCK_SCOPE_UPDATE,
    );
    assert!(entries.is_empty());
}

#[test]
fn test_get_matching_entries_drops_unconfigured_list_entries_for_non_ignored_package() {
    let filter_list_auditor = FilterListAuditor::new();
    let package = package();
    let filter_list_map: IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> =
        IndexMap::from([(
            BString::from("acme/package"),
            IndexMap::from([
                (
                    BString::from("configured"),
                    vec![entry(
                        B("configured"),
                        arr(vec![
                            (B("package"), s(B("acme/package"))),
                            (B("constraint"), s(B("*"))),
                        ]),
                    )],
                ),
                (
                    BString::from("unconfigured"),
                    vec![entry(
                        B("unconfigured"),
                        arr(vec![
                            (B("package"), s(B("acme/package"))),
                            (B("constraint"), s(B("*"))),
                        ]),
                    )],
                ),
            ]),
        )]);

    let policy_config = policy_config(arr(vec![(B("configured"), PhpMixed::Bool(true))]));

    let entries = filter_list_auditor.get_matching_block_entries(
        &package,
        &filter_list_map,
        &policy_config,
        list_policy_config::BLOCK_SCOPE_UPDATE,
    );

    assert_eq!(1, entries.len());
    assert_eq!("configured", entries[0].list_name);
}
