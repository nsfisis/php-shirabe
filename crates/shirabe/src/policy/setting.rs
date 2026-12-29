//! Reads values of the `policy` and `audit` settings, which are untyped: the schema check of the
//! global config only warns.

use bstr::{BStr, BString};
use shirabe_php_shim::{ArrayKey, PhpMixed, TypeError, array_entries, bformat, get_debug_type};

fn type_error(name: impl AsRef<[u8]>, expected: &BStr, value: &PhpMixed) -> anyhow::Error {
    TypeError::new(bformat!(
        "Invalid setting \"{}\": expected {}, got {}.",
        BStr::new(name.as_ref()),
        expected,
        get_debug_type(value)
    ))
    .into()
}

pub(crate) fn array_setting(
    value: &PhpMixed,
    name: impl AsRef<[u8]>,
) -> anyhow::Result<Vec<(ArrayKey<'_>, &PhpMixed)>> {
    array_entries(value).ok_or_else(|| type_error(name, BStr::new("array"), value))
}

pub(crate) fn bool_setting(value: &PhpMixed, name: impl AsRef<[u8]>) -> anyhow::Result<bool> {
    match value {
        PhpMixed::Bool(b) => Ok(*b),
        other => Err(type_error(name, BStr::new("bool"), other)),
    }
}

pub(crate) fn string_setting(value: &PhpMixed, name: impl AsRef<[u8]>) -> anyhow::Result<BString> {
    match value {
        PhpMixed::String(s) => Ok(s.clone()),
        other => Err(type_error(name, BStr::new("string"), other)),
    }
}

pub(crate) fn opt_string_setting(
    value: &PhpMixed,
    name: impl AsRef<[u8]>,
) -> anyhow::Result<Option<BString>> {
    match value {
        PhpMixed::Null => Ok(None),
        PhpMixed::String(s) => Ok(Some(s.clone())),
        other => Err(type_error(name, BStr::new("string or null"), other)),
    }
}
