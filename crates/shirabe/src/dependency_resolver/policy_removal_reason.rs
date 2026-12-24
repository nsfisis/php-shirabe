//! ref: composer/src/Composer/DependencyResolver/PolicyRemovalReason.php sha1:2614362db8288328f4919b87200a83642cd1dede

use crate::advisory::AnySecurityAdvisory;
use crate::filter_list::FilterListEntry;
use bstr::{BStr, BString};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_shim::{PhpTruthy as _, bformat, date_create, implode, php_str};
use shirabe_symfony_console::formatter::OutputFormatter;

/// The publication of a version withheld by the cooldown policy.
#[derive(Debug, Clone)]
pub struct CooldownInfo {
    pub release_date: BString,
    pub available_in: BString,
    pub source: BString,
}

/// Why a dependency policy removed a package version from the pool, and how to render that to the user
#[derive(Debug)]
pub struct PolicyRemovalReason {
    /// One of the constants of this type
    r#type: &'static BStr,
    package_name: BString,
    pretty_version: BString,
    advisories: Vec<std::rc::Rc<AnySecurityAdvisory>>,
    filter_list_entries: Vec<std::rc::Rc<FilterListEntry>>,
    cooldown: Option<CooldownInfo>,
}

impl PolicyRemovalReason {
    pub const ABANDONED: &'static BStr = php_str(b"abandoned");
    pub const ADVISORIES: &'static BStr = php_str(b"advisories");
    pub const FILTER_LIST: &'static BStr = php_str(b"filter-list");
    pub const COOLDOWN: &'static BStr = php_str(b"cooldown");

    pub const COOLDOWN_REMEDY: &'static BStr = php_str(b"To exempt the package from the cooldown policy, add it to the \"policy.cooldown.ignore\" config, or run the command with --no-cooldown for a one-off bypass.");

    fn new(r#type: &'static BStr, package_name: BString, pretty_version: BString) -> Self {
        Self {
            r#type,
            package_name,
            pretty_version,
            advisories: vec![],
            filter_list_entries: vec![],
            cooldown: None,
        }
    }

    pub fn abandoned(package_name: BString, pretty_version: BString) -> Self {
        Self::new(Self::ABANDONED, package_name, pretty_version)
    }

    pub fn advisories(
        package_name: BString,
        pretty_version: BString,
        advisories: Vec<std::rc::Rc<AnySecurityAdvisory>>,
    ) -> Self {
        Self {
            advisories,
            ..Self::new(Self::ADVISORIES, package_name, pretty_version)
        }
    }

    pub fn filter_list(
        package_name: BString,
        pretty_version: BString,
        entries: Vec<std::rc::Rc<FilterListEntry>>,
    ) -> Self {
        Self {
            filter_list_entries: entries,
            ..Self::new(Self::FILTER_LIST, package_name, pretty_version)
        }
    }

    /// `source`: "published-time" when the repository vouched for the date, "time" when it came from the package
    pub fn cooldown(
        package_name: BString,
        pretty_version: BString,
        release_date: BString,
        available_in: BString,
        source: BString,
    ) -> Self {
        Self {
            cooldown: Some(CooldownInfo {
                release_date,
                available_in,
                source,
            }),
            ..Self::new(Self::COOLDOWN, package_name, pretty_version)
        }
    }

    /// Merges the reasons of several versions removed by the same policy, so one sentence can explain them all
    pub fn combine<'a>(reasons: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut reasons = reasons.into_iter().peekable();
        let first = *reasons.peek().expect("at least one reason is given");
        let mut combined = Self::new(
            first.r#type,
            first.package_name.clone(),
            first.pretty_version.clone(),
        );
        let mut seen_advisories: IndexSet<&BStr> = IndexSet::new();
        for reason in reasons {
            assert!(
                reason.r#type == first.r#type,
                "Cannot combine reasons of different policies: {:?} and {:?}",
                first.r#type,
                reason.r#type
            );

            for advisory in &reason.advisories {
                if seen_advisories.insert(advisory.advisory_id()) {
                    combined.advisories.push(advisory.clone());
                }
            }

            for entry in &reason.filter_list_entries {
                if !combined
                    .filter_list_entries
                    .iter()
                    .any(|seen| std::rc::Rc::ptr_eq(seen, entry))
                {
                    combined.filter_list_entries.push(entry.clone());
                }
            }

            // point at the version that becomes available soonest
            if let Some(cooldown) = &reason.cooldown
                && combined.cooldown.as_ref().is_none_or(|soonest| {
                    Self::instant(&cooldown.release_date) < Self::instant(&soonest.release_date)
                })
            {
                combined.cooldown = Some(cooldown.clone());
                combined.pretty_version = reason.pretty_version.clone();
            }
        }

        combined
    }

    fn instant(release_date: &BString) -> chrono::DateTime<chrono::FixedOffset> {
        date_create(release_date).expect("the release date was formatted as DATE_ATOM")
    }

    pub fn get_type(&self) -> &'static BStr {
        self.r#type
    }

    pub fn get_package_name(&self) -> &BStr {
        self.package_name.as_ref()
    }

    pub fn get_pretty_version(&self) -> &BStr {
        self.pretty_version.as_ref()
    }

    pub fn get_advisories(&self) -> &[std::rc::Rc<AnySecurityAdvisory>] {
        &self.advisories
    }

    pub fn get_cooldown_info(&self) -> Option<&CooldownInfo> {
        self.cooldown.as_ref()
    }

    /// The verb that makes the description a sentence, e.g. "they are" + "abandoned"
    pub fn get_verb(&self, plural: bool) -> &'static BStr {
        BStr::new(match (self.r#type == Self::FILTER_LIST, plural) {
            (true, true) => "were",
            (true, false) => "was",
            (false, true) => "are",
            (false, false) => "is",
        })
    }

    pub fn get_description(&self) -> BString {
        if self.r#type == Self::ABANDONED {
            "abandoned".into()
        } else if self.r#type == Self::ADVISORIES {
            bformat!(
                "affected by security advisories (\"{}\")",
                implode("\", \"", &self.get_linked_advisory_identifiers())
            )
        } else if self.r#type == Self::FILTER_LIST {
            implode(
                ", ",
                &self
                    .get_filter_list_descriptions()
                    .into_values()
                    .collect::<Vec<_>>(),
            )
        } else if self.r#type == Self::COOLDOWN {
            let mut available_in = BString::default();
            if let Some(cooldown) = &self.cooldown {
                // When the policy had to rely on the author-controlled `time` field, say so, as the protection is weaker
                let source = if cooldown.source == "time" {
                    ", based on the package-supplied time field as the repository provides no published-time"
                } else {
                    ""
                };
                available_in = bformat!(" (available in {}{source})", cooldown.available_in);
            }

            bformat!("still in the cooldown period configured in \"policy.cooldown\"{available_in}")
        } else {
            panic!("Unknown policy: {:?}", self.r#type)
        }
    }

    /// How to let the package through while keeping the policy on, or "" if there is no such config
    pub fn get_remedy(&self) -> BString {
        if self.r#type == Self::ABANDONED {
            BString::default()
        } else if self.r#type == Self::ADVISORIES {
            bformat!(
                "{} To ignore the advisories, add their IDs to the \"policy.advisories.ignore-id\" config or add the package to \"policy.advisories.ignore\".",
                self.get_advisory_details_hint()
            )
        } else if self.r#type == Self::FILTER_LIST {
            bformat!(
                "To ignore filters for this package, add the package to the {} config.",
                implode(
                    " and ",
                    &self
                        .get_filter_list_names()
                        .iter()
                        .map(|list_name| bformat!("\"policy.{list_name}.ignore\""))
                        .collect::<Vec<_>>()
                )
            )
        } else if self.r#type == Self::COOLDOWN {
            Self::COOLDOWN_REMEDY.to_owned()
        } else {
            panic!("Unknown policy: {:?}", self.r#type)
        }
    }

    /// The config keys that turn the policy off, e.g. `"policy.advisories.block"`
    pub fn get_off_switch(&self) -> BString {
        if self.r#type == Self::FILTER_LIST {
            return implode(
                " and ",
                &self
                    .get_filter_list_names()
                    .iter()
                    .map(|list_name| bformat!("\"policy.{list_name}.block\""))
                    .collect::<Vec<_>>(),
            );
        }

        bformat!("\"policy.{}.block\"", self.r#type)
    }

    /// Identifiers linked to their advisory page where one is known
    fn get_linked_advisory_identifiers(&self) -> Vec<BString> {
        self.advisories
            .iter()
            .map(|advisory| {
                let advisory_id = advisory.advisory_id();
                let link = if let Some(link) = advisory
                    .as_security_advisory()
                    .and_then(|advisory| advisory.link.as_ref())
                    && !link.is_empty()
                {
                    link.clone()
                } else if advisory_id.starts_with(b"PKSA-") {
                    bformat!("https://packagist.org/security-advisories/{advisory_id}")
                } else {
                    return advisory_id.to_owned();
                };

                bformat!(
                    "<href={}>{advisory_id}</>",
                    OutputFormatter::escape(link).expect("OutputFormatter::escape does not fail")
                )
            })
            .collect()
    }

    fn get_advisory_details_hint(&self) -> &'static BStr {
        for advisory in &self.advisories {
            if !advisory.advisory_id().starts_with(b"PKSA-") {
                return BStr::new("Review the advisory details above for more information.");
            }
        }

        BStr::new("Go to https://packagist.org/security-advisories/ to find advisory details.")
    }

    fn get_filter_list_names(&self) -> Vec<BString> {
        self.get_filter_list_descriptions().into_keys().collect()
    }

    /// list name => description
    fn get_filter_list_descriptions(&self) -> IndexMap<BString, BString> {
        let mut lists: IndexMap<BString, Vec<BString>> = IndexMap::new();
        for entry in &self.filter_list_entries {
            let source = match &entry.source {
                Some(source) if source.is_truthy() => bformat!(" reported by {source}"),
                _ => BString::default(),
            };
            let url = match &entry.url {
                Some(url) if url.is_truthy() => bformat!(" (see {url})"),
                _ => BString::default(),
            };
            let reason = match &entry.reason {
                Some(reason) if reason.is_truthy() => bformat!(" reason: {reason}"),
                _ => BString::default(),
            };

            lists
                .entry(entry.list_name.clone())
                .or_default()
                .push(bformat!("{source}{url}{reason}"));
        }

        let mut result: IndexMap<BString, BString> = IndexMap::new();
        for (list_name, list_entries) in lists {
            let action = if list_name == "malware" {
                "flagged as "
            } else {
                "filtered by "
            };
            let value = bformat!("{action}{list_name}{}", implode(", ", &list_entries));
            result.insert(list_name, value);
        }

        result
    }
}
