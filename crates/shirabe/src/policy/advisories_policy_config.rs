//! ref: composer/src/Composer/Policy/AdvisoriesPolicyConfig.php sha1:4e93fb42a58d007b6d4b07271ba1560266c8dab1

use crate::policy::list_policy_config::{
    self, ListPolicyConfig, ListPolicyConfigBase, merge_reason, parse_legacy_audit_ignore,
    parse_legacy_single_ignore,
};
use crate::policy::{
    ArrayKey, IgnoreIdRule, IgnorePackageRule, IgnoreSeverityRule, array_arg, bool_arg, get_or,
    is_empty_array, isset, opt_string_arg, string_arg,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, ToPhpString as _, php_str};
use shirabe_semver::VersionParser;

#[derive(Debug, Clone)]
pub struct AdvisoriesPolicyConfig {
    pub(crate) inner: ListPolicyConfigBase,
    pub ignore_id: IndexMap<BString, IgnoreIdRule>,
    pub ignore_severity: IndexMap<BString, IgnoreSeverityRule>,
}

impl AdvisoriesPolicyConfig {
    pub const NAME: &'static BStr = php_str(b"advisories");

    pub fn new(
        block: bool,
        audit: BString,
        ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
        ignore_id: IndexMap<BString, IgnoreIdRule>,
        ignore_severity: IndexMap<BString, IgnoreSeverityRule>,
    ) -> Self {
        Self {
            inner: ListPolicyConfigBase::new(BString::from(Self::NAME), block, audit, ignore),
            ignore_id,
            ignore_severity,
        }
    }

    /// Get ignore-id rules filtered for a specific operation (advisories only).
    ///
    /// Keyed by advisory/CVE ID => reason
    pub fn get_ignore_id_for_operation(
        &self,
        operation: &BStr,
    ) -> IndexMap<BString, Option<BString>> {
        let mut result = IndexMap::new();
        for (id, rule) in &self.ignore_id {
            if (operation == "block" && rule.on_block) || (operation == "audit" && rule.on_audit) {
                result.insert(id.clone(), rule.reason.clone());
            }
        }

        result
    }

    /// Get the flat ignore-list for a specific operation, combining `ignore-id` rules with
    /// package-name `ignore` rules.
    ///
    /// The Auditor's flat <id|pkgName, reason> shape predates the structured rule format;
    /// this method preserves backwards compatibility for that consumer while keeping the
    /// structured rules as the single source of truth.
    ///
    /// Keyed by advisory ID or package name => reason
    pub fn get_ignore_list_for_operation(
        &self,
        operation: &BStr,
    ) -> IndexMap<BString, Option<BString>> {
        let mut result = self.get_ignore_id_for_operation(operation);

        for (package_name, reason) in self.get_flat_ignore_for_operation(operation) {
            let merged = merge_reason(&result, package_name.as_ref(), reason.as_ref());
            result.insert(package_name, merged);
        }

        result
    }

    /// Get ignore-severity rules filtered for a specific operation (advisories only).
    ///
    /// Keyed by severity => reason
    pub fn get_ignore_severity_for_operation(
        &self,
        operation: &BStr,
    ) -> IndexMap<BString, Option<BString>> {
        let mut result = IndexMap::new();
        for (severity, rule) in &self.ignore_severity {
            if (operation == "block" && rule.on_block) || (operation == "audit" && rule.on_audit) {
                result.insert(severity.clone(), rule.reason.clone());
            }
        }

        result
    }

    /// Merge an audit-scoped list of severity overrides (e.g. from a CLI
    /// --ignore-severity flag) into the existing severity rules. Existing
    /// rules win on overlap so any reason configured in policy survives.
    pub fn with_ignore_severity(&self, severities: &[BString]) -> Self {
        let mut ignore_severity = self.ignore_severity.clone();
        for severity in severities {
            if !ignore_severity.contains_key(severity) {
                ignore_severity.insert(
                    severity.clone(),
                    IgnoreSeverityRule::new(severity.clone(), None, false, true),
                );
            }
        }

        Self::new(
            self.inner.block,
            self.inner.audit.clone(),
            self.inner.ignore.clone(),
            self.ignore_id.clone(),
            ignore_severity,
        )
    }

    pub fn from_raw_config(
        policy_config: &PhpMixed,
        audit_config: &PhpMixed,
        parser: &VersionParser,
    ) -> anyhow::Result<Self> {
        let constructor = "Composer\\Policy\\AdvisoriesPolicyConfig::__construct";
        let empty = PhpMixed::Array(IndexMap::new());

        if !isset(policy_config, Self::NAME) && !is_empty_array(audit_config) {
            let legacy_ignore =
                parse_legacy_audit_ignore(get_or(audit_config, "ignore", &empty), parser)?;

            return Ok(Self::new(
                bool_arg(
                    get_or(audit_config, "block-insecure", &PhpMixed::Bool(true)),
                    constructor,
                    1,
                    "block",
                )?,
                BString::from(list_policy_config::AUDIT_FAIL),
                legacy_ignore.packages,
                legacy_ignore.ids,
                Self::parse_legacy_severity_with_apply(get_or(
                    audit_config,
                    "ignore-severity",
                    &empty,
                ))?,
            ));
        }

        let advisory_config = get_or(policy_config, Self::NAME, &empty);
        if matches!(advisory_config, PhpMixed::Bool(false)) {
            return Ok(Self::disabled());
        }

        let advisory_config = match advisory_config {
            PhpMixed::List(_) | PhpMixed::Array(_) => advisory_config,
            _ => &empty,
        };

        Ok(Self::new(
            get_or(advisory_config, "block", &PhpMixed::Bool(true)).to_bool(),
            string_arg(
                get_or(
                    advisory_config,
                    "audit",
                    &PhpMixed::string(list_policy_config::AUDIT_FAIL),
                ),
                constructor,
                2,
                "audit",
            )?,
            IgnorePackageRule::parse_ignore_map(
                get_or(advisory_config, "ignore", &empty),
                Some(parser),
            )?,
            IgnoreIdRule::parse_ignore_id_map(get_or(advisory_config, "ignore-id", &empty))?,
            IgnoreSeverityRule::parse_ignore_severity_map(get_or(
                advisory_config,
                "ignore-severity",
                &empty,
            ))?,
        ))
    }

    pub fn disabled() -> Self {
        Self::new(
            false,
            BString::from(list_policy_config::AUDIT_IGNORE),
            IndexMap::new(),
            IndexMap::new(),
            IndexMap::new(),
        )
    }

    fn parse_legacy_severity_with_apply(
        config: &PhpMixed,
    ) -> anyhow::Result<IndexMap<BString, IgnoreSeverityRule>> {
        let config = array_arg(
            config,
            "Composer\\Policy\\AdvisoriesPolicyConfig::parseLegacySeverityWithApply",
            1,
            "config",
        )?;
        let mut result = IndexMap::new();
        for (key, value) in config {
            let severity = match key {
                ArrayKey::Int(_) => value.to_php_string(),
                ArrayKey::String(key) => key.to_owned(),
            };
            let parsed = parse_legacy_single_ignore(key, value)?;
            let reason = opt_string_arg(
                &parsed.reason,
                "Composer\\Policy\\IgnoreSeverityRule::__construct",
                2,
                "reason",
            )?;
            result.insert(
                severity.clone(),
                IgnoreSeverityRule::new(severity, reason, parsed.on_block, parsed.on_audit),
            );
        }

        Ok(result)
    }
}

impl ListPolicyConfig for AdvisoriesPolicyConfig {
    fn base(&self) -> &ListPolicyConfigBase {
        &self.inner
    }

    fn with_blocking_disabled(&self) -> Self {
        Self::new(
            false,
            self.inner.audit.clone(),
            self.inner.ignore.clone(),
            self.ignore_id.clone(),
            self.ignore_severity.clone(),
        )
    }

    fn with_audit(&self, audit: BString) -> Self {
        Self::new(
            self.inner.block,
            audit,
            self.inner.ignore.clone(),
            self.ignore_id.clone(),
            self.ignore_severity.clone(),
        )
    }
}
