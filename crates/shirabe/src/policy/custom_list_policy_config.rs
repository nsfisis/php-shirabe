//! ref: composer/src/Composer/Policy/CustomListPolicyConfig.php sha1:6b5c931b12c84ec947c7cdaa47ad7df0f017a6b0

use crate::filter_list::source::{SourceValidator, UrlSource};
use crate::policy::IgnorePackageRule;
use crate::policy::list_policy_config::{
    self, ListPolicyConfig, ListPolicyConfigBase, base_should_block,
};
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    PhpMixed, UnexpectedValueException, array_entries, bformat, get_or, implode, json_encode,
    string_arg,
};
use shirabe_semver::VersionParser;

#[derive(Debug, Clone)]
pub struct CustomListPolicyConfig {
    pub(crate) inner: ListPolicyConfigBase,
    pub block_scope: BString,
    /// URL sources for custom lists.
    pub sources: Vec<UrlSource>,
}

impl CustomListPolicyConfig {
    pub fn new(
        name: BString,
        block: bool,
        audit: BString,
        block_scope: BString,
        ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
        sources: Vec<UrlSource>,
    ) -> Self {
        Self {
            inner: ListPolicyConfigBase::new(name, block, audit, ignore),
            block_scope,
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

        // Reject unknown values: the global config's schema check only warns, and a typo would silently disable blocking
        let default_block_scope = PhpMixed::string(list_policy_config::BLOCK_SCOPE_UPDATE);
        let block_scope = get_or(list_config, "block-scope", &default_block_scope);
        let Some(block_scope) = block_scope
            .as_string()
            .filter(|block_scope| list_policy_config::AVAILABLE_BLOCK_SCOPES.contains(block_scope))
        else {
            return Err(UnexpectedValueException::new(bformat!(
                "Invalid block-scope for policy list \"{}\": expected one of \"{}\", got {}.",
                list_name,
                implode("\", \"", &list_policy_config::AVAILABLE_BLOCK_SCOPES),
                json_encode(block_scope).unwrap_or_default()
            ))
            .into());
        };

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
            block_scope.to_owned(),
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
            BString::from(list_policy_config::BLOCK_SCOPE_UPDATE),
            IndexMap::new(),
            Vec::new(),
        )
    }
}

impl ListPolicyConfig for CustomListPolicyConfig {
    fn base(&self) -> &ListPolicyConfigBase {
        &self.inner
    }

    /// Custom lists opt into install-time pool filtering via the base-class hook,
    /// so a `block-scope` of `install` or `all` is honoured during `composer install`.
    /// The per-list `block-scope` config field narrows the decision inside shouldBlock().
    fn supports_install_block_scope(&self) -> bool {
        true
    }

    fn should_block(&self, block_scope: &BStr) -> bool {
        // Defer the "is this list enabled at all + supports this scope?" question
        // to the base class; only the per-list `block-scope` narrowing is list-specific.
        if !base_should_block(self, block_scope) {
            return false;
        }

        self.block_scope == list_policy_config::BLOCK_SCOPE_ALL || self.block_scope == block_scope
    }

    fn with_blocking_disabled(&self) -> Self {
        Self::new(
            self.inner.name.clone(),
            false,
            self.inner.audit.clone(),
            self.block_scope.clone(),
            self.inner.ignore.clone(),
            self.sources.clone(),
        )
    }

    fn with_audit(&self, audit: BString) -> Self {
        Self::new(
            self.inner.name.clone(),
            self.inner.block,
            audit,
            self.block_scope.clone(),
            self.inner.ignore.clone(),
            self.sources.clone(),
        )
    }
}
