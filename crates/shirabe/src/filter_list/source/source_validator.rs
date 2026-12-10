//! ref: composer/src/Composer/FilterList/Source/SourceValidator.php sha1:c0d8ed283208275ec8c9cc3613ed2d0145c842db

use crate::filter_list::source::UrlSource;
use bstr::{BStr, ByteSlice as _};
use shirabe_php_shim::{PhpMixed, RuntimeException, ToPhpString as _, bformat};

#[derive(Debug)]
pub struct SourceValidator;

impl SourceValidator {
    pub fn new() -> Self {
        Self
    }

    pub fn validate(&self, list_name: &BStr, source: &PhpMixed) -> anyhow::Result<UrlSource> {
        let r#type = match source.get("type") {
            Some(PhpMixed::Null) | None => {
                return Err(RuntimeException::new(
                    "Source configuration is missing the \"type\" field.",
                )
                .into());
            }
            Some(r#type) => r#type,
        };

        if matches!(r#type, PhpMixed::String(t) if t == "url") {
            return self.validate_url_source(list_name, source);
        }

        Err(RuntimeException::new(bformat!(
            "Unsupported source type \"{}\". Only \"url\" is currently supported.",
            r#type.to_php_string()
        ))
        .into())
    }

    fn validate_url_source(
        &self,
        list_name: &BStr,
        source: &PhpMixed,
    ) -> anyhow::Result<UrlSource> {
        let Some(PhpMixed::String(url)) = source.get("url") else {
            return Err(RuntimeException::new(
                "Source configuration is missing a string \"url\" field.",
            )
            .into());
        };
        if !url.starts_with_str("https://") {
            return Err(RuntimeException::new(bformat!(
                "Source URL for policy list \"{}\" must start with \"https://\"; got \"{}\".",
                list_name,
                url
            ))
            .into());
        }

        Ok(UrlSource::new(list_name.to_owned(), url.clone()))
    }
}

impl Default for SourceValidator {
    fn default() -> Self {
        Self::new()
    }
}
