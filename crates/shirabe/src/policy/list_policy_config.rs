//! ref: composer/src/Composer/Policy/ListPolicyConfig.php sha1:e13939183daed4e1c059e1e939c030975f8c3953

use crate::policy::{
    ArrayKey, IgnoreIdRule, IgnorePackageRule, MalwarePolicyConfig, array_arg, get_or,
    opt_string_arg,
};
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_php_shim::{
    InvalidArgumentException, PhpMixed, ToPhpString as _, bformat, explode, get_debug_type,
    php_str, trim,
};
use shirabe_semver::VersionParser;
use shirabe_semver::constraint::MatchAllConstraint;

pub const AUDIT_IGNORE: &BStr = php_str(b"ignore");
pub const AUDIT_REPORT: &BStr = php_str(b"report");
pub const AUDIT_FAIL: &BStr = php_str(b"fail");

pub const AUDITS: [&BStr; 3] = [AUDIT_IGNORE, AUDIT_REPORT, AUDIT_FAIL];

/// "update" = block during update/require only
/// "install" = block during install only
/// "all" = block during both
pub const BLOCK_SCOPE_UPDATE: &BStr = php_str(b"update");
pub const BLOCK_SCOPE_INSTALL: &BStr = php_str(b"install");
pub const BLOCK_SCOPE_ALL: &BStr = php_str(b"all");

pub const AVAILABLE_BLOCK_SCOPES: [&BStr; 3] =
    [BLOCK_SCOPE_UPDATE, BLOCK_SCOPE_INSTALL, BLOCK_SCOPE_ALL];

/// The properties of the abstract `ListPolicyConfig`, which every list embeds.
#[derive(Debug, Clone)]
pub struct ListPolicyConfigBase {
    /// List name
    pub name: BString,
    /// Whether this list blocks matching versions during update/require — and during install for
    /// lists that opt into install-time blocking via supportsInstallBlockScope().
    pub block: bool,
    /// How composer audit treats matches from this list
    pub audit: BString,
    /// Package-level ignore rules
    pub ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
}

impl ListPolicyConfigBase {
    pub fn new(
        name: BString,
        block: bool,
        audit: BString,
        ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
    ) -> Self {
        Self {
            name,
            block,
            audit,
            ignore,
        }
    }
}

/// Configuration for a single policy list (advisories, malware, abandoned, or custom).
///
/// Every list follows the same skeleton:
/// - block: bool
/// - audit: self::AUDIT_*
/// - ignore: IgnorePackageRule[]
pub trait ListPolicyConfig: std::fmt::Debug {
    fn base(&self) -> &ListPolicyConfigBase;

    fn name(&self) -> &BStr {
        self.base().name.as_bstr()
    }

    fn block(&self) -> bool {
        self.base().block
    }

    fn audit(&self) -> &BStr {
        self.base().audit.as_bstr()
    }

    fn ignore(&self) -> &IndexMap<BString, Vec<IgnorePackageRule>> {
        &self.base().ignore
    }

    fn supports_install_block_scope(&self) -> bool {
        false
    }

    /// Whether blocking applies to a given command context.
    ///
    /// Lists that do not opt into install-time blocking via supportsInstallBlockScope()
    /// are never active for BLOCK_SCOPE_INSTALL — even if `block` is true.
    fn should_block(&self, block_scope: &BStr) -> bool {
        base_should_block(self, block_scope)
    }

    /// `$list instanceof MalwarePolicyConfig`.
    fn as_malware(&self) -> Option<&MalwarePolicyConfig> {
        None
    }

    /// Get ignore rules filtered for a specific operation.
    fn get_ignore_for_operation(
        &self,
        operation: &BStr,
    ) -> IndexMap<BString, Vec<IgnorePackageRule>> {
        IgnorePackageRule::filter_by_operation(self.ignore(), operation)
    }

    /// Flatten the package-name ignore rules into a `<packageName, mergedReason>` map for the given operation.
    ///
    /// When several rules apply to the same package, their reasons are merged with `mergeReason()`
    /// so a non-null reason is never silently dropped by a later null rule.
    fn get_flat_ignore_for_operation(
        &self,
        operation: &BStr,
    ) -> IndexMap<BString, Option<BString>> {
        let mut result = IndexMap::new();
        for (package_name, rules) in self.ignore() {
            for rule in rules {
                if (operation == "block" && rule.on_block)
                    || (operation == "audit" && rule.on_audit)
                {
                    let merged = merge_reason(&result, package_name.as_ref(), rule.reason.as_ref());
                    result.insert(package_name.clone(), merged);
                }
            }
        }

        result
    }

    fn with_blocking_disabled(&self) -> Self
    where
        Self: Sized;

    fn with_audit(&self, audit: BString) -> Self
    where
        Self: Sized;
}

/// The body of `ListPolicyConfig::shouldBlock`, which its subclasses call as
/// `parent::shouldBlock()`.
pub fn base_should_block(this: &(impl ListPolicyConfig + ?Sized), block_scope: &BStr) -> bool {
    if !this.block() {
        return false;
    }

    if block_scope == BLOCK_SCOPE_INSTALL && !this.supports_install_block_scope() {
        return false;
    }

    true
}

/// Merge a new reason for a key into an existing flat reason map.
///
/// Without merging, the last rule's reason silently overwrites earlier ones; this helper
/// preserves all non-null reasons by joining unique values with "; ".
pub(crate) fn merge_reason(
    map: &IndexMap<BString, Option<BString>>,
    key: &BStr,
    new_reason: Option<&BString>,
) -> Option<BString> {
    let Some(existing) = map.get(key) else {
        return new_reason.cloned();
    };

    let Some(new_reason) = new_reason else {
        return existing.clone();
    };
    let Some(existing) = existing else {
        return Some(new_reason.clone());
    };
    if existing == new_reason {
        return Some(existing.clone());
    }

    // Avoid re-appending if newReason is already part of a previously merged value
    let parts: Vec<BString> = explode(";", existing).into_iter().map(trim).collect();
    if parts.contains(new_reason) {
        return Some(existing.clone());
    }

    Some(bformat!("{}; {}", existing, new_reason))
}

/// The ignore rules `parseLegacyAuditIgnore()` splits the legacy `audit.ignore` config into.
#[derive(Debug)]
pub(crate) struct LegacyAuditIgnore {
    pub packages: IndexMap<BString, Vec<IgnorePackageRule>>,
    pub ids: IndexMap<BString, IgnoreIdRule>,
}

/// Parse the legacy audit.ignore format which mixed advisory IDs and package names.
///
/// Advisory IDs look like CVE-*, GHSA-*, or contain no '/'.
/// Package names contain '/'.
pub(crate) fn parse_legacy_audit_ignore(
    config: &PhpMixed,
    _parser: &VersionParser,
) -> anyhow::Result<LegacyAuditIgnore> {
    let config = array_arg(
        config,
        "Composer\\Policy\\ListPolicyConfig::parseLegacyAuditIgnore",
        1,
        "config",
    )?;
    let mut packages: IndexMap<BString, Vec<IgnorePackageRule>> = IndexMap::new();
    let mut ids = IndexMap::new();

    for (key, value) in config {
        // Determine the identifier
        let id = match key {
            ArrayKey::Int(_) => value.to_php_string(),
            ArrayKey::String(key) => key.to_owned(),
        };

        // Detect if this is a package name (contains /) or an advisory ID
        let is_package_name = id.contains(&b'/');

        // Parse the apply/reason from old format
        let parsed = parse_legacy_single_ignore(key, value)?;

        if is_package_name {
            let reason = opt_string_arg(
                &parsed.reason,
                "Composer\\Policy\\IgnorePackageRule::__construct",
                3,
                "reason",
            )?;
            packages
                .entry(id.clone())
                .or_default()
                .push(IgnorePackageRule::new(
                    id,
                    MatchAllConstraint::new(None).into(),
                    reason,
                    parsed.on_block,
                    parsed.on_audit,
                ));
        } else {
            let reason = opt_string_arg(
                &parsed.reason,
                "Composer\\Policy\\IgnoreIdRule::__construct",
                2,
                "reason",
            )?;
            ids.insert(
                id.clone(),
                IgnoreIdRule::new(id, reason, parsed.on_block, parsed.on_audit),
            );
        }
    }

    Ok(LegacyAuditIgnore { packages, ids })
}

/// Parse the legacy ignore format that used "apply": "audit|block|all".
pub(crate) fn parse_legacy_ignore_with_apply(
    config: &PhpMixed,
) -> anyhow::Result<IndexMap<BString, Vec<IgnorePackageRule>>> {
    let config = array_arg(
        config,
        "Composer\\Policy\\ListPolicyConfig::parseLegacyIgnoreWithApply",
        1,
        "config",
    )?;
    let mut result = IndexMap::new();
    for (key, value) in config {
        let package_name = match key {
            ArrayKey::Int(_) => value.to_php_string(),
            ArrayKey::String(key) => key.to_owned(),
        };
        let parsed = parse_legacy_single_ignore(key, value)?;
        let reason = opt_string_arg(
            &parsed.reason,
            "Composer\\Policy\\IgnorePackageRule::__construct",
            3,
            "reason",
        )?;
        result.insert(
            package_name.clone(),
            vec![IgnorePackageRule::new(
                package_name,
                MatchAllConstraint::new(None).into(),
                reason,
                parsed.on_block,
                parsed.on_audit,
            )],
        );
    }

    Ok(result)
}

#[derive(Debug)]
pub(crate) struct LegacySingleIgnore {
    /// Untyped in PHP: it is checked by the `?string $reason` parameter it is passed to.
    pub reason: PhpMixed,
    pub on_block: bool,
    pub on_audit: bool,
}

/// Parse a single entry from the legacy ignore format.
pub(crate) fn parse_legacy_single_ignore(
    key: ArrayKey<'_>,
    value: &PhpMixed,
) -> anyhow::Result<LegacySingleIgnore> {
    let mut reason = PhpMixed::Null;
    let mut on_block = true;
    let mut on_audit = true;

    match (key, value) {
        (ArrayKey::Int(_), PhpMixed::String(_)) => {
            // Simple: ['CVE-123']
        }
        (_, PhpMixed::String(value)) => {
            // With reason: ['CVE-123' => 'reason']
            reason = PhpMixed::String(value.clone());
        }
        (_, PhpMixed::List(_) | PhpMixed::Array(_)) => {
            // Detailed: ['CVE-123' => ['apply' => '...', 'reason' => '...']]
            let all = PhpMixed::string("all");
            let null = PhpMixed::Null;
            let apply = get_or(value, "apply", &all);
            reason = get_or(value, "reason", &null).clone();
            let apply = match apply {
                PhpMixed::String(apply)
                    if ["audit", "block", "all"].iter().any(|a| apply == *a) =>
                {
                    apply
                }
                _ => {
                    return Err(InvalidArgumentException::new(bformat!(
                        "Invalid 'apply' value for '{}': {}. Expected 'audit', 'block', or 'all'.",
                        key.to_php_string(),
                        match apply {
                            PhpMixed::String(apply) => apply.clone(),
                            other => get_debug_type(other),
                        }
                    ))
                    .into());
                }
            };
            on_block = apply == "block" || apply == "all";
            on_audit = apply == "audit" || apply == "all";
        }
        _ => {}
    }

    Ok(LegacySingleIgnore {
        reason,
        on_block,
        on_audit,
    })
}
