//! ref: composer/src/Composer/FilterList/FilterListEntryBuilder.php sha1:aa90a1605401356150becd82866ae1e0d6738c52

use crate::filter_list::FilterListEntry;
use crate::package::version::VersionParser;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    ArrayKey, PhpMixed, TypeError, array_entries, bformat, get_debug_type, isset,
};
use shirabe_semver::constraint::AnyConstraint;

/// Builds FilterListEntry objects from raw JSON dicts grouped by list name and drops entries
/// that do not match the supplied package constraint map.
#[derive(Debug)]
pub struct FilterListEntryBuilder {
    version_parser: VersionParser,
}

impl FilterListEntryBuilder {
    pub fn new(version_parser: Option<VersionParser>) -> Self {
        Self {
            version_parser: version_parser.unwrap_or_default(),
        }
    }

    /// `$rawByList`: list name => raw entry dicts.
    ///
    /// `$defaultPackage`: when the raw entries omit a "package" field (e.g. per-package
    /// metadata files where the package is implicit from the URL), use this as the package name.
    pub fn build(
        &self,
        raw_by_list: &PhpMixed,
        package_constraint_map: &IndexMap<BString, AnyConstraint>,
        default_package: Option<&BStr>,
    ) -> anyhow::Result<IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>> {
        let raw_by_list = array_entries(raw_by_list).ok_or_else(|| {
            TypeError::new(bformat!(
                "The filter lists must be an array, got {}.",
                get_debug_type(raw_by_list)
            ))
        })?;
        let mut result: IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>> = IndexMap::new();
        for (list_name, entries) in raw_by_list {
            let ArrayKey::String(list_name) = list_name else {
                continue;
            };
            let Some(entries) = array_entries(entries) else {
                continue;
            };
            for (_, data) in entries {
                if !matches!(data, PhpMixed::List(_) | PhpMixed::Array(_)) {
                    continue;
                }

                if !isset(data, "constraint") {
                    continue;
                }

                let mut data = data.clone();
                if !isset(&data, "package") {
                    let Some(default_package) = default_package else {
                        continue;
                    };

                    let Some(map) = data.as_array_mut() else {
                        // A list has no "constraint" key, so it never gets here.
                        unreachable!("an array with a \"constraint\" key is a map");
                    };
                    map.insert("package".into(), PhpMixed::string(default_package));
                }

                let entry = FilterListEntry::create(list_name, &data, &self.version_parser)?;

                let Some(package_constraint) = package_constraint_map.get(&entry.package_name)
                else {
                    continue;
                };

                if !entry.constraint.matches(package_constraint) {
                    continue;
                }

                result
                    .entry(list_name.to_owned())
                    .or_default()
                    .push(std::rc::Rc::new(entry));
            }
        }

        Ok(result)
    }
}
