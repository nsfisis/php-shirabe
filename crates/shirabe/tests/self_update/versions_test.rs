//! ref: composer/tests/Composer/Test/SelfUpdate/VersionsTest.php sha1:abd04be788b71b1c887345ffcb39526e1a6b8341

use crate::http_downloader_mock::{HttpDownloaderMockGuard, expect_full, get_http_downloader_mock};
use bstr::{B, BStr, BString};
use indexmap::IndexMap;
use shirabe::config::Config;
use shirabe::self_update::{MaintenanceWarning, Versions};
use shirabe::util::HttpDownloaderMockHandler;
use shirabe_php_shim::{PhpMixed, UnexpectedValueException, bformat, date_create, json_encode};

#[test]
fn test_get_maintenance_warning() {
    // fixed "now" so the 6 month critical-security threshold is deterministic; +6 months is 2026-12-04
    let now = date_create("2026-06-04 00:00:00").unwrap();

    for (name, entry, expected) in provide_maintenance_warnings() {
        assert_eq!(
            expected,
            Versions::get_maintenance_warning(&entry, now),
            "{name:?}"
        );
    }
}

fn provide_maintenance_warnings() -> Vec<(
    &'static BStr,
    IndexMap<BString, PhpMixed>,
    Option<MaintenanceWarning>,
)> {
    vec![
        (
            BStr::new("eol always warns regardless of date"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("1.10.28")),
                (BStr::new("maintenance"), PhpMixed::string("eol")),
                (
                    BStr::new("maintenance-until"),
                    PhpMixed::string("2026-06-30"),
                ),
                (BStr::new("lts"), PhpMixed::Bool(false)),
            ]),
            Some(warning(
                BStr::new("eol"),
                BStr::new("1.10.28"),
                Some(BStr::new("2026-06-30")),
                false,
            )),
        ),
        (
            BStr::new("eol with null until still warns"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("1.10.28")),
                (BStr::new("maintenance"), PhpMixed::string("eol")),
                (BStr::new("maintenance-until"), PhpMixed::Null),
                (BStr::new("lts"), PhpMixed::Bool(false)),
            ]),
            Some(warning(BStr::new("eol"), BStr::new("1.10.28"), None, false)),
        ),
        (
            BStr::new("critical-security within 6 months warns"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.2.28")),
                (
                    BStr::new("maintenance"),
                    PhpMixed::string("critical-security"),
                ),
                (
                    BStr::new("maintenance-until"),
                    PhpMixed::string("2026-09-30"),
                ),
                (BStr::new("lts"), PhpMixed::Bool(true)),
            ]),
            Some(warning(
                BStr::new("critical-security"),
                BStr::new("2.2.28"),
                Some(BStr::new("2026-09-30")),
                true,
            )),
        ),
        (
            BStr::new("critical-security exactly 6 months away warns (inclusive)"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.2.28")),
                (
                    BStr::new("maintenance"),
                    PhpMixed::string("critical-security"),
                ),
                (
                    BStr::new("maintenance-until"),
                    PhpMixed::string("2026-12-04"),
                ),
                (BStr::new("lts"), PhpMixed::Bool(true)),
            ]),
            Some(warning(
                BStr::new("critical-security"),
                BStr::new("2.2.28"),
                Some(BStr::new("2026-12-04")),
                true,
            )),
        ),
        (
            BStr::new("critical-security just over 6 months away stays quiet"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.2.28")),
                (
                    BStr::new("maintenance"),
                    PhpMixed::string("critical-security"),
                ),
                (
                    BStr::new("maintenance-until"),
                    PhpMixed::string("2026-12-05"),
                ),
                (BStr::new("lts"), PhpMixed::Bool(true)),
            ]),
            None,
        ),
        (
            BStr::new("critical-security far in the future stays quiet"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.2.28")),
                (
                    BStr::new("maintenance"),
                    PhpMixed::string("critical-security"),
                ),
                (
                    BStr::new("maintenance-until"),
                    PhpMixed::string("2027-12-31"),
                ),
                (BStr::new("lts"), PhpMixed::Bool(true)),
            ]),
            None,
        ),
        (
            BStr::new("critical-security with null until stays quiet"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.2.28")),
                (
                    BStr::new("maintenance"),
                    PhpMixed::string("critical-security"),
                ),
                (BStr::new("maintenance-until"), PhpMixed::Null),
                (BStr::new("lts"), PhpMixed::Bool(true)),
            ]),
            None,
        ),
        (
            BStr::new("critical-security with malformed until stays quiet"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.2.28")),
                (
                    BStr::new("maintenance"),
                    PhpMixed::string("critical-security"),
                ),
                (BStr::new("maintenance-until"), PhpMixed::string("soon")),
                (BStr::new("lts"), PhpMixed::Bool(true)),
            ]),
            None,
        ),
        (
            BStr::new("security tier does not warn"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.6.0")),
                (BStr::new("maintenance"), PhpMixed::string("security")),
                (
                    BStr::new("maintenance-until"),
                    PhpMixed::string("2026-07-01"),
                ),
                (BStr::new("lts"), PhpMixed::Bool(false)),
            ]),
            None,
        ),
        (
            BStr::new("active bugfix release does not warn"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.10.0")),
                (BStr::new("maintenance"), PhpMixed::string("bugfix")),
                (BStr::new("maintenance-until"), PhpMixed::Null),
                (BStr::new("lts"), PhpMixed::Bool(false)),
            ]),
            None,
        ),
        (
            BStr::new("missing maintenance field does not warn"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("2.9.9")),
                (BStr::new("min-php"), PhpMixed::Int(70205)),
            ]),
            None,
        ),
        (
            BStr::new("unknown future maintenance value does not warn"),
            entry_of(vec![
                (BStr::new("version"), PhpMixed::string("3.0.0")),
                (BStr::new("maintenance"), PhpMixed::string("something-new")),
                (
                    BStr::new("maintenance-until"),
                    PhpMixed::string("2026-07-01"),
                ),
            ]),
            None,
        ),
    ]
}

fn entry_of(entries: Vec<(&BStr, PhpMixed)>) -> IndexMap<BString, PhpMixed> {
    entries
        .into_iter()
        .map(|(key, value)| (BString::from(key), value))
        .collect()
}

fn warning(
    r#type: &'static BStr,
    version: &BStr,
    until: Option<&BStr>,
    lts: bool,
) -> MaintenanceWarning {
    MaintenanceWarning {
        r#type,
        version: version.into(),
        until: until.map(BString::from),
        lts,
    }
}

#[test]
fn test_get_latest_skips_versions_requiring_newer_php() {
    shirabe::php_worker::install();
    let (mut versions, _guard) = versions(vec![
        entry("2.10.0", php_version_id() + 10000, false, "bugfix", None),
        entry(
            "2.2.28",
            php_version_id() - 10000,
            true,
            "critical-security",
            Some(BStr::new("2026-12-31")),
        ),
    ]);

    // 2.10.0 needs a newer PHP than the runtime, so the installable LTS fallback is returned instead
    assert_eq!(
        PhpMixed::string("2.2.28"),
        versions
            .get_latest(Some(BStr::new("stable")))
            .unwrap()
            .unwrap()[B("version")]
    );
}

#[test]
fn test_get_latest_throws_when_nothing_is_installable() {
    shirabe::php_worker::install();
    let (mut versions, _guard) = versions(vec![entry(
        "2.10.0",
        php_version_id() + 10000,
        false,
        "bugfix",
        None,
    )]);

    let _: UnexpectedValueException = versions
        .get_latest(Some(BStr::new("stable")))
        .unwrap()
        .unwrap_err();
}

#[test]
fn test_get_newer_php_blocked_version_returns_the_blocked_head() {
    shirabe::php_worker::install();
    let (mut versions, _guard) = versions(vec![
        entry("2.10.0", php_version_id() + 10000, false, "bugfix", None),
        entry(
            "2.2.28",
            php_version_id() - 10000,
            true,
            "critical-security",
            Some(BStr::new("2026-12-31")),
        ),
    ]);

    let blocked = versions
        .get_newer_php_blocked_version(Some(BStr::new("stable")))
        .unwrap()
        .unwrap();
    assert_eq!(PhpMixed::string("2.10.0"), blocked[B("version")]);
}

#[test]
fn test_get_newer_php_blocked_version_returns_null_when_head_is_installable() {
    shirabe::php_worker::install();
    let (mut versions, _guard) = versions(vec![
        entry("2.10.0", php_version_id() - 10000, false, "bugfix", None),
        entry(
            "2.2.28",
            php_version_id() - 10000,
            true,
            "critical-security",
            Some(BStr::new("2026-12-31")),
        ),
    ]);

    assert!(
        versions
            .get_newer_php_blocked_version(Some(BStr::new("stable")))
            .unwrap()
            .is_none()
    );
}

fn php_version_id() -> i64 {
    shirabe_php_rpc::get_php_version().unwrap().version_id
}

/// ref: VersionsTest::versions, given the entries of the `stable` channel.
fn versions(stable: Vec<PhpMixed>) -> (Versions, HttpDownloaderMockGuard) {
    let data = PhpMixed::Array(IndexMap::from([(
        BString::from("stable"),
        PhpMixed::List(stable),
    )]));
    let (http_downloader, guard) = get_http_downloader_mock(
        vec![expect_full(
            "https://getcomposer.org/versions",
            None,
            200,
            json_encode(&data).unwrap(),
            vec![BString::default()],
        )],
        false,
        HttpDownloaderMockHandler::default(),
    );

    (
        Versions::new(std::rc::Rc::new(Config::new(false, None)), http_downloader),
        guard,
    )
}

fn entry(
    version: impl AsRef<[u8]>,
    min_php: i64,
    lts: bool,
    maintenance: impl AsRef<[u8]>,
    until: Option<&BStr>,
) -> PhpMixed {
    let version = BStr::new(version.as_ref());
    PhpMixed::Array(entry_of(vec![
        (
            BStr::new("path"),
            PhpMixed::string(bformat!("/download/{version}/composer.phar")),
        ),
        (BStr::new("version"), PhpMixed::string(version)),
        (BStr::new("min-php"), PhpMixed::Int(min_php)),
        (BStr::new("lts"), PhpMixed::Bool(lts)),
        (
            BStr::new("maintenance"),
            PhpMixed::string(maintenance.as_ref()),
        ),
        (
            BStr::new("maintenance-until"),
            until.map_or(PhpMixed::Null, PhpMixed::string),
        ),
    ]))
}
