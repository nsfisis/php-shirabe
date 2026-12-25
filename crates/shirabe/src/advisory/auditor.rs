//! ref: composer/src/Composer/Advisory/Auditor.php sha1:69b5b19d0a57510c99876b3f791b8eaebce9697b

use crate::advisory::{AnySecurityAdvisory, CooldownAuditor, CooldownPackage, SecurityAdvisory};
use crate::filter_list::filter_list_provider::FilterListProviderSet;
use crate::filter_list::{FilterListAuditor, FilterListEntry};
use crate::io::{BufferIO, ConsoleIO, IOInterface, IOInterfaceWrite};
use crate::json::JsonFile;
use crate::package::{CompletePackageInterfaceHandle, PackageInterfaceHandle, base_package};
use crate::policy::{ListPolicyConfig as _, PolicyConfig, list_policy_config};
use crate::repository::RepositorySet;
use crate::util::PackageInfo;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    DATE_ATOM, InvalidArgumentException, PhpMixed, array_all, array_any, array_key_exists,
    array_keys, array_reduce, bformat, display_to_bytes, get_class, implode, json_bytes, php_str,
    preg_is_match,
};
use shirabe_symfony_console::formatter::OutputFormatter;
use shirabe_symfony_console::helper::Cell;

/// Shape of the `--format=json` audit output.
#[derive(serde::Serialize)]
struct AuditJsonReport<'a> {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "json_bytes::option_keyed"
    )]
    advisories: Option<&'a IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>>,
    #[serde(
        rename = "ignored-advisories",
        skip_serializing_if = "Option::is_none",
        serialize_with = "json_bytes::option_keyed"
    )]
    ignored_advisories: Option<&'a IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>>,
    #[serde(
        rename = "unreachable-repositories",
        skip_serializing_if = "Option::is_none",
        serialize_with = "json_bytes::option_str_vec"
    )]
    unreachable_repositories: Option<&'a Vec<BString>>,
    #[serde(serialize_with = "shirabe_php_shim::json_bytes::keyed_option_str")]
    abandoned: IndexMap<BString, Option<BString>>,
    #[serde(serialize_with = "json_bytes::keyed")]
    filter: IndexMap<BString, Vec<AuditJsonFilterEntry>>,
    #[serde(serialize_with = "json_bytes::keyed")]
    cooldown: IndexMap<BString, CooldownPackage>,
}

/// `(array) $entry` of a `FilterListEntry`, with its constraint replaced by the pretty string.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AuditJsonFilterEntry {
    #[serde(serialize_with = "json_bytes::str")]
    package_name: BString,
    #[serde(serialize_with = "json_bytes::str")]
    list_name: BString,
    #[serde(serialize_with = "json_bytes::str")]
    constraint: BString,
    #[serde(serialize_with = "json_bytes::option_str")]
    url: Option<BString>,
    #[serde(serialize_with = "json_bytes::option_str")]
    reason: Option<BString>,
    #[serde(serialize_with = "json_bytes::option_str")]
    id: Option<BString>,
    #[serde(serialize_with = "json_bytes::option_str")]
    source: Option<BString>,
}

#[derive(Debug)]
pub struct Auditor {
    cooldown_auditor: CooldownAuditor,
}

impl Auditor {
    pub const FORMAT_TABLE: &'static BStr = php_str(b"table");

    pub const FORMAT_PLAIN: &'static BStr = php_str(b"plain");

    pub const FORMAT_JSON: &'static BStr = php_str(b"json");

    pub const FORMAT_SUMMARY: &'static BStr = php_str(b"summary");

    pub const FORMATS: [&'static BStr; 4] = [
        Self::FORMAT_TABLE,
        Self::FORMAT_PLAIN,
        Self::FORMAT_JSON,
        Self::FORMAT_SUMMARY,
    ];

    #[deprecated(note = "Use list_policy_config::AUDIT_IGNORE instead")]
    pub const ABANDONED_IGNORE: &'static BStr = list_policy_config::AUDIT_IGNORE;
    #[deprecated(note = "Use list_policy_config::AUDIT_REPORT instead")]
    pub const ABANDONED_REPORT: &'static BStr = list_policy_config::AUDIT_REPORT;
    #[deprecated(note = "Use list_policy_config::AUDIT_FAIL instead")]
    pub const ABANDONED_FAIL: &'static BStr = list_policy_config::AUDIT_FAIL;

    /// Values to determine the audit result.
    pub const STATUS_OK: i64 = 0;
    pub const STATUS_FAILED: i64 = 1;

    pub fn new(cooldown_auditor: Option<CooldownAuditor>) -> Self {
        Self {
            cooldown_auditor: cooldown_auditor.unwrap_or_else(|| CooldownAuditor::new(None)),
        }
    }

    /// Returns 0 on success (no issues found), and 1 when there were issues found.
    #[allow(clippy::too_many_arguments, reason = "to keep PHP signature")]
    pub fn audit(
        &self,
        io: &std::rc::Rc<dyn IOInterface>,
        repo_set: &RepositorySet,
        policy_config: &PolicyConfig,
        packages: Vec<PackageInterfaceHandle>,
        format: &BStr,
        warning_only: bool,
        filter_list_provider_set: Option<&FilterListProviderSet>,
    ) -> anyhow::Result<i64> {
        let ignore_list = policy_config
            .advisories
            .get_ignore_list_for_operation(BStr::new("audit"));
        let ignored_severities = policy_config
            .advisories
            .get_ignore_severity_for_operation(BStr::new("audit"));

        let mut all_advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
            IndexMap::new();
        let mut unreachable_repos: Vec<BString> = vec![];
        if policy_config.advisories.audit() != list_policy_config::AUDIT_IGNORE {
            let result = repo_set.get_matching_security_advisories(
                packages.clone(),
                format == Self::FORMAT_SUMMARY,
                policy_config.ignore_unreachable.audit,
            )?;
            all_advisories = result.advisories;
            unreachable_repos = result.unreachable_repos;

            // we need the CVE & remote IDs set to filter ignores correctly so if we have any matches using the optimized codepath above
            // and ignores are set then we need to query again the full data to make sure it can be filtered
            if format == Self::FORMAT_SUMMARY
                && self.needs_complete_advisory_load(
                    &all_advisories,
                    &ignore_list,
                    &ignored_severities,
                )
            {
                let result = repo_set.get_matching_security_advisories(
                    packages.clone(),
                    false,
                    policy_config.ignore_unreachable.audit,
                )?;
                all_advisories = result.advisories;
                unreachable_repos.extend(result.unreachable_repos);
            }
        }
        let processed = self.process_advisories(all_advisories, &ignore_list, &ignored_severities);
        let advisories = processed.advisories;
        let ignored_advisories = processed.ignored_advisories;

        let mut abandoned_count: i64 = 0;
        let affected_packages_count = advisories.len() as i64;
        let failed_advisories_count =
            if policy_config.advisories.audit() == list_policy_config::AUDIT_FAIL {
                affected_packages_count
            } else {
                0
            };
        let abandoned_packages: Vec<CompletePackageInterfaceHandle>;
        if policy_config.abandoned.audit() == list_policy_config::AUDIT_IGNORE {
            abandoned_packages = vec![];
        } else {
            // abandonment is per package, so aliases would only report it twice
            let canonical_packages: Vec<PackageInterfaceHandle> = packages
                .iter()
                .filter(|package| package.as_alias().is_none())
                .cloned()
                .collect();
            abandoned_packages = self.filter_abandoned_packages(
                &canonical_packages,
                &policy_config
                    .abandoned
                    .get_flat_ignore_for_operation(BStr::new("audit")),
            )?;
            if policy_config.abandoned.audit() == list_policy_config::AUDIT_FAIL {
                abandoned_count = abandoned_packages.len() as i64;
            }
        }

        let filter_auditor = FilterListAuditor::new();
        let mut filtered_packages: IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>> =
            IndexMap::new();
        let mut filtered_count: i64 = 0;
        let active_audit_filter_lists = policy_config.get_active_audit_filter_lists();
        if let Some(filter_list_provider_set) = filter_list_provider_set
            && !active_audit_filter_lists.is_empty()
        {
            let mut failing_list_names: IndexMap<BString, bool> = IndexMap::new();
            for (name, list) in &active_audit_filter_lists {
                if list.audit() == list_policy_config::AUDIT_FAIL {
                    failing_list_names.insert(name.clone(), true);
                }
            }

            let filter_result = filter_auditor.collect_filter_lists(
                &packages,
                filter_list_provider_set,
                &array_keys(&active_audit_filter_lists),
                policy_config.ignore_unreachable.audit,
            )?;
            unreachable_repos.extend(filter_result.unreachable_repos);
            for package in &packages {
                let matching_entries = filter_auditor.get_matching_audit_entries(
                    package.as_rc().as_package_interface(),
                    &filter_result.filter,
                    policy_config,
                );
                for entry in matching_entries {
                    let entries = filtered_packages.entry(package.get_name()).or_default();
                    // an alias can match the same entry as the package it aliases
                    if entries.iter().any(|seen| std::rc::Rc::ptr_eq(seen, &entry)) {
                        continue;
                    }
                    let is_failing = failing_list_names.contains_key(&entry.list_name);
                    entries.push(entry);

                    if is_failing {
                        filtered_count += 1;
                    }
                }
            }
        }

        let mut cooldown_packages: IndexMap<BString, CooldownPackage> = IndexMap::new();
        let mut cooldown_count = 0;
        if policy_config.cooldown.audit() != list_policy_config::AUDIT_IGNORE {
            cooldown_packages = self
                .cooldown_auditor
                .collect(&packages, &policy_config.cooldown);
            if policy_config.cooldown.audit() == list_policy_config::AUDIT_FAIL {
                cooldown_count = cooldown_packages.len();
            }
        }

        let audit_result = if 0 < failed_advisories_count
            || 0 < abandoned_count
            || 0 < filtered_count
            || 0 < cooldown_count
        {
            Self::STATUS_FAILED
        } else {
            Self::STATUS_OK
        };

        if Self::FORMAT_JSON == format {
            let abandoned = array_reduce(
                &abandoned_packages,
                |mut carry: IndexMap<BString, Option<BString>>,
                 package: &CompletePackageInterfaceHandle| {
                    carry.insert(
                        BString::from(&package.get_pretty_name()[..]),
                        package
                            .get_replacement_package()
                            .map(|s| BString::from(&s[..])),
                    );
                    carry
                },
                IndexMap::new(),
            );
            let filter: IndexMap<BString, Vec<AuditJsonFilterEntry>> = filtered_packages
                .iter()
                .map(|(package_name, entries)| {
                    (
                        package_name.clone(),
                        entries
                            .iter()
                            .map(|entry| AuditJsonFilterEntry {
                                package_name: entry.package_name.clone(),
                                list_name: entry.list_name.clone(),
                                constraint: entry.constraint.get_pretty_string(),
                                url: entry.url.clone(),
                                reason: entry.reason.clone(),
                                id: entry.id.clone(),
                                source: entry.source.clone(),
                            })
                            .collect(),
                    )
                })
                .collect();
            let report = AuditJsonReport {
                // an empty list would read as "checked, nothing found"
                advisories: if policy_config.advisories.audit() != list_policy_config::AUDIT_IGNORE
                {
                    Some(&advisories)
                } else {
                    None
                },
                ignored_advisories: if ignored_advisories.is_empty() {
                    None
                } else {
                    Some(&ignored_advisories)
                },
                unreachable_repositories: if unreachable_repos.is_empty() {
                    None
                } else {
                    Some(&unreachable_repos)
                },
                abandoned,
                filter,
                cooldown: cooldown_packages,
            };

            io.write(&JsonFile::encode(&report)?);

            return Ok(audit_result);
        }

        let error_or_warn = BStr::new(if !warning_only && failed_advisories_count > 0 {
            "error"
        } else {
            "warning"
        });
        if affected_packages_count > 0 || !ignored_advisories.is_empty() {
            let passes: Vec<(
                &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
                &BStr,
                &BStr,
            )> = vec![
                (
                    &ignored_advisories,
                    BStr::new("info"),
                    BStr::new("ignored "),
                ),
                (&advisories, error_or_warn, BStr::new("")),
            ];
            for (advisories_to_output, tag, ignored) in passes {
                let (pkg_count, total_advisory_count) = self.count_advisories(advisories_to_output);
                if pkg_count > 0 {
                    let plurality = if total_advisory_count == 1 {
                        "y"
                    } else {
                        "ies"
                    };
                    let pkg_plurality = if pkg_count == 1 { "" } else { "s" };
                    let punctuation = if format == "summary" { "." } else { ":" };
                    io.write(bformat!("<{tag}>Found {total_advisory_count} {ignored}security vulnerability advisor{plurality} affecting {pkg_count} package{pkg_plurality}{punctuation}</{tag}>"));
                    self.output_advisories(io, advisories_to_output, format)?;
                }
            }

            if format == Self::FORMAT_SUMMARY {
                io.write("Run \"shirabe audit\" for a full list of advisories.");
            }
        } else if policy_config.advisories.audit() != list_policy_config::AUDIT_IGNORE {
            io.write("<info>No security vulnerability advisories found.</info>");
        }

        if !unreachable_repos.is_empty() {
            io.write_error("<warning>The following repositories were unreachable:</warning>");
            for repo in &unreachable_repos {
                io.write_error(bformat!("  - {repo}"));
            }
        }

        if !abandoned_packages.is_empty() && format != Self::FORMAT_SUMMARY {
            self.output_abandoned_packages(io, &abandoned_packages, format)?;
        }

        if !filtered_packages.is_empty() {
            let plurality = if filtered_packages.len() == 1 {
                ""
            } else {
                "s"
            };
            let punctuation = if format == Self::FORMAT_SUMMARY {
                "."
            } else {
                ":"
            };
            let style = if filtered_count > 0 {
                "error"
            } else {
                "warning"
            };

            io.write(bformat!(
                "<{style}>Found {} package{plurality} matching filters{punctuation}</{style}>",
                filtered_packages.len() as i64
            ));
            if format != Self::FORMAT_SUMMARY {
                self.output_filtered_packages(io, &filtered_packages, format)?;
            }
        }

        if !cooldown_packages.is_empty() {
            let plurality = if cooldown_packages.len() == 1 {
                ""
            } else {
                "s"
            };
            let punctuation = if format == Self::FORMAT_SUMMARY {
                "."
            } else {
                ":"
            };
            let style = if cooldown_count > 0 {
                "error"
            } else {
                "warning"
            };

            io.write(bformat!(
                "<{style}>Found {} package{plurality} still in the cooldown period configured in \"policy.cooldown\"{punctuation}</{style}>",
                cooldown_packages.len()
            ));
            if format != Self::FORMAT_SUMMARY {
                self.output_cooldown_packages(io, &cooldown_packages);
            }
        }

        Ok(audit_result)
    }

    fn output_cooldown_packages(
        &self,
        io: &std::rc::Rc<dyn IOInterface>,
        cooldown_packages: &IndexMap<BString, CooldownPackage>,
    ) {
        for (name, info) in cooldown_packages {
            io.write(bformat!(
                "  - {} ({}) published {}, available in {}",
                name,
                info.pretty_version,
                info.release_date,
                info.available_in
            ));
            if info.source == "time" {
                io.write("    The cooldown policy relied on the package-supplied time field because the repository provides no published-time.");
            }
        }
    }

    pub fn needs_complete_advisory_load(
        &self,
        advisories: &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
        ignore_list: &IndexMap<BString, Option<BString>>,
        ignored_severities: &IndexMap<BString, Option<BString>>,
    ) -> bool {
        if advisories.is_empty() {
            return false;
        }

        // no partial advisories present
        let advisories_values: Vec<_> = advisories.values().collect();
        if array_all(&advisories_values, |pkg_advisories| {
            array_all(
                pkg_advisories,
                |advisory: &std::rc::Rc<AnySecurityAdvisory>| {
                    advisory.as_security_advisory().is_some()
                },
            )
        }) {
            return false;
        }

        // partial advisories have no severity so they need to be fully loaded to be filtered by severity
        if !ignored_severities.is_empty() {
            return true;
        }

        let ignored_ids = array_keys(ignore_list);

        array_any(&ignored_ids, |id: &BString| !id.starts_with(b"PKSA-"))
    }

    pub fn filter_abandoned_packages(
        &self,
        packages: &[PackageInterfaceHandle],
        ignore_abandoned: &IndexMap<BString, Option<BString>>,
    ) -> anyhow::Result<Vec<CompletePackageInterfaceHandle>> {
        let mut filter: Option<BString> = None;
        if !ignore_abandoned.is_empty() {
            filter = Some(
                base_package::package_names_to_regexp(
                    &array_keys(ignore_abandoned),
                    BStr::new("{^(?:%s)$}iD"),
                )
                .to_owned(),
            );
        }

        // PHP: array_filter($packages, fn(PackageInterface $pkg) => $pkg instanceof CompletePackageInterface && $pkg->isAbandoned() && ($filter === null || !Preg::isMatch($filter, $pkg->getName())))
        let mut result: Vec<CompletePackageInterfaceHandle> = vec![];
        for pkg in packages {
            let Some(pkg) = pkg.as_complete() else {
                continue;
            };
            if pkg.is_abandoned()
                && (filter.is_none() || !preg_is_match(filter.as_ref().unwrap(), pkg.get_name()))
            {
                result.push(pkg);
            }
        }
        Ok(result)
    }

    pub fn process_advisories(
        &self,
        all_advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
        ignore_list: &IndexMap<BString, Option<BString>>,
        ignored_severities: &IndexMap<BString, Option<BString>>,
    ) -> ProcessAdvisoriesResult {
        if ignore_list.is_empty() && ignored_severities.is_empty() {
            return ProcessAdvisoriesResult {
                advisories: all_advisories,
                ignored_advisories: IndexMap::new(),
            };
        }

        let mut advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> =
            IndexMap::new();
        let mut ignored: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>> = IndexMap::new();
        let mut ignore_reason: Option<BString> = None;

        for (package, pkg_advisories) in all_advisories {
            for advisory in pkg_advisories {
                let mut is_active = true;

                if array_key_exists(&package, ignore_list) {
                    is_active = false;
                    ignore_reason = ignore_list.get(&package).cloned().unwrap_or(None);
                }

                if array_key_exists(bstr::B(advisory.advisory_id()), ignore_list) {
                    is_active = false;
                    ignore_reason = ignore_list
                        .get(bstr::B(advisory.advisory_id()))
                        .cloned()
                        .unwrap_or(None);
                }

                if let Some(full) = advisory.as_security_advisory() {
                    if let Some(severity) = &full.severity
                        && array_key_exists(severity, ignored_severities)
                    {
                        is_active = false;
                        ignore_reason = ignored_severities
                            .get(severity)
                            .cloned()
                            .flatten()
                            .or_else(|| Some(bformat!("{severity} severity is ignored")));
                    }

                    if let Some(cve) = &full.cve
                        && array_key_exists(cve, ignore_list)
                    {
                        is_active = false;
                        ignore_reason = ignore_list.get(cve).cloned().flatten();
                    }

                    for source in &full.sources {
                        let remote_id = source
                            .get(b"remoteId".as_slice())
                            .cloned()
                            .unwrap_or_default();
                        if array_key_exists(&remote_id, ignore_list) {
                            is_active = false;
                            ignore_reason = ignore_list.get(&remote_id).cloned().flatten();
                            break;
                        }
                    }
                }

                if is_active {
                    advisories
                        .entry(package.clone())
                        .or_default()
                        .push(advisory);
                    continue;
                }

                // Partial security advisories only used in summary mode
                // and in that case we do not need to cast the object.
                let advisory = if advisory.as_security_advisory().is_some() {
                    let full = advisory.as_security_advisory().unwrap();
                    std::rc::Rc::new(AnySecurityAdvisory::Ignored(
                        full.to_ignored_advisory(ignore_reason.clone()),
                    ))
                } else {
                    advisory
                };

                ignored.entry(package.clone()).or_default().push(advisory);
            }
        }

        ProcessAdvisoriesResult {
            advisories,
            ignored_advisories: ignored,
        }
    }

    fn count_advisories(
        &self,
        advisories: &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
    ) -> (i64, i64) {
        let mut count: i64 = 0;
        for package_advisories in advisories.values() {
            count += package_advisories.len() as i64;
        }

        (advisories.len() as i64, count)
    }

    fn output_advisories(
        &self,
        io: &std::rc::Rc<dyn IOInterface>,
        advisories: &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
        format: &BStr,
    ) -> anyhow::Result<()> {
        match format {
            _ if format == Self::FORMAT_TABLE => {
                // PHP: `$io instanceof ConsoleIO`. BufferIO extends ConsoleIO in PHP but is
                // modeled as composition here, so also unwrap it to its inner ConsoleIO.
                let io_as_console = io.as_any().downcast_ref::<ConsoleIO>().or_else(|| {
                    io.as_any()
                        .downcast_ref::<BufferIO>()
                        .map(|buffer_io| &buffer_io.inner)
                });
                if io_as_console.is_none() {
                    return Err(InvalidArgumentException::new(bformat!(
                        "Cannot use table format with {}",
                        get_class(&PhpMixed::Null)
                    ))
                    .into());
                }
                self.output_advisories_table(io_as_console.unwrap(), advisories)?;

                Ok(())
            }
            _ if format == Self::FORMAT_PLAIN => {
                self.output_advisories_plain(io, advisories)?;

                Ok(())
            }
            _ if format == Self::FORMAT_SUMMARY => Ok(()),
            _ => {
                Err(InvalidArgumentException::new(bformat!("Invalid format \"{format}\".")).into())
            }
        }
    }

    fn output_advisories_table(
        &self,
        io: &ConsoleIO,
        advisories: &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
    ) -> anyhow::Result<()> {
        for package_advisories in advisories.values() {
            for advisory in package_advisories {
                let (headers, row): (Vec<BString>, Vec<BString>) =
                    self.get_advisory_fields(advisory).into_iter().unzip();
                let mut table = io.get_table();
                table
                    .set_horizontal(true)
                    .set_headers(headers.into_iter().map(|h| h.into()).collect());
                table.add_row(
                    row.iter()
                        .map(|cell| ConsoleIO::sanitize(cell, true).into())
                        .collect::<Vec<Cell>>()
                        .into(),
                );
                table
                    .set_column_width(1, 80)
                    .set_column_max_width(1, 80)
                    .render()?;
            }
        }

        Ok(())
    }

    fn output_advisories_plain(
        &self,
        io: &std::rc::Rc<dyn IOInterface>,
        advisories: &IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
    ) -> anyhow::Result<()> {
        let mut error: Vec<BString> = vec![];
        let mut first_advisory = true;
        for package_advisories in advisories.values() {
            for advisory in package_advisories {
                if !first_advisory {
                    error.push(BString::from("--------"));
                }
                for (label, value) in self.get_advisory_fields(advisory) {
                    let value = if label == "Title" || label == "Affected versions" {
                        OutputFormatter::escape(value)?
                    } else {
                        value
                    };
                    error.push(bformat!("{label}: {value}"));
                }
                first_advisory = false;
            }
        }
        for line in &error {
            io.write(line);
        }

        Ok(())
    }

    /// A partial advisory only has the fields its repository provided, so the others are left out
    fn get_advisory_fields(&self, advisory: &AnySecurityAdvisory) -> Vec<(BString, BString)> {
        let Some(full) = advisory.as_security_advisory() else {
            return vec![
                ("Package".into(), advisory.package_name().into()),
                ("Advisory ID".into(), self.get_advisory_id(advisory)),
                (
                    "Affected versions".into(),
                    advisory.affected_versions().get_pretty_string(),
                ),
            ];
        };

        let mut fields: Vec<(BString, BString)> = vec![
            ("Package".into(), full.package_name().into()),
            ("Severity".into(), self.get_severity(full)),
            ("Advisory ID".into(), self.get_advisory_id(advisory)),
            ("CVE".into(), self.get_cve(full)),
            ("Title".into(), full.title.clone()),
            ("URL".into(), self.get_url(full)),
            (
                "Affected versions".into(),
                full.affected_versions().get_pretty_string(),
            ),
            (
                "Reported at".into(),
                display_to_bytes(full.reported_at.format(DATE_ATOM)),
            ),
        ];
        if let Some(ignored) = advisory.as_ignored() {
            fields.push((
                "Ignore reason".into(),
                ignored
                    .ignore_reason
                    .clone()
                    .unwrap_or_else(|| "None specified".into()),
            ));
        }

        fields
    }

    fn output_abandoned_packages(
        &self,
        io: &std::rc::Rc<dyn IOInterface>,
        packages: &[CompletePackageInterfaceHandle],
        format: &BStr,
    ) -> anyhow::Result<()> {
        io.write(bformat!(
            "<error>Found {} abandoned package{}:</error>",
            packages.len() as i64,
            if packages.len() > 1 { "s" } else { "" }
        ));

        if format == Self::FORMAT_PLAIN {
            for pkg in packages {
                let replacement = match pkg.get_replacement_package() {
                    Some(replacement) => {
                        bformat!("Use {} instead", OutputFormatter::escape(&replacement)?)
                    }
                    None => BString::from("No replacement was suggested"),
                };
                io.write(bformat!(
                    "{} is abandoned. {replacement}.",
                    self.get_package_name_with_link(pkg.clone().into())
                ));
            }

            return Ok(());
        }

        // PHP: `$io instanceof ConsoleIO`. BufferIO extends ConsoleIO in PHP but is modeled as
        // composition here, so also unwrap it to its inner ConsoleIO.
        let io_as_console = io.as_any().downcast_ref::<ConsoleIO>().or_else(|| {
            io.as_any()
                .downcast_ref::<BufferIO>()
                .map(|buffer_io| &buffer_io.inner)
        });
        if io_as_console.is_none() {
            return Err(InvalidArgumentException::new(bformat!(
                "Cannot use table format with {}",
                get_class(&PhpMixed::Null)
            ))
            .into());
        }

        let mut table = io_as_console.unwrap().get_table();
        table
            .set_headers(vec![
                BString::from("Abandoned Package").into(),
                BString::from("Suggested Replacement").into(),
            ])
            .set_column_width(1, 80)
            .set_column_max_width(1, 80);

        for pkg in packages {
            let replacement = match pkg.get_replacement_package() {
                Some(replacement) => OutputFormatter::escape(&replacement)?,
                None => BString::from("none"),
            };
            let row: Vec<Cell> = vec![
                ConsoleIO::sanitize(self.get_package_name_with_link(pkg.clone().into()), true)
                    .into(),
                ConsoleIO::sanitize(&replacement, true).into(),
            ];
            table.add_row(row.into());
        }

        table.render()?;

        Ok(())
    }

    fn get_package_name_with_link(&self, package: PackageInterfaceHandle) -> BString {
        let package_url = PackageInfo::get_view_source_or_homepage_url(package.clone());

        if let Some(package_url) = package_url {
            bformat!(
                "<href={}>{}</>",
                OutputFormatter::escape(&package_url)
                    .expect("OutputFormatter::escape does not fail"),
                package.get_pretty_name()
            )
        } else {
            package.get_pretty_name()
        }
    }

    fn get_severity(&self, advisory: &SecurityAdvisory) -> BString {
        if advisory.severity.is_none() {
            return BString::default();
        }

        advisory.severity.clone().unwrap()
    }

    fn get_advisory_id(&self, advisory: &AnySecurityAdvisory) -> BString {
        let advisory_id = advisory.advisory_id();
        if advisory_id.starts_with(b"PKSA-") {
            return bformat!(
                "<href=https://packagist.org/security-advisories/{advisory_id}>{advisory_id}</>"
            );
        }

        BString::from(advisory_id)
    }

    fn get_cve(&self, advisory: &SecurityAdvisory) -> BString {
        let Some(cve) = advisory.cve.as_ref() else {
            return BString::from("NO CVE");
        };

        bformat!("<href=https://www.cve.org/CVERecord?id={cve}>{cve}</>")
    }

    fn get_url(&self, advisory: &SecurityAdvisory) -> BString {
        let Some(link) = advisory.link.as_ref() else {
            return BString::default();
        };

        let link = OutputFormatter::escape(link).expect("OutputFormatter::escape does not fail");
        bformat!("<href={link}>{link}</>")
    }

    fn output_filtered_packages(
        &self,
        io: &std::rc::Rc<dyn IOInterface>,
        filtered_packages: &IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>,
        format: &BStr,
    ) -> anyhow::Result<()> {
        if format == Self::FORMAT_PLAIN {
            for data in filtered_packages.values() {
                for entry in data {
                    let mut parts: Vec<BString> = vec![bformat!(
                        "{} matched dependency policy \"{}\"",
                        entry.package_name,
                        entry.list_name
                    )];
                    if let Some(reason) = &entry.reason {
                        parts.push(bformat!("Reason: {reason}"));
                    }
                    if let Some(url) = &entry.url {
                        parts.push(bformat!("URL: {url}"));
                    }
                    if let Some(source) = &entry.source {
                        parts.push(bformat!("Source: {source}"));
                    }
                    io.write(bformat!("{}.", implode(". ", &parts)));
                }
            }

            return Ok(());
        }

        // PHP: `$io instanceof ConsoleIO`. BufferIO extends ConsoleIO in PHP but is modeled as
        // composition here, so also unwrap it to its inner ConsoleIO.
        let io_as_console = io.as_any().downcast_ref::<ConsoleIO>().or_else(|| {
            io.as_any()
                .downcast_ref::<BufferIO>()
                .map(|buffer_io| &buffer_io.inner)
        });
        if io_as_console.is_none() {
            return Err(InvalidArgumentException::new(bformat!(
                "Cannot use table format with {}",
                get_class(&PhpMixed::Null)
            ))
            .into());
        }

        let mut table = io_as_console.unwrap().get_table();
        table
            .set_headers(vec![
                BString::from("Package").into(),
                BString::from("Versions").into(),
                BString::from("List").into(),
                BString::from("URL").into(),
                BString::from("Reason").into(),
                BString::from("ID").into(),
                BString::from("Source").into(),
            ])
            .set_column_max_width(4, 40);

        for data in filtered_packages.values() {
            for entry in data {
                let row: Vec<Cell> = [
                    entry.package_name.clone(),
                    entry.constraint.get_pretty_string(),
                    entry.list_name.clone(),
                    entry.url.clone().unwrap_or_default(),
                    entry.reason.clone().unwrap_or_default(),
                    entry.id.clone().unwrap_or_default(),
                    entry.source.clone().unwrap_or_default(),
                ]
                .iter()
                .map(|cell| ConsoleIO::sanitize(cell, true).into())
                .collect();
                table.add_row(row.into());
            }
        }

        table.render()?;

        Ok(())
    }
}

#[derive(Debug)]
pub struct ProcessAdvisoriesResult {
    pub advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
    pub ignored_advisories: IndexMap<BString, Vec<std::rc::Rc<AnySecurityAdvisory>>>,
}
