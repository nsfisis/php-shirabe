//! ref: composer/src/Composer/FilterList/FilterListAuditor.php sha1:f7815fe73b8cb80d43aff6f7a7b876f401bcc5de

use crate::filter_list::FilterListEntry;
use crate::filter_list::filter_list_provider::FilterListProviderSet;
use crate::package::{PackageInterface, PackageInterfaceHandle, base_package};
use crate::policy::{ListPolicyConfig, MalwarePolicyConfig, PolicyConfig};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, in_array_strict, ksort, preg_is_match};
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

/// `collectFilterLists()`'s `array{filter: ..., unreachableRepos: ...}`.
#[derive(Debug)]
pub struct CollectedFilterLists {
    /// packageName => listName => entries
    pub filter: IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>>,
    pub unreachable_repos: Vec<BString>,
}

#[derive(Debug, Default)]
pub struct FilterListAuditor;

impl FilterListAuditor {
    pub fn new() -> Self {
        Self
    }

    pub fn collect_filter_lists(
        &self,
        packages: &[PackageInterfaceHandle],
        provider_set: &FilterListProviderSet,
        configured_lists: &[BString],
        ignore_unreachable: bool,
    ) -> anyhow::Result<CollectedFilterLists> {
        let result = provider_set.get_matching_filter_lists(
            packages,
            configured_lists,
            ignore_unreachable,
        )?;

        let mut filter_list_map: IndexMap<
            BString,
            IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>,
        > = IndexMap::new();
        for entries in result.filter.into_values() {
            for entry in entries {
                filter_list_map
                    .entry(entry.package_name.clone())
                    .or_default()
                    .entry(entry.list_name.clone())
                    .or_default()
                    .push(entry);
            }
        }

        ksort(&mut filter_list_map);

        Ok(CollectedFilterLists {
            filter: filter_list_map,
            unreachable_repos: result.unreachable_repos,
        })
    }

    pub fn get_matching_audit_entries(
        &self,
        package: &dyn PackageInterface,
        filter_list_map: &IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>>,
        policy_config: &PolicyConfig,
    ) -> Vec<std::rc::Rc<FilterListEntry>> {
        self.matching_entries(
            package,
            filter_list_map,
            &policy_config.get_active_audit_filter_lists(),
            BStr::new("audit"),
        )
    }

    pub fn get_matching_block_entries(
        &self,
        package: &dyn PackageInterface,
        filter_list_map: &IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>>,
        policy_config: &PolicyConfig,
        block_scope: &BStr,
    ) -> Vec<std::rc::Rc<FilterListEntry>> {
        self.matching_entries(
            package,
            filter_list_map,
            &policy_config.get_active_block_filter_lists(block_scope),
            BStr::new("block"),
        )
    }

    fn matching_entries(
        &self,
        package: &dyn PackageInterface,
        filter_list_map: &IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>>,
        active_list_configs: &IndexMap<BString, &dyn ListPolicyConfig>,
        operation: &BStr,
    ) -> Vec<std::rc::Rc<FilterListEntry>> {
        if package.as_root_package_interface().is_some() || filter_list_map.is_empty() {
            return Vec::new();
        }

        let filtered_map;
        let mut filter_list_map = filter_list_map;
        if let Some(malware) = active_list_configs
            .get(MalwarePolicyConfig::NAME)
            .and_then(|list| list.as_malware())
        {
            filtered_map = self.apply_malware_ignore_source(filter_list_map, malware);
            filter_list_map = &filtered_map;
        }

        let mut matching_entries = Vec::new();
        let mut all_package_names: Vec<BString> = Vec::new();
        for active_list_config in active_list_configs.values() {
            all_package_names.extend(
                active_list_config
                    .get_ignore_for_operation(operation)
                    .into_keys(),
            );
        }
        let all_ignored_package_names_regex =
            base_package::package_names_to_regexp(&all_package_names, BStr::new("{^(?:%s)$}iD"));
        let package_constraint: AnyConstraint =
            SimpleConstraint::new("==", package.get_version().to_owned(), None).into();

        for package_name in package.get_names(false) {
            let Some(package_map) = filter_list_map.get(&package_name) else {
                continue;
            };

            let mut package_entries: IndexMap<&BString, &Vec<std::rc::Rc<FilterListEntry>>> =
                package_map
                    .iter()
                    .filter(|(list_name, _)| active_list_configs.contains_key(*list_name))
                    .collect();
            if preg_is_match(&all_ignored_package_names_regex, &package_name) {
                package_entries.retain(|list_name, _| {
                    !self.is_package_ignored(
                        package_name.as_ref(),
                        &package_constraint,
                        active_list_configs[*list_name],
                        operation,
                    )
                });
            }

            for entries in package_entries.values() {
                for entry in entries.iter() {
                    if entry.constraint.matches(&package_constraint) {
                        matching_entries.push(entry.clone());
                    }
                }
            }
        }

        matching_entries
    }

    fn is_package_ignored(
        &self,
        package_name: &BStr,
        package_constraint: &AnyConstraint,
        list_config: &dyn ListPolicyConfig,
        operation: &BStr,
    ) -> bool {
        for ignore_package_rules in list_config.get_ignore_for_operation(operation).values() {
            for ignore_package_rule in ignore_package_rules {
                if preg_is_match(&ignore_package_rule.package_name_regex, package_name)
                    && ignore_package_rule.constraint.matches(package_constraint)
                {
                    return true;
                }
            }
        }

        false
    }

    /// Drop malware-list entries whose `source` is listed in `policy.malware.ignore-source`.
    fn apply_malware_ignore_source(
        &self,
        filter_list_map: &IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>>,
        malware_policy_config: &MalwarePolicyConfig,
    ) -> IndexMap<BString, IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        let ignore_source = &malware_policy_config.ignore_source;
        let mut filter_list_map = filter_list_map.clone();
        if ignore_source.is_empty() {
            return filter_list_map;
        }

        let package_names: Vec<BString> = filter_list_map.keys().cloned().collect();
        for package_name in package_names {
            let entries = &filter_list_map[&package_name];
            let Some(malware_entries) = entries.get(MalwarePolicyConfig::NAME) else {
                continue;
            };

            let package_entries: Vec<std::rc::Rc<FilterListEntry>> = malware_entries
                .iter()
                .filter(|malware_entry| {
                    let source = match &malware_entry.source {
                        Some(source) => PhpMixed::string(source.clone()),
                        None => PhpMixed::Null,
                    };
                    !in_array_strict(source, ignore_source)
                })
                .cloned()
                .collect();

            let entries = filter_list_map.get_mut(&package_name).unwrap();
            if !package_entries.is_empty() {
                entries.insert(BString::from(MalwarePolicyConfig::NAME), package_entries);
            } else {
                entries.shift_remove(MalwarePolicyConfig::NAME);
                if entries.is_empty() {
                    filter_list_map.shift_remove(&package_name);
                }
            }
        }

        filter_list_map
    }
}
