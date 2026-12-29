//! ref: composer/src/Composer/FilterList/FilterListEntry.php sha1:0bb0f2c8f9b6f3cae02c6288c6fc6bf3e30e1805

use crate::package::version::VersionParser;
use bstr::{BStr, BString};
use shirabe_php_shim::{PhpMixed, ToPhpString as _, TypeError, bformat, get_debug_type, get_or};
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

        let field = |name: &[u8]| -> anyhow::Result<Option<BString>> {
            match get_or(data, name, &null) {
                PhpMixed::Null => Ok(None),
                PhpMixed::String(value) => Ok(Some(value.clone())),
                other => Err(TypeError::new(bformat!(
                    "Invalid \"{}\" in an entry of the filter list \"{}\": expected string, got {}.",
                    BStr::new(name),
                    list_name,
                    get_debug_type(other)
                ))
                .into()),
            }
        };
        let package_name = field(b"package")?.ok_or_else(|| {
            TypeError::new(bformat!(
                "An entry of the filter list \"{list_name}\" has no \"package\"."
            ))
        })?;

        Ok(Self::new(
            package_name,
            constraint,
            list_name.to_owned(),
            field(b"url")?,
            field(b"reason")?,
            field(b"id")?,
            field(b"source")?,
        ))
    }
}
