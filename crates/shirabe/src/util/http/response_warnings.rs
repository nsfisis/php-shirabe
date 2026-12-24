//! ref: composer/src/Composer/Util/Http/ResponseWarnings.php sha1:82cf7c1082b473aa9a194f458a995c4661f7db53

use crate::composer;
use crate::io::{IOInterface, IOInterfaceWrite as _};
use crate::package::version::VersionParser;
use crate::util::Url;
use bstr::{B, BStr, BString};
use indexmap::{IndexMap, IndexSet};
use shirabe_php_shim::{
    PhpMixed, bformat, bwrite, empty, json_encode, parse_url, pcre_check_utf8_subject,
    preg_replace, substr, ucfirst,
};
use shirabe_semver::constraint::SimpleConstraint;

thread_local! {
    /// Warnings which were already shown, keyed by host and warning, see output()
    static SHOWN_WARNINGS: std::cell::RefCell<IndexSet<BString>> =
        std::cell::RefCell::new(IndexSet::new());
}

/// Shows the warnings/infos which repositories can send in their responses
#[derive(Debug)]
pub struct ResponseWarnings;

impl ResponseWarnings {
    /// Shows the warnings/infos of a response, unless the same host already showed the same ones
    ///
    /// `data` is the decoded response body, `None` if it is not an array.
    ///
    /// Returns whether any warning/info was shown, now or before.
    pub fn output(
        io: std::rc::Rc<dyn IOInterface>,
        url: impl AsRef<[u8]>,
        data: Option<&IndexMap<BString, PhpMixed>>,
    ) -> anyhow::Result<bool> {
        let Some(data) = data else {
            return Ok(false);
        };
        let url = url.as_ref();

        // the parts of the body which are not shown do not make a warning a different one
        // key by host so callers passing an origin or a repository url share the same entry, see Url::getOrigin
        let components = parse_url(url);
        let mut host = components
            .as_ref()
            .and_then(|components| components.host.clone())
            .unwrap_or_default();
        if host.is_empty() {
            host = url.into();
        } else if let Some(port) = components.and_then(|components| components.port) {
            bwrite!(host, ":{port}");
        }
        if host == "repo.packagist.org" {
            host = "packagist.org".into();
        }
        let shown: IndexMap<BString, PhpMixed> = data
            .iter()
            .filter(|(key, _)| {
                [
                    "warning",
                    "warning-versions",
                    "info",
                    "info-versions",
                    "warnings",
                    "infos",
                ]
                .iter()
                .any(|shown| *key == shown)
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let shown_key = bformat!(
            "{host}:{}",
            json_encode(&PhpMixed::Array(shown)).unwrap_or_default()
        );
        if SHOWN_WARNINGS.with_borrow(|shown_warnings| shown_warnings.contains(&shown_key)) {
            return Ok(true);
        }

        let mut wrote = false;
        let clean_message = |msg: &BStr| -> anyhow::Result<BString> {
            if !io.is_decorated() {
                pcre_check_utf8_subject("preg_replace", "{\x1b\\[[;\\d]*m}u", msg)?;
                return Ok(preg_replace("{\x1b\\[[;\\d]*m}u", "", msg));
            }

            Ok(msg.to_owned())
        };

        // legacy warning/info keys
        for r#type in ["warning", "info"].iter() {
            let entry = data.get(B(r#type));
            if entry.is_none() || empty(entry.unwrap()) {
                continue;
            }

            let versions_key = bformat!("{}-versions", r#type);
            if let Some(versions_value) = data.get(B(&versions_key))
                && !empty(versions_value)
            {
                let version_parser: VersionParser = VersionParser::new();
                let constraint = version_parser
                    .parse_constraints(versions_value.as_string().unwrap_or_default())?;
                let composer_constraint = SimpleConstraint::new(
                    "==",
                    version_parser.normalize(composer::get_version(), None)?,
                    None,
                );
                if !constraint.matches(&composer_constraint.into()) {
                    continue;
                }
            }

            io.write_error(bformat!(
                "<{}>{} from {}: {}</{}>",
                r#type,
                ucfirst(r#type),
                Url::sanitize(url),
                clean_message(entry.unwrap().as_string().unwrap_or_default())?,
                r#type
            ));
            wrote = true;
        }

        // modern Composer 2.2+ format with support for multiple warning/info messages
        for key in ["warnings", "infos"].iter() {
            let entry = data.get(B(key));
            if entry.is_none() || empty(entry.unwrap()) {
                continue;
            }

            let version_parser: VersionParser = VersionParser::new();
            if let Some(PhpMixed::List(list)) = entry {
                for spec in list {
                    let r#type = substr(key, 0, Some(-1));
                    if let PhpMixed::Array(spec_map) = spec {
                        let constraint = version_parser.parse_constraints(
                            spec_map
                                .get(B("versions"))
                                .and_then(|v| v.as_string())
                                .unwrap_or_default(),
                        )?;
                        let composer_constraint = SimpleConstraint::new(
                            "==",
                            version_parser.normalize(composer::get_version(), None)?,
                            None,
                        );
                        if !constraint.matches(&composer_constraint.into()) {
                            continue;
                        }

                        io.write_error(bformat!(
                            "<{}>{} from {}: {}</{}>",
                            r#type,
                            ucfirst(&r#type),
                            Url::sanitize(url),
                            clean_message(
                                spec_map
                                    .get(B("message"))
                                    .and_then(|v| v.as_string())
                                    .unwrap_or_default()
                            )?,
                            r#type
                        ));
                        wrote = true;
                    }
                }
            }
        }

        if wrote {
            SHOWN_WARNINGS.with_borrow_mut(|shown_warnings| shown_warnings.insert(shown_key));
        }

        Ok(wrote)
    }

    /// Forgets which warnings were shown, so long-running processes can show them again in their next job
    pub fn reset() {
        SHOWN_WARNINGS.with_borrow_mut(IndexSet::clear);
    }
}
