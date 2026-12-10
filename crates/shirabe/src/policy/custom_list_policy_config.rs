//! ref: composer/src/Composer/Policy/CustomListPolicyConfig.php sha1:3db1ab37d4ea6f7ee39f190a8ae613c7e236a191

use crate::filter_list::source::{SourceValidator, UrlSource};
use crate::policy::list_policy_config::{self, ListPolicyConfig, ListPolicyConfigBase};
use crate::policy::{IgnorePackageRule, array_entries, get_or, string_arg};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::PhpMixed;
use shirabe_semver::VersionParser;

#[derive(Debug, Clone)]
pub struct CustomListPolicyConfig {
    pub(crate) inner: ListPolicyConfigBase,
    /// URL sources for custom lists.
    pub sources: Vec<UrlSource>,
}

impl CustomListPolicyConfig {
    pub fn new(
        name: BString,
        block: bool,
        audit: BString,
        ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
        sources: Vec<UrlSource>,
    ) -> Self {
        Self {
            inner: ListPolicyConfigBase::new(name, block, audit, ignore),
            sources,
        }
    }

    pub fn from_raw_config(
        list_name: &BStr,
        list_config: &PhpMixed,
        parser: &VersionParser,
    ) -> anyhow::Result<Self> {
        let empty = PhpMixed::Array(IndexMap::new());

        let list_config = match list_config {
            PhpMixed::Bool(false) => return Ok(Self::disabled(list_name)),
            PhpMixed::Bool(true) => &empty,
            PhpMixed::List(_) | PhpMixed::Array(_) => list_config,
            _ => return Ok(Self::disabled(list_name)),
        };

        let mut sources = Vec::new();
        let source_validator = SourceValidator::new();
        // TODO(php-semantics): PHP's foreach over a non-array `sources` value warns, which
        // Composer's error handler turns into an exception; it is skipped here.
        for (_, source_config) in
            array_entries(get_or(list_config, "sources", &empty)).unwrap_or_default()
        {
            if let PhpMixed::List(_) | PhpMixed::Array(_) = source_config {
                sources.push(source_validator.validate(list_name, source_config)?);
            }
        }

        Ok(Self::new(
            list_name.to_owned(),
            get_or(list_config, "block", &PhpMixed::Bool(true)).to_bool(),
            string_arg(
                get_or(
                    list_config,
                    "audit",
                    &PhpMixed::string(list_policy_config::AUDIT_FAIL),
                ),
                "Composer\\Policy\\CustomListPolicyConfig::__construct",
                3,
                "audit",
            )?,
            IgnorePackageRule::parse_ignore_map(
                get_or(list_config, "ignore", &empty),
                Some(parser),
            )?,
            sources,
        ))
    }

    pub fn disabled(list_name: &BStr) -> Self {
        Self::new(
            list_name.to_owned(),
            false,
            BString::from(list_policy_config::AUDIT_IGNORE),
            IndexMap::new(),
            Vec::new(),
        )
    }
}

impl ListPolicyConfig for CustomListPolicyConfig {
    fn base(&self) -> &ListPolicyConfigBase {
        &self.inner
    }

    fn with_blocking_disabled(&self) -> Self {
        Self::new(
            self.inner.name.clone(),
            false,
            self.inner.audit.clone(),
            self.inner.ignore.clone(),
            self.sources.clone(),
        )
    }

    fn with_audit(&self, audit: BString) -> Self {
        Self::new(
            self.inner.name.clone(),
            self.inner.block,
            audit,
            self.inner.ignore.clone(),
            self.sources.clone(),
        )
    }
}
