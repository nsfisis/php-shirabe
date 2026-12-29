//! ref: composer/src/Composer/Policy/PolicyConfig.php sha1:e6cf3dc3de6564cfa83cd716428eb645c022db82

use crate::config::Config;
use crate::policy::list_policy_config::{self, ListPolicyConfig};
use crate::policy::{
    AbandonedPolicyConfig, AdvisoriesPolicyConfig, CooldownPolicyConfig, CustomListPolicyConfig,
    IgnoreUnreachable, MalwarePolicyConfig,
};
use crate::util::Platform;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    ArrayKey, PhpMixed, RuntimeException, TypeError, UnexpectedValueException, array_entries,
    bformat, implode, isset, php_str,
};
use shirabe_semver::VersionParser;

/// Unified policy configuration.
///
/// Parses config.policy (with BC support for config.audit and config.filter)
/// into a collection of ListPolicyConfig objects.
#[derive(Debug, Clone)]
pub struct PolicyConfig {
    /// Main switch — false disables all policy enforcement
    pub enabled: bool,
    pub advisories: AdvisoriesPolicyConfig,
    pub malware: MalwarePolicyConfig,
    pub abandoned: AbandonedPolicyConfig,
    pub cooldown: CooldownPolicyConfig,
    /// Custom named lists
    pub custom_lists: IndexMap<BString, CustomListPolicyConfig>,
    /// For which operations unreachable repositories and policy sources should be silently ignored
    pub ignore_unreachable: IgnoreUnreachable,
}

impl PolicyConfig {
    /// Names reserved for built-in lists — repos must not advertise these.
    pub const RESERVED_NAMES: [&'static BStr; 3] = [
        AdvisoriesPolicyConfig::NAME,
        AbandonedPolicyConfig::NAME,
        CooldownPolicyConfig::NAME,
    ];

    pub const BUILTIN_LIST_NAMES: [&'static BStr; 4] = [
        AdvisoriesPolicyConfig::NAME,
        AbandonedPolicyConfig::NAME,
        MalwarePolicyConfig::NAME,
        CooldownPolicyConfig::NAME,
    ];

    /// Names reserved for future use.
    pub const FUTURE_RESERVED_PREFIXES: [&'static BStr; 1] = [php_str(b"ignore")];

    pub const FUTURE_RESERVED_NAMES: [&'static BStr; 10] = [
        php_str(b"package"),
        php_str(b"packages"),
        php_str(b"license"),
        php_str(b"licence"),
        php_str(b"licenses"),
        php_str(b"licences"),
        php_str(b"support"),
        php_str(b"maintenance"),
        php_str(b"security"),
        php_str(b"minimum-release-age"),
    ];

    /// Keys that are not list names at the top level of the policy config.
    pub const NON_LIST_KEYS: [&'static BStr; 1] = [php_str(b"ignore-unreachable")];

    pub fn new(
        enabled: bool,
        advisories: AdvisoriesPolicyConfig,
        malware: MalwarePolicyConfig,
        abandoned: AbandonedPolicyConfig,
        cooldown: CooldownPolicyConfig,
        custom_lists: IndexMap<BString, CustomListPolicyConfig>,
        ignore_unreachable: IgnoreUnreachable,
    ) -> Self {
        Self {
            enabled,
            advisories,
            malware,
            abandoned,
            cooldown,
            custom_lists,
            ignore_unreachable,
        }
    }

    /// Returns the reason the given name collides with a future-reserved identifier
    /// (FUTURE_RESERVED_PREFIXES or FUTURE_RESERVED_NAMES), or null if it does not.
    pub fn get_future_reserved_list_name_error(list_name: &BStr) -> Option<BString> {
        for prefix in Self::FUTURE_RESERVED_PREFIXES {
            if list_name.starts_with(prefix) {
                return Some(bformat!(
                    "\"{}\" starts with reserved prefix \"{}\".",
                    list_name,
                    prefix
                ));
            }
        }

        if Self::FUTURE_RESERVED_NAMES.contains(&list_name) {
            return Some(bformat!("\"{}\" is reserved for future use.", list_name));
        }

        None
    }

    /// Reject custom-list names that collide with reserved or future-reserved
    /// identifiers (RESERVED_NAMES, FUTURE_RESERVED_NAMES, or any
    /// FUTURE_RESERVED_PREFIXES entry).
    ///
    /// In the normal fromConfig flow, built-in list keys (`advisories`, `malware`,
    /// `abandoned`) and known non-list sibling keys (`ignore-unreachable`) are
    /// filtered out before this check. The RESERVED_NAMES check is therefore
    /// defence-in-depth for `advisories` and `abandoned` if that loop skip ever
    /// changes; `malware` is intentionally absent from RESERVED_NAMES because
    /// repositories are allowed to advertise a `malware` list, so it relies
    /// solely on the loop's BUILTIN_LIST_NAMES skip.
    fn assert_custom_list_name_allowed(list_name: &BStr) -> anyhow::Result<()> {
        if Self::RESERVED_NAMES.contains(&list_name) {
            return Err(UnexpectedValueException::new(bformat!(
                "Invalid custom dependency policy name \"{}\": this name is reserved for a built-in dependency policy.",
                list_name
            ))
            .into());
        }

        if let Some(error) = Self::get_future_reserved_list_name_error(list_name) {
            return Err(UnexpectedValueException::new(bformat!(
                "Invalid custom dependency policy name: {}",
                error
            ))
            .into());
        }

        Ok(())
    }

    /// Reads config.policy with BC fallback to config.audit.
    pub fn from_config(config: &Config) -> anyhow::Result<Self> {
        let policy_raw = config.get("policy")?;
        let audit_raw = config.get("audit")?;
        let parser = VersionParser;

        // The global kill switch wins over COMPOSER_POLICY_COOLDOWN_PERIOD, so it can be set globally in CI
        if matches!(policy_raw, PhpMixed::Bool(false)) {
            return Ok(Self::new(
                false,
                AdvisoriesPolicyConfig::disabled(),
                MalwarePolicyConfig::disabled(),
                AbandonedPolicyConfig::disabled(),
                CooldownPolicyConfig::disabled(),
                IndexMap::new(),
                IgnoreUnreachable::all(),
            ));
        }

        let empty = PhpMixed::Array(IndexMap::new());
        let policy_config = match &policy_raw {
            PhpMixed::List(_) | PhpMixed::Array(_) => &policy_raw,
            _ => &empty,
        };
        let audit_config = match &audit_raw {
            PhpMixed::List(_) | PhpMixed::Array(_) => &audit_raw,
            _ => &empty,
        };

        let mut advisories =
            AdvisoriesPolicyConfig::from_raw_config(policy_config, audit_config, &parser)?;
        let mut malware = MalwarePolicyConfig::from_raw_config(policy_config, &parser)?;
        let mut abandoned =
            AbandonedPolicyConfig::from_raw_config(policy_config, audit_config, &parser)?;
        let mut cooldown = CooldownPolicyConfig::from_raw_config(policy_config, &parser)?;

        let mut custom_lists = IndexMap::new();
        for (list_name, list_config) in
            array_entries(policy_config).expect("checked to be an array")
        {
            let list_name = match list_name {
                ArrayKey::String(list_name) => {
                    if Self::BUILTIN_LIST_NAMES.contains(&list_name)
                        || Self::NON_LIST_KEYS.contains(&list_name)
                    {
                        continue;
                    }

                    Self::assert_custom_list_name_allowed(list_name)?;

                    list_name.to_owned()
                }
                ArrayKey::Int(_) => {
                    Self::assert_custom_list_name_allowed(list_name.to_php_string().as_ref())?;

                    return Err(TypeError::new(
                        "Composer\\Policy\\CustomListPolicyConfig::fromRawConfig(): Argument #1 ($listName) must be of type string, int given",
                    )
                    .into());
                }
            };

            custom_lists.insert(
                list_name.clone(),
                CustomListPolicyConfig::from_raw_config(list_name.as_ref(), list_config, &parser)?,
            );
        }

        let mut ignore_unreachable = IgnoreUnreachable::default();
        if isset(policy_config, "ignore-unreachable") {
            ignore_unreachable = IgnoreUnreachable::from_raw_policy_config(policy_config);
        } else if isset(audit_config, "ignore-unreachable") {
            ignore_unreachable = IgnoreUnreachable::from_raw_audit_config(audit_config);
        }

        let advisories_block_override =
            Platform::get_bool_env("COMPOSER_POLICY_ADVISORIES_BLOCK", None)?;
        if let Some(advisories_block_override) = advisories_block_override {
            advisories = AdvisoriesPolicyConfig::new(
                advisories_block_override,
                advisories.audit().to_owned(),
                advisories.ignore().clone(),
                advisories.ignore_id.clone(),
                advisories.ignore_severity.clone(),
            );
        }

        let malware_block_override = Platform::get_bool_env("COMPOSER_POLICY_MALWARE_BLOCK", None)?;
        if let Some(malware_block_override) = malware_block_override {
            malware = MalwarePolicyConfig::new(
                malware_block_override,
                malware.audit().to_owned(),
                malware.block_scope.clone(),
                malware.ignore().clone(),
                malware.ignore_source.clone(),
            );
        }

        // COMPOSER_POLICY_ABANDONED_BLOCK is the canonical name following the
        // COMPOSER_POLICY_<LIST>_BLOCK pattern; COMPOSER_SECURITY_BLOCKING_ABANDONED
        // is the legacy alias and only applies when the canonical var is unset.
        let abandoned_block_override =
            match Platform::get_bool_env("COMPOSER_POLICY_ABANDONED_BLOCK", None)? {
                Some(value) => Some(value),
                None => Platform::get_bool_env("COMPOSER_SECURITY_BLOCKING_ABANDONED", None)?,
            };
        if let Some(abandoned_block_override) = abandoned_block_override {
            abandoned = AbandonedPolicyConfig::new(
                abandoned_block_override,
                abandoned.audit().to_owned(),
                abandoned.ignore().clone(),
            );
        }

        if let Some(audit_abandoned_env) = Platform::get_env("COMPOSER_AUDIT_ABANDONED") {
            let allowed = [
                list_policy_config::AUDIT_IGNORE,
                list_policy_config::AUDIT_REPORT,
                list_policy_config::AUDIT_FAIL,
            ];
            if !allowed.iter().any(|a| audit_abandoned_env == *a) {
                return Err(RuntimeException::new(bformat!(
                    "Invalid value for COMPOSER_AUDIT_ABANDONED: {}. Expected one of {}.",
                    audit_abandoned_env,
                    implode(", ", &allowed)
                ))
                .into());
            }
            abandoned = AbandonedPolicyConfig::new(
                abandoned.block(),
                audit_abandoned_env,
                abandoned.ignore().clone(),
            );
        }

        let cooldown_block_override =
            Platform::get_bool_env("COMPOSER_POLICY_COOLDOWN_BLOCK", None)?;
        if let Some(cooldown_block_override) = cooldown_block_override {
            cooldown = CooldownPolicyConfig::new(
                cooldown_block_override,
                cooldown.audit().to_owned(),
                cooldown.ignore().clone(),
                cooldown.period,
            );
        }

        Ok(Self::new(
            true,
            advisories,
            malware,
            abandoned,
            cooldown,
            custom_lists,
            ignore_unreachable,
        ))
    }

    /// Get all list configs (built-in + custom).
    pub fn get_all_lists(&self) -> IndexMap<BString, &dyn ListPolicyConfig> {
        let mut lists: IndexMap<BString, &dyn ListPolicyConfig> = IndexMap::new();
        lists.insert(BString::from("advisories"), &self.advisories);
        lists.insert(BString::from("malware"), &self.malware);
        lists.insert(BString::from("abandoned"), &self.abandoned);
        lists.insert(BString::from("cooldown"), &self.cooldown);
        for (name, list) in &self.custom_lists {
            lists.insert(name.clone(), list);
        }

        lists
    }

    /// Filter lists active for `composer audit` reporting.
    pub fn get_active_audit_filter_lists(&self) -> IndexMap<BString, &dyn ListPolicyConfig> {
        let mut lists = IndexMap::new();
        for (name, list) in self.filterable_lists() {
            if list.audit() != list_policy_config::AUDIT_IGNORE {
                lists.insert(name, list);
            }
        }

        lists
    }

    /// Filter lists active for blocking during the given block scope (update/install).
    pub fn get_active_block_filter_lists(
        &self,
        block_scope: &BStr,
    ) -> IndexMap<BString, &dyn ListPolicyConfig> {
        let mut lists = IndexMap::new();
        for (name, list) in self.filterable_lists() {
            if list.should_block(block_scope) {
                lists.insert(name, list);
            }
        }

        lists
    }

    pub fn get_active_audit_filter_list_names(&self) -> Vec<BString> {
        self.get_active_audit_filter_lists().into_keys().collect()
    }

    pub fn get_active_block_filter_list_names(&self, block_scope: &BStr) -> Vec<BString> {
        self.get_active_block_filter_lists(block_scope)
            .into_keys()
            .collect()
    }

    /// Lists eligible for filter-list filtering (i.e. all lists except `advisories`
    /// and `abandoned`, which are surfaced via dedicated code paths).
    fn filterable_lists(&self) -> IndexMap<BString, &dyn ListPolicyConfig> {
        let mut all_lists = self.get_all_lists();
        // `advisories` and `abandoned` are surfaced via SecurityAdvisoryPoolFilter;
        // `cooldown` has its own dedicated CooldownPoolFilter (it is time-based and
        // has no URL sources to fetch), so it is likewise excluded here.
        all_lists.shift_remove(b"abandoned".as_slice());
        all_lists.shift_remove(b"advisories".as_slice());
        all_lists.shift_remove(b"cooldown".as_slice());

        all_lists
    }

    /// Get all custom list configs that have URL sources.
    pub fn get_custom_lists_with_sources(&self) -> IndexMap<BString, &CustomListPolicyConfig> {
        self.custom_lists
            .iter()
            .filter(|(_, list)| !list.sources.is_empty())
            .map(|(name, list)| (name.clone(), list))
            .collect()
    }

    /// Create a copy with all blocking disabled (for --no-blocking / --no-security-blocking / COMPOSER_NO_SECURITY_BLOCKING / COMPOSER_NO_BLOCKING).
    pub fn with_blocking_disabled(&self) -> Self {
        let custom_lists = self
            .custom_lists
            .iter()
            .map(|(name, list)| (name.clone(), list.with_blocking_disabled()))
            .collect();

        Self::new(
            self.enabled,
            self.advisories.with_blocking_disabled(),
            self.malware.with_blocking_disabled(),
            self.abandoned.with_blocking_disabled(),
            self.cooldown.with_blocking_disabled(),
            custom_lists,
            self.ignore_unreachable.clone(),
        )
    }

    /// Create a copy with only the cooldown blocking disabled (for --no-cooldown).
    pub fn with_cooldown_blocking_disabled(&self) -> Self {
        Self::new(
            self.enabled,
            self.advisories.clone(),
            self.malware.clone(),
            self.abandoned.clone(),
            self.cooldown.with_blocking_disabled(),
            self.custom_lists.clone(),
            self.ignore_unreachable.clone(),
        )
    }

    /// Flip the listed scopes (audit, install, update) to true, leaving the
    /// remaining scopes at their current value. At least one scope is required —
    /// the caller must declare the scope they intend to widen.
    pub fn with_ignore_unreachable(&self, scopes: &[&BStr]) -> anyhow::Result<Self> {
        Ok(Self::new(
            self.enabled,
            self.advisories.clone(),
            self.malware.clone(),
            self.abandoned.clone(),
            self.cooldown.clone(),
            self.custom_lists.clone(),
            self.ignore_unreachable.with(scopes)?,
        ))
    }

    pub fn with_ignore_severity(&self, severities: &[BString]) -> Self {
        Self::new(
            self.enabled,
            self.advisories.with_ignore_severity(severities),
            self.malware.clone(),
            self.abandoned.clone(),
            self.cooldown.clone(),
            self.custom_lists.clone(),
            self.ignore_unreachable.clone(),
        )
    }

    /// `$abandoned` overrides only the abandoned list audit setting.
    pub fn with_audit(&self, abandoned: Option<BString>) -> Self {
        Self::new(
            self.enabled,
            self.advisories.clone(),
            self.malware.clone(),
            self.abandoned.with_audit(match abandoned {
                Some(abandoned) => abandoned,
                None => self.abandoned.audit().to_owned(),
            }),
            self.cooldown.clone(),
            self.custom_lists.clone(),
            self.ignore_unreachable.clone(),
        )
    }
}
