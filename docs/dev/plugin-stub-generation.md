# Plugin proxy stub and guard generation

## Purpose

`scripts/plugin-stub-generator/generate-stubs` derives from the classifier report (see
[plugin-class-classification.md](./plugin-class-classification.md)) everything on both sides of the
PHP worker boundary that can be derived mechanically:

* the proxy stubs and guards the worker loads in place of Composer's own classes;
* the sources of the dual classes, with their forwarding prologues (see
  [dual-mode-classes.md](./dual-mode-classes.md)), under `crates/shirabe/php/dual/`, and the list of
  dual classes the worker's `Shirabe\DualClassRuntime` reads;
* the list of by-value classes;
* the PHP declarations the Rust bindings are generated from;
* Rust tables naming what the hand-written Rust side has to provide.

None of its output is edited by hand.

## Running

```
cd scripts/plugin-stub-generator
./generate-stubs
```

`just setup` installs its dependencies.

The generator reads the classifier report and the Composer checkout, and nothing else. It locates
sources through the checkout's PSR-4 autoload map, so interfaces from Composer's dependencies
resolve too. It never decides how a class crosses the boundary from what the worker runtime or the
Rust side implements; it only checks that they agree with the report. To change how a class
crosses, change its classification, regenerate the report with
`scripts/plugin-class-classifier/classify`, and then run the generator.

## What a stub looks like

A proxy stub is a class with the FQCN of a Composer class whose treatment is `stub`, and whose
public surface forwards to the Rust-side entity over RPC (see "Proxy stubs, runtime classes and
guards" in [php-worker.md](./php-worker.md)). It keeps the real `extends`/`implements` hierarchy
and additionally implements `\Shirabe\RustStub`.

Constructors reproduce the real parameter list and ask the Rust side to allocate a new entity, so
`new` on a proxied class in plugin code always yields a stub bound to an entity. A stub revived for
an entity that already exists is bound without running its constructor. A plugin class extending a
stub cannot be constructed: the Rust side answers with an error.

Instance methods forward to the Rust side. A stub of a subclass declares only the methods whose
names it does not inherit from its parent stub, so an override in the real subclass is reached
through the inherited forward. A method returning `self` or `static` returns `$this` after the
call, which keeps object identity. `PartialComposer::getLoop()` is the one method answered in the
worker instead: `Composer\Util\Loop` is a two-world class the Rust side never hands out as an
entity, so the stub returns the worker's own Loop (see [plugin-async.md](./plugin-async.md)).

By-reference parameters stay by-reference on the stub, and the stub assigns back the values the
answer carries (see "By-ref parameters" in [php-rpc.md](./php-rpc.md)).

A stub sends every declared parameter, defaults included, except when the real method body calls
`func_num_args()`. Then the stub sends only the arguments the caller passed, because the Rust side
has to tell the calls apart: `ProcessExecutor::execute($cmd)` forwards the child's output, while
`execute($cmd, $out)` captures it.

Class constants, public static properties and static methods are copied from the real source and
run in the worker, together with the non-public static helpers they call. A static method forwards
to the Rust side instead when it could not run correctly in the worker: when it reads a static
property whose value the Rust side owns, as `ProcessExecutor::$timeout`, or reaches a class that a
guard shadows in the worker, as `ProcessExecutor::escape()` reaches `Composer\Util\Platform`.

Instance properties are entity state, so a stub declares none. Every access goes through the
stub's `__get`/`__set`/`__isset`/`__unset` to the Rust side, where the entity declaration
(`properties` in the `handlers` of `php_entity!`) names the function serving each property; an
access to any other property raises an error instead of PHP's silent default.

`__toString` forwards like any other method. `__clone` asks the Rust side to clone the entity and
binds the copy to the clone, so the clone semantics of the real class are those of the Rust port.

## What a guard looks like

A guard is a class with the FQCN of a Composer class whose treatment is `guard`. Without it, the
worker's autoloader would load the real Composer class, and code running there would work on a
second instance the Rust side never sees.

A guard reproduces the real declaration (`abstract`/`final`, `extends`, `implements`, constants and
public static properties), so that `instanceof`, `catch`, `X::class` and class constants keep
working. The constructor and every public and protected method it would otherwise inherit from real
code raise an error naming the class and the member. Abstract methods stay abstract. A method an
ancestor declares `final` cannot be redeclared, so it still runs the real implementation; the
guard's header comment names each such method.

A static method the classification forwards for a guarded class (`statics` in `forced.json`)
forwards to the Rust side like a forwarded static method of a stub. `Factory::getComposerFile()` is
one: it reads nothing but the `COMPOSER` environment variable.

## Runtime classes

Classes whose treatment is `runtime` are written by hand under `crates/shirabe/php/runtime/Composer/`:
two-world classes such as `Composer\Util\Loop` and `Composer\Console\Application`, and dual-mode
classes such as `Composer\EventDispatcher\Event`, which forward when revived for an existing entity
and run in the worker when constructed there. The generator does not write them, but a stub may
extend one.

## Forwarding modules

For every class whose worker-side counterpart forwards members to the Rust side, the generator
writes a Rust module with a marker type standing for the class. The dispatch of the forwarded
members is generated by the entity declarations (`php_entity!`, `php_statics!`) from the PHP
declarations below, so every class whose stub forwards a constructor or static methods needs an
entity declaration on the Rust side.

The worker runtime also has classes of its own, such as `Shirabe\RustPluginStub`, that stand for
Rust-side objects no Composer class describes. The report knows nothing of them, so the generator
takes their forwarded members from the `RpcRuntime::callRust` calls in their PHP source.

## Declarations

`crates/shirabe/php-decls/` holds one JSON file per Composer class or interface the Rust bindings
answer for, at the path of its namespace (`Composer/Package/Locker.json` for
`Composer\Package\Locker`). The `shirabe-php-binding-macros` crate reads them at compile time:
`#[php_binding]` generates the adapters of a Rust trait or inherent impl, and `php_entity!` the
dispatch routing each forwarded member to an adapter, to a hand-written function, or to the error
of a member it lists as `unimplemented` or `refused`.

The declarations cover the Composer types only: those with their source under `composer/src/`, and
the worker runtime's own classes. PHP's built-in types and the types of Composer's dependencies are
neither described nor traversed. A member that only such a type declares is not part of the
surface, and one that it declares along with a Composer type counts as the Composer type's.

A method is listed if the type declares it, inherits it or takes it from a trait. Magic methods
other than `__toString` are not listed. The parameters and types of a method are those of its
nearest declaration, which is what the stub reproduces. Some fields are not self-explanatory:

* `declaredIn` is the topmost Composer declaration of the method: the interface that declares it
  while no Composer interface it extends does, or the topmost class when no interface declares it.
* `nullable` is true whenever null can arrive: the parameter is untyped, its type admits null, or
  it defaults to null. Default values themselves are not described.
* `docType` is the `@param` type as written; a `@phpstan-` or `@psalm-` tag wins over the plain one.
* `forwarded` is false for a static method that runs in the worker and for `getLoop()` above.
* `workerOnly` lists members of a worker runtime class that only the worker runtime itself calls.

## Codec and push tables

For every by-value class, the Rust side provides an encoder and a decoder in `php_worker::codec`.
For every shared static property whose state lives in the worker, it provides the function that
pushes the Rust side's state there. The generated tables refer to these functions by name.

## Coverage assertions

The generator does not emit stubs for variadic parameters, by-reference parameters of constructors
or of forwarded static methods, `func_get_args()` in a forwarded method, static interface methods,
or magic methods other than `__toString` and `__clone`. It fails on them instead of emitting a stub
that behaves differently from the real class. Supporting such a member, when a Composer release
adds one, means extending the generator or deciding how to port it.
