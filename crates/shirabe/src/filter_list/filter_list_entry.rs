//! ref: composer/src/Composer/FilterList/FilterListEntry.php sha1:0bb0f2c8f9b6f3cae02c6288c6fc6bf3e30e1805

use crate::package::version::VersionParser;
use crate::policy::{get_or, opt_string_arg, string_arg};
use bstr::{BStr, BString};
use shirabe_php_shim::{PhpMixed, ToPhpString as _};
use shirabe_semver::constraint::AnyConstraint;

#[derive(Debug, Clone)]
pub struct FilterListEntry {
    pub package_name: BString,
    pub list_name: BString,
    pub constraint: AnyConstraint,
    pub url: Option<BString>,
    pub reason: Option<BString>,
    pub id: Option<BString>,
    pub source: Option<BString>,
}

impl FilterListEntry {
    pub fn new(
        package_name: BString,
        constraint: AnyConstraint,
        list_name: BString,
        url: Option<BString>,
        reason: Option<BString>,
        id: Option<BString>,
        source: Option<BString>,
    ) -> Self {
        Self {
            package_name,
            list_name,
            constraint,
            url,
            reason,
            id,
            source,
        }
    }

    /// `$data`: `array{package: string, constraint: string, url?: string, reason?: string, id?: string, source?: ?string}`
    pub fn create(
        list_name: &BStr,
        data: &PhpMixed,
        parser: &VersionParser,
    ) -> anyhow::Result<Self> {
        let null = PhpMixed::Null;
        let constraint =
            parser.parse_constraints(get_or(data, "constraint", &null).to_php_string())?;

        let constructor = "Composer\\FilterList\\FilterListEntry::__construct";
        Ok(Self::new(
            string_arg(
                get_or(data, "package", &null),
                constructor,
                1,
                "packageName",
            )?,
            constraint,
            list_name.to_owned(),
            opt_string_arg(get_or(data, "url", &null), constructor, 4, "url")?,
            opt_string_arg(get_or(data, "reason", &null), constructor, 5, "reason")?,
            opt_string_arg(get_or(data, "id", &null), constructor, 6, "id")?,
            opt_string_arg(get_or(data, "source", &null), constructor, 7, "source")?,
        ))
    }
}
