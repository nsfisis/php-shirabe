# Porting rules

Shirabe ports Composer and its PHP dependencies to Rust file by file. The rules below keep every
piece of Rust code traceable to, and comparable side by side with, the PHP code it came from.

## Crate layout

Each Composer package becomes one crate, named `shirabe-foo` for `composer/foo` and
`shirabe-bar-baz` for `bar/baz`. Some crates correspond to no package. A crate based on a package
names the package in the `description` field of its `Cargo.toml`, and the repository bundles the
package's license file (see [LICENSE.md](../../LICENSE.md)), once the license has been checked to be
compatible.

## File and directory layout

PHP files and namespaces map one to one onto Rust files and modules. Strip the package directory
from the path of the PHP file, convert each path component to lower snake case, replace `.php` with
`.rs`, and put the result under the `src/` directory of the crate:

* `composer/src/Composer/Json/JsonFile.php` → `crates/shirabe/src/json/json_file.rs`
* `composer/vendor/symfony/console/Input/InputInterface.php` →
  `crates/shirabe-symfony-console/src/input/input_interface.rs`

Each file starts with the path of the PHP file it ports, relative to the repository root, and the
SHA-1 of that file's content in lowercase hex:

```rust
//! ref: composer/src/Composer/Command/InstallCommand.php sha1:<40 hex digits>
```

## Identifiers and class structure

* Identifiers stay the same as in PHP, converted from camel case to snake case. Class and interface
  names keep their case. An identifier that is a Rust keyword becomes a raw identifier such as
  `r#type`.
* An interface becomes a trait, keeping the `Interface` suffix, and an interface that is returned
  or stored becomes a trait object.
* The superclass of a PHP class becomes a non-`pub` field named `inner`, unless that name collides
  with a PHP property.
* A private property becomes non-`pub`, a public one `pub`, and a protected one `pub(crate)`.
* Rust has no default arguments, so a PHP function with default arguments becomes one function per
  arity, numbered by argument count (`write`, `write2`, `write3`). When only a few arguments have
  defaults and passing `None` for them is enough, a single function may cover them all. Later
  refactoring may give these functions more descriptive names.

## Types

* `bool` → `bool`
* `int` → `i64`
* `float` → `f64`
* `string` → `BString`, `Vec<u8>`, `PathBuf`, `OsString` or their borrowed forms (see
  [strings-porting.md](strings-porting.md))
* `array` → `Vec` when it is used as a list, and `indexmap::IndexMap` when it is used as a map.
  PHP arrays keep insertion order, so use `IndexMap` even where the order does not seem to matter.
* `null` → `None`, and `?T` → `Option<T>`
* `mixed` → a type chosen from the context, or `shirabe_php_shim::PhpMixed` when none fits

## Exceptions and error handling

Code that throws returns `anyhow::Result`. Where Composer catches an exception with `try`-`catch`,
use a nested result such as `anyhow::Result<Result<T, E>>`: the outer result carries the errors
Composer does not catch, and the inner one the errors it catches.

A `\LogicException` (or a subclass) that only a programming error can throw becomes a `panic!` (or
an `assert!` for a conditional check), not a `Result`. One that a correct program can throw at run
time, used as a convenient exception that aborts, becomes a `Result` like any other exception.

PHP's built-in exception classes, such as `\Exception` and `\RuntimeException`, are defined in
`shirabe-php-shim` as flat structs with `message: BString` and `code: i64` fields, without PHP's
exception hierarchy. Composer's exception classes, including empty ones that only extend another
exception, are newtypes such as `pub struct MaxFileSizeExceededException(pub TransportException);`.

## Late static binding

When a child delegates a method to `self.inner`, calls through `$this->` in the parent's method body
no longer reach the child's overrides. When a parent method calls, through `$this->`, a method that a
child overrides, port it as follows:

* Move the body of the parent method into a helper named `base_<method name>` (for example
  `FileDownloader::base_update`), which takes PHP's `$this` as a trait object argument, such as
  `this: &dyn DownloaderInterface`.
* Call the helper with `self` as `this` from the parent's own trait impl and from the child.
* If the method called through `$this->` is not part of the trait, such as a PHP protected method,
  compute its result at the call site and pass it to the helper as an argument.

## Shared objects

PHP objects have reference semantics, and a method running on `$this` does not lock the object: a
listener, a plugin or an RPC call may call back into the same object meanwhile. A PHP class whose
instances are shared, held by several objects or reachable from PHP through RPC, is ported as
follows:

* Share it as `Rc<dyn T>`, or `Rc<T>` for a class without an interface, not as `Rc<RefCell<...>>`,
  and make every method take `&self`.
* Keep a property that changes after construction in `shirabe_php_shim::PhpProp<T>`, and a property
  that never changes as a plain field.

A struct that is only used locally keeps `&mut self` methods.

## PHP language and standard library

`shirabe-php-shim` holds what PHP itself provides and Composer's code takes for granted, whichever
part of the port needs it first:

* Built-in functions, classes and constants, under the same name as in PHP.
* The behavior of the language: operators (`==`, `??`), `isset` and `empty`, casts and truthiness,
  the conversion of array keys, and the type checks of arguments, with the `TypeError` they throw.
  These have no function name to port, so look for an existing equivalent, including the methods of
  `PhpMixed`, before adding one.
* The types that represent PHP values and objects, such as `PhpMixed` and `PhpProp`.

Do not write such code as a helper in the module that happens to need it, even a private one. The
test is whether the code can be described in terms of PHP alone: if explaining it takes a concept
of Composer or of another ported package, it does not belong in the shim.

Use the shim where the exact behavior of PHP is needed. When Rust's standard library or an inherent
method has an obvious counterpart, such as `.len()` for `count()`, use that instead.

Code written by reading php-src, the C implementation of PHP, goes in `shirabe-php-src` and nowhere
else, `shirabe-php-shim` included, because php-src's license (3-clause BSD, or zlib for
`ext/standard/strnatcmp.c`) differs from Shirabe's MIT license. `shirabe-php-shim` may depend on
`shirabe-php-src`, but not the other way around. Code written without reading php-src, from the
specification or by delegating to the standard library, goes in `shirabe-php-shim`; when in doubt,
put it in `shirabe-php-src`. A shim function that only wraps such code, for example to validate
arguments, may stay in `shirabe-php-shim` under MIT, and a function that is itself derived from
php-src is re-exported there with `pub use`.

The modules of `shirabe-php-src` follow the php-src tree (code from `ext/standard/string.c` goes in
`src/standard/string.rs`), and each function records its origin in a doc comment:

```rust
/// php-src: ext/standard/strnatcmp.c `strnatcmp_ex` (PHP 8.5.2)
```

## Plugin bindings

The answers that the Rust side gives the PHP worker, and the adapters through which Rust calls PHP
objects, are generated from the PHP declarations under `crates/shirabe/php-decls/` (see
[php-worker.md](php-worker.md) and [plugin-stub-generation.md](plugin-stub-generation.md)). A type
that crosses the boundary is ported so that its bindings can be generated:

* Put `#[php_binding(r"<PHP FQCN>")]` on the trait or inherent impl that stands for the PHP type,
  above `#[async_trait]`. A Rust method answers the PHP method of the same name in snake case. When
  a method is split by arity, put `#[php(name = "...")]` on the version that takes every argument,
  since the stub always sends every declared argument.
* Keep the parameter types the PHP declaration allows: an `Option` or `PhpMixed` where PHP lets null
  or an untyped value through, and `#[php(decode = T)]` for a generic parameter.
* Mark a method whose types cannot cross with `#[php(skip)]`, and list it as `refused` or
  `unimplemented` in the entity declaration.
* Write a binding by hand, with `#[php(custom = ...)]` or a `custom` entry of the entity
  declaration, only where the shapes of the PHP API and of the Rust port really differ.

## Regular expressions

See [regex-porting.md](regex-porting.md).

## Strings

See [strings-porting.md](strings-porting.md).

## Environment variables

See [env-vars-porting.md](env-vars-porting.md).
