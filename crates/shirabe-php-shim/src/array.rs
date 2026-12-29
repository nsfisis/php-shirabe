use crate::{
    PhpMixed, ToPhpString, bformat, boolval, canonical_int_key, display_to_bytes,
    is_numeric_string, loosely_compare, strnatcasecmp, utf8_text,
};
use bstr::{B, BStr, BString};
use indexmap::IndexMap;

/// A key of a PHP array, which PHP stores as an int when the string is a canonical integer.
#[derive(Debug, Clone, Copy)]
pub enum ArrayKey<'a> {
    Int(i64),
    String(&'a BStr),
}

impl ArrayKey<'_> {
    /// `(string) $key`.
    pub fn to_php_string(self) -> BString {
        match self {
            ArrayKey::Int(i) => bformat!("{}", i),
            ArrayKey::String(s) => s.to_owned(),
        }
    }
}

/// The entries of a PHP array in order, with keys typed as PHP types them. `None` if the value is
/// not an array.
pub fn array_entries(value: &PhpMixed) -> Option<Vec<(ArrayKey<'_>, &PhpMixed)>> {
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

/// `$array[$key]`, or `None` where PHP finds no element. `value` may be of any type.
fn array_element<'a>(value: &'a PhpMixed, key: &[u8]) -> Option<&'a PhpMixed> {
    match value {
        PhpMixed::List(list) => list.get(usize::try_from(canonical_int_key(key)?).ok()?),
        PhpMixed::Array(map) => map.get(key),
        _ => None,
    }
}

/// `$array[$key] ?? $default` for a value that may not be an array.
pub fn get_or<'a>(
    array: &'a PhpMixed,
    key: impl AsRef<[u8]>,
    default: &'a PhpMixed,
) -> &'a PhpMixed {
    match array_element(array, key.as_ref()) {
        Some(PhpMixed::Null) | None => default,
        Some(value) => value,
    }
}

/// `isset($array[$key])` for a value that may not be an array.
// TODO(php-semantics): a string offset, as in `isset("abc"[0])`, is never set here.
pub fn isset(array: &PhpMixed, key: impl AsRef<[u8]>) -> bool {
    !matches!(
        array_element(array, key.as_ref()),
        Some(PhpMixed::Null) | None
    )
}

/// `$value === []`.
pub fn is_empty_array(value: &PhpMixed) -> bool {
    match value {
        PhpMixed::List(list) => list.is_empty(),
        PhpMixed::Array(map) => map.is_empty(),
        _ => false,
    }
}

pub fn array_values<K, V: Clone>(array: &IndexMap<K, V>) -> Vec<V> {
    array.values().cloned().collect()
}

pub fn array_values_mixed(value: &PhpMixed) -> Vec<PhpMixed> {
    match value {
        PhpMixed::List(items) => items.clone(),
        PhpMixed::Array(map) => map.values().cloned().collect(),
        _ => panic!("array_values(): Argument #1 ($array) must be of type array"),
    }
}

pub fn array_key_first(array: &PhpMixed) -> Option<PhpMixed> {
    match array {
        PhpMixed::List(items) => (!items.is_empty()).then_some(PhpMixed::Int(0)),
        PhpMixed::Array(map) => map.keys().next().map(|key| match canonical_int_key(key) {
            Some(i) => PhpMixed::Int(i),
            None => PhpMixed::String(key.clone()),
        }),
        _ => panic!("array_key_first(): Argument #1 ($array) must be of type array"),
    }
}

pub fn array_keys<K: Clone, V>(array: &IndexMap<K, V>) -> Vec<K> {
    array.keys().cloned().collect()
}

pub fn array_push<T>(array: &mut Vec<T>, value: T) -> i64 {
    array.push(value);
    array.len() as i64
}

pub fn array_search_in_vec(
    needle: impl AsRef<[u8]>,
    haystack: &[impl AsRef<[u8]>],
) -> Option<usize> {
    haystack.iter().position(|s| s.as_ref() == needle.as_ref())
}

pub fn array_slice_strs<T: Clone>(value: &[T], offset: i64, length: Option<i64>) -> Vec<T> {
    let (start, end) = php_slice_bounds(value.len() as i64, offset, length);
    value[start..end].to_vec()
}

pub fn array_fill_keys(keys: PhpMixed, value: PhpMixed) -> PhpMixed {
    let entries: Vec<&PhpMixed> = match &keys {
        PhpMixed::List(items) => items.iter().collect(),
        PhpMixed::Array(map) => map.values().collect(),
        _ => panic!("array_fill_keys(): Argument #1 ($keys) must be of type array"),
    };
    let mut result: IndexMap<BString, PhpMixed> = IndexMap::new();
    for key in entries {
        result.insert(key.to_php_string(), value.clone());
    }
    PhpMixed::Array(result)
}

/// PHP `array_merge`.
///
/// Must reproduce PHP's mixed integer/string key semantics:
/// - string keys: a later array's value overwrites an earlier one, keeping the
///   earlier key's position;
/// - integer-like keys ("0","1",...): values are appended and renumbered
///   sequentially across all inputs (they are NOT overwritten by key).
///
/// A naive per-entry `IndexMap::insert` is INCORRECT for inputs that mix string
/// and integer keys (e.g. an AliasPackage's provides/replaces, where
/// self.version expansion appends links under "0","1",... keys). See the typed
/// [`array_merge_map`] variant used by such call sites.
pub fn array_merge(array1: PhpMixed, array2: PhpMixed) -> PhpMixed {
    let mut result: IndexMap<BString, PhpMixed> = IndexMap::new();
    let mut next_int: i64 = 0;
    for array in [array1, array2] {
        match array {
            PhpMixed::List(items) => {
                for value in items {
                    result.insert(next_int.to_php_string(), value);
                    next_int += 1;
                }
            }
            PhpMixed::Array(map) => {
                for (key, value) in map {
                    if canonical_int_key(&key).is_some() {
                        result.insert(next_int.to_php_string(), value);
                        next_int += 1;
                        continue;
                    }
                    result.insert(key, value);
                }
            }
            _ => panic!("array_merge(): Argument must be of type array"),
        }
    }
    let is_list = result
        .keys()
        .enumerate()
        .all(|(i, k)| *k == i.to_php_string());
    if is_list {
        PhpMixed::List(result.into_values().collect())
    } else {
        PhpMixed::Array(result)
    }
}

/// PHP `array_merge` for a string-keyed map that MAY also contain integer-like
/// keys. Typed counterpart of [`array_merge`] for `IndexMap<String, V>` values
/// (e.g. `Link` maps from `getProvides`/`getReplaces`).
///
/// Must reproduce the same mixed-key semantics as [`array_merge`]: string keys
/// overwrite in place (later wins), integer-like keys ("0","1",...) are appended
/// and renumbered sequentially across both inputs. A naive `IndexMap::insert`
/// per entry is INCORRECT because it would collide on shared integer keys.
pub fn array_merge_map<K, V>(array1: IndexMap<K, V>, array2: IndexMap<K, V>) -> IndexMap<K, V>
where
    K: std::hash::Hash + Eq + AsRef<[u8]> + From<BString>,
{
    let mut result: IndexMap<K, V> = IndexMap::new();
    let mut next_int: i64 = 0;
    for array in [array1, array2] {
        for (key, value) in array {
            if canonical_int_key(key.as_ref()).is_some() {
                result.insert(next_int.to_php_string().into(), value);
                next_int += 1;
                continue;
            }
            result.insert(key, value);
        }
    }
    result
}

pub fn array_diff<T: Clone + PartialEq>(array1: &[T], array2: &[T]) -> Vec<T> {
    array1
        .iter()
        .filter(|&x| !array2.contains(x))
        .cloned()
        .collect()
}

// PHP's default array_unique flag is SORT_STRING, comparing elements as
// strings. For the `String`/`&str`-like element types used by every caller,
// `PartialEq` is equivalent. First occurrence is kept, matching PHP.
pub fn array_unique<T: Clone + PartialEq>(array: &[T]) -> Vec<T> {
    let mut result: Vec<T> = Vec::new();
    for item in array {
        if !result.contains(item) {
            result.push(item.clone());
        }
    }
    result
}

pub fn array_intersect_key(
    array1: &IndexMap<BString, PhpMixed>,
    array2: &IndexMap<BString, PhpMixed>,
) -> IndexMap<BString, PhpMixed> {
    array1
        .iter()
        .filter(|(k, _)| array2.contains_key(B(k)))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn array_replace_recursive(
    mut base: IndexMap<BString, PhpMixed>,
    replacement: IndexMap<BString, PhpMixed>,
) -> IndexMap<BString, PhpMixed> {
    for (key, replacement_value) in replacement {
        let merged = match base.get(&key) {
            Some(base_value) => {
                array_replace_recursive_value(base_value.clone(), replacement_value)
            }
            None => replacement_value,
        };
        base.insert(key, merged);
    }
    base
}

// PHP recurses only when both the existing and the replacing value are arrays;
// otherwise the replacing value wins outright.
fn array_replace_recursive_value(base: PhpMixed, replacement: PhpMixed) -> PhpMixed {
    match (base, replacement) {
        (PhpMixed::Array(base), PhpMixed::Array(replacement)) => {
            PhpMixed::Array(array_replace_recursive_assoc(base, replacement))
        }
        (PhpMixed::List(base), PhpMixed::List(replacement)) => {
            PhpMixed::List(array_replace_recursive_list(base, replacement))
        }
        (_, replacement) => replacement,
    }
}

fn array_replace_recursive_assoc(
    mut base: IndexMap<BString, PhpMixed>,
    replacement: IndexMap<BString, PhpMixed>,
) -> IndexMap<BString, PhpMixed> {
    for (key, replacement_value) in replacement {
        let merged = match base.get(&key) {
            Some(base_value) => {
                array_replace_recursive_value(base_value.clone(), replacement_value)
            }
            None => replacement_value,
        };
        base.insert(key, merged);
    }
    base
}

fn array_replace_recursive_list(
    mut base: Vec<PhpMixed>,
    replacement: Vec<PhpMixed>,
) -> Vec<PhpMixed> {
    for (index, replacement_value) in replacement.into_iter().enumerate() {
        if index < base.len() {
            base[index] = array_replace_recursive_value(base[index].clone(), replacement_value);
        } else {
            base.push(replacement_value);
        }
    }
    base
}

pub fn array_search_mixed(
    needle: &PhpMixed,
    haystack: &PhpMixed,
    strict: bool,
) -> Option<PhpMixed> {
    let matches = |value: &PhpMixed| -> bool {
        if strict {
            value == needle
        } else {
            loose_eq(value, needle)
        }
    };
    match haystack {
        PhpMixed::List(items) => items
            .iter()
            .position(matches)
            .map(|i| PhpMixed::Int(i as i64)),
        PhpMixed::Array(map) => map
            .iter()
            .find(|(_, value)| matches(value))
            .map(|(key, _)| php_key_to_mixed(key)),
        _ => None,
    }
}

pub fn array_search<K: Clone, V: AsRef<[u8]>>(
    needle: impl AsRef<[u8]>,
    haystack: &IndexMap<K, V>,
) -> Option<K> {
    haystack
        .iter()
        .find(|(_, value)| value.as_ref() == needle.as_ref())
        .map(|(key, _)| key.clone())
}

pub fn array_shift<T>(array: &mut Vec<T>) -> Option<T> {
    if array.is_empty() {
        None
    } else {
        Some(array.remove(0))
    }
}

pub fn array_pop<T>(array: &mut Vec<T>) -> Option<T> {
    array.pop()
}

pub fn array_unshift<T>(array: &mut Vec<T>, value: T) {
    array.insert(0, value);
}

pub fn array_reverse<T: Clone>(array: &[T], _preserve_keys: bool) -> Vec<T> {
    array.iter().rev().cloned().collect()
}

pub fn array_filter<T: Clone, F>(array: &[T], callback: F) -> Vec<T>
where
    F: Fn(&T) -> bool,
{
    array.iter().filter(|&x| callback(x)).cloned().collect()
}

pub fn array_filter_map<F>(
    array: &IndexMap<BString, PhpMixed>,
    callback: F,
) -> IndexMap<BString, PhpMixed>
where
    F: Fn(&PhpMixed) -> bool,
{
    array
        .iter()
        .filter(|&(_, v)| callback(v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn array_all<T, F>(array: &[T], callback: F) -> bool
where
    F: Fn(&T) -> bool,
{
    array.iter().all(callback)
}

pub fn array_any<T, F>(array: &[T], callback: F) -> bool
where
    F: Fn(&T) -> bool,
{
    array.iter().any(callback)
}

pub fn array_reduce<T, U, F>(array: &[T], callback: F, initial: U) -> U
where
    F: Fn(U, &T) -> U,
{
    array.iter().fold(initial, callback)
}

pub fn array_intersect<T: Clone + PartialEq>(array1: &[T], array2: &[T]) -> Vec<T> {
    array1
        .iter()
        .filter(|&x| array2.contains(x))
        .cloned()
        .collect()
}

pub fn array_flip(array: &PhpMixed) -> PhpMixed {
    let mut result: IndexMap<BString, PhpMixed> = IndexMap::new();
    match array {
        PhpMixed::List(items) => {
            for (i, value) in items.iter().enumerate() {
                match value {
                    PhpMixed::Int(n) => {
                        result.insert(n.to_php_string(), PhpMixed::Int(i as i64));
                    }
                    PhpMixed::String(s) => {
                        result.insert(s.clone(), PhpMixed::Int(i as i64));
                    }
                    // Non int/string values cannot be array keys and are skipped.
                    _ => {}
                }
            }
        }
        PhpMixed::Array(map) => {
            for (key, value) in map {
                match value {
                    PhpMixed::Int(n) => {
                        result.insert(n.to_php_string(), php_key_to_mixed(key));
                    }
                    PhpMixed::String(s) => {
                        result.insert(s.clone(), php_key_to_mixed(key));
                    }
                    _ => {}
                }
            }
        }
        _ => panic!("array_flip(): Argument #1 ($array) must be of type array"),
    }
    PhpMixed::Array(result)
}

pub fn array_key_exists<Q, K, V>(key: &Q, array: &IndexMap<K, V>) -> bool
where
    Q: ?Sized + std::hash::Hash + indexmap::Equivalent<K>,
{
    array.contains_key(key)
}

pub fn array_is_list(array: &PhpMixed) -> bool {
    match array {
        PhpMixed::List(_) => true,
        PhpMixed::Array(map) => map.keys().enumerate().all(|(i, k)| *k == i.to_php_string()),
        _ => panic!("array_is_list(): Argument #1 ($array) must be of type array"),
    }
}

pub fn array_splice<T>(
    array: &mut Vec<T>,
    offset: i64,
    length: Option<i64>,
    replacement: Vec<T>,
) -> Vec<T> {
    let (start, end) = php_slice_bounds(array.len() as i64, offset, length);
    array.splice(start..end, replacement).collect()
}

pub fn array_merge_recursive(arrays: Vec<PhpMixed>) -> PhpMixed {
    let mut acc: Vec<(MergeKey, PhpMixed)> = Vec::new();
    let mut next_int: i64 = 0;
    for arr in arrays {
        merge_recursive_into(&mut acc, &mut next_int, arr);
    }
    merge_build(acc)
}

#[derive(Clone)]
enum MergeKey {
    Int(i64),
    Str(BString),
}

// Split a PHP array value into (key, value) entries. Integer and integer-like
// string keys become `Int`, everything else stays `Str`, matching how PHP
// normalises array keys.
fn merge_entries(value: PhpMixed) -> Vec<(MergeKey, PhpMixed)> {
    match value {
        PhpMixed::List(items) => items
            .into_iter()
            .enumerate()
            .map(|(i, v)| (MergeKey::Int(i as i64), v))
            .collect(),
        PhpMixed::Array(map) => map
            .into_iter()
            .map(|(k, v)| (merge_parse_key(k), v))
            .collect(),
        _ => panic!("array_merge_recursive(): Argument must be of type array"),
    }
}

fn merge_parse_key(key: BString) -> MergeKey {
    match canonical_int_key(&key) {
        Some(n) => MergeKey::Int(n),
        None => MergeKey::Str(key),
    }
}

// Wrap a scalar into a single-element list, mirroring PHP's behaviour of
// promoting a non-array value to an array before a recursive merge.
fn merge_wrap_array(value: PhpMixed) -> PhpMixed {
    match value {
        PhpMixed::List(_) | PhpMixed::Array(_) => value,
        scalar => PhpMixed::List(vec![scalar]),
    }
}

fn merge_recursive_into(acc: &mut Vec<(MergeKey, PhpMixed)>, next_int: &mut i64, src: PhpMixed) {
    for (key, value) in merge_entries(src) {
        match key {
            MergeKey::Int(_) => {
                acc.push((MergeKey::Int(*next_int), value));
                *next_int += 1;
            }
            MergeKey::Str(s) => {
                let existing = acc
                    .iter()
                    .position(|(k, _)| matches!(k, MergeKey::Str(es) if *es == s));
                match existing {
                    Some(pos) => {
                        let merged = merge_two_recursive(acc[pos].1.clone(), value);
                        acc[pos].1 = merged;
                    }
                    None => acc.push((MergeKey::Str(s), value)),
                }
            }
        }
    }
}

fn merge_two_recursive(a: PhpMixed, b: PhpMixed) -> PhpMixed {
    let mut acc = merge_entries(merge_wrap_array(a));
    let mut next_int = acc
        .iter()
        .filter_map(|(k, _)| match k {
            MergeKey::Int(n) => Some(*n + 1),
            MergeKey::Str(_) => None,
        })
        .max()
        .unwrap_or(0);
    merge_recursive_into(&mut acc, &mut next_int, merge_wrap_array(b));
    merge_build(acc)
}

// Re-assemble entries into a PhpMixed, preferring a `List` when the keys are a
// dense 0..n integer sequence (PHP renders such an array as a list).
fn merge_build(acc: Vec<(MergeKey, PhpMixed)>) -> PhpMixed {
    let is_list = acc
        .iter()
        .enumerate()
        .all(|(i, (k, _))| matches!(k, MergeKey::Int(n) if *n == i as i64));
    if is_list {
        PhpMixed::List(acc.into_iter().map(|(_, v)| v).collect())
    } else {
        PhpMixed::Array(
            acc.into_iter()
                .map(|(k, v)| match k {
                    MergeKey::Int(n) => (n.to_php_string(), v),
                    MergeKey::Str(s) => (s, v),
                })
                .collect(),
        )
    }
}

pub fn array_slice<K: Clone + std::hash::Hash + Eq, V: Clone>(
    array: &IndexMap<K, V>,
    offset: i64,
    length: Option<i64>,
) -> IndexMap<K, V> {
    let (start, end) = php_slice_bounds(array.len() as i64, offset, length);
    array
        .iter()
        .skip(start)
        .take(end - start)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn array_map<T, U, F>(callback: F, array: &[T]) -> Vec<U>
where
    F: Fn(&T) -> U,
{
    array.iter().map(callback).collect()
}

pub fn array_chunk<T: Clone>(array: &[T], size: i64, _preserve_keys: bool) -> Vec<Vec<T>> {
    array.chunks(size as usize).map(|c| c.to_vec()).collect()
}

pub fn array_diff_key(
    array1: IndexMap<BString, PhpMixed>,
    array2: &IndexMap<BString, PhpMixed>,
) -> IndexMap<BString, PhpMixed> {
    array1
        .into_iter()
        .filter(|(k, _)| !array2.contains_key(B(k)))
        .collect()
}

/// Map a PHP array key (always stored as a `String` here) back to its PHP value
/// type: an integer-like key becomes an int, anything else stays a string.
fn php_key_to_mixed(key: &BString) -> PhpMixed {
    match canonical_int_key(key) {
        Some(n) => PhpMixed::Int(n),
        None => PhpMixed::String(key.clone()),
    }
}

/// Resolve PHP array_slice/substr-style (offset, length) into a `[start, end)`
/// pair of indices, honouring negative offsets and lengths.
fn php_slice_bounds(len: i64, offset: i64, length: Option<i64>) -> (usize, usize) {
    let start = if offset < 0 {
        (len + offset).max(0)
    } else {
        offset.min(len)
    };
    let end = match length {
        None => len,
        Some(l) if l < 0 => (len + l).max(start),
        Some(l) => (start + l).min(len),
    };
    (start as usize, end as usize)
}

pub fn in_array_strict<'a>(
    needle: impl Into<PhpMixed>,
    haystack: impl IntoIterator<Item = &'a PhpMixed>,
) -> bool {
    let needle = needle.into();
    haystack.into_iter().any(|value| *value == needle)
}

pub fn in_array_loose<'a>(
    needle: impl Into<PhpMixed>,
    haystack: impl IntoIterator<Item = &'a PhpMixed>,
) -> bool {
    let needle = needle.into();
    haystack.into_iter().any(|value| loose_eq(value, &needle))
}

/// PHP numeric-string-aware conversion to a number, used by loose comparison.
fn loose_to_number(s: &[u8]) -> Option<f64> {
    if is_numeric_string(s) {
        utf8_text(s)?.trim().parse::<f64>().ok()
    } else {
        None
    }
}

fn loose_num_to_string(value: &PhpMixed) -> BString {
    match value {
        PhpMixed::Int(i) => i.to_php_string(),
        PhpMixed::Float(f) => display_to_bytes(f),
        _ => BString::default(),
    }
}

fn loose_num_value(value: &PhpMixed) -> f64 {
    match value {
        PhpMixed::Int(i) => *i as f64,
        PhpMixed::Float(f) => *f,
        _ => 0.0,
    }
}

/// PHP `==` loose comparison.
pub fn loose_eq(a: &PhpMixed, b: &PhpMixed) -> bool {
    use PhpMixed::*;
    match (a, b) {
        (Null, Null) => true,
        // null compares loosely against the "empty"/false-y value of the other type.
        (Null, other) | (other, Null) => !boolval(other),
        // If either operand is a bool, both are converted to bool.
        (Bool(x), other) => *x == boolval(other),
        (other, Bool(y)) => boolval(other) == *y,
        (Int(x), Int(y)) => x == y,
        (Int(_) | Float(_), Int(_) | Float(_)) => loose_num_value(a) == loose_num_value(b),
        (String(x), String(y)) => match (loose_to_number(x), loose_to_number(y)) {
            (Some(nx), Some(ny)) => nx == ny,
            _ => x == y,
        },
        (Int(_) | Float(_), String(s)) => match loose_to_number(s) {
            Some(ns) => loose_num_value(a) == ns,
            None => loose_num_to_string(a) == *s,
        },
        (String(s), Int(_) | Float(_)) => match loose_to_number(s) {
            Some(ns) => loose_num_value(b) == ns,
            None => *s == loose_num_to_string(b),
        },
        (List(x), List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| loose_eq(p, q))
        }
        (Array(x), Array(y)) | (Object(x), Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).map(|w| loose_eq(v, w)).unwrap_or(false))
        }
        _ => false,
    }
}

pub fn krsort<V>(array: &mut IndexMap<i64, V>) {
    array.sort_by(|k1, _, k2, _| k2.cmp(k1));
}

pub fn uasort<T, F>(array: &mut [T], compare: F)
where
    F: FnMut(&T, &T) -> i64,
{
    let mut compare = compare;
    array.sort_by(|a, b| compare(a, b).cmp(&0));
}

pub fn uasort_map<K, V, F>(array: &mut IndexMap<K, V>, compare: F)
where
    F: FnMut(&V, &V) -> i64,
{
    let mut compare = compare;
    array.sort_by(|_, v1, _, v2| compare(v1, v2).cmp(&0));
}

pub fn sort<T: Ord>(array: &mut [T]) {
    array.sort();
}

/// `sort()` with `SORT_REGULAR` over ints, floats and strings.
pub fn sort_mixed(array: &mut [PhpMixed]) {
    array.sort_by(compare_scalars);
}

/// PHP `<=>` between ints, floats and strings.
fn compare_scalars(a: &PhpMixed, b: &PhpMixed) -> std::cmp::Ordering {
    use PhpMixed::*;
    let compare_floats = |x: f64, y: f64| x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Greater);
    match (a, b) {
        (Int(x), Int(y)) => x.cmp(y),
        (Int(_) | Float(_), Int(_) | Float(_)) => {
            compare_floats(loose_num_value(a), loose_num_value(b))
        }
        (String(x), String(y)) => loosely_compare(x, y),
        (Int(_) | Float(_), String(s)) => match loose_to_number(s) {
            Some(n) => compare_floats(loose_num_value(a), n),
            None => loose_num_to_string(a).cmp(s),
        },
        (String(_), Int(_) | Float(_)) => compare_scalars(b, a).reverse(),
        // TODO(php-semantics): the comparisons with null, bool, array and object.
        _ => todo!(),
    }
}

pub const SORT_REGULAR: i64 = 0;
pub const SORT_NUMERIC: i64 = 1;
pub const SORT_STRING: i64 = 2;
pub const SORT_NATURAL: i64 = 6;
pub const SORT_FLAG_CASE: i64 = 8;

pub fn usort<T, F>(array: &mut [T], compare: F)
where
    F: FnMut(&T, &T) -> i64,
{
    let mut compare = compare;
    array.sort_by(|a, b| compare(a, b).cmp(&0));
}

pub fn ksort<K: AsRef<[u8]>, V>(array: &mut IndexMap<K, V>) {
    array.sort_by(|k1, _, k2, _| php_sort_regular_key(k1.as_ref(), k2.as_ref()));
}

// PHP's default SORT_REGULAR comparison for array keys: two integer-like keys
// compare numerically, otherwise byte-wise as strings.
// TODO(php-semantics): full SORT_REGULAR semantics for mixed integer/non-numeric-string
// keys are not reproduced; every current caller uses homogeneous string keys.
fn php_sort_regular_key(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    if let (Some(na), Some(nb)) = (canonical_int_key(a), canonical_int_key(b)) {
        return na.cmp(&nb);
    }
    a.cmp(b)
}

pub fn asort<K, V: Ord>(array: &mut IndexMap<K, V>) {
    array.sort_by(|_, v1, _, v2| v1.cmp(v2));
}

pub fn uksort<K, Q, V, F>(array: &mut IndexMap<K, V>, callback: F)
where
    K: AsRef<Q>,
    Q: ?Sized,
    F: FnMut(&Q, &Q) -> i64,
{
    let mut callback = callback;
    array.sort_by(|k1, _, k2, _| callback(k1.as_ref(), k2.as_ref()).cmp(&0));
}

pub fn sort_natural_flag_case<T: AsRef<[u8]>>(values: &mut [T]) {
    values.sort_by(|a, b| strnatcasecmp(a, b).cmp(&0));
}

pub fn count(value: &PhpMixed) -> usize {
    match value {
        PhpMixed::List(items) => items.len(),
        PhpMixed::Array(entries) => entries.len(),
        PhpMixed::Object(object) => object.len(),
        // PHP 8 throws a `TypeError` for non-countable arguments.
        PhpMixed::Null
        | PhpMixed::Bool(_)
        | PhpMixed::Int(_)
        | PhpMixed::Float(_)
        | PhpMixed::String(_) => {
            panic!("count(): Argument #1 ($value) must be of type Countable|array")
        }
    }
}

pub fn iterator_to_array<I>(iter: I) -> Vec<I::Item>
where
    I: IntoIterator,
{
    iter.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_key_first_matches_php() {
        // Expected values are the output of PHP 8.5.12's array_key_first().
        let map = |key: &[u8]| PhpMixed::Array(IndexMap::from([(key.into(), PhpMixed::Int(1))]));
        assert_eq!(array_key_first(&map(b"10")), Some(PhpMixed::Int(10)));
        assert_eq!(
            array_key_first(&map(b"01")),
            Some(PhpMixed::String("01".into()))
        );
        assert_eq!(
            array_key_first(&PhpMixed::List(vec![PhpMixed::Int(5)])),
            Some(PhpMixed::Int(0))
        );
        assert_eq!(array_key_first(&PhpMixed::List(vec![])), None);
    }
}
