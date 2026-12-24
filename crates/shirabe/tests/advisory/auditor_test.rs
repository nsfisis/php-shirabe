//! ref: composer/tests/Composer/Test/Advisory/AuditorTest.php sha1:85789d8dafd8767801039b7ea81b32bf32d21389

use crate::io_mock::{Expectation, get_io_mock};
use crate::test_case::{get_complete_package, get_package};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe::advisory::{
    AnySecurityAdvisory, Auditor, CooldownAuditor, PartialSecurityAdvisory, SecurityAdvisory,
};
use shirabe::downloader::TransportException;
use shirabe::io::{BufferIO, IOInterface, io_interface};
use shirabe::package::{
    BasePackageHandle, CompleteAliasPackageHandle, CompletePackageHandle, PackageHandle,
    PackageInterfaceHandle,
};
use shirabe::policy::{
    AbandonedPolicyConfig, AdvisoriesPolicyConfig, CooldownPolicyConfig, CustomListPolicyConfig,
    IgnoreIdRule, IgnorePackageRule, IgnoreSeverityRule, IgnoreUnreachable, MalwarePolicyConfig,
    PolicyConfig, list_policy_config,
};
use shirabe::repository::{
    AdvisoryProviderInterface, FindPackageConstraint, LoadPackagesResult, PackageRepository,
    ProviderInfo, RepositoryInterface, RepositoryInterfaceHandle, RepositorySet, SearchResult,
    SecurityAdvisoryResult,
};
use shirabe_php_shim::{
    PhpMixed, ToPhpString, date_create, error_message, impl_php_class, json_decode_assoc,
    str_replace, trim,
};
use shirabe_semver::VersionParser;
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint, SimpleConstraint};
use shirabe_symfony_console::output::output_interface;

fn constraint(operator: &BStr, version: &BStr) -> shirabe_semver::constraint::AnyConstraint {
    SimpleConstraint::new(operator, version.to_php_string(), None).into()
}

fn full_advisory() -> std::rc::Rc<AnySecurityAdvisory> {
    let mut source: IndexMap<BString, BString> = IndexMap::new();
    source.insert(BString::from("name"), BString::from("foo"));
    source.insert(BString::from("remoteId"), BString::from("remoteID"));
    std::rc::Rc::new(AnySecurityAdvisory::Full(SecurityAdvisory::new(
        BString::from("foo/bar"),
        BString::from("123"),
        constraint(BStr::new("="), BStr::new("1.0.0.0")),
        BString::from("test"),
        vec![source.into_iter().collect::<indexmap::IndexMap<_, _>>()],
        chrono::Utc::now(),
        None,
        None,
        None,
    )))
}

fn full_advisory_with_id(advisory_id: &BStr) -> std::rc::Rc<AnySecurityAdvisory> {
    let mut source: IndexMap<BString, BString> = IndexMap::new();
    source.insert(BString::from("name"), BString::from("foo"));
    source.insert(BString::from("remoteId"), BString::from("remoteID"));
    std::rc::Rc::new(AnySecurityAdvisory::Full(SecurityAdvisory::new(
        BString::from("foo/bar"),
        advisory_id.to_php_string(),
        constraint(BStr::new("="), BStr::new("1.0.0.0")),
        BString::from("test"),
        vec![source.into_iter().collect::<indexmap::IndexMap<_, _>>()],
        chrono::Utc::now(),
        None,
        None,
        None,
    )))
}

fn partial_advisory(advisory_id: &BStr) -> std::rc::Rc<AnySecurityAdvisory> {
    std::rc::Rc::new(AnySecurityAdvisory::Partial(PartialSecurityAdvisory::new(
        BString::from("foo/bar"),
        advisory_id.to_php_string(),
        constraint(BStr::new("="), BStr::new("1.0.0.0")),
    )))
}

fn ignore_list(pairs: Vec<(&BStr, Option<&BStr>)>) -> IndexMap<BString, Option<BString>> {
    pairs
        .into_iter()
        .map(|(k, v)| (BString::from(k), v.map(BString::from)))
        .collect()
}

/// Behavior of the mocked repository's advisory provider. Replaces PHP's
/// `getMockBuilder(ComposerRepository::class)` partial mock; the real `RepositorySet` still drives
/// `getMatchingSecurityAdvisories`, only the per-repo advisory lookup is stubbed.
#[derive(Debug)]
enum AdvisorySource {
    /// Mirrors `AuditorTest::getMockAdvisories()` filtered by the package constraint map.
    Table,
    /// Returns a fixed advisory map regardless of the request (reachable repo).
    Fixed(IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>),
    /// Throws a `TransportException`, simulating an unreachable repository.
    Unreachable(BString),
}

#[derive(Debug)]
struct MockAdvisoryRepository {
    source: AdvisorySource,
}

impl AdvisoryProviderInterface for MockAdvisoryRepository {
    fn has_security_advisories(&self) -> anyhow::Result<bool> {
        Ok(true)
    }

    fn get_security_advisories(
        &self,
        package_constraint_map: IndexMap<BString, AnyConstraint>,
        _allow_partial_advisories: bool,
    ) -> anyhow::Result<SecurityAdvisoryResult> {
        match &self.source {
            AdvisorySource::Unreachable(message) => {
                Err(TransportException::new(message.clone(), 404).into())
            }
            AdvisorySource::Fixed(advisories) => Ok(SecurityAdvisoryResult {
                names_found: package_constraint_map.keys().cloned().collect(),
                advisories: advisories.clone(),
            }),
            AdvisorySource::Table => {
                let mut advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
                    IndexMap::new();
                for (package, list) in mock_advisories() {
                    let Some(constraint) = package_constraint_map.get(bstr::B(&package)) else {
                        continue;
                    };
                    let filtered: Vec<std::rc::Rc<AnySecurityAdvisory>> = list
                        .into_iter()
                        .filter(|advisory| advisory.affected_versions().matches(constraint))
                        .collect();
                    if !filtered.is_empty() {
                        advisories.insert(package, filtered);
                    }
                }
                Ok(SecurityAdvisoryResult {
                    names_found: package_constraint_map.keys().cloned().collect(),
                    advisories,
                })
            }
        }
    }
}

// PHP mocks ComposerRepository.
impl_php_class!(
    MockAdvisoryRepository,
    r"Composer\Repository\ComposerRepository"
);

impl RepositoryInterface for MockAdvisoryRepository {
    fn count(&self) -> anyhow::Result<usize> {
        unimplemented!("not used by Auditor")
    }
    fn has_package(&self, _package: PackageInterfaceHandle) -> anyhow::Result<bool> {
        unimplemented!("not used by Auditor")
    }
    fn find_package(
        &self,
        _name: &BStr,
        _constraint: FindPackageConstraint,
    ) -> anyhow::Result<Option<BasePackageHandle>> {
        unimplemented!("not used by Auditor")
    }
    fn find_packages(
        &self,
        _name: &BStr,
        _constraint: Option<FindPackageConstraint>,
    ) -> anyhow::Result<Vec<BasePackageHandle>> {
        unimplemented!("not used by Auditor")
    }
    fn get_packages(&self) -> anyhow::Result<Vec<BasePackageHandle>> {
        unimplemented!("not used by Auditor")
    }
    fn load_packages(
        &self,
        _package_name_map: IndexMap<BString, Option<AnyConstraint>>,
        _acceptable_stabilities: IndexMap<BString, i64>,
        _stability_flags: IndexMap<BString, i64>,
        _already_loaded: IndexMap<BString, IndexMap<BString, PackageInterfaceHandle>>,
    ) -> anyhow::Result<LoadPackagesResult> {
        unimplemented!("not used by Auditor")
    }
    fn search(
        &self,
        _query: BString,
        _mode: i64,
        _type: Option<BString>,
    ) -> anyhow::Result<Vec<SearchResult>> {
        unimplemented!("not used by Auditor")
    }
    fn get_providers(
        &self,
        _package_name: BString,
    ) -> anyhow::Result<IndexMap<BString, ProviderInfo>> {
        unimplemented!("not used by Auditor")
    }
    fn get_repo_name(&self) -> anyhow::Result<BString> {
        Ok("mock advisory repo".into())
    }
    fn as_advisory_provider(&self) -> Option<&dyn AdvisoryProviderInterface> {
        Some(self)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// ref: AuditorTest::getMockAdvisories. All entries carry full data so they load as
/// `SecurityAdvisory` (never partial) regardless of `allowPartialAdvisories`.
fn mock_advisories() -> IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> {
    let mut advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> = IndexMap::new();
    advisories.insert(
        BString::from("vendor1/package1"),
        vec![
            mock_advisory(
                BStr::new("vendor1/package1"),
                BStr::new("ID1"),
                BStr::new("advisory1"),
                BStr::new("https://advisory.example.com/advisory1"),
                BStr::new("CVE1"),
                BStr::new(">=3,<3.4.3|>=1,<2.5.6"),
                BStr::new("source1"),
                BStr::new("RemoteID1"),
                BStr::new("2022-05-25 13:21:00"),
                BStr::new("medium"),
            ),
            mock_advisory(
                BStr::new("vendor1/package1"),
                BStr::new("ID4"),
                BStr::new("advisory4"),
                BStr::new("https://advisory.example.com/advisory4"),
                BStr::new("CVE3"),
                BStr::new(">=8,<8.2.2|>=1,<2.5.6"),
                BStr::new("source2"),
                BStr::new("RemoteID4"),
                BStr::new("2022-05-25 13:21:00"),
                BStr::new("high"),
            ),
            mock_advisory(
                BStr::new("vendor1/package1"),
                BStr::new("ID5"),
                BStr::new("advisory5"),
                BStr::new("https://advisory.example.com/advisory5"),
                BStr::new(""),
                BStr::new(">=8,<8.2.2|>=1,<2.5.6"),
                BStr::new("source1"),
                BStr::new("RemoteID3"),
                BStr::new("2022-05-25 13:21:00"),
                BStr::new("medium"),
            ),
        ],
    );
    advisories.insert(
        BString::from("vendor1/package2"),
        vec![mock_advisory(
            BStr::new("vendor1/package2"),
            BStr::new("ID2"),
            BStr::new("advisory2"),
            BStr::new("https://advisory.example.com/advisory2"),
            BStr::new(""),
            BStr::new(">=3,<3.4.3|>=1,<2.5.6"),
            BStr::new("source1"),
            BStr::new("RemoteID2"),
            BStr::new("2022-05-25 13:21:00"),
            BStr::new("medium"),
        )],
    );
    advisories.insert(
        BString::from("vendorx/packagex"),
        vec![mock_advisory(
            BStr::new("vendorx/packagex"),
            BStr::new("IDx"),
            BStr::new("advisory17"),
            BStr::new("https://advisory.example.com/advisory17"),
            BStr::new("CVE5"),
            BStr::new(">=3,<3.4.3|>=1,<2.5.6"),
            BStr::new("source2"),
            BStr::new("RemoteIDx"),
            BStr::new("2015-05-25 13:21:00"),
            BStr::new("medium"),
        )],
    );
    advisories.insert(
        BString::from("vendor2/package1"),
        vec![
            mock_advisory(
                BStr::new("vendor2/package1"),
                BStr::new("ID3"),
                BStr::new("advisory3"),
                BStr::new("https://advisory.example.com/advisory3"),
                BStr::new("CVE2"),
                BStr::new(">=3,<3.4.3|>=1,<2.5.6"),
                BStr::new("source2"),
                BStr::new("RemoteID1"),
                BStr::new("2022-05-25 13:21:00"),
                BStr::new("medium"),
            ),
            mock_advisory(
                BStr::new("vendor2/package1"),
                BStr::new("ID6"),
                BStr::new("advisory6"),
                BStr::new("https://advisory.example.com/advisory6"),
                BStr::new("CVE4"),
                BStr::new(">=3,<3.4.3|>=1,<2.5.6"),
                BStr::new("source2"),
                BStr::new("RemoteID3"),
                BStr::new("2015-05-25 13:21:00"),
                BStr::new("medium"),
            ),
        ],
    );
    advisories.insert(
        BString::from("vendory/packagey"),
        vec![mock_advisory(
            BStr::new("vendory/packagey"),
            BStr::new("IDy"),
            BStr::new("advisory7"),
            BStr::new("https://advisory.example.com/advisory7"),
            BStr::new("CVE5"),
            BStr::new(">=3,<3.4.3|>=1,<2.5.6"),
            BStr::new("source2"),
            BStr::new("RemoteID4"),
            BStr::new("2015-05-25 13:21:00"),
            BStr::new("medium"),
        )],
    );
    advisories.insert(
        BString::from("vendor3/package1"),
        vec![mock_advisory(
            BStr::new("vendor3/package1"),
            BStr::new("ID7"),
            BStr::new("advisory7"),
            BStr::new("https://advisory.example.com/advisory7"),
            BStr::new("CVE5"),
            BStr::new(">=3,<3.4.3|>=1,<2.5.6"),
            BStr::new("source2"),
            BStr::new("RemoteID4"),
            BStr::new("2015-05-25 13:21:00"),
            BStr::new("medium"),
        )],
    );
    advisories
}

#[allow(
    clippy::too_many_arguments,
    reason = "mirrors the PHP advisory data shape"
)]
fn mock_advisory(
    package_name: &BStr,
    advisory_id: &BStr,
    title: &BStr,
    link: &BStr,
    cve: &BStr,
    affected_versions: &BStr,
    source_name: &BStr,
    remote_id: &BStr,
    reported_at: &BStr,
    severity: &BStr,
) -> std::rc::Rc<AnySecurityAdvisory> {
    let mut source: IndexMap<BString, BString> = IndexMap::new();
    source.insert(BString::from("name"), source_name.to_php_string());
    source.insert(BString::from("remoteId"), remote_id.to_php_string());
    std::rc::Rc::new(AnySecurityAdvisory::Full(SecurityAdvisory::new(
        package_name.to_php_string(),
        advisory_id.to_php_string(),
        VersionParser.parse_constraints(affected_versions).unwrap(),
        title.to_php_string(),
        vec![source.into_iter().collect::<indexmap::IndexMap<_, _>>()],
        date_create::<chrono::Utc>(reported_at).unwrap(),
        Some(cve.to_php_string()),
        Some(link.to_php_string()),
        Some(severity.to_php_string()),
    )))
}

/// ref: AuditorTest::getRepoSet. Real `RepositorySet` holding a single repository whose advisory
/// provider serves `getMockAdvisories()`.
fn get_repo_set() -> RepositorySet {
    let mut repo_set = RepositorySet::new(
        "stable",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    repo_set
        .add_repository(RepositoryInterfaceHandle::new(MockAdvisoryRepository {
            source: AdvisorySource::Table,
        }))
        .unwrap();
    repo_set
}

/// ref: AuditorTest::testAudit (auditProvider).
#[test]
fn test_audit() {
    #[derive(Clone)]
    struct Case {
        packages: Vec<PackageInterfaceHandle>,
        warning_only: bool,
        advisories: &'static BStr,
        abandoned: &'static BStr,
        format: &'static BStr,
        ignore_abandoned: IndexMap<BString, Option<BString>>,
        expected: i64,
        output: &'static BStr,
    }

    let abandoned_with_replacement = || {
        let p = get_complete_package("vendor/abandoned", "1.0.0");
        p.set_abandoned(PhpMixed::string(BString::from("foo/bar")));
        let handle: PackageInterfaceHandle = p.into();
        handle
    };
    let abandoned_no_replacement = || {
        let p = get_complete_package("vendor/abandoned2", "1.0.0");
        p.set_abandoned(PhpMixed::Bool(true));
        let handle: PackageInterfaceHandle = p.into();
        handle
    };

    let cases: Vec<Case> = vec![
        Case {
            packages: vec![
                get_package("vendor1/package2", "9.0.0"),
                get_package("vendor1/package1", "9.0.0"),
                get_package("vendor3/package1", "9.0.0"),
            ],
            warning_only: true,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new("No security vulnerability advisories found."),
        },
        Case {
            packages: vec![
                get_package("vendor1/package2", "9.0.0"),
                get_package("vendor1/package1", "8.2.1"),
                get_package("vendor3/package1", "9.0.0"),
            ],
            warning_only: true,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_FAILED,
            output:
                BStr::new("<warning>Found 2 security vulnerability advisories affecting 1 package:</warning>
Package: vendor1/package1
Severity: high
Advisory ID: ID4
CVE: CVE3
Title: advisory4
URL: https://advisory.example.com/advisory4
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00
--------
Package: vendor1/package1
Severity: medium
Advisory ID: ID5
CVE: \nTitle: advisory5
URL: https://advisory.example.com/advisory5
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00"),
        },
        Case {
            packages: vec![get_package("vendor1/package1", "8.2.1")],
            warning_only: true,
            advisories: list_policy_config::AUDIT_REPORT,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new("<warning>Found 2 security vulnerability advisories affecting 1 package:</warning>
Package: vendor1/package1
Severity: high
Advisory ID: ID4
CVE: CVE3
Title: advisory4
URL: https://advisory.example.com/advisory4
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00
--------
Package: vendor1/package1
Severity: medium
Advisory ID: ID5
CVE: \nTitle: advisory5
URL: https://advisory.example.com/advisory5
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00"),
        },
        Case {
            packages: vec![get_package("vendor1/package1", "8.2.1")],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_FAILED,
            output: BStr::new("Found 2 security vulnerability advisories affecting 1 package:
Package: vendor1/package1
Severity: high
Advisory ID: ID4
CVE: CVE3
Title: advisory4
URL: https://advisory.example.com/advisory4
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00
--------
Package: vendor1/package1
Severity: medium
Advisory ID: ID5
CVE: \nTitle: advisory5
URL: https://advisory.example.com/advisory5
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00"),
        },
        Case {
            packages: vec![get_package("vendor1/package1", "8.2.1")],
            warning_only: false,
            advisories: list_policy_config::AUDIT_REPORT,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new("<warning>Found 2 security vulnerability advisories affecting 1 package:</warning>
Package: vendor1/package1
Severity: high
Advisory ID: ID4
CVE: CVE3
Title: advisory4
URL: https://advisory.example.com/advisory4
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00
--------
Package: vendor1/package1
Severity: medium
Advisory ID: ID5
CVE: \nTitle: advisory5
URL: https://advisory.example.com/advisory5
Affected versions: >=8,<8.2.2|>=1,<2.5.6
Reported at: 2022-05-25T13:21:00+00:00"),
        },
        Case {
            packages: vec![get_package("vendor1/package1", "8.2.1")],
            warning_only: false,
            advisories: list_policy_config::AUDIT_IGNORE,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new(""),
        },
        Case {
            packages: vec![get_package("vendor1/package1", "8.2.1")],
            warning_only: false,
            advisories: list_policy_config::AUDIT_IGNORE,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_JSON,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new("{
    \"abandoned\": [],
    \"filter\": [],
    \"cooldown\": []
}"),
        },
        Case {
            packages: vec![get_package("vendor1/package1", "8.2.1")],
            warning_only: false,
            advisories: list_policy_config::AUDIT_IGNORE,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_SUMMARY,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new(""),
        },
        Case {
            packages: vec![abandoned_with_replacement(), abandoned_no_replacement()],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_IGNORE,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new("No security vulnerability advisories found."),
        },
        Case {
            packages: vec![abandoned_with_replacement(), abandoned_no_replacement()],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_FAIL,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: ignore_list(vec![(BStr::new("vendor/*"), None)]),
            expected: Auditor::STATUS_OK,
            output: BStr::new("No security vulnerability advisories found."),
        },
        Case {
            packages: vec![abandoned_with_replacement(), abandoned_no_replacement()],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_FAIL,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: ignore_list(vec![
                (BStr::new("vendor/abandoned"), None),
                (BStr::new("vendor/abandoned2"), None),
            ]),
            expected: Auditor::STATUS_OK,
            output: BStr::new("No security vulnerability advisories found."),
        },
        Case {
            packages: vec![abandoned_with_replacement(), abandoned_no_replacement()],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_FAIL,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: ignore_list(vec![(BStr::new("acme/test"), Some(BStr::new("ignoring because yolo")))]),
            expected: Auditor::STATUS_FAILED,
            output: BStr::new("No security vulnerability advisories found.
Found 2 abandoned packages:
vendor/abandoned is abandoned. Use foo/bar instead.
vendor/abandoned2 is abandoned. No replacement was suggested."),
        },
        Case {
            packages: vec![abandoned_with_replacement(), abandoned_no_replacement()],
            warning_only: true,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_REPORT,
            format: Auditor::FORMAT_PLAIN,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_OK,
            output: BStr::new("No security vulnerability advisories found.
Found 2 abandoned packages:
vendor/abandoned is abandoned. Use foo/bar instead.
vendor/abandoned2 is abandoned. No replacement was suggested."),
        },
        Case {
            packages: vec![abandoned_with_replacement(), abandoned_no_replacement()],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_FAIL,
            format: Auditor::FORMAT_TABLE,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_FAILED,
            output: BStr::new("No security vulnerability advisories found.
Found 2 abandoned packages:
+-------------------+----------------------------------------------------------------------------------+
| Abandoned Package | Suggested Replacement                                                            |
+-------------------+----------------------------------------------------------------------------------+
| vendor/abandoned  | foo/bar                                                                          |
| vendor/abandoned2 | none                                                                             |
+-------------------+----------------------------------------------------------------------------------+"),
        },
        Case {
            packages: vec![
                get_package("vendor1/package1", "8.2.1"),
                abandoned_with_replacement(),
                abandoned_no_replacement(),
            ],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_FAIL,
            format: Auditor::FORMAT_TABLE,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_FAILED,
            output: BStr::new("Found 2 security vulnerability advisories affecting 1 package:
+-------------------+----------------------------------------------------------------------------------+
| Package           | vendor1/package1                                                                 |
| Severity          | high                                                                             |
| Advisory ID       | ID4                                                                              |
| CVE               | CVE3                                                                             |
| Title             | advisory4                                                                        |
| URL               | https://advisory.example.com/advisory4                                           |
| Affected versions | >=8,<8.2.2|>=1,<2.5.6                                                            |
| Reported at       | 2022-05-25T13:21:00+00:00                                                        |
+-------------------+----------------------------------------------------------------------------------+
+-------------------+----------------------------------------------------------------------------------+
| Package           | vendor1/package1                                                                 |
| Severity          | medium                                                                           |
| Advisory ID       | ID5                                                                              |
| CVE               |                                                                                  |
| Title             | advisory5                                                                        |
| URL               | https://advisory.example.com/advisory5                                           |
| Affected versions | >=8,<8.2.2|>=1,<2.5.6                                                            |
| Reported at       | 2022-05-25T13:21:00+00:00                                                        |
+-------------------+----------------------------------------------------------------------------------+
Found 2 abandoned packages:
+-------------------+----------------------------------------------------------------------------------+
| Abandoned Package | Suggested Replacement                                                            |
+-------------------+----------------------------------------------------------------------------------+
| vendor/abandoned  | foo/bar                                                                          |
| vendor/abandoned2 | none                                                                             |
+-------------------+----------------------------------------------------------------------------------+"),
        },
        Case {
            packages: vec![abandoned_with_replacement(), abandoned_no_replacement()],
            warning_only: false,
            advisories: list_policy_config::AUDIT_FAIL,
            abandoned: list_policy_config::AUDIT_FAIL,
            format: Auditor::FORMAT_JSON,
            ignore_abandoned: IndexMap::new(),
            expected: Auditor::STATUS_FAILED,
            output: BStr::new("{
    \"advisories\": [],
    \"abandoned\": {
        \"vendor/abandoned\": \"foo/bar\",
        \"vendor/abandoned2\": null
    },
    \"filter\": [],
    \"cooldown\": []
}"),
        },
    ];

    for case in cases {
        let repo_set = get_repo_set();
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
            BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
        );
        let policy_config = create_policy_config(
            case.abandoned,
            false,
            None,
            BStr::new("test-list"),
            IndexMap::new(),
            vec![],
            case.ignore_abandoned.clone(),
            case.advisories,
        );
        let auditor = Auditor::new(None);
        let result = auditor
            .audit(
                &io,
                &repo_set,
                &policy_config,
                case.packages.clone(),
                bstr::BStr::new(case.format),
                case.warning_only,
                None,
            )
            .unwrap();
        assert_eq!(case.expected, result);
        assert_eq!(
            case.output,
            trim(str_replace(
                "\r",
                "",
                io.as_any().downcast_ref::<BufferIO>().unwrap().get_output()
            ))
        );
    }
}

/// ref: AuditorTest::testAuditWithIgnore (ignoredIdsProvider).
#[test]
fn test_audit_with_ignore() {
    struct Case {
        packages: Vec<PackageInterfaceHandle>,
        ignored_ids: IndexMap<BString, Option<BString>>,
        exit_code: i64,
        expected_output: Vec<Expectation>,
    }

    let cases: Vec<Case> = vec![
        Case {
            packages: vec![get_package("vendor1/package1", "3.0.0.0")],
            ignored_ids: ignore_list(vec![(BStr::new("CVE1"), None)]),
            exit_code: 0,
            expected_output: vec![
                Expectation::text(
                    "Found 1 ignored security vulnerability advisory affecting 1 package:",
                ),
                Expectation::text("Package: vendor1/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID1"),
                Expectation::text("CVE: CVE1"),
                Expectation::text("Title: advisory1"),
                Expectation::text("URL: https://advisory.example.com/advisory1"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2022-05-25T13:21:00+00:00"),
            ],
        },
        Case {
            packages: vec![get_package("vendor1/package1", "3.0.0.0")],
            ignored_ids: ignore_list(vec![(BStr::new("CVE1"), Some(BStr::new("A good reason")))]),
            exit_code: 0,
            expected_output: vec![
                Expectation::text(
                    "Found 1 ignored security vulnerability advisory affecting 1 package:",
                ),
                Expectation::text("Package: vendor1/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID1"),
                Expectation::text("CVE: CVE1"),
                Expectation::text("Title: advisory1"),
                Expectation::text("URL: https://advisory.example.com/advisory1"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2022-05-25T13:21:00+00:00"),
                Expectation::text("Ignore reason: A good reason"),
            ],
        },
        Case {
            packages: vec![get_package("vendor1/package2", "3.0.0.0")],
            ignored_ids: ignore_list(vec![(BStr::new("ID2"), None)]),
            exit_code: 0,
            expected_output: vec![
                Expectation::text(
                    "Found 1 ignored security vulnerability advisory affecting 1 package:",
                ),
                Expectation::text("Package: vendor1/package2"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID2"),
                Expectation::text("CVE: "),
                Expectation::text("Title: advisory2"),
                Expectation::text("URL: https://advisory.example.com/advisory2"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2022-05-25T13:21:00+00:00"),
            ],
        },
        Case {
            packages: vec![get_package("vendorx/packagex", "3.0.0.0")],
            ignored_ids: ignore_list(vec![(BStr::new("RemoteIDx"), None)]),
            exit_code: 0,
            expected_output: vec![
                Expectation::text(
                    "Found 1 ignored security vulnerability advisory affecting 1 package:",
                ),
                Expectation::text("Package: vendorx/packagex"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: IDx"),
                Expectation::text("CVE: CVE5"),
                Expectation::text("Title: advisory17"),
                Expectation::text("URL: https://advisory.example.com/advisory17"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2015-05-25T13:21:00+00:00"),
            ],
        },
        Case {
            packages: vec![get_package("vendor1/package1", "3.0.0.0")],
            ignored_ids: ignore_list(vec![(BStr::new("vendor1/package1"), None)]),
            exit_code: 0,
            expected_output: vec![
                Expectation::text(
                    "Found 1 ignored security vulnerability advisory affecting 1 package:",
                ),
                Expectation::text("Package: vendor1/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID1"),
                Expectation::text("CVE: CVE1"),
                Expectation::text("Title: advisory1"),
                Expectation::text("URL: https://advisory.example.com/advisory1"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2022-05-25T13:21:00+00:00"),
            ],
        },
        Case {
            packages: vec![get_package("vendor1/package1", "3.0.0.0")],
            ignored_ids: ignore_list(vec![(
                BStr::new("vendor1/package1"),
                Some(BStr::new("Package has known safe usage")),
            )]),
            exit_code: 0,
            expected_output: vec![
                Expectation::text(
                    "Found 1 ignored security vulnerability advisory affecting 1 package:",
                ),
                Expectation::text("Package: vendor1/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID1"),
                Expectation::text("CVE: CVE1"),
                Expectation::text("Title: advisory1"),
                Expectation::text("URL: https://advisory.example.com/advisory1"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2022-05-25T13:21:00+00:00"),
                Expectation::text("Ignore reason: Package has known safe usage"),
            ],
        },
        Case {
            packages: vec![get_package("vendor1/package1", "3.0.0.0")],
            ignored_ids: IndexMap::new(),
            exit_code: 1,
            expected_output: vec![
                Expectation::text("Found 1 security vulnerability advisory affecting 1 package:"),
                Expectation::text("Package: vendor1/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID1"),
                Expectation::text("CVE: CVE1"),
                Expectation::text("Title: advisory1"),
                Expectation::text("URL: https://advisory.example.com/advisory1"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2022-05-25T13:21:00+00:00"),
            ],
        },
        Case {
            packages: vec![
                get_package("vendor3/package1", "3.0.0.0"),
                get_package("vendorx/packagex", "3.0.0.0"),
                get_package("vendor2/package1", "3.0.0.0"),
            ],
            ignored_ids: ignore_list(vec![
                (BStr::new("RemoteIDx"), None),
                (BStr::new("ID3"), None),
                (BStr::new("ID6"), None),
            ]),
            exit_code: 1,
            expected_output: vec![
                Expectation::text(
                    "Found 3 ignored security vulnerability advisories affecting 2 packages:",
                ),
                Expectation::text("Package: vendor2/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID3"),
                Expectation::text("CVE: CVE2"),
                Expectation::text("Title: advisory3"),
                Expectation::text("URL: https://advisory.example.com/advisory3"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2022-05-25T13:21:00+00:00"),
                Expectation::text("Ignore reason: None specified"),
                Expectation::text("--------"),
                Expectation::text("Package: vendor2/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID6"),
                Expectation::text("CVE: CVE4"),
                Expectation::text("Title: advisory6"),
                Expectation::text("URL: https://advisory.example.com/advisory6"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2015-05-25T13:21:00+00:00"),
                Expectation::text("Ignore reason: None specified"),
                Expectation::text("--------"),
                Expectation::text("Package: vendorx/packagex"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: IDx"),
                Expectation::text("CVE: CVE5"),
                Expectation::text("Title: advisory17"),
                Expectation::text("URL: https://advisory.example.com/advisory17"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2015-05-25T13:21:00+00:00"),
                Expectation::text("Ignore reason: None specified"),
                Expectation::text("Found 1 security vulnerability advisory affecting 1 package:"),
                Expectation::text("Package: vendor3/package1"),
                Expectation::text("Severity: medium"),
                Expectation::text("Advisory ID: ID7"),
                Expectation::text("CVE: CVE5"),
                Expectation::text("Title: advisory7"),
                Expectation::text("URL: https://advisory.example.com/advisory7"),
                Expectation::text("Affected versions: >=3,<3.4.3|>=1,<2.5.6"),
                Expectation::text("Reported at: 2015-05-25T13:21:00+00:00"),
            ],
        },
    ];

    for case in cases {
        let repo_set = get_repo_set();
        let (io_mock, _io_guard) = get_io_mock(io_interface::NORMAL).unwrap();
        let auditor = Auditor::new(None);
        let io_dyn: std::rc::Rc<dyn IOInterface> = io_mock.clone();
        let policy_config = create_policy_config(
            list_policy_config::AUDIT_IGNORE,
            false,
            None,
            BStr::new("test-list"),
            case.ignored_ids.clone(),
            vec![],
            IndexMap::new(),
            list_policy_config::AUDIT_FAIL,
        );
        let result = auditor
            .audit(
                &io_dyn,
                &repo_set,
                &policy_config,
                case.packages.clone(),
                bstr::BStr::new(Auditor::FORMAT_PLAIN),
                false,
                None,
            )
            .unwrap();
        io_mock.expects(case.expected_output.clone(), true).unwrap();
        assert_eq!(case.exit_code, result);
    }
}

/// ref: AuditorTest::testAuditWithIgnoreUnreachable. The whole `RepositorySet` is mocked in PHP;
/// here a real `RepositorySet` holds a reachable repo (fixed advisories) followed by an
/// unreachable repo (throws `TransportException`), reproducing the same merged result.
#[test]
fn test_audit_with_ignore_unreachable() {
    let packages = vec![get_package("vendor1/package1", "3.0.0.0")];

    let unreachable_message = BString::from(
        "The \"https://example.org/packages.json\" file could not be downloaded: HTTP/1.1 404 Not Found",
    );

    let make_repo_set = || {
        let mut fixed: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> = IndexMap::new();
        fixed.insert(
            BString::from("vendor1/package1"),
            vec![
                std::rc::Rc::new(AnySecurityAdvisory::Full(SecurityAdvisory::new(
                    BString::from("vendor1/package1"),
                    BString::from("CVE-2023-12345"),
                    constraint(BStr::new("="), BStr::new("3.0.0.0")),
                    BString::from("First repo advisory"),
                    vec![{
                        let mut s: IndexMap<BString, BString> = IndexMap::new();
                        s.insert(BString::from("name"), BString::from("test"));
                        s.insert(BString::from("remoteId"), BString::from("1"));
                        s.into_iter().collect::<indexmap::IndexMap<_, _>>()
                    }],
                    date_create::<chrono::Utc>("2023-01-01").unwrap(),
                    Some(BString::from("CVE-2023-12345")),
                    Some(BString::from("https://example.com/advisory/1")),
                    Some(BString::from("medium")),
                ))),
                std::rc::Rc::new(AnySecurityAdvisory::Full(SecurityAdvisory::new(
                    BString::from("vendor1/package1"),
                    BString::from("CVE-2023-67890"),
                    constraint(BStr::new("="), BStr::new("3.0.0.0")),
                    BString::from("Third repo advisory"),
                    vec![{
                        let mut s: IndexMap<BString, BString> = IndexMap::new();
                        s.insert(BString::from("name"), BString::from("test"));
                        s.insert(BString::from("remoteId"), BString::from("3"));
                        s.into_iter().collect::<indexmap::IndexMap<_, _>>()
                    }],
                    date_create::<chrono::Utc>("2023-01-01").unwrap(),
                    Some(BString::from("CVE-2023-67890")),
                    Some(BString::from("https://example.com/advisory/3")),
                    Some(BString::from("high")),
                ))),
            ],
        );

        let mut repo_set = RepositorySet::new(
            "stable",
            IndexMap::new(),
            vec![],
            IndexMap::new(),
            IndexMap::new(),
            IndexMap::new(),
        );
        repo_set
            .add_repository(RepositoryInterfaceHandle::new(MockAdvisoryRepository {
                source: AdvisorySource::Fixed(fixed),
            }))
            .unwrap();
        repo_set
            .add_repository(RepositoryInterfaceHandle::new(MockAdvisoryRepository {
                source: AdvisorySource::Unreachable(unreachable_message.clone()),
            }))
            .unwrap();
        repo_set
    };

    let auditor = Auditor::new(None);

    // Without the ignoreUnreachable flag the TransportException propagates.
    {
        let repo_set = make_repo_set();
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
            BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
        );
        let err = auditor
            .audit(
                &io,
                &repo_set,
                &create_policy_config(
                    list_policy_config::AUDIT_IGNORE,
                    false,
                    None,
                    BStr::new("test-list"),
                    IndexMap::new(),
                    vec![],
                    IndexMap::new(),
                    list_policy_config::AUDIT_FAIL,
                ),
                packages.clone(),
                bstr::BStr::new(Auditor::FORMAT_PLAIN),
                false,
                None,
            )
            .expect_err("Expected TransportException was not thrown");
        assert!(error_message(&err).contains_str("HTTP/1.1 404 Not Found"));
    }

    // With the ignoreUnreachable flag the advisories from reachable repos are reported.
    {
        let repo_set = make_repo_set();
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
            BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
        );
        let result = auditor
            .audit(
                &io,
                &repo_set,
                &create_policy_config(
                    list_policy_config::AUDIT_IGNORE,
                    true,
                    None,
                    BStr::new("test-list"),
                    IndexMap::new(),
                    vec![],
                    IndexMap::new(),
                    list_policy_config::AUDIT_FAIL,
                ),
                packages.clone(),
                bstr::BStr::new(Auditor::FORMAT_PLAIN),
                false,
                None,
            )
            .unwrap();
        assert_eq!(Auditor::STATUS_FAILED, result);

        let output = io.as_any().downcast_ref::<BufferIO>().unwrap().get_output();
        assert!(output.contains_str("The following repositories were unreachable:"));
        assert!(output.contains_str("HTTP/1.1 404 Not Found"));
        assert!(output.contains_str("First repo advisory"));
        assert!(output.contains_str("Third repo advisory"));
        assert!(output.contains_str("CVE-2023-12345"));
        assert!(output.contains_str("CVE-2023-67890"));
    }

    // With JSON format the unreachable repositories and advisories are both included.
    {
        let repo_set = make_repo_set();
        let io: std::rc::Rc<dyn IOInterface> = std::rc::Rc::new(
            BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
        );
        let result = auditor
            .audit(
                &io,
                &repo_set,
                &create_policy_config(
                    list_policy_config::AUDIT_IGNORE,
                    true,
                    None,
                    BStr::new("test-list"),
                    IndexMap::new(),
                    vec![],
                    IndexMap::new(),
                    list_policy_config::AUDIT_FAIL,
                ),
                packages,
                bstr::BStr::new(Auditor::FORMAT_JSON),
                false,
                None,
            )
            .unwrap();
        assert_eq!(Auditor::STATUS_FAILED, result);

        let json: serde_json::Value =
            serde_json::from_slice(&io.as_any().downcast_ref::<BufferIO>().unwrap().get_output())
                .unwrap();
        let unreachable = json
            .get("unreachable-repositories")
            .and_then(|v| v.as_array())
            .unwrap();
        assert_eq!(1, unreachable.len());
        assert!(
            unreachable[0]
                .as_str()
                .unwrap()
                .contains("HTTP/1.1 404 Not Found")
        );

        let pkg_advisories = json
            .get("advisories")
            .and_then(|v| v.get("vendor1/package1"))
            .and_then(|v| v.as_array())
            .unwrap();
        assert_eq!(2, pkg_advisories.len());
        assert_eq!("CVE-2023-12345", pkg_advisories[0]["cve"].as_str().unwrap());
        assert_eq!(
            "First repo advisory",
            pkg_advisories[0]["title"].as_str().unwrap()
        );
        assert_eq!("CVE-2023-67890", pkg_advisories[1]["cve"].as_str().unwrap());
        assert_eq!(
            "Third repo advisory",
            pkg_advisories[1]["title"].as_str().unwrap()
        );
    }
}

/// ref: AuditorTest::testAuditWithIgnoreSeverity (ignoreSeverityProvider).
#[test]
fn test_audit_with_ignore_severity() {
    struct Case {
        packages: Vec<PackageInterfaceHandle>,
        ignored_severities: IndexMap<BString, Option<BString>>,
        exit_code: i64,
        expected_output: Vec<Expectation>,
    }

    let cases: Vec<Case> = vec![
        Case {
            packages: vec![get_package("vendor1/package1", "2.0.0.0")],
            ignored_severities: ignore_list(vec![(BStr::new("medium"), None)]),
            exit_code: 1,
            expected_output: vec![Expectation::text(
                "Found 2 ignored security vulnerability advisories affecting 1 package:",
            )],
        },
        Case {
            packages: vec![get_package("vendor1/package1", "2.0.0.0")],
            ignored_severities: ignore_list(vec![(BStr::new("high"), None)]),
            exit_code: 1,
            expected_output: vec![Expectation::text(
                "Found 1 ignored security vulnerability advisory affecting 1 package:",
            )],
        },
        Case {
            packages: vec![get_package("vendor1/package1", "2.0.0.0")],
            ignored_severities: ignore_list(vec![
                (BStr::new("high"), None),
                (BStr::new("medium"), None),
            ]),
            exit_code: 0,
            expected_output: vec![Expectation::text(
                "Found 3 ignored security vulnerability advisories affecting 1 package:",
            )],
        },
    ];

    for case in cases {
        let repo_set = get_repo_set();
        let (io_mock, _io_guard) = get_io_mock(io_interface::NORMAL).unwrap();
        let auditor = Auditor::new(None);
        let io_dyn: std::rc::Rc<dyn IOInterface> = io_mock.clone();
        let policy_config = create_policy_config(
            list_policy_config::AUDIT_IGNORE,
            false,
            None,
            BStr::new("test-list"),
            IndexMap::new(),
            case.ignored_severities.keys().cloned().collect(),
            IndexMap::new(),
            list_policy_config::AUDIT_FAIL,
        );
        let result = auditor
            .audit(
                &io_dyn,
                &repo_set,
                &policy_config,
                case.packages.clone(),
                bstr::BStr::new(Auditor::FORMAT_PLAIN),
                false,
                None,
            )
            .unwrap();
        io_mock.expects(case.expected_output.clone(), true).unwrap();
        assert_eq!(case.exit_code, result);
    }
}

#[test]
#[ignore = "requires a partial mock of FilterListProviderSet::getMatchingFilterLists; FilterListProviderSet has no seam to override it"]
fn test_audit_with_filter() {
    // TODO(mock): the test replaces `FilterListProviderSet::getMatchingFilterLists()` with a
    // partial mock returning fixed entries, and `FilterListProviderSet` has no such seam.
    todo!()
}

#[test]
#[ignore = "requires a partial mock of FilterListProviderSet::getMatchingFilterLists; FilterListProviderSet has no seam to override it"]
fn test_audit_with_filter_json() {
    // TODO(mock): the test replaces `FilterListProviderSet::getMatchingFilterLists()` with a
    // partial mock returning fixed entries, and `FilterListProviderSet` has no such seam.
    todo!()
}

#[test]
#[ignore = "requires a partial mock of FilterListProviderSet::getMatchingFilterLists; FilterListProviderSet has no seam to override it"]
fn test_audit_with_filter_reports_aliased_package_once() {
    // TODO(mock): the test replaces `FilterListProviderSet::getMatchingFilterLists()` with a
    // partial mock returning fixed entries, and `FilterListProviderSet` has no such seam.
    todo!()
}

#[test]
#[ignore = "requires a partial mock of FilterListProviderSet::getMatchingFilterLists; FilterListProviderSet has no seam to override it"]
fn test_audit_with_filter_and_vulnerabilities() {
    // TODO(mock): the test replaces `FilterListProviderSet::getMatchingFilterLists()` with a
    // partial mock returning fixed entries, and `FilterListProviderSet` has no such seam.
    todo!()
}

fn repo_set_with_advisories(advisories: serde_json::Value) -> RepositorySet {
    let config = json_decode_assoc(
        serde_json::to_vec(&serde_json::json!({
            "package": [],
            "security-advisories": advisories,
        }))
        .unwrap(),
    )
    .unwrap();
    let mut repo_set = RepositorySet::new(
        "stable",
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        IndexMap::new(),
        IndexMap::new(),
    );
    repo_set
        .add_repository(RepositoryInterfaceHandle::new(PackageRepository::new(
            config.as_array().unwrap().clone(),
        )))
        .unwrap();
    repo_set
}

fn audit_to_buffer(
    auditor: &Auditor,
    repo_set: &RepositorySet,
    policy_config: &PolicyConfig,
    packages: Vec<PackageInterfaceHandle>,
    format: &BStr,
) -> (i64, BString) {
    let io = std::rc::Rc::new(
        BufferIO::new(BString::default(), output_interface::VERBOSITY_NORMAL, None).unwrap(),
    );
    let io_dyn: std::rc::Rc<dyn IOInterface> = io.clone();
    let result = auditor
        .audit(
            &io_dyn,
            repo_set,
            policy_config,
            packages,
            format,
            false,
            None,
        )
        .unwrap();
    (result, io.get_output())
}

#[test]
fn test_cooldown_audit_wiring() {
    let now = php_date("2026-01-15 12:00:00");
    let recent = PackageHandle::new("vendor/recent".into(), "2.0.0.0".into(), "2.0.0".into());
    // 1 day old, within a 7-day cooldown
    recent.set_release_date(Some(php_date("2026-01-14 12:00:00")));
    let packages: Vec<PackageInterfaceHandle> = vec![recent.into()];

    // fail -> non-zero exit, JSON carries the cooldown entry
    let (result, output) = audit_to_buffer(
        &Auditor::new(Some(CooldownAuditor::new(Some(now)))),
        &get_repo_set(),
        &policy_config_with_cooldown(list_policy_config::AUDIT_FAIL),
        packages.clone(),
        Auditor::FORMAT_JSON,
    );
    assert_eq!(Auditor::STATUS_FAILED, result);
    assert!(output.contains_str("\"cooldown\""), "{output:?}");
    assert!(output.contains_str("vendor/recent"), "{output:?}");

    // report -> listed but does not fail the audit
    let (result, output) = audit_to_buffer(
        &Auditor::new(Some(CooldownAuditor::new(Some(now)))),
        &get_repo_set(),
        &policy_config_with_cooldown(list_policy_config::AUDIT_REPORT),
        packages.clone(),
        Auditor::FORMAT_PLAIN,
    );
    assert_eq!(Auditor::STATUS_OK, result);
    assert!(
        output.contains_str("still in the cooldown period"),
        "{output:?}"
    );

    // ignore -> not evaluated at all
    let (result, output) = audit_to_buffer(
        &Auditor::new(Some(CooldownAuditor::new(Some(now)))),
        &get_repo_set(),
        &policy_config_with_cooldown(list_policy_config::AUDIT_IGNORE),
        packages,
        Auditor::FORMAT_PLAIN,
    );
    assert_eq!(Auditor::STATUS_OK, result);
    assert!(
        !output.contains_str("still in the cooldown period"),
        "{output:?}"
    );
}

fn php_date(date: impl AsRef<[u8]>) -> chrono::DateTime<chrono::FixedOffset> {
    date_create(date).unwrap()
}

fn policy_config_with_cooldown(audit: &BStr) -> PolicyConfig {
    PolicyConfig::new(
        true,
        AdvisoriesPolicyConfig::disabled(),
        MalwarePolicyConfig::disabled(),
        AbandonedPolicyConfig::disabled(),
        CooldownPolicyConfig::new(true, audit.to_owned(), IndexMap::new(), Some(7 * 24 * 3600)),
        IndexMap::new(),
        IgnoreUnreachable::default(),
    )
}

#[test]
fn test_audit_skips_dev_branches_but_matches_their_branch_aliases() {
    let advisory = |package_name: &serde_json::Value,
                    id: &serde_json::Value,
                    affected_versions: &serde_json::Value| {
        serde_json::json!({
            "advisoryId": id,
            "packageName": package_name,
            "remoteId": id,
            "title": "advisory",
            "link": null,
            "cve": null,
            "affectedVersions": affected_versions,
            "source": "test",
            "reportedAt": "2024-04-31 12:37:47",
            "composerRepository": "Package Repository",
            "severity": "high",
            "sources": [{ "name": "test", "remoteId": id }],
        })
    };
    let repo_set = repo_set_with_advisories(serde_json::json!({
        "acme/dev-only": [advisory(&"acme/dev-only".into(), &"ID-DEV".into(), &"*".into())],
        "acme/aliased": [advisory(&"acme/aliased".into(), &"ID-ALIAS".into(), &"<3.5".into())],
    }));

    let dev_only: PackageInterfaceHandle =
        CompletePackageHandle::new("acme/dev-only".into(), "dev-main".into(), "dev-main".into())
            .into();
    let aliased =
        CompletePackageHandle::new("acme/aliased".into(), "dev-main".into(), "dev-main".into());
    aliased.set_abandoned(PhpMixed::Bool(true));
    let branch_alias: PackageInterfaceHandle = CompleteAliasPackageHandle::new(
        aliased.clone(),
        "3.3.9999999.9999999-dev".into(),
        "3.3.x-dev".into(),
    )
    .unwrap()
    .into();
    let packages = vec![dev_only, aliased.into(), branch_alias];
    let policy_config = create_policy_config(
        list_policy_config::AUDIT_FAIL,
        false,
        None,
        BStr::new("test-list"),
        IndexMap::new(),
        vec![],
        IndexMap::new(),
        list_policy_config::AUDIT_FAIL,
    );

    let auditor = Auditor::new(None);
    let (result, output) = audit_to_buffer(
        &auditor,
        &repo_set,
        &policy_config,
        packages.clone(),
        Auditor::FORMAT_JSON,
    );

    assert_eq!(Auditor::STATUS_FAILED, result);
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        vec!["acme/aliased"],
        json["advisories"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>()
    );
    assert_eq!(
        "ID-ALIAS",
        json["advisories"]["acme/aliased"][0]["advisoryId"]
    );
    assert_eq!(
        serde_json::json!({ "acme/aliased": null }),
        json["abandoned"]
    );

    let (_, output) = audit_to_buffer(
        &auditor,
        &repo_set,
        &policy_config,
        packages,
        Auditor::FORMAT_PLAIN,
    );
    assert!(
        output.contains_str("Found 1 abandoned package:"),
        "{output:?}"
    );
}

#[test]
fn test_audit_outputs_partial_advisories() {
    let repo_set = repo_set_with_advisories(serde_json::json!({
        "acme/lib": [{ "advisoryId": "ACME-2026-001", "affectedVersions": "<1.0.1" }],
    }));

    let (result, output) = audit_to_buffer(
        &Auditor::new(None),
        &repo_set,
        &create_policy_config(
            list_policy_config::AUDIT_IGNORE,
            false,
            None,
            BStr::new("test-list"),
            IndexMap::new(),
            vec![],
            IndexMap::new(),
            list_policy_config::AUDIT_FAIL,
        ),
        vec![PackageHandle::new("acme/lib".into(), "1.0.0.0".into(), "1.0.0".into()).into()],
        Auditor::FORMAT_PLAIN,
    );

    assert_eq!(Auditor::STATUS_FAILED, result);
    assert_eq!(
        "Found 1 security vulnerability advisory affecting 1 package:
Package: acme/lib
Advisory ID: ACME-2026-001
Affected versions: <1.0.1",
        trim(str_replace("\r", "", output))
    );
}

/// `$ignoreAdvisories` is a mixed flat map of advisory IDs and package names => reason, and a
/// package name in `$ignoreAbandoned` may be a wildcard pattern.
#[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
fn create_policy_config(
    abandoned: &BStr,
    ignore_unreachable_audit: bool,
    filtered_audit: Option<&BStr>,
    filtered_list_name: &BStr,
    ignore_advisories: IndexMap<BString, Option<BString>>,
    ignore_severities: Vec<BString>,
    ignore_abandoned: IndexMap<BString, Option<BString>>,
    advisories_audit: &BStr,
) -> PolicyConfig {
    let mut custom_lists: IndexMap<BString, CustomListPolicyConfig> = IndexMap::new();
    if let Some(filtered_audit) = filtered_audit {
        custom_lists.insert(
            filtered_list_name.to_owned(),
            CustomListPolicyConfig::new(
                filtered_list_name.to_owned(),
                false,
                filtered_audit.to_owned(),
                list_policy_config::BLOCK_SCOPE_UPDATE.to_owned(),
                IndexMap::new(),
                vec![],
            ),
        );
    }

    let mut package_rules: IndexMap<BString, Vec<IgnorePackageRule>> = IndexMap::new();
    let mut id_rules: IndexMap<BString, IgnoreIdRule> = IndexMap::new();
    for (key, reason) in ignore_advisories {
        if key.contains_str("/") {
            package_rules
                .entry(key.clone())
                .or_default()
                .push(IgnorePackageRule::new(
                    key,
                    MatchAllConstraint::new(None).into(),
                    reason,
                    true,
                    true,
                ));
        } else {
            id_rules.insert(key.clone(), IgnoreIdRule::new(key, reason, true, true));
        }
    }
    let mut severity_rules: IndexMap<BString, IgnoreSeverityRule> = IndexMap::new();
    for severity in ignore_severities {
        severity_rules.insert(
            severity.clone(),
            IgnoreSeverityRule::new(severity, None, true, true),
        );
    }
    let advisories = AdvisoriesPolicyConfig::new(
        false,
        advisories_audit.to_owned(),
        package_rules,
        id_rules,
        severity_rules,
    );

    let mut abandoned_ignore: IndexMap<BString, Vec<IgnorePackageRule>> = IndexMap::new();
    for (package_name, reason) in ignore_abandoned {
        abandoned_ignore
            .entry(package_name.clone())
            .or_default()
            .push(IgnorePackageRule::new(
                package_name,
                MatchAllConstraint::new(None).into(),
                reason,
                true,
                true,
            ));
    }

    PolicyConfig::new(
        true,
        advisories,
        MalwarePolicyConfig::disabled(),
        AbandonedPolicyConfig::new(false, abandoned.to_owned(), abandoned_ignore),
        CooldownPolicyConfig::disabled(),
        custom_lists,
        if ignore_unreachable_audit {
            IgnoreUnreachable::all()
        } else {
            IgnoreUnreachable::default()
        },
    )
}

#[test]
fn test_needs_complete_advisory_load() {
    let cases: Vec<(
        IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
        IndexMap<BString, Option<BString>>,
        bool,
        IndexMap<BString, Option<BString>>,
    )> = vec![
        // no filter or advisories
        (IndexMap::new(), ignore_list(vec![]), false, IndexMap::new()),
        // packagist filters are IDs so work fine with partial advisories
        (
            IndexMap::new(),
            ignore_list(vec![(BStr::new("PKSA-foo-bar"), None)]),
            false,
            IndexMap::new(),
        ),
        // packagist filters are IDs so work fine with partial advisories/2
        (
            {
                let mut m: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
                    IndexMap::new();
                m.insert(
                    BString::from("vendor1/package1"),
                    vec![full_advisory(), partial_advisory(BStr::new("1234"))],
                );
                m
            },
            ignore_list(vec![(
                BStr::new("PKSA-foo-bar"),
                Some(BStr::new("this is fine 🔥")),
            )]),
            false,
            IndexMap::new(),
        ),
        // no advisories no need to load any further
        (
            IndexMap::new(),
            ignore_list(vec![(BStr::new("CVE-2025-1234"), None)]),
            false,
            IndexMap::new(),
        ),
        // no advisories no need to load any further/2
        (
            {
                let mut m: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
                    IndexMap::new();
                m.insert(BString::from("vendor1/package1"), vec![]);
                m
            },
            ignore_list(vec![(BStr::new("CVE-2025-1234"), None)]),
            false,
            IndexMap::new(),
        ),
        // CVE filter or other non-packagist ones might need to fully load for safety if partial advisories are present
        (
            {
                let mut m: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
                    IndexMap::new();
                m.insert(
                    BString::from("vendor1/package1"),
                    vec![full_advisory(), partial_advisory(BStr::new("1234"))],
                );
                m
            },
            ignore_list(vec![(BStr::new("CVE-2025-1234"), None)]),
            true,
            IndexMap::new(),
        ),
        // filter does not trigger load if all advisories are fully loaded
        (
            {
                let mut m: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
                    IndexMap::new();
                m.insert(BString::from("vendor1/package1"), vec![full_advisory()]);
                m.insert(
                    BString::from("vendor1/package2"),
                    vec![full_advisory_with_id(BStr::new("1234"))],
                );
                m
            },
            ignore_list(vec![(BStr::new("CVE-2025-1234"), None)]),
            false,
            IndexMap::new(),
        ),
        // severity filter needs to fully load if partial advisories are present
        (
            IndexMap::from([(
                BString::from("vendor1/package1"),
                vec![partial_advisory(BStr::new("1234"))],
            )]),
            IndexMap::new(),
            true,
            IndexMap::from([(BString::from("low"), None)]),
        ),
    ];

    let auditor = Auditor::new(None);
    for (advisories, ignore_list, expected, ignored_severities) in cases {
        assert_eq!(
            expected,
            auditor.needs_complete_advisory_load(&advisories, &ignore_list, &ignored_severities)
        );
    }
}
