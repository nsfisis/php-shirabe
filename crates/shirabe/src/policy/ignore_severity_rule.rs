//! ref: composer/src/Composer/Policy/IgnoreSeverityRule.php sha1:c25926310ca4178bc3a735276a2086f1b2e63681

use crate::policy::{ArrayKey, array_arg, bool_arg, get_or, opt_string_arg};
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, UnexpectedValueException, bformat, get_debug_type};

/// Ignore rule for a severity level (low, medium, high, critical).
#[derive(Debug, Clone)]
pub struct IgnoreSeverityRule {
    pub severity: BString,
    pub reason: Option<BString>,
    pub on_block: bool,
    pub on_audit: bool,
}

impl IgnoreSeverityRule {
    pub fn new(severity: BString, reason: Option<BString>, on_block: bool, on_audit: bool) -> Self {
        Self {
            severity,
            reason,
            on_block,
            on_audit,
        }
    }

    /// Parse an ignore-severity map from config.
    ///
    /// Supports:
    /// - "low": "reason"
    /// - "low": {"on-block": false, "reason": "..."}
    /// - "low": null
    /// - ["low", "medium"]
    pub fn parse_ignore_severity_map(config: &PhpMixed) -> anyhow::Result<IndexMap<BString, Self>> {
        let config = array_arg(
            config,
            "Composer\\Policy\\IgnoreSeverityRule::parseIgnoreSeverityMap",
            1,
            "config",
        )?;
        let mut rules = IndexMap::new();

        for (key, value) in config {
            let key = match key {
                ArrayKey::Int(index) => {
                    let PhpMixed::String(value) = value else {
                        return Err(UnexpectedValueException::new(bformat!(
                            "Invalid ignore-severity entry at index {}: expected a severity string, got {}.",
                            index,
                            get_debug_type(value)
                        ))
                        .into());
                    };
                    rules.insert(value.clone(), Self::new(value.clone(), None, true, true));
                    continue;
                }
                ArrayKey::String(key) => key.to_owned(),
            };

            match value {
                PhpMixed::Null => {
                    rules.insert(key.clone(), Self::new(key, None, true, true));
                }
                PhpMixed::String(reason) => {
                    rules.insert(
                        key.clone(),
                        Self::new(key, Some(reason.clone()), true, true),
                    );
                }
                PhpMixed::List(_) | PhpMixed::Array(_) => {
                    let null = PhpMixed::Null;
                    let r#true = PhpMixed::Bool(true);
                    let constructor = "Composer\\Policy\\IgnoreSeverityRule::__construct";
                    let rule = Self::new(
                        key.clone(),
                        opt_string_arg(get_or(value, "reason", &null), constructor, 2, "reason")?,
                        bool_arg(
                            get_or(value, "on-block", &r#true),
                            constructor,
                            3,
                            "onBlock",
                        )?,
                        bool_arg(
                            get_or(value, "on-audit", &r#true),
                            constructor,
                            4,
                            "onAudit",
                        )?,
                    );
                    rules.insert(key, rule);
                }
                other => {
                    return Err(UnexpectedValueException::new(bformat!(
                        "Invalid ignore-severity entry for \"{}\": value of type {} is not a supported shape. Expected null, a reason string, or a rule object.",
                        key,
                        get_debug_type(other)
                    ))
                    .into());
                }
            }
        }

        Ok(rules)
    }
}
