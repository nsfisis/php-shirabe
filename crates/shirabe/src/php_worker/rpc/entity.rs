//! The Rust-side entities a PHP proxy stub points back to, and the context one forwarded call is
//! answered in.
//!
//! An entity crosses the boundary as one of the worker-side classes that forward members to the
//! Rust side (a proxy stub, a runtime class). `forwarding` holds a marker type for each of those
//! classes and routes the worker's constructor and static calls to them; the entity declarations
//! in `entities` (`php_entity!`) generate, for each class, the `ForwardedClass` impl of its marker
//! type and the dispatch of its methods, which answers a member the Rust side does not serve with
//! an error. They route the other members to the adapters `#[php_binding]` generates next to the
//! Rust trait or type standing for the class (see `binding`), or to hand-written functions.

use crate::php_worker::rpc::dispatch::error_throw;
use crate::php_worker::rpc::table;
use bstr::{BStr, BString};
use indexmap::IndexMap;
use shirabe_php_rpc::codec::DecodeError;
use shirabe_php_rpc::{FromRpcValue, PhpEntityHandle, PhpThrow, RpcValue, RustEntityHandle, codec};
use shirabe_php_shim::bformat;

/// A handle type pointing to a Rust-side entity that crosses the boundary.
pub trait Entity: Clone + 'static {
    /// How a Rust entity id naming another kind of entity is reported ("a Locker").
    const EXPECTED: &'static [u8];

    /// The allocation that is the PHP object's identity (`===`).
    fn address(&self) -> *const ();

    /// The class this entity crosses as. An error for a concrete type no forwarding class
    /// stands for.
    fn class(&self) -> Result<&'static Bindings<Self>, PhpThrow>;

    /// `__clone`. Only the kinds of entity whose Rust type models the PHP clone override this.
    fn clone_entity(&self) -> Result<Self, PhpThrow> {
        Err(PhpThrow::runtime(
            "cloning this Rust-side entity over RPC is not supported",
        ))
    }

    /// `__get` / `__set` / `__isset` / `__unset`.
    fn property(&self, access: PropertyAccess<'_>) -> Result<RpcValue, PhpThrow> {
        unavailable_property(&access)
    }

    /// A method only the worker runtime itself calls on this entity (`__shirabe_loop_services` on the
    /// Composer instance); `None` for every other name.
    fn worker_method(&self, call: &mut Call<'_>) -> Option<Result<RpcValue, PhpThrow>> {
        let _ = call;
        None
    }

    /// The PHP object this entity is the adapter of: such an entity crosses back as that object
    /// rather than as an entity of the Rust entity table.
    fn php_object(&self) -> Option<PhpEntityHandle> {
        None
    }

    /// The adapter of a PHP object arriving where this kind of entity is expected, or `None`
    /// when the Rust side has no adapter for it.
    fn from_php_object(handle: &PhpEntityHandle) -> Result<Option<Self>, DecodeError> {
        let _ = handle;
        Ok(None)
    }
}

/// The answer of a property forwarder for a property the entity declaration does not serve.
pub fn unavailable_property(access: &PropertyAccess<'_>) -> Result<RpcValue, PhpThrow> {
    // TODO(plugin): the instance properties the proxied classes expose are widened on demand.
    // Each one has to decide how the state the real class keeps in that property is served from
    // the Rust-side entity.
    Err(PhpThrow::runtime(bformat!(
        "the property `{}` is not available over RPC yet",
        access.name()
    )))
}

/// One of the property forwarders every stub carries.
#[derive(Debug)]
pub enum PropertyAccess<'a> {
    Get { name: &'a BStr },
    Set { name: &'a BStr, value: &'a RpcValue },
    Isset { name: &'a BStr },
    Unset { name: &'a BStr },
}

impl<'a> PropertyAccess<'a> {
    pub fn name(&self) -> &'a BStr {
        match self {
            PropertyAccess::Get { name }
            | PropertyAccess::Set { name, .. }
            | PropertyAccess::Isset { name }
            | PropertyAccess::Unset { name } => name,
        }
    }
}

/// An entity crossing as one forwarding class: the name the child builds its stub as, and the
/// routing of the members that class forwards.
pub struct Bindings<H: 'static> {
    pub name: &'static [u8],
    pub dispatch: fn(&H, &mut Call<'_>) -> Result<RpcValue, PhpThrow>,
}

impl<H> std::fmt::Debug for Bindings<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bindings")
            .field("name", &BStr::new(self.name))
            .finish_non_exhaustive()
    }
}

/// The constructor and the static methods of a forwarding class, which `forwarding`'s routing
/// tables reach through the class's marker type.
pub(crate) trait ForwardedClass {
    /// A `NewObject`: builds the entity, registers it and answers its Rust entity id.
    fn construct(call: &mut Call<'_>) -> Result<u64, PhpThrow>;

    /// A `CallStaticMethod`.
    fn call_static(call: &mut Call<'_>) -> Result<RpcValue, PhpThrow>;
}

/// One forwarded call: a method, a static method or a constructor of a forwarding class.
#[derive(Debug)]
pub struct Call<'a> {
    /// The forwarding class the call was dispatched through, for messages.
    class: &'a BStr,
    /// The method, static method or `__construct` being called.
    method: &'a BStr,
    args: &'a [RpcValue],
    out_params: &'a mut IndexMap<u32, RpcValue>,
}

impl<'a> Call<'a> {
    pub(crate) fn new(
        class: &'a BStr,
        method: &'a BStr,
        args: &'a [RpcValue],
        out_params: &'a mut IndexMap<u32, RpcValue>,
    ) -> Self {
        Self {
            class,
            method,
            args,
            out_params,
        }
    }

    pub fn class(&self) -> &'a BStr {
        self.class
    }

    pub fn method(&self) -> &'a BStr {
        self.method
    }

    /// The arguments as they arrived in the frame, for a parameter `arg` cannot decode alone.
    pub fn args(&self) -> &'a [RpcValue] {
        self.args
    }

    /// Decodes the argument at `position`. A missing argument decodes the same way PHP's `null`
    /// does.
    pub fn arg<T: FromRpcValue>(&self, position: usize) -> Result<T, PhpThrow> {
        T::from_rpc_value(self.args.get(position).unwrap_or(&codec::NULL))
            .map_err(|error| self.arg_throw(position, error))
    }

    pub fn entity<H: Entity>(&self, position: usize) -> Result<H, PhpThrow> {
        self.arg::<EntityArg<H>>(position).map(|entity| entity.0)
    }

    pub fn optional_entity<H: Entity>(&self, position: usize) -> Result<Option<H>, PhpThrow> {
        self.arg::<Option<EntityArg<H>>>(position)
            .map(|entity| entity.map(|entity| entity.0))
    }

    /// The value written back to the by-reference argument at `position`.
    pub fn set_out_param(&mut self, position: u32, value: RpcValue) {
        self.out_params.insert(position, value);
    }

    /// The `TypeError` of an argument that did not decode, naming the argument.
    pub fn arg_throw(&self, position: usize, error: DecodeError) -> PhpThrow {
        DecodeError::new(bformat!(
            "{}::{} argument {position}: {}",
            self.class,
            self.method,
            error.message
        ))
        .into()
    }

    /// The `Throw` a failed Rust-side call of this member crosses the boundary as.
    pub fn failed(&self) -> impl Fn(anyhow::Error) -> PhpThrow + 'static {
        let context = bformat!("{}::{} failed", self.class, self.method);
        move |error| error_throw(&context, &error)
    }

    /// The answer of a forwarded member the Rust side does not serve.
    pub fn unsupported(&self) -> PhpThrow {
        PhpThrow::runtime(bformat!(
            "the {} method `{}` is not available over RPC yet",
            self.class,
            self.method
        ))
    }

    /// The answer of a forwarded constructor the Rust side does not serve. Each class has to
    /// decide what a plugin-built instance means for the Rust-side graph, which is why none is
    /// answered generically.
    pub fn unconstructible(&self) -> PhpThrow {
        PhpThrow::runtime(bformat!(
            "Shirabe does not support constructing {} inside the plugin process yet",
            self.class
        ))
    }

    /// The answer of a forwarded member the Rust side declines to serve, for `reason`.
    pub fn unavailable(&self, reason: impl AsRef<[u8]>) -> PhpThrow {
        PhpThrow::runtime(bformat!(
            "the {} method `{}` is not available over RPC yet: {}",
            self.class,
            self.method,
            reason.as_ref()
        ))
    }
}

/// A member name the class a call was dispatched through does not forward. The stubs send only
/// the members of their own class, and an entity's class is fixed when it is registered, so this
/// is a disagreement between the two sides of the protocol.
pub fn protocol_violation(call: &Call<'_>) -> ! {
    panic!(
        "protocol violation: {:?} does not forward {:?}",
        call.class(),
        call.method()
    )
}

/// Registers an entity a forwarded constructor of `class` built, and answers its Rust entity id.
pub(crate) fn constructed<H: Entity>(class: &BStr, entity: H) -> Result<u64, PhpThrow> {
    let (entity_id, bindings) = table::register(entity)?;
    assert_eq!(
        class,
        BStr::new(bindings.name),
        "a constructor builds an entity of its own class"
    );
    Ok(entity_id)
}

/// Registers `entity` in the Rust entity table and answers the Rust entity handle the child builds
/// its stub from.
pub fn entity_value<H: Entity>(entity: &H) -> Result<RpcValue, PhpThrow> {
    if let Some(handle) = entity.php_object() {
        return Ok(RpcValue::PhpEntityHandle(handle));
    }
    let (entity_id, class) = table::register(entity.clone())?;
    Ok(RpcValue::RustEntityHandle(RustEntityHandle {
        entity_id,
        class: BString::from(class.name),
    }))
}

/// An argument naming an entity of the Rust entity table.
#[derive(Debug)]
pub struct EntityArg<H>(pub H);

impl<H: Entity> FromRpcValue for EntityArg<H> {
    fn from_rpc_value(value: &RpcValue) -> Result<Self, DecodeError> {
        let handle = match value {
            RpcValue::RustEntityHandle(handle) => handle,
            RpcValue::PhpEntityHandle(handle) => {
                return H::from_php_object(handle)?
                    .map(EntityArg)
                    .ok_or_else(|| codec::unexpected(H::EXPECTED, value));
            }
            _ => return Err(codec::unexpected(H::EXPECTED, value)),
        };
        table::lookup::<H>(handle.entity_id)
            .map(EntityArg)
            .ok_or_else(|| {
                DecodeError::new(bformat!(
                    "expected {}, got Rust entity id {}",
                    BStr::new(H::EXPECTED),
                    handle.entity_id
                ))
            })
    }
}
