//! ref: composer/src/Composer/Policy/AbandonedPolicyConfig.php sha1:c0e1335d4f774fa1664aa15b4508427ac4e33e18

use crate::policy::IgnorePackageRule;
use crate::policy::list_policy_config::{
    self, ListPolicyConfig, ListPolicyConfigBase, parse_legacy_ignore_with_apply,
};
use crate::policy::setting::{bool_setting, string_setting};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{PhpMixed, get_or, is_empty_array, isset, php_str};
use shirabe_semver::VersionParser;

#[derive(Debug, Clone)]
pub struct AbandonedPolicyConfig {
    pub(crate) inner: ListPolicyConfigBase,
}

impl AbandonedPolicyConfig {
    pub const NAME: &'static BStr = php_str(b"abandoned");

    pub fn new(
        block: bool,
        audit: BString,
        ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
    ) -> Self {
        Self {
            inner: ListPolicyConfigBase::new(BString::from(Self::NAME), block, audit, ignore),
        }
    }

    pub fn from_raw_config(
        policy_config: &PhpMixed,
        audit_config: &PhpMixed,
        parser: &VersionParser,
    ) -> anyhow::Result<Self> {
        let empty = PhpMixed::Array(IndexMap::new());

        if !isset(policy_config, Self::NAME) && !is_empty_array(audit_config) {
            return Ok(Self::new(
                bool_setting(
                    get_or(audit_config, "block-abandoned", &PhpMixed::Bool(false)),
                    "audit.block-abandoned",
                )?,
                string_setting(
                    get_or(
                        audit_config,
                        "abandoned",
                        &PhpMixed::string(list_policy_config::AUDIT_FAIL),
                    ),
                    "audit.abandoned",
                )?,
                parse_legacy_ignore_with_apply(get_or(audit_config, "ignore-abandoned", &empty))?,
            ));
        }

        let abandoned_config = get_or(policy_config, Self::NAME, &empty);
        if matches!(abandoned_config, PhpMixed::Bool(false)) {
            return Ok(Self::disabled());
        }

        let abandoned_config = match abandoned_config {
            PhpMixed::List(_) | PhpMixed::Array(_) => abandoned_config,
            _ => &empty,
        };

        Ok(Self::new(
            get_or(abandoned_config, "block", &PhpMixed::Bool(false)).to_bool(),
            string_setting(
                get_or(
                    abandoned_config,
                    "audit",
                    &PhpMixed::string(list_policy_config::AUDIT_FAIL),
                ),
                "policy.abandoned.audit",
            )?,
            IgnorePackageRule::parse_ignore_map(
                get_or(abandoned_config, "ignore", &empty),
                Some(parser),
            )?,
        ))
    }

    pub fn disabled() -> Self {
        Self::new(
            false,
            BString::from(list_policy_config::AUDIT_IGNORE),
            IndexMap::new(),
        )
    }
}

impl ListPolicyConfig for AbandonedPolicyConfig {
    fn base(&self) -> &ListPolicyConfigBase {
        &self.inner
    }

    fn with_blocking_disabled(&self) -> Self {
        Self::new(false, self.inner.audit.clone(), self.inner.ignore.clone())
    }

    fn with_audit(&self, audit: BString) -> Self {
        Self::new(self.inner.block, audit, self.inner.ignore.clone())
    }
}
