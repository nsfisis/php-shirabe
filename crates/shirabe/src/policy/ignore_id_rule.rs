//! ref: composer/src/Composer/Policy/IgnoreIdRule.php sha1:743cda68f4feff14868d83c5d2e3073569d99b3a

use crate::policy::{ArrayKey, array_arg, bool_arg, get_or, opt_string_arg};
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, UnexpectedValueException, bformat, get_debug_type};

/// Ignore rule for a specific advisory ID (CVE, GHSA, etc).
#[derive(Debug, Clone)]
pub struct IgnoreIdRule {
    pub id: BString,
    pub reason: Option<BString>,
    pub on_block: bool,
    pub on_audit: bool,
}

impl IgnoreIdRule {
    pub fn new(id: BString, reason: Option<BString>, on_block: bool, on_audit: bool) -> Self {
        Self {
            id,
            reason,
            on_block,
            on_audit,
        }
    }

    /// Parse an ignore-id map from config.
    ///
    /// Supports:
    /// - "CVE-123": "reason"
    /// - "CVE-123": {"on-block": false, "reason": "..."}
    /// - "CVE-123": null
    pub fn parse_ignore_id_map(config: &PhpMixed) -> anyhow::Result<IndexMap<BString, Self>> {
        let config = array_arg(
            config,
            "Composer\\Policy\\IgnoreIdRule::parseIgnoreIdMap",
            1,
            "config",
        )?;
        let mut rules = IndexMap::new();

        for (key, value) in config {
            let key = match key {
                ArrayKey::Int(index) => {
                    let PhpMixed::String(value) = value else {
                        return Err(UnexpectedValueException::new(bformat!(
                            "Invalid ignore-id entry at index {}: expected an advisory ID string, got {}.",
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
                    let constructor = "Composer\\Policy\\IgnoreIdRule::__construct";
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
                        "Invalid ignore-id entry for \"{}\": value of type {} is not a supported shape. Expected null, a reason string, or a rule object.",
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
