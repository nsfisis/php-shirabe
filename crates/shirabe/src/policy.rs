pub mod abandoned_policy_config;
pub mod advisories_policy_config;
pub mod cooldown_policy_config;
pub mod custom_list_policy_config;
pub mod ignore_id_rule;
pub mod ignore_package_rule;
pub mod ignore_severity_rule;
pub mod ignore_unreachable;
pub mod list_policy_config;
pub mod malware_policy_config;
pub mod policy_config;

pub use abandoned_policy_config::*;
pub use advisories_policy_config::*;
pub use cooldown_policy_config::*;
pub use custom_list_policy_config::*;
pub use ignore_id_rule::*;
pub use ignore_package_rule::*;
pub use ignore_severity_rule::*;
pub use ignore_unreachable::*;
pub use list_policy_config::{ListPolicyConfig, ListPolicyConfigBase};
pub use malware_policy_config::*;
pub use policy_config::*;

use bstr::{BStr, BString};
use shirabe_php_shim::{PhpMixed, TypeError, bformat, canonical_int_key, get_debug_type};

/// A key of a PHP array, which PHP stores as an int when the string is a canonical integer.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ArrayKey<'a> {
    Int(i64),
    String(&'a BStr),
}

impl ArrayKey<'_> {
    /// `(string) $key`.
    pub(crate) fn to_php_string(self) -> BString {
        match self {
            ArrayKey::Int(i) => bformat!("{}", i),
            ArrayKey::String(s) => s.to_owned(),
        }
    }
}

/// The entries of a PHP array in order, with keys typed as PHP types them. `None` if the value is
/// not an array.
pub(crate) fn array_entries(value: &PhpMixed) -> Option<Vec<(ArrayKey<'_>, &PhpMixed)>> {
    match value {
        PhpMixed::List(list) => Some(
            list.iter()
                .enumerate()
                .map(|(i, v)| (ArrayKey::Int(i as i64), v))
                .collect(),
        ),
        PhpMixed::Array(map) => Some(
            map.iter()
                .map(|(k, v)| match canonical_int_key(k) {
                    Some(i) => (ArrayKey::Int(i), v),
                    None => (ArrayKey::String(BStr::new(k)), v),
                })
                .collect(),
        ),
        _ => None,
    }
}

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
pub(crate) fn array_arg<'a>(
    value: &'a PhpMixed,
    function: impl AsRef<[u8]>,
    position: usize,
    param: impl AsRef<[u8]>,
) -> anyhow::Result<Vec<(ArrayKey<'a>, &'a PhpMixed)>> {
    array_entries(value)
        .ok_or_else(|| type_error(function, position, param, BStr::new("array"), value))
}

/// A `bool` parameter under strict types.
pub(crate) fn bool_arg(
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
pub(crate) fn string_arg(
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
pub(crate) fn opt_string_arg(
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

/// `$array[$key] ?? $default` for a value that may not be an array.
pub(crate) fn get_or<'a>(
    array: &'a PhpMixed,
    key: impl AsRef<[u8]>,
    default: &'a PhpMixed,
) -> &'a PhpMixed {
    match array.get(key) {
        Some(PhpMixed::Null) | None => default,
        Some(value) => value,
    }
}

/// `isset($array[$key])`.
pub(crate) fn isset(array: &PhpMixed, key: impl AsRef<[u8]>) -> bool {
    !matches!(array.get(key), Some(PhpMixed::Null) | None)
}

/// `$value === []`.
pub(crate) fn is_empty_array(value: &PhpMixed) -> bool {
    match value {
        PhpMixed::List(list) => list.is_empty(),
        PhpMixed::Array(map) => map.is_empty(),
        _ => false,
    }
}
