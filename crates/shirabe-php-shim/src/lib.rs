extern crate self as shirabe_php_shim;

mod arg;
mod array;
mod bytes;
mod compress;
mod curl;
mod datetime;
mod env;
mod exception;
mod exit;
mod filter;
mod fs;
mod hash;
mod json;
mod json_serializer;
mod math;
mod net;
mod object;
mod openssl;
mod phar;
mod preg;
mod process;
mod random;
mod runtime;
mod stream;
mod string;
mod url;
mod var;
mod xml;
mod zip;

pub use arg::*;
pub use array::*;
pub use bytes::*;
pub use compress::*;
pub use curl::*;
pub use datetime::*;
pub use env::*;
pub use exception::*;
pub use exit::*;
pub use filter::*;
pub use fs::*;
pub use hash::*;
pub use json::*;
pub use json_serializer::*;
pub use math::*;
pub use net::*;
pub use object::*;
pub use openssl::*;
pub use phar::*;
pub use preg::*;
pub use process::*;
pub use random::*;
pub use runtime::*;
pub use stream::*;
pub use string::*;
pub use url::*;
pub use var::*;
pub use xml::*;
pub use zip::*;

use bstr::{BString, ByteSlice as _};
use indexmap::IndexMap;

#[derive(Debug, Clone, Default)]
pub enum PhpMixed {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(bstr::BString),
    List(Vec<PhpMixed>),
    Array(IndexMap<BString, PhpMixed>),
    // TODO(type-model): consolidate Object to Array.
    Object(IndexMap<BString, PhpMixed>),
    // Resources, arbitrary objects and callables are intentionally excluded. Do not add these
    // things to this type.
}

/// A PHP string, which a serializer receives as bytes. See [`PhpJson`].
struct ByteString<'a>(&'a [u8]);

impl serde::Serialize for ByteString<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}

/// `#[serde(serialize_with = "...")]` adapters for PHP strings held as bytes. Each passes the
/// bytes to `serialize_bytes`; serialize the value through [`PhpJson`](crate::PhpJson)
/// to write them as JSON strings.
pub mod json_bytes {
    use crate::ByteString;
    use bstr::BString;
    use indexmap::IndexMap;
    use serde::Serialize as _;
    use serde::ser::{SerializeMap as _, SerializeSeq as _};

    struct StrMap<'a>(&'a IndexMap<BString, BString>);

    struct StrVec<'a>(&'a [BString]);

    impl serde::Serialize for StrVec<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            str_vec(self.0, serializer)
        }
    }

    impl serde::Serialize for StrMap<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            str_map(self.0, serializer)
        }
    }

    pub fn str<S: serde::Serializer>(value: &BString, serializer: S) -> Result<S::Ok, S::Error> {
        ByteString(value).serialize(serializer)
    }

    pub fn option_str<S: serde::Serializer>(
        value: &Option<BString>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => ByteString(value).serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    /// Like [`option_str`], for a field whose value is itself nullable: `Some(None)` writes `null`.
    pub fn option_option_str<S: serde::Serializer>(
        value: &Option<Option<BString>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        option_str(value.as_ref().unwrap_or(&None), serializer)
    }

    pub fn str_vec<S: serde::Serializer>(
        value: &[BString],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(value.len()))?;
        for item in value {
            seq.serialize_element(&ByteString(item))?;
        }
        seq.end()
    }

    pub fn str_map<S: serde::Serializer>(
        value: &IndexMap<BString, BString>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (k, v) in value {
            map.serialize_entry(&ByteString(k), &ByteString(v))?;
        }
        map.end()
    }

    pub fn option_str_vec<S: serde::Serializer, V: AsRef<[BString]>>(
        value: &Option<V>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => str_vec(value.as_ref(), serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn option_str_map<
        S: serde::Serializer,
        M: std::borrow::Borrow<IndexMap<BString, BString>>,
    >(
        value: &Option<M>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => str_map(value.borrow(), serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn str_map_vec<S: serde::Serializer>(
        value: &[IndexMap<BString, BString>],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(value.len()))?;
        for item in value {
            seq.serialize_element(&StrMap(item))?;
        }
        seq.end()
    }

    /// A map keyed by PHP strings. PHP's `json_encode()` writes an empty array as `[]`.
    pub fn keyed<S: serde::Serializer, V: serde::Serialize>(
        value: &IndexMap<BString, V>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if value.is_empty() {
            return serializer.serialize_seq(Some(0))?.end();
        }
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (k, v) in value {
            map.serialize_entry(&ByteString(k), v)?;
        }
        map.end()
    }

    pub fn option_keyed<
        S: serde::Serializer,
        V: serde::Serialize,
        M: std::borrow::Borrow<IndexMap<BString, V>>,
    >(
        value: &Option<M>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => keyed(value.borrow(), serializer),
            None => serializer.serialize_none(),
        }
    }

    /// Like [`keyed`], for values that are lists of PHP strings.
    pub fn keyed_str_vec<S: serde::Serializer>(
        value: &IndexMap<BString, Vec<BString>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if value.is_empty() {
            return serializer.serialize_seq(Some(0))?.end();
        }
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (k, v) in value {
            map.serialize_entry(&ByteString(k), &StrVec(v))?;
        }
        map.end()
    }

    /// Like [`keyed`], for values that are themselves optional PHP strings.
    pub fn keyed_option_str<S: serde::Serializer>(
        value: &IndexMap<BString, Option<BString>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if value.is_empty() {
            return serializer.serialize_seq(Some(0))?.end();
        }
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (k, v) in value {
            map.serialize_entry(&ByteString(k), &v.as_ref().map(|v| ByteString(v)))?;
        }
        map.end()
    }
}

impl serde::Serialize for PhpMixed {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::{SerializeMap as _, SerializeSeq as _};
        match self {
            PhpMixed::Null => serializer.serialize_none(),
            PhpMixed::Bool(b) => serializer.serialize_bool(*b),
            PhpMixed::Int(i) => serializer.serialize_i64(*i),
            PhpMixed::Float(f) => serializer.serialize_f64(*f),
            PhpMixed::String(s) => ByteString(s).serialize(serializer),
            PhpMixed::List(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            PhpMixed::Array(entries) => {
                // PHP arrays do not distinguish an empty map from an empty list, and
                // `json_encode([])` always emits `[]`. Mirror that so an empty associative
                // array encodes as `[]` rather than `{}`.
                if entries.is_empty() {
                    return serializer.serialize_seq(Some(0))?.end();
                }
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    map.serialize_entry(&ByteString(k), v)?;
                }
                map.end()
            }
            PhpMixed::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    map.serialize_entry(&ByteString(k), v)?;
                }
                map.end()
            }
        }
    }
}

/// PHP `===` semantics: type-strict and, for arrays, order-sensitive.
impl PartialEq for PhpMixed {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (PhpMixed::Null, PhpMixed::Null) => true,
            (PhpMixed::Bool(a), PhpMixed::Bool(b)) => a == b,
            (PhpMixed::Int(a), PhpMixed::Int(b)) => a == b,
            (PhpMixed::Float(a), PhpMixed::Float(b)) => a == b,
            (PhpMixed::String(a), PhpMixed::String(b)) => a == b,
            (PhpMixed::List(a), PhpMixed::List(b)) => a == b,
            (PhpMixed::Array(a), PhpMixed::Array(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|((ka, va), (kb, vb))| ka == kb && va == vb)
            }
            (PhpMixed::Object(a), PhpMixed::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|((ka, va), (kb, vb))| ka == kb && va == vb)
            }
            _ => false,
        }
    }
}

impl PhpMixed {
    pub fn string(s: impl Into<BString>) -> PhpMixed {
        PhpMixed::String(s.into())
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            PhpMixed::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            PhpMixed::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self {
            PhpMixed::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_string(&self) -> Option<&bstr::BStr> {
        match self {
            PhpMixed::String(s) => Some(s.as_bstr()),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&Vec<PhpMixed>> {
        match self {
            PhpMixed::List(l) => Some(l),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&IndexMap<BString, PhpMixed>> {
        match self {
            PhpMixed::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_array_mut(&mut self) -> Option<&mut IndexMap<BString, PhpMixed>> {
        match self {
            PhpMixed::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_list_mut(&mut self) -> Option<&mut Vec<PhpMixed>> {
        match self {
            PhpMixed::List(l) => Some(l),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&IndexMap<BString, PhpMixed>> {
        match self {
            PhpMixed::Object(o) => Some(o),
            _ => None,
        }
    }

    /// Values of an array in insertion order. Panics on non-array values, mirroring the TypeError
    /// PHP raises when an array is expected.
    pub fn values(&self) -> Vec<&PhpMixed> {
        match self {
            PhpMixed::List(l) => l.iter().collect(),
            PhpMixed::Array(a) | PhpMixed::Object(a) => a.values().collect(),
            other => panic!("expected an array, got {:?}", other),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, PhpMixed::Null)
    }

    /// PHP's `$value[] = $item`. Null and false auto-vivify an empty array first.
    pub fn push(&mut self, item: PhpMixed) -> anyhow::Result<()> {
        if matches!(self, PhpMixed::Null | PhpMixed::Bool(false)) {
            *self = PhpMixed::List(Vec::new());
        }
        match self {
            PhpMixed::List(list) => {
                list.push(item);
                Ok(())
            }
            PhpMixed::Array(map) => {
                let next = map
                    .keys()
                    .filter_map(|k| canonical_int_key(k))
                    .max()
                    .map_or(0, |max| max + 1);
                map.insert(next.to_php_string(), item);
                Ok(())
            }
            PhpMixed::String(_) => Err(Error::new("[] operator not supported for strings").into()),
            PhpMixed::Object(_) => {
                Err(Error::new("Cannot use object of type stdClass as array").into())
            }
            _ => Err(Error::new("Cannot use a scalar value as an array").into()),
        }
    }

    /// PHP loose boolean cast `(bool) $value`.
    pub fn to_bool(&self) -> bool {
        self.is_truthy()
    }

    pub fn get(&self, key: impl AsRef<[u8]>) -> Option<&PhpMixed> {
        self.as_array().and_then(|m| m.get(key.as_ref()))
    }

    /// Treats PhpMixed::Null as None, everything else as Some.
    pub fn as_opt(&self) -> Option<&PhpMixed> {
        if self.is_null() { None } else { Some(self) }
    }

    pub fn unwrap_or(self, default: PhpMixed) -> PhpMixed {
        if self.is_null() { default } else { self }
    }

    pub fn unwrap_or_default(self) -> PhpMixed {
        if self.is_null() { PhpMixed::Null } else { self }
    }

    pub fn unwrap(self) -> PhpMixed {
        if self.is_null() {
            panic!("called `PhpMixed::unwrap()` on a `Null` value");
        }
        self
    }

    /// Treats PhpMixed::Null as None and applies the function for chaining.
    pub fn and_then<U, F: FnOnce(&PhpMixed) -> Option<U>>(&self, f: F) -> Option<U> {
        self.as_opt().and_then(f)
    }

    /// Treats `Null` and `Bool(false)` as the falsy case, anything else as Some.
    pub fn ok_or_else<E, F: FnOnce() -> E>(self, err: F) -> Result<PhpMixed, E> {
        match self {
            PhpMixed::Null | PhpMixed::Bool(false) => Err(err()),
            v => Ok(v),
        }
    }
}

impl From<()> for PhpMixed {
    fn from(_value: ()) -> Self {
        PhpMixed::Null
    }
}

impl From<bool> for PhpMixed {
    fn from(value: bool) -> Self {
        PhpMixed::Bool(value)
    }
}

/// Blanket downcast helper so trait objects (`dyn Command`, `dyn OutputInterface`,
/// etc.) can be downcast to their concrete type, mirroring PHP `instanceof`.
pub trait AsAny {
    fn as_any(&self) -> &dyn std::any::Any;
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}

impl<T: std::any::Any> AsAny for T {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// A ported type that reports the name of the PHP class it was ported from.
///
/// For ported types the PHP class name is stated once at the type's definition through
/// [`impl_php_class!`]; proxy types backed by a PHP-side entity report the entity's runtime
/// class instead. Implement this wherever the port needs what PHP's `\get_class()` would
/// report.
pub trait PhpClass {
    /// The fully-qualified class name, e.g. `Composer\Command\InstallCommand`.
    fn php_class_name(&self) -> &bstr::BStr;

    /// PHP's `get_debug_type()`. The name of an anonymous class contains a NUL byte, e.g.,
    /// `<parent class>@anonymous<NUL><file><line>`. `get_debug_type()` truncates the NUL, the
    /// file and the line.
    fn get_debug_type(&self) -> &bstr::BStr {
        let class = self.php_class_name();
        match class.find_byte(0) {
            Some(end) => &class[..end],
            None => class,
        }
    }
}

/// Implements [`PhpClass`] for a ported type, given the fully-qualified name of the PHP
/// class it was ported from.
///
/// ```ignore
/// impl_php_class!(InstallCommand, r"Composer\Command\InstallCommand");
/// ```
#[macro_export]
macro_rules! impl_php_class {
    ($ty:ty, $class_name:literal) => {
        impl $crate::PhpClass for $ty {
            fn php_class_name(&self) -> &::bstr::BStr {
                ::bstr::BStr::new($class_name)
            }
        }
    };
}

impl From<i64> for PhpMixed {
    fn from(value: i64) -> Self {
        PhpMixed::Int(value)
    }
}

impl From<f64> for PhpMixed {
    fn from(value: f64) -> Self {
        PhpMixed::Float(value)
    }
}

#[expect(clippy::disallowed_types, reason = "a string literal")]
impl From<&str> for PhpMixed {
    fn from(value: &str) -> Self {
        PhpMixed::string(value)
    }
}

impl From<BString> for PhpMixed {
    fn from(value: BString) -> Self {
        PhpMixed::String(value)
    }
}

impl From<&bstr::BStr> for PhpMixed {
    fn from(value: &bstr::BStr) -> Self {
        PhpMixed::String(value.to_owned())
    }
}

impl<T> From<IndexMap<BString, T>> for PhpMixed
where
    T: Into<PhpMixed>,
{
    fn from(value: IndexMap<BString, T>) -> Self {
        PhpMixed::Array(value.into_iter().map(|(k, v)| (k, v.into())).collect())
    }
}

impl<T> From<Vec<T>> for PhpMixed
where
    T: Into<PhpMixed>,
{
    fn from(value: Vec<T>) -> Self {
        PhpMixed::List(value.into_iter().map(|v| v.into()).collect())
    }
}

impl<T> From<Option<T>> for PhpMixed
where
    T: Into<PhpMixed>,
{
    fn from(value: Option<T>) -> Self {
        match value {
            Some(v) => v.into(),
            None => PhpMixed::Null,
        }
    }
}

impl<T> From<Box<T>> for PhpMixed
where
    T: Into<PhpMixed>,
{
    fn from(value: Box<T>) -> Self {
        (*value).into()
    }
}

#[derive(Debug, Clone)]
pub enum PhpResource {
    Stdin,
    Stdout,
    Stderr,
    Stream(std::rc::Rc<std::cell::RefCell<StreamState>>),
    Process(std::rc::Rc<std::cell::RefCell<process::ProcessState>>),
}

impl PhpResource {
    /// Returns the underlying OS file descriptor backing this resource, when it has one.
    /// Used by `stream_set_blocking`/`stream_select` to drive `fcntl(2)`/`select(2)`. In-memory
    /// streams (`php://memory`/`php://temp`) and process handles have no fd and return `None`.
    fn raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        use std::os::unix::io::AsRawFd as _;
        match self {
            PhpResource::Stdin => Some(std::io::stdin().as_raw_fd()),
            PhpResource::Stdout => Some(std::io::stdout().as_raw_fd()),
            PhpResource::Stderr => Some(std::io::stderr().as_raw_fd()),
            PhpResource::Process(_) => None,
            PhpResource::Stream(state) => {
                let state = state.borrow();
                if state.closed {
                    return None;
                }
                match &state.backing {
                    StreamBacking::File(f) => Some(f.as_raw_fd()),
                    StreamBacking::Pipe(p) => Some(p.as_raw_fd()),
                    StreamBacking::Memory(_) => None,
                }
            }
        }
    }
}

/// Combined capability of every seekable byte stream backing. Both `std::fs::File`
/// and `std::io::Cursor<Vec<u8>>` satisfy it, so a stream can be driven uniformly.
pub trait ReadWriteSeek: std::io::Read + std::io::Write + std::io::Seek {}
impl<T: std::io::Read + std::io::Write + std::io::Seek> ReadWriteSeek for T {}

#[derive(Debug)]
pub enum StreamBacking {
    /// A real file on disk (also `/dev/null`); the OS tracks the position.
    File(std::fs::File),
    /// `php://memory` and `php://temp` — an in-memory growable buffer.
    /// TODO(php-semantics): `php://temp/maxmemory:N` spills to a temp file past N bytes;
    /// the threshold is ignored here and everything stays in memory.
    Memory(std::io::Cursor<Vec<u8>>),
    /// A child process pipe created by `proc_open`. Half-duplex and not seekable.
    Pipe(ChildPipe),
}

impl StreamBacking {
    fn as_rws(&mut self) -> &mut dyn ReadWriteSeek {
        match self {
            StreamBacking::File(f) => f,
            StreamBacking::Memory(c) => c,
            StreamBacking::Pipe(p) => p,
        }
    }
}

/// One end of a child process pipe. Each variant supports only the direction PHP
/// allows for it; the unsupported operations return `ErrorKind::Unsupported` so the
/// `ReadWriteSeek` contract is satisfied without pretending pipes are seekable.
#[derive(Debug)]
pub enum ChildPipe {
    In(std::process::ChildStdin),
    Out(std::process::ChildStdout),
    Err(std::process::ChildStderr),
    /// The parent end of a pipe wired to a child descriptor beyond stderr. `std::process::Child`
    /// exposes no typed handle for those, so the raw end is kept as a file. Its direction is
    /// carried by the owning `StreamState`'s `readable`/`writable` flags.
    Extra(std::fs::File),
}

impl std::io::Read for ChildPipe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            ChildPipe::Out(o) => o.read(buf),
            ChildPipe::Err(e) => e.read(buf),
            ChildPipe::Extra(f) => f.read(buf),
            ChildPipe::In(_) => Err(std::io::Error::from(std::io::ErrorKind::Unsupported)),
        }
    }
}

impl std::io::Write for ChildPipe {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            ChildPipe::In(i) => i.write(buf),
            ChildPipe::Extra(f) => f.write(buf),
            ChildPipe::Out(_) | ChildPipe::Err(_) => {
                Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            ChildPipe::In(i) => i.flush(),
            ChildPipe::Extra(f) => f.flush(),
            ChildPipe::Out(_) | ChildPipe::Err(_) => Ok(()),
        }
    }
}

impl std::io::Seek for ChildPipe {
    fn seek(&mut self, _pos: std::io::SeekFrom) -> std::io::Result<u64> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

impl std::os::unix::io::AsRawFd for ChildPipe {
    fn as_raw_fd(&self) -> std::os::unix::io::RawFd {
        match self {
            ChildPipe::In(i) => i.as_raw_fd(),
            ChildPipe::Out(o) => o.as_raw_fd(),
            ChildPipe::Err(e) => e.as_raw_fd(),
            ChildPipe::Extra(f) => f.as_raw_fd(),
        }
    }
}

#[derive(Debug)]
pub struct StreamState {
    backing: StreamBacking,
    /// Whether the mode opened the stream for reading.
    readable: bool,
    /// Whether the mode opened the stream for writing.
    writable: bool,
    /// Set once a read attempt sees end-of-stream, mirroring PHP's `feof()` which
    /// only reports true after a read has hit the end; cleared by a seek.
    eof: bool,
    closed: bool,
    /// The mode string passed to `fopen`, reported back by `stream_get_meta_data`.
    mode: BString,
    /// The path/URI the stream was opened from, reported back by `stream_get_meta_data`.
    uri: BString,
}

impl StreamState {
    fn new(
        backing: StreamBacking,
        readable: bool,
        writable: bool,
        mode: BString,
        uri: BString,
    ) -> StreamState {
        StreamState {
            backing,
            readable,
            writable,
            eof: false,
            closed: false,
            mode,
            uri,
        }
    }
}
