//! ref: composer/src/Composer/Policy/IgnorePackageRule.php sha1:240e4fe03f2bb186f33ba8d910099444fb85b84c

use crate::package::base_package;
use crate::policy::{ArrayKey, array_arg, array_entries, bool_arg, get_or, opt_string_arg};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    PhpMixed, ToPhpString as _, UnexpectedValueException, bformat, get_debug_type,
};
use shirabe_semver::VersionParser;
use shirabe_semver::constraint::{AnyConstraint, MatchAllConstraint};

/// A unified ignore rule for policy lists.
///
/// Supports:
/// - package name (with wildcard)
/// - optional version constraint
/// - on-block/on-audit scoping
#[derive(Debug, Clone)]
pub struct IgnorePackageRule {
    /// Package name pattern (may contain wildcards)
    pub package_name: BString,
    pub constraint: AnyConstraint,
    pub reason: Option<BString>,
    pub on_block: bool,
    pub on_audit: bool,
    /// Regex for matching package names
    pub package_name_regex: BString,
}

impl IgnorePackageRule {
    pub fn new(
        package_name: BString,
        constraint: AnyConstraint,
        reason: Option<BString>,
        on_block: bool,
        on_audit: bool,
    ) -> Self {
        let package_name_regex = base_package::package_name_to_regexp(&package_name);
        Self {
            package_name,
            constraint,
            reason,
            on_block,
            on_audit,
            package_name_regex,
        }
    }

    /// Parse an ignore map from config into IgnoreRule objects.
    ///
    /// Supports:
    /// - "vendor/pkg": "reason"
    /// - "vendor/pkg": {"constraint": "^2.0", "on-block": false, "reason": "..."}
    /// - "vendor/pkg": [{"constraint": "^1.0", ...}, {"constraint": "^3.0", ...}]
    /// - "vendor/pkg": null
    ///
    /// Keyed by package name pattern
    pub fn parse_ignore_map(
        config: &PhpMixed,
        parser: Option<&VersionParser>,
    ) -> anyhow::Result<IndexMap<BString, Vec<Self>>> {
        let config = array_arg(
            config,
            "Composer\\Policy\\IgnorePackageRule::parseIgnoreMap",
            1,
            "config",
        )?;
        let parser = parser.unwrap_or(&VersionParser);

        let mut rules: IndexMap<BString, Vec<Self>> = IndexMap::new();

        for (key, value) in config {
            // "vendor/pkg": null
            if value.is_null() {
                let key = key.to_php_string();
                rules.entry(key.clone()).or_default().push(Self::new(
                    key,
                    MatchAllConstraint::new(None).into(),
                    None,
                    true,
                    true,
                ));
                continue;
            }

            match (key, value) {
                // Simple string reason: "vendor/pkg": "reason"
                (ArrayKey::String(key), PhpMixed::String(reason)) => {
                    rules.entry(key.to_owned()).or_default().push(Self::new(
                        key.to_owned(),
                        MatchAllConstraint::new(None).into(),
                        Some(reason.clone()),
                        true,
                        true,
                    ));
                }
                // Numeric key with string value: ["vendor/pkg"]
                (ArrayKey::Int(_), PhpMixed::String(package_name)) => {
                    rules
                        .entry(package_name.clone())
                        .or_default()
                        .push(Self::new(
                            package_name.clone(),
                            MatchAllConstraint::new(None).into(),
                            None,
                            true,
                            true,
                        ));
                }
                // Array of rule objects: "vendor/pkg": [{...}, {...}]
                (ArrayKey::String(key), PhpMixed::List(_) | PhpMixed::Array(_))
                    if isset_first_element(value) =>
                {
                    for (_, rule_config) in array_entries(value).expect("checked to be an array") {
                        if !matches!(rule_config, PhpMixed::List(_) | PhpMixed::Array(_)) {
                            return Err(UnexpectedValueException::new(bformat!(
                                "Invalid ignore rule for \"{}\": expected an object, got {}.",
                                key,
                                get_debug_type(rule_config)
                            ))
                            .into());
                        }
                        let rule = Self::from_rule_object(key, rule_config, parser)?;
                        rules.entry(key.to_owned()).or_default().push(rule);
                    }
                }
                // Single rule object: "vendor/pkg": {"constraint": "...", ...}
                (ArrayKey::String(key), PhpMixed::List(_) | PhpMixed::Array(_)) => {
                    let rule = Self::from_rule_object(key, value, parser)?;
                    rules.entry(key.to_owned()).or_default().push(rule);
                }
                (key, value) => {
                    return Err(UnexpectedValueException::new(bformat!(
                        "Invalid ignore entry at key \"{}\": value of type {} is not a supported shape. Expected null, a reason string, a rule object, or a list of rule objects.",
                        key.to_php_string(),
                        get_debug_type(value)
                    ))
                    .into());
                }
            }
        }

        Ok(rules)
    }

    fn from_rule_object(
        package_name: &BStr,
        config: &PhpMixed,
        parser: &VersionParser,
    ) -> anyhow::Result<Self> {
        let constraint = match config.get("constraint") {
            Some(PhpMixed::Null) | None => MatchAllConstraint::new(None).into(),
            Some(constraint) => parser.parse_constraints(constraint.to_php_string())?,
        };

        let null = PhpMixed::Null;
        let r#true = PhpMixed::Bool(true);
        let constructor = "Composer\\Policy\\IgnorePackageRule::__construct";
        Ok(Self::new(
            package_name.to_owned(),
            constraint,
            opt_string_arg(get_or(config, "reason", &null), constructor, 3, "reason")?,
            bool_arg(
                get_or(config, "on-block", &r#true),
                constructor,
                4,
                "onBlock",
            )?,
            bool_arg(
                get_or(config, "on-audit", &r#true),
                constructor,
                5,
                "onAudit",
            )?,
        ))
    }

    /// Filter a list of IgnoreRule maps to only include rules for the given operation.
    pub fn filter_by_operation(
        rules: &IndexMap<BString, Vec<Self>>,
        operation: &BStr,
    ) -> IndexMap<BString, Vec<Self>> {
        let mut filtered: IndexMap<BString, Vec<Self>> = IndexMap::new();
        for (package_name, rule_list) in rules {
            for rule in rule_list {
                if (operation == "block" && rule.on_block)
                    || (operation == "audit" && rule.on_audit)
                {
                    filtered
                        .entry(package_name.clone())
                        .or_default()
                        .push(rule.clone());
                }
            }
        }

        filtered
    }
}

/// `isset($value[0])` on an array.
fn isset_first_element(value: &PhpMixed) -> bool {
    match value {
        PhpMixed::List(list) => list.first().is_some_and(|v| !v.is_null()),
        PhpMixed::Array(map) => map.get(b"0".as_slice()).is_some_and(|v| !v.is_null()),
        _ => false,
    }
}
