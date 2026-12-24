//! The RPC values standing for the domain values that cross the worker boundary by value.
//!
//! Most of them are immutable values that cross as real PHP objects. A proxied entity crosses as a handle, but a value object has no
//! entity to point at — the child has to hold a genuine instance of the real class. Each value
//! therefore crosses as the object record PHP's `serialize()` writes for it: the class name and
//! the property table, which `unserialize()` revives on the other side without running a
//! constructor. `Shirabe\ByValueObject` in the worker is the PHP half of the same protocol,
//! and names the classes allowed to cross.
//!
//! Writing the fields directly is what makes the two sides equivalent: a constructor normalizes
//! its arguments and leaves the rest of the state to setters, so a value whose state a
//! constructor cannot express (an unset pretty string, a `Link` built without a pretty
//! constraint) has no faithful constructor call.
//!
//! Each class that crosses by value has an `encode_*` and a `decode_*` function here, named after
//! its module path (`encode_package_link` for `Composer\Package\Link`); the generated
//! `php_worker::by_value` names them for every class whose treatment is by-value in the classifier
//! report.

use crate::filter_list::FilterListEntry;
use crate::filter_list::source::UrlSource;
use crate::package::{DisplayMode, Link, Mirror};
use crate::policy::{
    AbandonedPolicyConfig, AdvisoriesPolicyConfig, CooldownPolicyConfig, CustomListPolicyConfig,
    IgnoreIdRule, IgnorePackageRule, IgnoreSeverityRule, IgnoreUnreachable, ListPolicyConfigBase,
    MalwarePolicyConfig, PolicyConfig,
};
use crate::util::StreamContextOptions;
use crate::util::http::Response;
use bstr::{BStr, BString, ByteSlice as _};
use indexmap::IndexMap;
use shirabe_class_map_generator::class_map::ClassMap;
use shirabe_php_rpc::codec::DecodeError;
use shirabe_php_rpc::{FromRpcValue, PhpObject, RpcValue, ToRpcValue, codec};
use shirabe_php_shim::{PhpMixed, bformat, display_to_bytes, error_message, php_str};
use shirabe_semver::constraint::{
    AnyConstraint, MatchAllConstraint, MatchNoneConstraint, MultiConstraint, SimpleConstraint,
};

const LINK_CLASS: &BStr = php_str(b"Composer\\Package\\Link");
const RESPONSE_CLASS: &BStr = php_str(b"Composer\\Util\\Http\\Response");
const CLASS_MAP_CLASS: &BStr = php_str(b"Composer\\ClassMapGenerator\\ClassMap");
const CONSTRAINT_CLASS: &BStr = php_str(b"Composer\\Semver\\Constraint\\Constraint");
const MULTI_CONSTRAINT_CLASS: &BStr = php_str(b"Composer\\Semver\\Constraint\\MultiConstraint");
const MATCH_ALL_CLASS: &BStr = php_str(b"Composer\\Semver\\Constraint\\MatchAllConstraint");
const MATCH_NONE_CLASS: &BStr = php_str(b"Composer\\Semver\\Constraint\\MatchNoneConstraint");
const FILTER_LIST_ENTRY_CLASS: &BStr = php_str(b"Composer\\FilterList\\FilterListEntry");
const URL_SOURCE_CLASS: &BStr = php_str(b"Composer\\FilterList\\Source\\UrlSource");
const ABANDONED_POLICY_CONFIG_CLASS: &BStr = php_str(b"Composer\\Policy\\AbandonedPolicyConfig");
const ADVISORIES_POLICY_CONFIG_CLASS: &BStr = php_str(b"Composer\\Policy\\AdvisoriesPolicyConfig");
const COOLDOWN_POLICY_CONFIG_CLASS: &BStr = php_str(b"Composer\\Policy\\CooldownPolicyConfig");
const CUSTOM_LIST_POLICY_CONFIG_CLASS: &BStr = php_str(b"Composer\\Policy\\CustomListPolicyConfig");
const IGNORE_ID_RULE_CLASS: &BStr = php_str(b"Composer\\Policy\\IgnoreIdRule");
const IGNORE_PACKAGE_RULE_CLASS: &BStr = php_str(b"Composer\\Policy\\IgnorePackageRule");
const IGNORE_SEVERITY_RULE_CLASS: &BStr = php_str(b"Composer\\Policy\\IgnoreSeverityRule");
const IGNORE_UNREACHABLE_CLASS: &BStr = php_str(b"Composer\\Policy\\IgnoreUnreachable");
const MALWARE_POLICY_CONFIG_CLASS: &BStr = php_str(b"Composer\\Policy\\MalwarePolicyConfig");
const POLICY_CONFIG_CLASS: &BStr = php_str(b"Composer\\Policy\\PolicyConfig");

fn as_object(value: &RpcValue) -> Option<&PhpObject> {
    match value {
        RpcValue::PhpObject(object) => Some(object),
        _ => None,
    }
}

/// Decodes the property `value`, if any, `context` names.
fn property<T: FromRpcValue>(
    context: impl AsRef<[u8]>,
    value: Option<&RpcValue>,
) -> Result<T, DecodeError> {
    T::from_rpc_value(value.unwrap_or(&codec::NULL))
        .map_err(|error| DecodeError::new(bformat!("{}: {}", context.as_ref(), error.message)))
}

// Whether the pretty string was ever set is observable (`getPrettyString()` falls back to the
// string form), so an unset one crosses as null rather than as an absent property.
fn pretty_string(pretty: Option<BString>) -> RpcValue {
    match pretty {
        Some(pretty) => RpcValue::string(pretty),
        None => RpcValue::Null,
    }
}

pub(crate) fn constraint_to_rpc_value(constraint: AnyConstraint) -> RpcValue {
    match constraint {
        AnyConstraint::Simple(c) => encode_semver_constraint_constraint(c),
        AnyConstraint::Multi(c) => encode_semver_constraint_multi_constraint(c),
        AnyConstraint::MatchAll(c) => encode_semver_constraint_match_all_constraint(c),
        AnyConstraint::MatchNone(c) => encode_semver_constraint_match_none_constraint(c),
    }
}

/// `Composer\Semver\Constraint\Constraint`.
pub(crate) fn encode_semver_constraint_constraint(constraint: SimpleConstraint) -> RpcValue {
    let (operator, version, pretty) = constraint.into_parts();
    let mut object = PhpObject::new(CONSTRAINT_CLASS);
    object.set_protected(
        "operator",
        RpcValue::Int(SimpleConstraint::get_operator_constant(operator)),
    );
    object.set_protected("version", RpcValue::string(version));
    object.set_protected("prettyString", pretty_string(pretty));
    // A cold memo rather than missing state: PHP derives the bounds from the operator and the
    // version the first time anything asks for them, and this port keeps no such cache to carry
    // over.
    object.set_protected("lowerBound", RpcValue::Null);
    object.set_protected("upperBound", RpcValue::Null);
    RpcValue::PhpObject(object)
}

/// `Composer\Semver\Constraint\MultiConstraint`.
pub(crate) fn encode_semver_constraint_multi_constraint(constraint: MultiConstraint) -> RpcValue {
    let (constraints, conjunctive, pretty) = constraint.into_parts();
    let mut object = PhpObject::new(MULTI_CONSTRAINT_CLASS);
    object.set_protected(
        "constraints",
        RpcValue::List(
            constraints
                .into_iter()
                .map(constraint_to_rpc_value)
                .collect(),
        ),
    );
    object.set_protected("prettyString", pretty_string(pretty));
    // A cold memo like the bounds below, of the rendering PHP derives from the constraints and
    // the conjunctive flag.
    object.set_protected("string", RpcValue::Null);
    object.set_protected("conjunctive", RpcValue::Bool(conjunctive));
    object.set_protected("lowerBound", RpcValue::Null);
    object.set_protected("upperBound", RpcValue::Null);
    RpcValue::PhpObject(object)
}

/// `Composer\Semver\Constraint\MatchAllConstraint`.
pub(crate) fn encode_semver_constraint_match_all_constraint(
    constraint: MatchAllConstraint,
) -> RpcValue {
    let mut object = PhpObject::new(MATCH_ALL_CLASS);
    object.set_protected("prettyString", pretty_string(constraint.into_parts()));
    RpcValue::PhpObject(object)
}

/// `Composer\Semver\Constraint\MatchNoneConstraint`.
pub(crate) fn encode_semver_constraint_match_none_constraint(
    constraint: MatchNoneConstraint,
) -> RpcValue {
    let mut object = PhpObject::new(MATCH_NONE_CLASS);
    object.set_protected("prettyString", pretty_string(constraint.into_parts()));
    RpcValue::PhpObject(object)
}

fn constraint_pretty_string(object: &PhpObject) -> Result<Option<BString>, DecodeError> {
    property(
        "a semver constraint pretty string",
        object.protected("prettyString"),
    )
}

/// `Composer\Semver\Constraint\Constraint`.
pub(crate) fn decode_semver_constraint_constraint(
    object: &PhpObject,
) -> Result<SimpleConstraint, DecodeError> {
    let code: i64 = property("a semver constraint operator", object.protected("operator"))?;
    let operator = SimpleConstraint::from_operator_constant(code).ok_or_else(|| {
        DecodeError::new(bformat!(
            "a semver constraint has an unknown operator: {code}"
        ))
    })?;
    Ok(SimpleConstraint::from_parts(
        operator,
        property("a semver constraint version", object.protected("version"))?,
        constraint_pretty_string(object)?,
    ))
}

/// `Composer\Semver\Constraint\MultiConstraint`.
pub(crate) fn decode_semver_constraint_multi_constraint(
    object: &PhpObject,
) -> Result<MultiConstraint, DecodeError> {
    let pretty_string = constraint_pretty_string(object)?;
    let constraints = match object.protected("constraints") {
        Some(RpcValue::List(items)) => items
            .iter()
            .map(constraint_from_rpc_value)
            .collect::<Result<Vec<_>, _>>()?,
        // A MultiConstraint built from a PHP associative array crosses as a map.
        Some(RpcValue::Array(items)) => items
            .values()
            .map(constraint_from_rpc_value)
            .collect::<Result<Vec<_>, _>>()?,
        other => {
            return Err(DecodeError::new(bformat!(
                "a MultiConstraint expects a list of constraints, got {}",
                display_to_bytes(format_args!("{other:?}"))
            )));
        }
    };
    if constraints.len() < 2 {
        return Err(DecodeError::new(
            "a MultiConstraint needs at least two constraints",
        ));
    }
    let conjunctive = property(
        "a MultiConstraint conjunctive flag",
        object.protected("conjunctive"),
    )?;
    Ok(MultiConstraint::new(
        constraints,
        conjunctive,
        pretty_string,
    ))
}

/// `Composer\Semver\Constraint\MatchAllConstraint`.
pub(crate) fn decode_semver_constraint_match_all_constraint(
    object: &PhpObject,
) -> Result<MatchAllConstraint, DecodeError> {
    Ok(MatchAllConstraint::new(constraint_pretty_string(object)?))
}

/// `Composer\Semver\Constraint\MatchNoneConstraint`.
pub(crate) fn decode_semver_constraint_match_none_constraint(
    object: &PhpObject,
) -> Result<MatchNoneConstraint, DecodeError> {
    Ok(MatchNoneConstraint::new(constraint_pretty_string(object)?))
}

pub(crate) fn constraint_from_rpc_value(value: &RpcValue) -> Result<AnyConstraint, DecodeError> {
    let object = as_object(value).ok_or_else(|| {
        DecodeError::new(bformat!(
            "expected a semver constraint from the plugin, got {}",
            display_to_bytes(format_args!("{value:?}"))
        ))
    })?;
    // The pretty string every constraint class carries is checked before the class itself.
    constraint_pretty_string(object)?;
    let class = object.class.as_bstr();
    Ok(match class {
        class if class == CONSTRAINT_CLASS => {
            AnyConstraint::Simple(decode_semver_constraint_constraint(object)?)
        }
        class if class == MULTI_CONSTRAINT_CLASS => {
            AnyConstraint::Multi(decode_semver_constraint_multi_constraint(object)?)
        }
        class if class == MATCH_ALL_CLASS => {
            AnyConstraint::MatchAll(decode_semver_constraint_match_all_constraint(object)?)
        }
        class if class == MATCH_NONE_CLASS => {
            AnyConstraint::MatchNone(decode_semver_constraint_match_none_constraint(object)?)
        }
        // TODO(plugin): a plugin-defined ConstraintInterface implementation has no Rust
        // counterpart; the four composer/semver classes are the whole vocabulary here.
        other => {
            return Err(DecodeError::new(bformat!(
                "the semver constraint class `{other}` cannot cross the plugin boundary"
            )));
        }
    })
}

/// A `Response` is built for one request and never retained by the object graph, so the child
/// holds a real instance rather than a handle, and `collect()` frees the copy it holds.
///
/// TODO(type-model): PHP's `$request` is the whole request array (`url`, `options`, `copyTo`)
/// and this port keeps only the url, which is all `decodeJson()` reads back out of it.
///
/// TODO(port): Composer answers a curl request with a `Composer\Util\Http\CurlResponse`
/// carrying the transfer info; the native downloader that takes those requests here flattens its
/// response into `Response` before the value leaves `HttpDownloader`, so `getCurlInfo()` is gone
/// and `get_class()` differs.
impl ToRpcValue for Response {
    fn to_rpc_value(self) -> RpcValue {
        encode_util_http_response(self)
    }
}

/// `Composer\Util\Http\Response`.
pub(crate) fn encode_util_http_response(response: Response) -> RpcValue {
    let (url, code, headers, body) = response.into_parts();
    let mut object = PhpObject::new(RESPONSE_CLASS);
    let mut request = indexmap::IndexMap::new();
    request.insert("url".into(), RpcValue::string(url));
    object.set_private(RESPONSE_CLASS, "request", RpcValue::Array(request));
    object.set_private(RESPONSE_CLASS, "code", RpcValue::Int(code));
    object.set_private(
        RESPONSE_CLASS,
        "headers",
        RpcValue::List(headers.into_iter().map(RpcValue::string).collect()),
    );
    object.set_private(
        RESPONSE_CLASS,
        "body",
        match body {
            Some(body) => RpcValue::string(body),
            None => RpcValue::Null,
        },
    );
    RpcValue::PhpObject(object)
}

/// `Composer\Util\Http\Response`.
pub(crate) fn decode_util_http_response(object: &PhpObject) -> Result<Response, DecodeError> {
    let request: IndexMap<BString, RpcValue> = property(
        "a Response request",
        object.private(RESPONSE_CLASS, "request"),
    )?;
    Ok(Response::new(
        property(
            "a Response request url",
            Some(request.get(b"url".as_slice()).unwrap_or(&codec::NULL)),
        )?,
        property("a Response code", object.private(RESPONSE_CLASS, "code"))?,
        property(
            "a Response headers",
            object.private(RESPONSE_CLASS, "headers"),
        )?,
        property::<Option<BString>>("a Response body", object.private(RESPONSE_CLASS, "body"))?
            .map(Vec::from),
    ))
}

/// `Composer\ClassMapGenerator\ClassMap`, which `AutoloadGenerator::dump()` returns. The child
/// owns the revived instance outright: the Rust side keeps no entity behind it.
pub(crate) fn encode_class_map_generator_class_map(class_map: &ClassMap) -> RpcValue {
    let mut object = PhpObject::new(CLASS_MAP_CLASS);
    object.set_public("map", class_map.get_map().clone().to_rpc_value());
    let ambiguous_classes = class_map
        .get_ambiguous_classes(None)
        .expect("no duplicates filter is applied");
    object.set_private(
        CLASS_MAP_CLASS,
        "ambiguousClasses",
        ambiguous_classes.to_rpc_value(),
    );
    let psr_violations: indexmap::IndexMap<bstr::BString, RpcValue> = class_map
        .get_raw_psr_violations()
        .iter()
        .map(|(path, violations)| {
            let violations = violations
                .iter()
                .map(|violation| {
                    RpcValue::Array(indexmap::IndexMap::from([
                        (
                            "warning".into(),
                            RpcValue::string(violation.warning.as_bstr()),
                        ),
                        (
                            "className".into(),
                            RpcValue::string(violation.class_name.clone()),
                        ),
                    ]))
                })
                .collect();
            (path.clone(), RpcValue::List(violations))
        })
        .collect();
    object.set_private(
        CLASS_MAP_CLASS,
        "psrViolations",
        psr_violations.to_rpc_value(),
    );
    RpcValue::PhpObject(object)
}

/// `Composer\ClassMapGenerator\ClassMap`.
pub(crate) fn decode_class_map_generator_class_map(
    object: &PhpObject,
) -> Result<ClassMap, DecodeError> {
    let mut class_map = ClassMap::new();
    let map: IndexMap<BString, BString> = property("a ClassMap map", object.public("map"))?;
    for (class_name, path) in map {
        class_map.add_class(class_name, path);
    }
    let ambiguous_classes: IndexMap<BString, Vec<BString>> = property(
        "a ClassMap ambiguous classes",
        object.private(CLASS_MAP_CLASS, "ambiguousClasses"),
    )?;
    for (class_name, paths) in ambiguous_classes {
        for path in paths {
            class_map.add_ambiguous_class(class_name.clone(), path);
        }
    }
    let psr_violations: IndexMap<BString, Vec<IndexMap<BString, BString>>> = property(
        "a ClassMap psr violations",
        object.private(CLASS_MAP_CLASS, "psrViolations"),
    )?;
    for (path, violations) in psr_violations {
        for violation in violations {
            let field = |key: &[u8]| {
                violation.get(key).cloned().ok_or_else(|| {
                    DecodeError::new(bformat!(
                        "a ClassMap psr violation lacks `{}`",
                        BStr::new(key)
                    ))
                })
            };
            class_map.add_psr_violation(field(b"warning")?, field(b"className")?, &path);
        }
    }
    Ok(class_map)
}

impl FromRpcValue for Link {
    fn from_rpc_value(value: &RpcValue) -> Result<Self, DecodeError> {
        let object = as_object(value).ok_or_else(|| {
            DecodeError::new(bformat!(
                "expected a Link from the plugin, got {}",
                display_to_bytes(format_args!("{value:?}"))
            ))
        })?;
        if object.class != LINK_CLASS {
            // TODO(plugin): Link subclasses have no Rust counterpart; the port models links as a
            // single value type.
            return Err(DecodeError::new(bformat!(
                "the class `{}` cannot cross the plugin boundary as a Link",
                object.class
            )));
        }
        decode_package_link(object)
    }
}

/// `Composer\Package\Link`.
pub(crate) fn decode_package_link(object: &PhpObject) -> Result<Link, DecodeError> {
    let constraint = constraint_from_rpc_value(
        object
            .protected("constraint")
            .ok_or_else(|| DecodeError::new("a Link expects a constraint"))?,
    )?;
    Ok(Link::from_parts(
        property("a Link source", object.protected("source"))?,
        property("a Link target", object.protected("target"))?,
        constraint,
        property("a Link description", object.protected("description"))?,
        property(
            "a Link pretty constraint",
            object.protected("prettyConstraint"),
        )?,
    ))
}

/// The child rebuilds a link as a real `Composer\Package\Link`, constraint included.
///
/// TODO(plugin): links have no entity to intern against, so two calls of the same getter answer
/// with distinct child-side objects where upstream returns the identical one.
impl ToRpcValue for Link {
    fn to_rpc_value(self) -> RpcValue {
        encode_package_link(self)
    }
}

/// `Composer\Package\Link`.
pub(crate) fn encode_package_link(link: Link) -> RpcValue {
    let (source, target, constraint, description, pretty_constraint) = link.into_parts();
    let mut object = PhpObject::new(LINK_CLASS);
    object.set_protected("source", RpcValue::string(source));
    object.set_protected("target", RpcValue::string(target));
    object.set_protected("constraint", constraint_to_rpc_value(constraint));
    object.set_protected("description", RpcValue::string(description));
    let pretty_constraint = match pretty_constraint {
        Some(pretty) => RpcValue::string(pretty),
        None => RpcValue::Null,
    };
    object.set_protected("prettyConstraint", pretty_constraint);
    RpcValue::PhpObject(object)
}

/// `DateTimeImmutable`, the class a date the Rust side hands over crosses as.
pub(crate) fn encode_date_time_immutable(instant: chrono::DateTime<chrono::Utc>) -> RpcValue {
    instant.to_rpc_value()
}

/// `DateTimeImmutable`.
pub(crate) fn decode_date_time_immutable(
    object: &PhpObject,
) -> Result<chrono::DateTime<chrono::Utc>, DecodeError> {
    chrono::DateTime::<chrono::Utc>::from_rpc_value(&RpcValue::PhpObject(object.clone()))
}

/// `DateTime`: the record of `DateTimeImmutable` under the mutable class, which has the same
/// properties.
pub(crate) fn encode_date_time(instant: chrono::DateTime<chrono::Utc>) -> RpcValue {
    let RpcValue::PhpObject(mut object) = instant.to_rpc_value() else {
        unreachable!("a date is written as an object record");
    };
    object.class = BString::from("DateTime");
    RpcValue::PhpObject(object)
}

/// `DateTime`.
pub(crate) fn decode_date_time(
    object: &PhpObject,
) -> Result<chrono::DateTime<chrono::Utc>, DecodeError> {
    chrono::DateTime::<chrono::Utc>::from_rpc_value(&RpcValue::PhpObject(object.clone()))
}

/// `array{url: string, preferred: bool}` as PHP shapes it.
impl FromRpcValue for Mirror {
    fn from_rpc_value(value: &RpcValue) -> Result<Self, DecodeError> {
        let row = IndexMap::<BString, RpcValue>::from_rpc_value(value)?;
        let field = |key: &[u8]| row.get(key).unwrap_or(&codec::NULL);
        Ok(Mirror {
            url: BString::from_rpc_value(field(b"url"))?,
            preferred: Option::<bool>::from_rpc_value(field(b"preferred"))?.unwrap_or(false),
        })
    }
}

impl ToRpcValue for Mirror {
    fn to_rpc_value(self) -> RpcValue {
        RpcValue::Array(IndexMap::from([
            ("url".into(), RpcValue::string(self.url)),
            ("preferred".into(), RpcValue::Bool(self.preferred)),
        ]))
    }
}

impl FromRpcValue for DisplayMode {
    fn from_rpc_value(value: &RpcValue) -> Result<Self, DecodeError> {
        match value {
            RpcValue::Int(0) => Ok(DisplayMode::SourceRefIfDev),
            RpcValue::Int(1) => Ok(DisplayMode::SourceRef),
            RpcValue::Int(2) => Ok(DisplayMode::DistRef),
            other => Err(codec::unexpected("a display mode of 0..=2", other)),
        }
    }
}

impl ToRpcValue for StreamContextOptions {
    fn to_rpc_value(self) -> RpcValue {
        PhpMixed::Array(self.into_array()).to_rpc_value()
    }
}

impl FromRpcValue for StreamContextOptions {
    fn from_rpc_value(value: &RpcValue) -> Result<Self, DecodeError> {
        Self::from_array(IndexMap::<BString, PhpMixed>::from_rpc_value(value)?)
            .map_err(|error| DecodeError::new(error_message(&error)))
    }
}

/// The object record `value` holds, when it is of `class` itself.
///
/// TODO(plugin): a plugin-defined subclass of a class that crosses by value has no Rust
/// counterpart, so only the class itself decodes.
fn value_object<'a>(value: &'a RpcValue, class: &BStr) -> Result<&'a PhpObject, DecodeError> {
    let object = as_object(value).ok_or_else(|| {
        DecodeError::new(bformat!(
            "expected a {class} from the plugin, got {}",
            display_to_bytes(format_args!("{value:?}"))
        ))
    })?;
    if object.class != class {
        return Err(DecodeError::new(bformat!(
            "the class `{}` cannot cross the plugin boundary as a {class}",
            object.class
        )));
    }
    Ok(object)
}

/// Decodes the constraint property `value`, if any, `context` names.
fn constraint_property(
    context: impl AsRef<[u8]>,
    value: Option<&RpcValue>,
) -> Result<AnyConstraint, DecodeError> {
    constraint_from_rpc_value(value.unwrap_or(&codec::NULL))
        .map_err(|error| DecodeError::new(bformat!("{}: {}", context.as_ref(), error.message)))
}

/// The `ToRpcValue` and `FromRpcValue` impls of a type that crosses by value as exactly one class.
macro_rules! by_value_rpc_value {
    ($ty:ty, $class:expr, $encode:ident, $decode:ident) => {
        impl ToRpcValue for $ty {
            fn to_rpc_value(self) -> RpcValue {
                $encode(self)
            }
        }

        impl FromRpcValue for $ty {
            fn from_rpc_value(value: &RpcValue) -> Result<Self, DecodeError> {
                $decode(value_object(value, $class)?)
            }
        }
    };
}

by_value_rpc_value!(
    UrlSource,
    URL_SOURCE_CLASS,
    encode_filter_list_source_url_source,
    decode_filter_list_source_url_source
);
by_value_rpc_value!(
    FilterListEntry,
    FILTER_LIST_ENTRY_CLASS,
    encode_filter_list_filter_list_entry,
    decode_filter_list_filter_list_entry
);
by_value_rpc_value!(
    IgnoreIdRule,
    IGNORE_ID_RULE_CLASS,
    encode_policy_ignore_id_rule,
    decode_policy_ignore_id_rule
);
by_value_rpc_value!(
    IgnorePackageRule,
    IGNORE_PACKAGE_RULE_CLASS,
    encode_policy_ignore_package_rule,
    decode_policy_ignore_package_rule
);
by_value_rpc_value!(
    IgnoreSeverityRule,
    IGNORE_SEVERITY_RULE_CLASS,
    encode_policy_ignore_severity_rule,
    decode_policy_ignore_severity_rule
);
by_value_rpc_value!(
    IgnoreUnreachable,
    IGNORE_UNREACHABLE_CLASS,
    encode_policy_ignore_unreachable,
    decode_policy_ignore_unreachable
);
by_value_rpc_value!(
    AbandonedPolicyConfig,
    ABANDONED_POLICY_CONFIG_CLASS,
    encode_policy_abandoned_policy_config,
    decode_policy_abandoned_policy_config
);
by_value_rpc_value!(
    AdvisoriesPolicyConfig,
    ADVISORIES_POLICY_CONFIG_CLASS,
    encode_policy_advisories_policy_config,
    decode_policy_advisories_policy_config
);
by_value_rpc_value!(
    CooldownPolicyConfig,
    COOLDOWN_POLICY_CONFIG_CLASS,
    encode_policy_cooldown_policy_config,
    decode_policy_cooldown_policy_config
);
by_value_rpc_value!(
    CustomListPolicyConfig,
    CUSTOM_LIST_POLICY_CONFIG_CLASS,
    encode_policy_custom_list_policy_config,
    decode_policy_custom_list_policy_config
);
by_value_rpc_value!(
    MalwarePolicyConfig,
    MALWARE_POLICY_CONFIG_CLASS,
    encode_policy_malware_policy_config,
    decode_policy_malware_policy_config
);
by_value_rpc_value!(
    PolicyConfig,
    POLICY_CONFIG_CLASS,
    encode_policy_policy_config,
    decode_policy_policy_config
);

/// `Composer\FilterList\Source\UrlSource`.
pub(crate) fn encode_filter_list_source_url_source(source: UrlSource) -> RpcValue {
    let mut object = PhpObject::new(URL_SOURCE_CLASS);
    object.set_public("listName", RpcValue::string(source.list_name));
    object.set_public("url", RpcValue::string(source.url));
    RpcValue::PhpObject(object)
}

/// `Composer\FilterList\Source\UrlSource`.
pub(crate) fn decode_filter_list_source_url_source(
    object: &PhpObject,
) -> Result<UrlSource, DecodeError> {
    Ok(UrlSource {
        list_name: property("a UrlSource list name", object.public("listName"))?,
        url: property("a UrlSource url", object.public("url"))?,
    })
}

/// `Composer\FilterList\FilterListEntry`.
pub(crate) fn encode_filter_list_filter_list_entry(entry: FilterListEntry) -> RpcValue {
    let mut object = PhpObject::new(FILTER_LIST_ENTRY_CLASS);
    object.set_public("packageName", RpcValue::string(entry.package_name));
    object.set_public("listName", RpcValue::string(entry.list_name));
    object.set_public("constraint", constraint_to_rpc_value(entry.constraint));
    object.set_public("url", entry.url.to_rpc_value());
    object.set_public("reason", entry.reason.to_rpc_value());
    object.set_public("id", entry.id.to_rpc_value());
    object.set_public("source", entry.source.to_rpc_value());
    RpcValue::PhpObject(object)
}

/// `Composer\FilterList\FilterListEntry`.
pub(crate) fn decode_filter_list_filter_list_entry(
    object: &PhpObject,
) -> Result<FilterListEntry, DecodeError> {
    Ok(FilterListEntry {
        package_name: property(
            "a FilterListEntry package name",
            object.public("packageName"),
        )?,
        list_name: property("a FilterListEntry list name", object.public("listName"))?,
        constraint: constraint_property(
            "a FilterListEntry constraint",
            object.public("constraint"),
        )?,
        url: property("a FilterListEntry url", object.public("url"))?,
        reason: property("a FilterListEntry reason", object.public("reason"))?,
        id: property("a FilterListEntry id", object.public("id"))?,
        source: property("a FilterListEntry source", object.public("source"))?,
    })
}

/// The `array<string, list<FilterListEntry>>` of filter list entries by list name that
/// `FilterListProviderInterface::getFilter()` answers under `filter`.
///
/// TODO(plugin): an entry has no entity to intern against, so an entry listed twice crosses as two
/// distinct objects where PHP holds one.
pub(crate) fn filter_lists_to_rpc_value(
    filter: IndexMap<BString, Vec<std::rc::Rc<FilterListEntry>>>,
) -> RpcValue {
    filter
        .into_iter()
        .map(|(list_name, entries)| {
            let entries: Vec<FilterListEntry> = entries
                .into_iter()
                .map(std::rc::Rc::unwrap_or_clone)
                .collect();
            (list_name, entries)
        })
        .collect::<IndexMap<BString, Vec<FilterListEntry>>>()
        .to_rpc_value()
}

/// `Composer\Policy\IgnoreIdRule`.
pub(crate) fn encode_policy_ignore_id_rule(rule: IgnoreIdRule) -> RpcValue {
    let mut object = PhpObject::new(IGNORE_ID_RULE_CLASS);
    object.set_public("id", RpcValue::string(rule.id));
    object.set_public("reason", rule.reason.to_rpc_value());
    object.set_public("onBlock", RpcValue::Bool(rule.on_block));
    object.set_public("onAudit", RpcValue::Bool(rule.on_audit));
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\IgnoreIdRule`.
pub(crate) fn decode_policy_ignore_id_rule(
    object: &PhpObject,
) -> Result<IgnoreIdRule, DecodeError> {
    Ok(IgnoreIdRule {
        id: property("an IgnoreIdRule id", object.public("id"))?,
        reason: property("an IgnoreIdRule reason", object.public("reason"))?,
        on_block: property("an IgnoreIdRule onBlock flag", object.public("onBlock"))?,
        on_audit: property("an IgnoreIdRule onAudit flag", object.public("onAudit"))?,
    })
}

/// `Composer\Policy\IgnorePackageRule`.
pub(crate) fn encode_policy_ignore_package_rule(rule: IgnorePackageRule) -> RpcValue {
    let mut object = PhpObject::new(IGNORE_PACKAGE_RULE_CLASS);
    object.set_public("packageName", RpcValue::string(rule.package_name));
    object.set_public("constraint", constraint_to_rpc_value(rule.constraint));
    object.set_public("reason", rule.reason.to_rpc_value());
    object.set_public("onBlock", RpcValue::Bool(rule.on_block));
    object.set_public("onAudit", RpcValue::Bool(rule.on_audit));
    object.set_public(
        "packageNameRegex",
        RpcValue::string(rule.package_name_regex),
    );
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\IgnorePackageRule`.
pub(crate) fn decode_policy_ignore_package_rule(
    object: &PhpObject,
) -> Result<IgnorePackageRule, DecodeError> {
    Ok(IgnorePackageRule {
        package_name: property(
            "an IgnorePackageRule package name",
            object.public("packageName"),
        )?,
        constraint: constraint_property(
            "an IgnorePackageRule constraint",
            object.public("constraint"),
        )?,
        reason: property("an IgnorePackageRule reason", object.public("reason"))?,
        on_block: property(
            "an IgnorePackageRule onBlock flag",
            object.public("onBlock"),
        )?,
        on_audit: property(
            "an IgnorePackageRule onAudit flag",
            object.public("onAudit"),
        )?,
        package_name_regex: property(
            "an IgnorePackageRule package name regex",
            object.public("packageNameRegex"),
        )?,
    })
}

/// `Composer\Policy\IgnoreSeverityRule`.
pub(crate) fn encode_policy_ignore_severity_rule(rule: IgnoreSeverityRule) -> RpcValue {
    let mut object = PhpObject::new(IGNORE_SEVERITY_RULE_CLASS);
    object.set_public("severity", RpcValue::string(rule.severity));
    object.set_public("reason", rule.reason.to_rpc_value());
    object.set_public("onBlock", RpcValue::Bool(rule.on_block));
    object.set_public("onAudit", RpcValue::Bool(rule.on_audit));
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\IgnoreSeverityRule`.
pub(crate) fn decode_policy_ignore_severity_rule(
    object: &PhpObject,
) -> Result<IgnoreSeverityRule, DecodeError> {
    Ok(IgnoreSeverityRule {
        severity: property("an IgnoreSeverityRule severity", object.public("severity"))?,
        reason: property("an IgnoreSeverityRule reason", object.public("reason"))?,
        on_block: property(
            "an IgnoreSeverityRule onBlock flag",
            object.public("onBlock"),
        )?,
        on_audit: property(
            "an IgnoreSeverityRule onAudit flag",
            object.public("onAudit"),
        )?,
    })
}

/// `Composer\Policy\IgnoreUnreachable`.
pub(crate) fn encode_policy_ignore_unreachable(ignore_unreachable: IgnoreUnreachable) -> RpcValue {
    let mut object = PhpObject::new(IGNORE_UNREACHABLE_CLASS);
    object.set_public("audit", RpcValue::Bool(ignore_unreachable.audit));
    object.set_public("install", RpcValue::Bool(ignore_unreachable.install));
    object.set_public("update", RpcValue::Bool(ignore_unreachable.update));
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\IgnoreUnreachable`.
pub(crate) fn decode_policy_ignore_unreachable(
    object: &PhpObject,
) -> Result<IgnoreUnreachable, DecodeError> {
    Ok(IgnoreUnreachable {
        audit: property("an IgnoreUnreachable audit flag", object.public("audit"))?,
        install: property(
            "an IgnoreUnreachable install flag",
            object.public("install"),
        )?,
        update: property("an IgnoreUnreachable update flag", object.public("update"))?,
    })
}

/// `Composer\Policy\ListPolicyConfig`, which is abstract: the record of the list class `class`,
/// holding the properties `ListPolicyConfig` declares, which come first in the record of every
/// list class.
pub(crate) fn encode_policy_list_policy_config(
    class: &BStr,
    base: ListPolicyConfigBase,
) -> PhpObject {
    let mut object = PhpObject::new(class);
    object.set_public("name", RpcValue::string(base.name));
    object.set_public("block", RpcValue::Bool(base.block));
    object.set_public("audit", RpcValue::string(base.audit));
    object.set_public("ignore", base.ignore.to_rpc_value());
    object
}

/// `Composer\Policy\ListPolicyConfig`: the properties it declares, out of the record of a list
/// class.
pub(crate) fn decode_policy_list_policy_config(
    object: &PhpObject,
) -> Result<ListPolicyConfigBase, DecodeError> {
    Ok(ListPolicyConfigBase::new(
        property("a ListPolicyConfig name", object.public("name"))?,
        property("a ListPolicyConfig block flag", object.public("block"))?,
        property("a ListPolicyConfig audit", object.public("audit"))?,
        property("a ListPolicyConfig ignore map", object.public("ignore"))?,
    ))
}

/// `Composer\Policy\AbandonedPolicyConfig`.
pub(crate) fn encode_policy_abandoned_policy_config(config: AbandonedPolicyConfig) -> RpcValue {
    RpcValue::PhpObject(encode_policy_list_policy_config(
        ABANDONED_POLICY_CONFIG_CLASS,
        config.inner,
    ))
}

/// `Composer\Policy\AbandonedPolicyConfig`.
pub(crate) fn decode_policy_abandoned_policy_config(
    object: &PhpObject,
) -> Result<AbandonedPolicyConfig, DecodeError> {
    Ok(AbandonedPolicyConfig {
        inner: decode_policy_list_policy_config(object)?,
    })
}

/// `Composer\Policy\AdvisoriesPolicyConfig`.
pub(crate) fn encode_policy_advisories_policy_config(config: AdvisoriesPolicyConfig) -> RpcValue {
    let mut object = encode_policy_list_policy_config(ADVISORIES_POLICY_CONFIG_CLASS, config.inner);
    object.set_public("ignoreId", config.ignore_id.to_rpc_value());
    object.set_public("ignoreSeverity", config.ignore_severity.to_rpc_value());
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\AdvisoriesPolicyConfig`.
pub(crate) fn decode_policy_advisories_policy_config(
    object: &PhpObject,
) -> Result<AdvisoriesPolicyConfig, DecodeError> {
    Ok(AdvisoriesPolicyConfig {
        inner: decode_policy_list_policy_config(object)?,
        ignore_id: property(
            "an AdvisoriesPolicyConfig ignoreId map",
            object.public("ignoreId"),
        )?,
        ignore_severity: property(
            "an AdvisoriesPolicyConfig ignoreSeverity map",
            object.public("ignoreSeverity"),
        )?,
    })
}

/// `Composer\Policy\CooldownPolicyConfig`.
pub(crate) fn encode_policy_cooldown_policy_config(config: CooldownPolicyConfig) -> RpcValue {
    let mut object = encode_policy_list_policy_config(COOLDOWN_POLICY_CONFIG_CLASS, config.inner);
    object.set_public("period", config.period.to_rpc_value());
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\CooldownPolicyConfig`.
pub(crate) fn decode_policy_cooldown_policy_config(
    object: &PhpObject,
) -> Result<CooldownPolicyConfig, DecodeError> {
    Ok(CooldownPolicyConfig {
        inner: decode_policy_list_policy_config(object)?,
        period: property("a CooldownPolicyConfig period", object.public("period"))?,
    })
}

/// `Composer\Policy\CustomListPolicyConfig`.
pub(crate) fn encode_policy_custom_list_policy_config(config: CustomListPolicyConfig) -> RpcValue {
    let mut object =
        encode_policy_list_policy_config(CUSTOM_LIST_POLICY_CONFIG_CLASS, config.inner);
    object.set_public("blockScope", RpcValue::string(config.block_scope));
    object.set_public("sources", config.sources.to_rpc_value());
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\CustomListPolicyConfig`.
pub(crate) fn decode_policy_custom_list_policy_config(
    object: &PhpObject,
) -> Result<CustomListPolicyConfig, DecodeError> {
    Ok(CustomListPolicyConfig {
        inner: decode_policy_list_policy_config(object)?,
        block_scope: property(
            "a CustomListPolicyConfig block scope",
            object.public("blockScope"),
        )?,
        sources: property(
            "a CustomListPolicyConfig sources list",
            object.public("sources"),
        )?,
    })
}

/// `Composer\Policy\MalwarePolicyConfig`.
pub(crate) fn encode_policy_malware_policy_config(config: MalwarePolicyConfig) -> RpcValue {
    let mut object = encode_policy_list_policy_config(MALWARE_POLICY_CONFIG_CLASS, config.inner);
    object.set_public("blockScope", RpcValue::string(config.block_scope));
    object.set_public("ignoreSource", config.ignore_source.to_rpc_value());
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\MalwarePolicyConfig`.
pub(crate) fn decode_policy_malware_policy_config(
    object: &PhpObject,
) -> Result<MalwarePolicyConfig, DecodeError> {
    Ok(MalwarePolicyConfig {
        inner: decode_policy_list_policy_config(object)?,
        block_scope: property(
            "a MalwarePolicyConfig block scope",
            object.public("blockScope"),
        )?,
        ignore_source: property(
            "a MalwarePolicyConfig ignoreSource list",
            object.public("ignoreSource"),
        )?,
    })
}

/// `Composer\Policy\PolicyConfig`.
pub(crate) fn encode_policy_policy_config(config: PolicyConfig) -> RpcValue {
    let mut object = PhpObject::new(POLICY_CONFIG_CLASS);
    object.set_public("enabled", RpcValue::Bool(config.enabled));
    object.set_public("advisories", config.advisories.to_rpc_value());
    object.set_public("malware", config.malware.to_rpc_value());
    object.set_public("abandoned", config.abandoned.to_rpc_value());
    object.set_public("cooldown", config.cooldown.to_rpc_value());
    object.set_public("customLists", config.custom_lists.to_rpc_value());
    object.set_public(
        "ignoreUnreachable",
        config.ignore_unreachable.to_rpc_value(),
    );
    RpcValue::PhpObject(object)
}

/// `Composer\Policy\PolicyConfig`.
pub(crate) fn decode_policy_policy_config(object: &PhpObject) -> Result<PolicyConfig, DecodeError> {
    Ok(PolicyConfig {
        enabled: property("a PolicyConfig enabled flag", object.public("enabled"))?,
        advisories: property(
            "a PolicyConfig advisories list",
            object.public("advisories"),
        )?,
        malware: property("a PolicyConfig malware list", object.public("malware"))?,
        // TODO(type-model): PHP types `$abandoned` as any ListPolicyConfig, and the port holds an
        // AbandonedPolicyConfig, so a record of another list class does not decode.
        abandoned: property("a PolicyConfig abandoned list", object.public("abandoned"))?,
        cooldown: property("a PolicyConfig cooldown list", object.public("cooldown"))?,
        custom_lists: property("a PolicyConfig custom lists", object.public("customLists"))?,
        ignore_unreachable: property(
            "a PolicyConfig ignoreUnreachable",
            object.public("ignoreUnreachable"),
        )?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use shirabe_php_rpc::value::{serialize, unserialize};
    use shirabe_php_shim::ToPhpString;

    fn simple(operator: &BStr, version: &BStr, pretty_string: Option<&BStr>) -> AnyConstraint {
        AnyConstraint::Simple(SimpleConstraint::new(
            operator,
            version.to_owned(),
            pretty_string.map(BString::from),
        ))
    }

    /// The expected bytes are what PHP writes for
    /// `new Link('a/b', 'c/d', new Constraint('>=', '1.0.0'), 'requires', '^1.0')`: the property
    /// set, its order and the visibility mangling all have to match, or `unserialize()` would
    /// revive an instance carrying defaults where the value has state.
    #[test]
    fn a_link_is_written_as_php_writes_it() {
        let link = Link::new(
            BString::from("a/b"),
            BString::from("c/d"),
            simple(BStr::new(">="), BStr::new("1.0.0"), None),
            Some(BString::from("requires")),
            Some(BString::from("^1.0")),
        );
        assert_eq!(
            BStr::new(&serialize(&link.clone().to_rpc_value())),
            BStr::new(
                b"O:21:\"Composer\\Package\\Link\":5:{\
                    s:9:\"\0*\0source\";s:3:\"a/b\";\
                    s:9:\"\0*\0target\";s:3:\"c/d\";\
                    s:13:\"\0*\0constraint\";O:37:\"Composer\\Semver\\Constraint\\Constraint\":5:{\
                        s:11:\"\0*\0operator\";i:4;\
                        s:10:\"\0*\0version\";s:5:\"1.0.0\";\
                        s:15:\"\0*\0prettyString\";N;\
                        s:13:\"\0*\0lowerBound\";N;\
                        s:13:\"\0*\0upperBound\";N;}\
                    s:14:\"\0*\0description\";s:8:\"requires\";\
                    s:19:\"\0*\0prettyConstraint\";s:4:\"^1.0\";}"
            ),
        );
    }

    /// The expected bytes are what PHP writes for
    /// `new Link('a/b', 'c/d', new MatchAllConstraint())`: a link built without a pretty
    /// constraint crosses with a null one, so `getPrettyConstraint()` throws in the plugin too.
    #[test]
    fn a_link_without_a_pretty_constraint_is_written_with_null() {
        let link = Link::new(
            BString::from("a/b"),
            BString::from("c/d"),
            AnyConstraint::MatchAll(MatchAllConstraint::new(None)),
            None,
            None,
        );
        assert_eq!(
            BStr::new(&serialize(&link.clone().to_rpc_value())),
            BStr::new(
                b"O:21:\"Composer\\Package\\Link\":5:{\
                    s:9:\"\0*\0source\";s:3:\"a/b\";\
                    s:9:\"\0*\0target\";s:3:\"c/d\";\
                    s:13:\"\0*\0constraint\";O:45:\"Composer\\Semver\\Constraint\\MatchAllConstraint\":1:{\
                        s:15:\"\0*\0prettyString\";N;}\
                    s:14:\"\0*\0description\";s:10:\"relates to\";\
                    s:19:\"\0*\0prettyConstraint\";N;}"
            ),
        );
        let decoded = Link::from_rpc_value(&link.to_rpc_value()).expect("decode failed");
        assert!(decoded.get_pretty_constraint().is_err());
        assert_eq!(None, decoded.into_parts().4);
    }

    /// The expected bytes are what PHP writes for
    /// `new MultiConstraint([new Constraint('>=', '1.0.0'), new Constraint('<', '2.0.0')], true)`
    /// with a pretty string set on it.
    #[test]
    fn a_multi_constraint_is_written_as_php_writes_it() {
        let constraint = AnyConstraint::Multi(MultiConstraint::new(
            vec![
                simple(BStr::new(">="), BStr::new("1.0.0"), None),
                simple(BStr::new("<"), BStr::new("2.0.0"), None),
            ],
            true,
            Some(BString::from("^1.0")),
        ));
        assert_eq!(
            BStr::new(&serialize(&constraint_to_rpc_value(constraint))),
            BStr::new(
                b"O:42:\"Composer\\Semver\\Constraint\\MultiConstraint\":6:{\
                    s:14:\"\0*\0constraints\";a:2:{\
                        i:0;O:37:\"Composer\\Semver\\Constraint\\Constraint\":5:{\
                            s:11:\"\0*\0operator\";i:4;\
                            s:10:\"\0*\0version\";s:5:\"1.0.0\";\
                            s:15:\"\0*\0prettyString\";N;\
                            s:13:\"\0*\0lowerBound\";N;\
                            s:13:\"\0*\0upperBound\";N;}\
                        i:1;O:37:\"Composer\\Semver\\Constraint\\Constraint\":5:{\
                            s:11:\"\0*\0operator\";i:1;\
                            s:10:\"\0*\0version\";s:5:\"2.0.0\";\
                            s:15:\"\0*\0prettyString\";N;\
                            s:13:\"\0*\0lowerBound\";N;\
                            s:13:\"\0*\0upperBound\";N;}}\
                    s:15:\"\0*\0prettyString\";s:4:\"^1.0\";\
                    s:9:\"\0*\0string\";N;\
                    s:14:\"\0*\0conjunctive\";b:1;\
                    s:13:\"\0*\0lowerBound\";N;\
                    s:13:\"\0*\0upperBound\";N;}"
            ),
        );
    }

    #[test]
    fn every_constraint_shape_round_trips() {
        let constraints = [
            simple(BStr::new(">="), BStr::new("1.0.0.0"), None),
            simple(
                BStr::new("!="),
                BStr::new("2.0.0.0"),
                Some(BStr::new("!=2.0")),
            ),
            AnyConstraint::Multi(MultiConstraint::new(
                vec![
                    simple(BStr::new("<"), BStr::new("1.0.0.0"), None),
                    AnyConstraint::Multi(MultiConstraint::new(
                        vec![
                            simple(BStr::new(">="), BStr::new("3.0.0.0"), None),
                            simple(BStr::new("<"), BStr::new("4.0.0.0"), None),
                        ],
                        true,
                        None,
                    )),
                ],
                false,
                Some(BString::from("<1.0 || ^3.0")),
            )),
            AnyConstraint::MatchAll(MatchAllConstraint::new(None)),
            AnyConstraint::MatchNone(MatchNoneConstraint::new(Some(BString::from("nothing")))),
        ];
        for constraint in constraints {
            let link = Link::new(
                BString::from("Vendor/Root"),
                BString::from("Vendor/Dep"),
                constraint,
                Some(Link::TYPE_DEV_REQUIRE.to_owned()),
                Some(BString::from("^1.0")),
            );
            let decoded =
                Link::from_rpc_value(&link.clone().to_rpc_value()).expect("decode failed");
            assert_eq!(link.to_php_string(), decoded.to_php_string());
            assert_eq!(link.get_description(), decoded.get_description());
            assert_eq!(
                link.get_constraint().get_pretty_string(),
                decoded.get_constraint().get_pretty_string()
            );
        }
    }

    #[test]
    fn a_response_round_trips() {
        let response = Response::new(
            BString::from("https://example.org/packages.json"),
            Some(200),
            vec![BString::from("HTTP/1.1 200 OK")],
            Some(b"{}".to_vec()),
        );
        let RpcValue::PhpObject(object) = encode_util_http_response(response) else {
            panic!("a Response is written as an object record");
        };
        let decoded = decode_util_http_response(&object).expect("decode failed");
        assert_eq!(
            decoded.into_parts(),
            (
                BString::from("https://example.org/packages.json"),
                200,
                vec![BString::from("HTTP/1.1 200 OK")],
                Some(b"{}".to_vec()),
            )
        );
    }

    #[test]
    fn a_class_map_round_trips() {
        let mut class_map = ClassMap::new();
        class_map.add_class("Vendor\\Foo", "/src/Foo.php");
        class_map.add_ambiguous_class("Vendor\\Foo", "/lib/Foo.php");
        class_map.add_psr_violation(BString::from("bad"), "Vendor\\Bar", "/src/Bar.php");
        let RpcValue::PhpObject(object) = encode_class_map_generator_class_map(&class_map) else {
            panic!("a ClassMap is written as an object record");
        };
        let decoded = decode_class_map_generator_class_map(&object).expect("decode failed");
        assert_eq!(decoded.get_map(), class_map.get_map());
        assert_eq!(
            decoded.get_ambiguous_classes(None).unwrap(),
            class_map.get_ambiguous_classes(None).unwrap()
        );
        assert_eq!(decoded.get_psr_violations(), class_map.get_psr_violations());
    }

    #[test]
    fn a_date_round_trips_as_either_class() {
        let instant = chrono::DateTime::from_timestamp(1_786_000_000, 123_456_000).unwrap();
        let RpcValue::PhpObject(object) = encode_date_time(instant) else {
            panic!("a date is written as an object record");
        };
        assert_eq!(object.class, "DateTime");
        assert_eq!(decode_date_time(&object).unwrap(), instant);
        let RpcValue::PhpObject(object) = encode_date_time_immutable(instant) else {
            panic!("a date is written as an object record");
        };
        assert_eq!(object.class, "DateTimeImmutable");
        assert_eq!(decode_date_time_immutable(&object).unwrap(), instant);
    }

    #[test]
    fn a_foreign_class_cannot_cross_as_a_value() {
        let mut object = PhpObject::new("MyPlugin\\OddConstraint");
        object.set_protected("prettyString", RpcValue::Null);
        let err = constraint_from_rpc_value(&RpcValue::PhpObject(object)).unwrap_err();
        assert!(
            err.message.contains_str("OddConstraint"),
            "{}",
            err.message.display_lossy()
        );

        let err = Link::from_rpc_value(&RpcValue::List(Vec::new())).unwrap_err();
        assert!(
            err.message.contains_str("expected a Link"),
            "{}",
            err.message.display_lossy()
        );
    }

    /// Writes `value`, reads the bytes back and writes the decoded value again: both writes have
    /// to be the same record. Answers the bytes.
    fn assert_round_trips<T: ToRpcValue + FromRpcValue>(value: T) -> Vec<u8> {
        let written = serialize(&value.to_rpc_value());
        let read = unserialize(&written).expect("the record reads back");
        let decoded = T::from_rpc_value(&read).expect("decode failed");
        assert_eq!(
            BStr::new(&serialize(&decoded.to_rpc_value())),
            BStr::new(&written)
        );
        written
    }

    fn ignore_package_rule(package_name: &BStr, constraint: AnyConstraint) -> IgnorePackageRule {
        IgnorePackageRule::new(
            package_name.to_owned(),
            constraint,
            Some(BString::from("why")),
            true,
            false,
        )
    }

    /// The expected bytes are what PHP writes for
    /// `new AdvisoriesPolicyConfig(true, 'fail', ['acme/*' => [new IgnorePackageRule('acme/*',
    /// new Constraint('>=', '1.0.0.0'), 'why', true, false)]], ['CVE-1' => new IgnoreIdRule('CVE-1',
    /// null, false, true)], ['low' => new IgnoreSeverityRule('low', 'meh')])`: the properties
    /// `ListPolicyConfig` declares come first.
    #[test]
    fn an_advisories_policy_config_is_written_as_php_writes_it() {
        let config = AdvisoriesPolicyConfig::new(
            true,
            BString::from("fail"),
            IndexMap::from([(
                BString::from("acme/*"),
                vec![ignore_package_rule(
                    BStr::new("acme/*"),
                    simple(BStr::new(">="), BStr::new("1.0.0.0"), None),
                )],
            )]),
            IndexMap::from([(
                BString::from("CVE-1"),
                IgnoreIdRule::new(BString::from("CVE-1"), None, false, true),
            )]),
            IndexMap::from([(
                BString::from("low"),
                IgnoreSeverityRule::new(
                    BString::from("low"),
                    Some(BString::from("meh")),
                    true,
                    true,
                ),
            )]),
        );
        assert_eq!(
            BStr::new(&assert_round_trips(config)),
            BStr::new(
                b"O:38:\"Composer\\Policy\\AdvisoriesPolicyConfig\":6:{\
                    s:4:\"name\";s:10:\"advisories\";\
                    s:5:\"block\";b:1;\
                    s:5:\"audit\";s:4:\"fail\";\
                    s:6:\"ignore\";a:1:{\
                        s:6:\"acme/*\";a:1:{\
                            i:0;O:33:\"Composer\\Policy\\IgnorePackageRule\":6:{\
                                s:11:\"packageName\";s:6:\"acme/*\";\
                                s:10:\"constraint\";O:37:\"Composer\\Semver\\Constraint\\Constraint\":5:{\
                                    s:11:\"\0*\0operator\";i:4;\
                                    s:10:\"\0*\0version\";s:7:\"1.0.0.0\";\
                                    s:15:\"\0*\0prettyString\";N;\
                                    s:13:\"\0*\0lowerBound\";N;\
                                    s:13:\"\0*\0upperBound\";N;}\
                                s:6:\"reason\";s:3:\"why\";\
                                s:7:\"onBlock\";b:1;\
                                s:7:\"onAudit\";b:0;\
                                s:16:\"packageNameRegex\";s:12:\"{^acme/.*$}i\";}}}\
                    s:8:\"ignoreId\";a:1:{\
                        s:5:\"CVE-1\";O:28:\"Composer\\Policy\\IgnoreIdRule\":4:{\
                            s:2:\"id\";s:5:\"CVE-1\";\
                            s:6:\"reason\";N;\
                            s:7:\"onBlock\";b:0;\
                            s:7:\"onAudit\";b:1;}}\
                    s:14:\"ignoreSeverity\";a:1:{\
                        s:3:\"low\";O:34:\"Composer\\Policy\\IgnoreSeverityRule\":4:{\
                            s:8:\"severity\";s:3:\"low\";\
                            s:6:\"reason\";s:3:\"meh\";\
                            s:7:\"onBlock\";b:1;\
                            s:7:\"onAudit\";b:1;}}}"
            ),
        );
    }

    /// The expected bytes are what PHP writes for `new PolicyConfig(true,
    /// AdvisoriesPolicyConfig::disabled(), new MalwarePolicyConfig(false, 'report', 'install', [],
    /// ['src']), AbandonedPolicyConfig::disabled(), CooldownPolicyConfig::disabled(), ['mine' => new CustomListPolicyConfig('mine',
    /// true, 'report', 'update', [], [new UrlSource('mine', 'https://u')])], new IgnoreUnreachable(true,
    /// false, true))`.
    #[test]
    fn a_policy_config_is_written_as_php_writes_it() {
        let config = PolicyConfig::new(
            true,
            AdvisoriesPolicyConfig::disabled(),
            MalwarePolicyConfig::new(
                false,
                BString::from("report"),
                BString::from("install"),
                IndexMap::new(),
                vec![PhpMixed::String(BString::from("src"))],
            ),
            AbandonedPolicyConfig::disabled(),
            CooldownPolicyConfig::disabled(),
            IndexMap::from([(
                BString::from("mine"),
                CustomListPolicyConfig::new(
                    BString::from("mine"),
                    true,
                    BString::from("report"),
                    BString::from("update"),
                    IndexMap::new(),
                    vec![UrlSource::new(
                        BString::from("mine"),
                        BString::from("https://u"),
                    )],
                ),
            )]),
            IgnoreUnreachable::new(true, false, true),
        );
        assert_eq!(
            BStr::new(&assert_round_trips(config)),
            BStr::new(
                b"O:28:\"Composer\\Policy\\PolicyConfig\":7:{\
                    s:7:\"enabled\";b:1;\
                    s:10:\"advisories\";O:38:\"Composer\\Policy\\AdvisoriesPolicyConfig\":6:{\
                        s:4:\"name\";s:10:\"advisories\";\
                        s:5:\"block\";b:0;\
                        s:5:\"audit\";s:6:\"ignore\";\
                        s:6:\"ignore\";a:0:{}\
                        s:8:\"ignoreId\";a:0:{}\
                        s:14:\"ignoreSeverity\";a:0:{}}\
                    s:7:\"malware\";O:35:\"Composer\\Policy\\MalwarePolicyConfig\":6:{\
                        s:4:\"name\";s:7:\"malware\";\
                        s:5:\"block\";b:0;\
                        s:5:\"audit\";s:6:\"report\";\
                        s:6:\"ignore\";a:0:{}\
                        s:10:\"blockScope\";s:7:\"install\";\
                        s:12:\"ignoreSource\";a:1:{\
                            i:0;s:3:\"src\";}}\
                    s:9:\"abandoned\";O:37:\"Composer\\Policy\\AbandonedPolicyConfig\":4:{\
                        s:4:\"name\";s:9:\"abandoned\";\
                        s:5:\"block\";b:0;\
                        s:5:\"audit\";s:6:\"ignore\";\
                        s:6:\"ignore\";a:0:{}}\
                    s:8:\"cooldown\";O:36:\"Composer\\Policy\\CooldownPolicyConfig\":5:{\
                        s:4:\"name\";s:8:\"cooldown\";\
                        s:5:\"block\";b:0;\
                        s:5:\"audit\";s:6:\"ignore\";\
                        s:6:\"ignore\";a:0:{}\
                        s:6:\"period\";N;}\
                    s:11:\"customLists\";a:1:{\
                        s:4:\"mine\";O:38:\"Composer\\Policy\\CustomListPolicyConfig\":6:{\
                            s:4:\"name\";s:4:\"mine\";\
                            s:5:\"block\";b:1;\
                            s:5:\"audit\";s:6:\"report\";\
                            s:6:\"ignore\";a:0:{}\
                            s:10:\"blockScope\";s:6:\"update\";\
                            s:7:\"sources\";a:1:{\
                                i:0;O:36:\"Composer\\FilterList\\Source\\UrlSource\":2:{\
                                    s:8:\"listName\";s:4:\"mine\";\
                                    s:3:\"url\";s:9:\"https://u\";}}}}\
                    s:17:\"ignoreUnreachable\";O:33:\"Composer\\Policy\\IgnoreUnreachable\":3:{\
                        s:5:\"audit\";b:1;\
                        s:7:\"install\";b:0;\
                        s:6:\"update\";b:1;}}"
            ),
        );
    }

    /// The expected bytes are what PHP writes for `new FilterListEntry('a/b',
    /// new MatchAllConstraint(), 'malware', 'https://x', null, 'ID-1')`: the properties come in
    /// declaration order, not in the order of the constructor's parameters.
    #[test]
    fn a_filter_list_entry_is_written_as_php_writes_it() {
        let entry = FilterListEntry::new(
            BString::from("a/b"),
            AnyConstraint::MatchAll(MatchAllConstraint::new(None)),
            BString::from("malware"),
            Some(BString::from("https://x")),
            None,
            Some(BString::from("ID-1")),
            None,
        );
        assert_eq!(
            BStr::new(&assert_round_trips(entry)),
            BStr::new(
                b"O:35:\"Composer\\FilterList\\FilterListEntry\":7:{\
                    s:11:\"packageName\";s:3:\"a/b\";\
                    s:8:\"listName\";s:7:\"malware\";\
                    s:10:\"constraint\";O:45:\"Composer\\Semver\\Constraint\\MatchAllConstraint\":1:{\
                        s:15:\"\0*\0prettyString\";N;}\
                    s:3:\"url\";s:9:\"https://x\";\
                    s:6:\"reason\";N;\
                    s:2:\"id\";s:4:\"ID-1\";\
                    s:6:\"source\";N;}"
            ),
        );
    }

    #[test]
    fn every_policy_value_round_trips() {
        let multi = AnyConstraint::Multi(MultiConstraint::new(
            vec![
                simple(BStr::new(">="), BStr::new("1.0.0.0"), None),
                simple(BStr::new("<"), BStr::new("2.0.0.0"), None),
            ],
            true,
            Some(BString::from("^1.0")),
        ));
        let ignore = IndexMap::from([(
            BString::from("vendor/*"),
            vec![
                ignore_package_rule(BStr::new("vendor/*"), multi.clone()),
                ignore_package_rule(
                    BStr::new("vendor/*"),
                    AnyConstraint::MatchAll(MatchAllConstraint::new(None)),
                ),
            ],
        )]);
        assert_round_trips(UrlSource::new(
            BString::from("list"),
            BString::from("https://example.org/list"),
        ));
        assert_round_trips(FilterListEntry::new(
            BString::from("vendor/package"),
            multi.clone(),
            BString::from("custom"),
            Some(BString::from("https://example.org/entry")),
            Some(BString::from("reason")),
            Some(BString::from("ID-2")),
            Some(BString::from("source")),
        ));
        assert_round_trips(IgnoreIdRule::new(
            BString::from("GHSA-1"),
            Some(BString::from("reason")),
            true,
            false,
        ));
        assert_round_trips(ignore_package_rule(BStr::new("vendor/*"), multi));
        assert_round_trips(IgnoreSeverityRule::new(
            BString::from("high"),
            None,
            false,
            true,
        ));
        assert_round_trips(IgnoreUnreachable::new(false, true, false));
        assert_round_trips(AbandonedPolicyConfig::new(
            true,
            BString::from("report"),
            ignore.clone(),
        ));
        assert_round_trips(AdvisoriesPolicyConfig::disabled());
        assert_round_trips(CooldownPolicyConfig::new(
            true,
            BString::from("report"),
            IndexMap::new(),
            Some(604800),
        ));
        assert_round_trips(CustomListPolicyConfig::new(
            BString::from("custom"),
            false,
            BString::from("fail"),
            BString::from("update"),
            ignore.clone(),
            vec![
                UrlSource::new(BString::from("custom"), BString::from("https://a")),
                UrlSource::new(BString::from("custom"), BString::from("https://b")),
            ],
        ));
        assert_round_trips(MalwarePolicyConfig::new(
            true,
            BString::from("fail"),
            BString::from("update"),
            ignore,
            vec![
                PhpMixed::String(BString::from("a")),
                PhpMixed::String(BString::from("b")),
            ],
        ));
        assert_round_trips(PolicyConfig::new(
            false,
            AdvisoriesPolicyConfig::disabled(),
            MalwarePolicyConfig::disabled(),
            AbandonedPolicyConfig::disabled(),
            CooldownPolicyConfig::disabled(),
            IndexMap::new(),
            IgnoreUnreachable::default(),
        ));
    }

    /// `ListPolicyConfig` is abstract: its codec reads and writes the properties it declares in the
    /// record of a list class.
    #[test]
    fn the_list_policy_config_properties_round_trip() {
        let base = ListPolicyConfigBase::new(
            BString::from("custom"),
            true,
            BString::from("report"),
            IndexMap::from([(
                BString::from("vendor/package"),
                vec![ignore_package_rule(
                    BStr::new("vendor/package"),
                    simple(BStr::new("=="), BStr::new("1.0.0.0"), None),
                )],
            )]),
        );
        let object =
            encode_policy_list_policy_config(BStr::new("Composer\\Policy\\Custom"), base.clone());
        assert_eq!(object.class, "Composer\\Policy\\Custom");
        let decoded = decode_policy_list_policy_config(&object).expect("decode failed");
        assert_eq!(
            encode_policy_list_policy_config(BStr::new("Composer\\Policy\\Custom"), decoded),
            object
        );
    }

    #[test]
    fn a_policy_value_of_another_class_does_not_decode() {
        let RpcValue::PhpObject(mut object) = PolicyConfig::new(
            true,
            AdvisoriesPolicyConfig::disabled(),
            MalwarePolicyConfig::disabled(),
            AbandonedPolicyConfig::disabled(),
            CooldownPolicyConfig::disabled(),
            IndexMap::new(),
            IgnoreUnreachable::default(),
        )
        .to_rpc_value() else {
            panic!("a PolicyConfig is written as an object record");
        };
        object.set_public("abandoned", MalwarePolicyConfig::disabled().to_rpc_value());
        let err = PolicyConfig::from_rpc_value(&RpcValue::PhpObject(object)).unwrap_err();
        assert!(
            err.message.contains_str("MalwarePolicyConfig"),
            "{}",
            err.message.display_lossy()
        );

        let mut object = PhpObject::new("MyPlugin\\Source");
        object.set_public("listName", RpcValue::string("list"));
        object.set_public("url", RpcValue::string("https://u"));
        let err = UrlSource::from_rpc_value(&RpcValue::PhpObject(object)).unwrap_err();
        assert!(
            err.message.contains_str("MyPlugin\\Source"),
            "{}",
            err.message.display_lossy()
        );
    }
}
