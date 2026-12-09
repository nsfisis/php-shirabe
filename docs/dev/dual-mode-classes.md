# Dual classes

## Purpose

A proxy stub stands for a Rust entity and nothing else: `new` on a stub creates the entity on the
Rust side, and every method call is forwarded. That breaks plugin code that builds a Composer object
of its own and expects it to work like upstream's, such as ergebnis/composer-normalize, which builds
a second `Composer` with `Factory::create()` and runs the real `Locker` and `Config` code on it.

A dual class is a class whose instances in the worker are one of two kinds:

* **a real instance**, which plugin code made with `new` (or the real code of another class made).
  It runs the real Composer source in the worker.
* **a proxy**, which stands for a Rust entity that crossed the boundary. It forwards every public
  method to the Rust side, like a stub.

Both kinds have the real class, so `instanceof`, type declarations and subclassing work the same for
either. The classifier gives the treatment `dual` to a class (see
[plugin-class-classification.md](./plugin-class-classification.md)); only a `rust-handle` class can
be `dual`, and the parent of a dual class must be dual too.

## Source transformation

The generator (`scripts/plugin-stub-generator/`, see
[plugin-stub-generation.md](./plugin-stub-generation.md)) copies the real source of every dual
class, and of every trait one uses, to `crates/shirabe/php/dual/<path in the Composer checkout>`,
with these insertions:

* At the start of each public, non-static, non-abstract method other than the constructor, a
  prologue that forwards the call when `$this` is a proxy:

  ```php
  /*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::call($this, 'm', [$a, &$b, ...$c]); } /*</shirabe>*/
  ```

  A `void` method returns nothing after the call. A by-ref parameter is passed by reference and
  gets the value the Rust side leaves in it. A method whose body calls `func_num_args()` passes
  that count as well, so that the Rust side sees only the arguments the caller gave. `__destruct`
  only returns on a proxy.
* On the line of the closing brace of the topmost dual class of a hierarchy, the property hooks
  `__get`, `__set`, `__isset` and `__unset` (see "Properties").
* For a few methods, a prologue that answers in the worker instead (`DualModeTransformer::
  LOCAL_PROLOGUES`): `PartialComposer::getLoop()` returns the worker-side `Loop` built over the
  proxies of the services that the Rust-side `Loop` drives.

Every insertion stays on a line of the original and is wrapped in `/*<shirabe>*/` and
`/*</shirabe>*/`, so line numbers do not move and removing the marked spans gives the original back
byte for byte. The build script replaces the bundle entry of each dual class with the transformed
file after checking exactly that against the Composer checkout, and fails if the check does not
hold.

The transformer refuses what the prologue cannot forward faithfully: methods returning by
reference, generators, `func_get_args()`, magic methods other than `__toString` and `__destruct`, a
`never` return type, trait method adaptations (`insteadof`, `as`), and a class that already
defines one of the property hooks.

Protected and private methods get no prologue and run in the worker on a proxy too. Upstream calls
them only from the class's own methods, which the prologue has already forwarded, so on a proxy
they are reached only from a subclass's method that runs in the worker.

## Proxies

`Shirabe\DualClassRuntime` (in `shirabe-php-rpc`) keeps the table of proxies: which instance stands
for which Rust entity. The table is keyed by `spl_object_id` and checked through a `WeakReference`,
so a proxy carries no property its class does not declare.

* A Rust entity of a dual class arrives in the worker as a proxy, made the first time the entity
  crosses with `ReflectionClass::newInstanceWithoutConstructor()`. The same entity always arrives as
  the same proxy while the proxy is alive.
* A proxy sent back to the Rust side becomes the entity it stands for again. A real instance crosses
  as a PHP entity handle like any other PHP object.
* `new` always makes a real instance. A plugin's subclass of a dual class is always real, and runs
  the real code of its parent.
* When control leaves the worker, `DualClassRuntime` looks for proxies that are gone and sends a
  `ReleaseHandle` for each.

## Properties

A proxy's declared properties are unset, scope by scope, so that every access from outside the
class, and from inside it, goes to the property hooks. On a proxy, the hooks forward `__get`,
`__set`, `__isset` and `__unset` to the Rust side, where the entity declaration answers them.
`#[php_binding(r"<FQCN>")]` on the struct of a class generates its property table, which maps each
instance property the class declares, private ones included, to the field of the same Rust name: a
field in a `PhpProp` can be read and assigned, and any other field only read. `#[php(skip)]` leaves
out a field whose value cannot cross. The entity declaration answers through the table with the
`property_table` handler, and through hand-written functions with `properties`. A property neither
answers is the "not available over RPC yet" error. On a real instance, the hooks run only for a property that is
undefined or that the caller cannot see, and reproduce what PHP does without them, including the
`Error` for an inaccessible property.

`__get` returns by reference. The value it reads is kept in a slot, so that in-place changes such as
`$proxy->list[] = $x`, and references taken to it, work. Whenever control leaves the worker (a call
to the Rust side, a return, a throw), the slots that changed are written back with `__set`, and
every slot is dropped, since the Rust side may change the property behind it.

## Rust side

A dual class is declared on the Rust side as a stub class is: an entity declaration answers its
forwarded methods. A dual class forwards no constructor, since `new` makes a real instance.

When a real instance of a dual class, or any object plugin code built, is passed where the Rust side
expects one of its own types, the entity declaration can adapt it with the `php_object` and
`from_php_object` handlers: `from_php_object` builds a Rust adapter that calls the PHP object over
RPC (`PhpRepositoryProxy` for a repository, `PhpEventProxy` for an event), and `php_object` makes
the adapter cross back as the PHP object it wraps.

## Differences from upstream

* Stack traces of exceptions thrown on the Rust side show the `DualClassRuntime` frames, and plugin
  code that reads the source of a dual class sees the insertions.
* Proxies do not support `clone`, `serialize()`, `var_dump()`, `(array)`, `get_object_vars()`,
  `foreach` over the object, or `==`: these do not go through the property hooks, and see a proxy
  with no properties.
* A dual class loaded from a Composer checkout named by `SHIRABE_COMPOSER_PHP_DIR` has no
  insertions, so its proxies do not work (see
  [composer-runtime-bundle.md](./composer-runtime-bundle.md)).
