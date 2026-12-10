//! ref: composer/src/Composer/Policy/IgnoreUnreachable.php sha1:4d829a4ddc216c727524ef7adb7139d0a999df10

use crate::policy::list_policy_config;
use bstr::BStr;
use shirabe_php_shim::{InvalidArgumentException, PhpMixed, bformat, implode, php_str};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreUnreachable {
    pub audit: bool,
    pub install: bool,
    pub update: bool,
}

impl IgnoreUnreachable {
    pub const SCOPES: [&'static BStr; 3] =
        [php_str(b"audit"), php_str(b"install"), php_str(b"update")];

    pub fn new(audit: bool, install: bool, update: bool) -> Self {
        Self {
            audit,
            install,
            update,
        }
    }

    pub fn for_block_scope(&self, block_scope: &BStr) -> bool {
        if block_scope == list_policy_config::BLOCK_SCOPE_INSTALL {
            self.install
        } else {
            self.update
        }
    }

    #[expect(
        clippy::should_implement_trait,
        reason = "ports IgnoreUnreachable::default()"
    )]
    pub fn default() -> Self {
        Self::new(false, true, true)
    }

    pub fn all() -> Self {
        Self::new(true, true, true)
    }

    pub fn none() -> Self {
        Self::new(false, false, false)
    }

    /// Return a copy with the listed scopes flipped to true; other scopes keep
    /// their current value. Requires at least one scope so the caller has to
    /// declare which scope they are widening.
    pub fn with(&self, scopes: &[&BStr]) -> anyhow::Result<Self> {
        if scopes.is_empty() {
            return Err(InvalidArgumentException::new("At least one scope is required.").into());
        }

        let mut audit = self.audit;
        let mut install = self.install;
        let mut update = self.update;
        for &scope in scopes {
            if !Self::SCOPES.contains(&scope) {
                return Err(InvalidArgumentException::new(bformat!(
                    "Unknown scope \"{}\". Expected one of {}.",
                    scope,
                    implode(", ", &Self::SCOPES)
                ))
                .into());
            }
            if scope == "audit" {
                audit = true;
            } else if scope == "install" {
                install = true;
            } else if scope == "update" {
                update = true;
            }
        }

        Ok(Self::new(audit, install, update))
    }

    pub fn from_raw_policy_config(config: &PhpMixed) -> Self {
        let ignore_unreachable = match config.get("ignore-unreachable") {
            Some(PhpMixed::Null) | None => return Self::default(),
            Some(value) => value,
        };

        if let PhpMixed::List(_) | PhpMixed::Array(_) = ignore_unreachable {
            let values = ignore_unreachable.values();
            let contains = |scope: &[u8]| {
                values
                    .iter()
                    .any(|v| matches!(v, PhpMixed::String(s) if s == scope))
            };
            return Self::new(
                contains(b"audit"),
                contains(b"install"),
                contains(b"update"),
            );
        }

        if ignore_unreachable.to_bool() {
            Self::all()
        } else {
            Self::none()
        }
    }

    pub fn from_raw_audit_config(audit_config: &PhpMixed) -> Self {
        if audit_config
            .get("ignore-unreachable")
            .is_some_and(|v| !v.is_null() && v.to_bool())
        {
            return Self::new(true, false, false);
        }

        Self::default()
    }
}
