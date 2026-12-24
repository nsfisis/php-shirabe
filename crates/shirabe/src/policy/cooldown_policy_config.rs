//! ref: composer/src/Composer/Policy/CooldownPolicyConfig.php sha1:d95be5ab3c271f37bee336cb8f67f7ab2e30a4dc

use crate::package::PackageInterfaceHandle;
use crate::policy::list_policy_config::{
    self, ListPolicyConfig, ListPolicyConfigBase, base_should_block,
};
use crate::policy::{IgnorePackageRule, get_or, string_arg};
use crate::repository::ComposerRepository;
use crate::util::Platform;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_shim::{
    Catch as _, PhpMixed, RuntimeException, TypeError, bformat, implode, intval, is_numeric,
    php_regex, php_str, preg_is_match, preg_match, trim, utf8_text,
};
use shirabe_semver::VersionParser;
use shirabe_semver::constraint::{AnyConstraint, SimpleConstraint};

/// Configuration for the cooldown policy.
///
/// A cooldown withholds package versions whose publication is more recent than
/// the configured `period` during update/require, to reduce exposure to a
/// compromised-maintainer release. On top of the shared list skeleton
/// (block/audit/ignore), it carries the cooldown duration in `period`.
#[derive(Debug, Clone)]
pub struct CooldownPolicyConfig {
    pub(crate) inner: ListPolicyConfigBase,
    /// Cooldown duration in seconds. null means no cooldown is configured (feature inactive).
    pub period: Option<i64>,
}

impl CooldownPolicyConfig {
    pub const NAME: &'static BStr = php_str(b"cooldown");

    pub fn new(
        block: bool,
        audit: BString,
        ignore: IndexMap<BString, Vec<IgnorePackageRule>>,
        period: Option<i64>,
    ) -> Self {
        Self {
            inner: ListPolicyConfigBase::new(BString::from(Self::NAME), block, audit, ignore),
            period,
        }
    }

    /// Whether a cooldown duration is actually configured. Without one, the
    /// policy is inert regardless of the `block` flag.
    pub fn has_cooldown(&self) -> bool {
        self.period.is_some_and(|period| period > 0)
    }

    /// The timestamp the cooldown is measured against.
    ///
    /// Prefers the server-set publication date (which the package author cannot
    /// influence) and falls back to the author-controlled release date when the
    /// repository does not provide one.
    pub fn get_effective_date(
        &self,
        package: &PackageInterfaceHandle,
    ) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        package
            .get_published_date()
            .or_else(|| package.get_release_date())
    }

    /// Refuses to apply the cooldown to a version whose Composer repository provides no publication
    /// date, as the cooldown then cannot tell whether the version is new or old.
    pub fn assert_published_time_provided(
        &self,
        package: &PackageInterfaceHandle,
    ) -> anyhow::Result<()> {
        if package.get_published_date().is_some() {
            return Ok(());
        }

        let Some(repository) = package.get_repository() else {
            return Ok(());
        };
        let requires_published_time = repository
            .as_any()
            .downcast_ref::<ComposerRepository>()
            .is_some_and(|repository| repository.requires_published_time());
        if !requires_published_time {
            return Ok(());
        }

        Err(RuntimeException::new(bformat!(
            "{} {} from {} has no published-time, so the cooldown policy configured in \"policy.cooldown\" cannot tell whether it is new or old. Make sure the repository provides publication times (run \"shirabe clear-cache\" if it only recently started to), or set \"require-published-time\": false on that repository to fall back to the package-supplied \"time\" field, which offers weaker protection.",
            package.get_pretty_name(),
            package.get_pretty_version(),
            repository.get_repo_name()?
        ))
        .into())
    }

    /// Whether a package version matches a configured policy.cooldown.ignore rule
    /// for the given operation.
    pub fn is_ignored(&self, package: &PackageInterfaceHandle, operation: &BStr) -> bool {
        let ignore = self.get_ignore_for_operation(operation);
        if ignore.is_empty() {
            return false;
        }

        let package_constraint: AnyConstraint =
            SimpleConstraint::new("==", package.get_version(), None).into();
        for rules in ignore.values() {
            for rule in rules {
                // only the package's own name, so declaring a replace of an ignored name cannot skip the cooldown
                if preg_is_match(&rule.package_name_regex, package.get_name())
                    && rule.constraint.matches(&package_constraint)
                {
                    return true;
                }
            }
        }

        false
    }

    /// Whether the given effective date is still inside the cooldown window
    /// relative to $now (i.e. too recent to be allowed).
    pub fn is_within_cooldown(
        &self,
        effective_date: &chrono::DateTime<chrono::FixedOffset>,
        now: &chrono::DateTime<chrono::FixedOffset>,
    ) -> bool {
        let Some(period) = self.period.filter(|period| *period > 0) else {
            return false;
        };

        // PHP formats $now as DATE_ATOM first, which drops the fraction of the second
        let cutoff = now.timestamp().saturating_sub(period);

        (
            effective_date.timestamp(),
            effective_date.timestamp_subsec_micros(),
        ) > (cutoff, 0)
    }

    /// Format the time until a package version will clear the cooldown.
    ///
    /// `short`: e.g. "3d 4h" instead of "3 days 4 hours", for tight table columns
    pub fn format_time_until_available(
        &self,
        effective_date: &chrono::DateTime<chrono::FixedOffset>,
        now: &chrono::DateTime<chrono::FixedOffset>,
        short: bool,
    ) -> BString {
        let available_at = effective_date
            .timestamp()
            .saturating_add(self.period.unwrap_or(0));
        let micros = i128::from(available_at) * 1_000_000 - i128::from(now.timestamp_micros());
        let seconds = (micros.unsigned_abs() / 1_000_000) as i64;
        let days = seconds / 86400;
        let hours = seconds % 86400 / 3600;
        let minutes = seconds % 3600 / 60;

        let plural = |count: i64| if count > 1 { "s" } else { "" };
        let mut parts: Vec<BString> = vec![];
        if days > 0 {
            parts.push(if short {
                bformat!("{days}d")
            } else {
                bformat!("{days} day{}", plural(days))
            });
        }
        if hours > 0 {
            parts.push(if short {
                bformat!("{hours}h")
            } else {
                bformat!("{hours} hour{}", plural(hours))
            });
        }
        if parts.is_empty() && minutes > 0 {
            parts.push(if short {
                bformat!("{minutes}m")
            } else {
                bformat!("{minutes} minute{}", plural(minutes))
            });
        }

        if !parts.is_empty() {
            return implode(" ", &parts);
        }

        BString::from(if short { "<1m" } else { "less than a minute" })
    }

    pub fn from_raw_config(
        policy_config: &PhpMixed,
        parser: &VersionParser,
    ) -> anyhow::Result<Self> {
        let empty = PhpMixed::Array(IndexMap::new());

        let mut cooldown_config = get_or(policy_config, Self::NAME, &empty);
        let env_period = Self::get_env_period()?;

        // Like the other policies' env overrides, the env var re-enables an explicitly disabled policy
        if matches!(cooldown_config, PhpMixed::Bool(false)) {
            if env_period.flatten().is_none() {
                return Ok(Self::disabled());
            }
            cooldown_config = &empty;
        }

        let cooldown_config = match cooldown_config {
            PhpMixed::List(_) | PhpMixed::Array(_) => cooldown_config,
            _ => &empty,
        };

        let mut period = Self::parse_duration(get_or(cooldown_config, "period", &PhpMixed::Null))?;

        // Environment variable overrides the configured duration but preserves
        // the block/audit/ignore settings from config
        if let Some(env_period) = env_period {
            period = env_period;
        }

        Ok(Self::new(
            get_or(cooldown_config, "block", &PhpMixed::Bool(true)).to_bool(),
            string_arg(
                get_or(
                    cooldown_config,
                    "audit",
                    &PhpMixed::string(list_policy_config::AUDIT_IGNORE),
                ),
                "Composer\\Policy\\CooldownPolicyConfig::__construct",
                2,
                "audit",
            )?,
            IgnorePackageRule::parse_ignore_map(
                get_or(cooldown_config, "ignore", &empty),
                Some(parser),
            )?,
            period,
        ))
    }

    /// Returns the parsed period, or the outer `None` when the environment variable is not set.
    fn get_env_period() -> anyhow::Result<Option<Option<i64>>> {
        let Some(env_value) =
            Platform::get_env("COMPOSER_POLICY_COOLDOWN_PERIOD").filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };

        match Self::parse_duration(&PhpMixed::String(env_value.clone())) {
            Ok(period) => Ok(Some(period)),
            Err(e) if e.is_instanceof::<RuntimeException>() => {
                Err(RuntimeException::new(bformat!(
                    "Invalid value for COMPOSER_POLICY_COOLDOWN_PERIOD: {env_value}. Use formats like '7 days', '24 hours', or an integer number of seconds."
                ))
                .into())
            }
            Err(e) => Err(e),
        }
    }

    pub fn disabled() -> Self {
        Self::new(
            false,
            BString::from(list_policy_config::AUDIT_IGNORE),
            IndexMap::new(),
            None,
        )
    }

    /// Parse a duration into seconds.
    ///
    /// Accepts an integer number of seconds, an integer string, or an explicit
    /// unit duration such as "7 days", "24 hours", "30 minutes", "90 seconds" or
    /// "1 week" (the unit must be lowercase and may be singular or plural).
    /// null, an empty string, and 0 all mean "no cooldown".
    ///
    /// Relative phrases such as "tomorrow" or "next week" are intentionally
    /// rejected: they would resolve to surprising values (and some to 0, which
    /// silently disables the policy), so a typo throws instead of distorting the
    /// cooldown.
    pub fn parse_duration(duration: &PhpMixed) -> anyhow::Result<Option<i64>> {
        match duration {
            PhpMixed::Null | PhpMixed::Int(0) => return Ok(None),
            PhpMixed::String(duration) if duration.is_empty() || duration == "0" => {
                return Ok(None);
            }
            PhpMixed::Int(duration) => {
                if *duration < 0 {
                    return Err(RuntimeException::new(bformat!(
                        "Invalid policy.cooldown.period: duration cannot be negative ({duration})."
                    ))
                    .into());
                }

                return Ok(Some(*duration));
            }
            _ => {}
        }

        let value = duration;
        let duration = string_arg(value, "Composer\\Pcre\\Preg::isMatch", 2, "subject")?;

        // A plain integer is interpreted as a number of seconds.
        if preg_is_match(php_regex!(r"/^\d+$/D"), &duration) {
            return Ok(Some(intval(value)));
        }

        // Reject any other numeric value (negative or fractional) with a clear message.
        if is_numeric(value)
            && utf8_text(&trim(&duration))
                .and_then(|duration| duration.parse::<f64>().ok())
                .is_some_and(|duration| duration < 0.0)
        {
            return Err(RuntimeException::new(bformat!(
                "Invalid policy.cooldown.period: duration cannot be negative ({duration})."
            ))
            .into());
        }

        // Otherwise only explicit unit durations are accepted.
        if !is_numeric(value)
            && let Some(matches) = preg_match(
                php_regex!(r"/^(\d+)\s*(second|minute|hour|day|week)s?$/D"),
                &duration,
            )
        {
            let unit = match &**matches.get(2).unwrap() {
                b"second" => 1,
                b"minute" => 60,
                b"hour" => 3600,
                b"day" => 86400,
                b"week" => 604800,
                _ => unreachable!("the pattern only matches these units"),
            };

            return match intval(&PhpMixed::string(matches.get(1).unwrap())).checked_mul(unit) {
                Some(period) => Ok(Some(period)),
                None => Err(TypeError::new(
                    "Composer\\Policy\\CooldownPolicyConfig::parseDuration(): Return value must be of type ?int, float returned",
                )
                .into()),
            };
        }

        Err(RuntimeException::new(bformat!(
            "Invalid policy.cooldown.period format: {duration}. Use an integer number of seconds or a duration like '7 days', '24 hours', '30 minutes' or '1 week'."
        ))
        .into())
    }
}

impl ListPolicyConfig for CooldownPolicyConfig {
    fn base(&self) -> &ListPolicyConfigBase {
        &self.inner
    }

    fn should_block(&self, block_scope: &BStr) -> bool {
        if !self.has_cooldown() {
            return false;
        }

        base_should_block(self, block_scope)
    }

    fn with_blocking_disabled(&self) -> Self {
        Self::new(
            false,
            self.inner.audit.clone(),
            self.inner.ignore.clone(),
            self.period,
        )
    }

    fn with_audit(&self, audit: BString) -> Self {
        Self::new(
            self.inner.block,
            audit,
            self.inner.ignore.clone(),
            self.period,
        )
    }
}
