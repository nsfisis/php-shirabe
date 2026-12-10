//! ref: composer/src/Composer/FilterList/ComposerRepositoryFilterInformation.php sha1:4ffa307e25728c709c2ac774a547c7a25127b784

use crate::policy::{ArrayKey, PolicyConfig, array_entries};
use bstr::{BStr, BString, ByteSlice as _};
use shirabe_php_shim::PhpMixed;

#[derive(Debug, Clone)]
pub struct ComposerRepositoryFilterInformation {
    pub metadata: bool,
    pub lists: Vec<BString>,
    pub summary_url: Option<BString>,
    pub api_url: Option<BString>,
}

impl ComposerRepositoryFilterInformation {
    fn new(
        metadata: bool,
        lists: Vec<BString>,
        summary_url: Option<BString>,
        api_url: Option<BString>,
    ) -> Self {
        Self {
            metadata,
            lists,
            summary_url,
            api_url,
        }
    }

    /// `$canonicalizeUrl`: optional URL canonicalizer applied to summary-url and api-url
    pub fn from_data(
        data: &PhpMixed,
        canonicalize_url: Option<&dyn Fn(&BStr) -> anyhow::Result<BString>>,
    ) -> anyhow::Result<Self> {
        let mut lists: Vec<BString> = Vec::new();
        if let Some(data_lists) = data.get("lists")
            && let Some(entries) = array_entries(data_lists)
        {
            for (name, config) in entries {
                let ArrayKey::String(name) = name else {
                    continue;
                };
                if !matches!(config, PhpMixed::List(_) | PhpMixed::Array(_))
                    || !config.get("enabled").is_some_and(|v| v.to_bool())
                {
                    continue;
                }
                lists.push(name.to_owned());
            }
        }

        // Repos must not advertise built-in list names or names that collide with
        // future-reserved identifiers; drop them silently so they cannot shadow
        // Composer's own advisory/abandoned handling or claim a future reserved slot.
        lists.retain(|name| {
            if PolicyConfig::RESERVED_NAMES.iter().any(|n| name == n)
                || PolicyConfig::FUTURE_RESERVED_NAMES
                    .iter()
                    .any(|n| name == n)
            {
                return false;
            }

            for prefix in PolicyConfig::FUTURE_RESERVED_PREFIXES {
                if name.starts_with_str(prefix) {
                    return false;
                }
            }

            true
        });

        let mut summary_url = None;
        if let Some(PhpMixed::String(url)) = data.get("summary-url")
            && !url.is_empty()
        {
            summary_url = Some(match canonicalize_url {
                Some(canonicalize_url) => canonicalize_url(url.as_ref())?,
                None => url.clone(),
            });
        }

        let mut api_url = None;
        if let Some(PhpMixed::String(url)) = data.get("api-url")
            && !url.is_empty()
        {
            api_url = Some(match canonicalize_url {
                Some(canonicalize_url) => canonicalize_url(url.as_ref())?,
                None => url.clone(),
            });
        }

        Ok(Self::new(
            data.get("metadata").is_some_and(|v| v.to_bool()),
            lists,
            summary_url,
            api_url,
        ))
    }
}
