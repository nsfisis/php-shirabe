//! What the property tables `#[php_binding]` generates for a struct build on: reading and writing
//! a field as the value of the PHP property it stands for.

use crate::php_worker::rpc::entity::PropertyAccess;
use bstr::BString;
use indexmap::IndexMap;
use shirabe_php_rpc::codec::DecodeError;
use shirabe_php_rpc::{FromRpcValue, PhpThrow, RpcValue, ToRpcValue};
use shirabe_php_shim::{PhpMixed, PhpProp, bformat};

/// A Rust value that a PHP property holds.
pub trait PropertyValue: Sized {
    fn encode(&self) -> RpcValue;
    fn decode(value: &RpcValue) -> Result<Self, DecodeError>;
}

macro_rules! by_codec {
    ($($type:ty),*) => {
        $(
            impl PropertyValue for $type {
                fn encode(&self) -> RpcValue {
                    self.clone().to_rpc_value()
                }

                fn decode(value: &RpcValue) -> Result<Self, DecodeError> {
                    <$type as FromRpcValue>::from_rpc_value(value)
                }
            }
        )*
    };
}

by_codec!(bool, i64, f64, BString, PhpMixed);

impl<T: PropertyValue> PropertyValue for Option<T> {
    fn encode(&self) -> RpcValue {
        self.as_ref().map_or(RpcValue::Null, PropertyValue::encode)
    }

    fn decode(value: &RpcValue) -> Result<Self, DecodeError> {
        match value {
            RpcValue::Null => Ok(None),
            value => T::decode(value).map(Some),
        }
    }
}

impl<T: PropertyValue> PropertyValue for Vec<T> {
    fn encode(&self) -> RpcValue {
        RpcValue::List(self.iter().map(PropertyValue::encode).collect())
    }

    fn decode(value: &RpcValue) -> Result<Self, DecodeError> {
        Vec::<RpcValue>::from_rpc_value(value)?
            .iter()
            .map(T::decode)
            .collect()
    }
}

impl<T: PropertyValue> PropertyValue for IndexMap<BString, T> {
    fn encode(&self) -> RpcValue {
        RpcValue::Array(
            self.iter()
                .map(|(key, value)| (key.clone(), value.encode()))
                .collect(),
        )
    }

    fn decode(value: &RpcValue) -> Result<Self, DecodeError> {
        IndexMap::<BString, RpcValue>::from_rpc_value(value)?
            .into_iter()
            .map(|(key, value)| Ok((key, T::decode(&value)?)))
            .collect()
    }
}

impl<T: PropertyValue> PropertyValue for std::rc::Rc<T> {
    fn encode(&self) -> RpcValue {
        (**self).encode()
    }

    fn decode(value: &RpcValue) -> Result<Self, DecodeError> {
        T::decode(value).map(std::rc::Rc::new)
    }
}

/// A field standing for a PHP property.
pub trait PropertyField {
    fn access(&self, access: &PropertyAccess<'_>) -> Result<RpcValue, PhpThrow>;
}

/// A property that changes after construction.
impl<T: PropertyValue + Clone> PropertyField for PhpProp<T> {
    fn access(&self, access: &PropertyAccess<'_>) -> Result<RpcValue, PhpThrow> {
        match access {
            PropertyAccess::Get { .. } => Ok(self.cloned().encode()),
            PropertyAccess::Isset { .. } => Ok(RpcValue::Bool(!matches!(
                self.cloned().encode(),
                RpcValue::Null
            ))),
            PropertyAccess::Set { name, value } => {
                let value = T::decode(value).map_err(|error| {
                    // TODO(type-model): PHP converts or rejects the value by the type the property
                    // declares; this rejects every value the field's Rust type cannot hold.
                    PhpThrow::new(
                        "TypeError",
                        bformat!(
                            "Cannot assign this value to property ${name}: {}",
                            error.message
                        ),
                        0,
                    )
                })?;
                self.set(value);
                Ok(RpcValue::Null)
            }
            PropertyAccess::Unset { name } => Err(unsettable(name)),
        }
    }
}

/// A property that the Rust side never changes after construction.
impl<T: PropertyValue> PropertyField for T {
    fn access(&self, access: &PropertyAccess<'_>) -> Result<RpcValue, PhpThrow> {
        match access {
            PropertyAccess::Get { .. } => Ok(self.encode()),
            PropertyAccess::Isset { .. } => {
                Ok(RpcValue::Bool(!matches!(self.encode(), RpcValue::Null)))
            }
            PropertyAccess::Set { name, .. } | PropertyAccess::Unset { name } => {
                // TODO(plugin): the Rust side keeps this property in a field fixed after
                // construction, so a plugin cannot change it on an instance the Rust side owns.
                Err(PhpThrow::runtime(bformat!(
                    "the property `{name}` of an object the Rust side owns cannot be changed yet"
                )))
            }
        }
    }
}

fn unsettable(name: &bstr::BStr) -> PhpThrow {
    // TODO(plugin): a property of an object the Rust side owns is always initialized there, and
    // the field cannot stand for an uninitialized property.
    PhpThrow::runtime(bformat!(
        "the property `{name}` of an object the Rust side owns cannot be unset yet"
    ))
}
