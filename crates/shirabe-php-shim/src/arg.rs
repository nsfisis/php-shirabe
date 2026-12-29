use crate::{ArrayKey, PhpMixed, TypeError, array_entries, bformat, get_debug_type, to_array};
use bstr::{BStr, BString};
use indexmap::IndexMap;

/// The `TypeError` PHP throws for an argument of the wrong type.
fn type_error(
    function: impl AsRef<[u8]>,
    position: usize,
    param: impl AsRef<[u8]>,
    ty: &BStr,
    given: &PhpMixed,
) -> anyhow::Error {
    TypeError::new(bformat!(
        "{}(): Argument #{} (${}) must be of type {}, {} given",
        BStr::new(function.as_ref()),
        position,
        BStr::new(param.as_ref()),
        ty,
        get_debug_type(given)
    ))
    .into()
}

/// An `array` parameter under strict types.
pub fn array_arg<'a>(
    value: &'a PhpMixed,
    function: impl AsRef<[u8]>,
    position: usize,
    param: impl AsRef<[u8]>,
) -> anyhow::Result<Vec<(ArrayKey<'a>, &'a PhpMixed)>> {
    array_entries(value)
        .ok_or_else(|| type_error(function, position, param, BStr::new("array"), value))
}

/// An `array` parameter under strict types, as an owned map.
pub fn array_arg_owned(
    value: &PhpMixed,
    function: impl AsRef<[u8]>,
    position: usize,
    param: impl AsRef<[u8]>,
) -> anyhow::Result<IndexMap<BString, PhpMixed>> {
    match value {
        PhpMixed::List(_) | PhpMixed::Array(_) => Ok(to_array(value.clone())),
        other => Err(type_error(
            function,
            position,
            param,
            BStr::new("array"),
            other,
        )),
    }
}

/// A `bool` parameter under strict types.
pub fn bool_arg(
    value: &PhpMixed,
    function: impl AsRef<[u8]>,
    position: usize,
    param: impl AsRef<[u8]>,
) -> anyhow::Result<bool> {
    match value {
        PhpMixed::Bool(b) => Ok(*b),
        other => Err(type_error(
            function,
            position,
            param,
            BStr::new("bool"),
            other,
        )),
    }
}

/// A `string` parameter under strict types.
pub fn string_arg(
    value: &PhpMixed,
    function: impl AsRef<[u8]>,
    position: usize,
    param: impl AsRef<[u8]>,
) -> anyhow::Result<BString> {
    match value {
        PhpMixed::String(s) => Ok(s.clone()),
        other => Err(type_error(
            function,
            position,
            param,
            BStr::new("string"),
            other,
        )),
    }
}

/// A `?string` parameter under strict types.
pub fn opt_string_arg(
    value: &PhpMixed,
    function: impl AsRef<[u8]>,
    position: usize,
    param: impl AsRef<[u8]>,
) -> anyhow::Result<Option<BString>> {
    match value {
        PhpMixed::Null => Ok(None),
        PhpMixed::String(s) => Ok(Some(s.clone())),
        other => Err(type_error(
            function,
            position,
            param,
            BStr::new("?string"),
            other,
        )),
    }
}
