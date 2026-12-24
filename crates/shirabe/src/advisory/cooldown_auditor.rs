//! ref: composer/src/Composer/Advisory/CooldownAuditor.php sha1:67f4a7e569260e47e01f289c4a7e6de3b6ec3363

use crate::package::PackageInterfaceHandle;
use crate::policy::CooldownPolicyConfig;
use crate::repository::PlatformRepository;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{DATE_ATOM, date_time_immutable_now, display_to_bytes, json_bytes};

/// A version still within the cooldown, as reported by `CooldownAuditor::collect()`.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CooldownPackage {
    #[serde(serialize_with = "json_bytes::str")]
    pub pretty_version: BString,
    #[serde(serialize_with = "json_bytes::str")]
    pub release_date: BString,
    #[serde(serialize_with = "json_bytes::str")]
    pub available_in: BString,
    #[serde(serialize_with = "json_bytes::str")]
    pub source: BString,
}

/// Reports installed/locked package versions whose publication is still within the
/// configured cooldown period, for `composer audit`.
///
/// This is the audit-time counterpart to [`crate::dependency_resolver::CooldownPoolFilter`].
/// It operates on a flat package list with no resolver request.
#[derive(Debug)]
pub struct CooldownAuditor {
    now: chrono::DateTime<chrono::FixedOffset>,
}

impl CooldownAuditor {
    pub fn new(now: Option<chrono::DateTime<chrono::FixedOffset>>) -> Self {
        Self {
            now: now.unwrap_or_else(date_time_immutable_now),
        }
    }

    /// Map of package name => cooldown info, for versions still within the cooldown
    pub fn collect(
        &self,
        packages: &[PackageInterfaceHandle],
        cooldown: &CooldownPolicyConfig,
    ) -> IndexMap<BString, CooldownPackage> {
        if !cooldown.has_cooldown() {
            return IndexMap::new();
        }

        let mut result = IndexMap::new();
        for package in packages {
            // Decide on the aliased package, as the block path does
            let package: PackageInterfaceHandle = match package.as_alias() {
                Some(alias) => alias.get_alias_of().into(),
                None => package.clone(),
            };

            // Mirror the block path's skips: root, platform, dev, ignored, and
            // versions without a verifiable publication date.
            if package.as_root().is_some()
                || PlatformRepository::is_platform_package(package.get_name())
                || package.is_dev()
                || cooldown.is_ignored(&package, BStr::new("audit"))
            {
                continue;
            }

            let Some(release_date) = cooldown
                .get_effective_date(&package)
                .filter(|release_date| cooldown.is_within_cooldown(release_date, &self.now))
            else {
                continue;
            };

            result.insert(
                package.get_name(),
                CooldownPackage {
                    pretty_version: package.get_pretty_version(),
                    release_date: display_to_bytes(release_date.format(DATE_ATOM)),
                    available_in: cooldown.format_time_until_available(
                        &release_date,
                        &self.now,
                        false,
                    ),
                    source: if package.get_published_date().is_some() {
                        "published-time".into()
                    } else {
                        "time".into()
                    },
                },
            );
        }

        result
    }
}
