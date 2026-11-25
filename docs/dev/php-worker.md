# PHP worker runtime

The RPC protocol ([docs/dev/php-rpc.md](./php-rpc.md)) carries calls, values and handles between
the Rust process and the PHP worker without knowing any class or function by name. This document
covers what Shirabe builds on top of it: the named entry points each side answers, the PHP classes
the worker loads, the classes that are sent as by-value objects, and how the console application is
split between the two sides. Which treatment each Composer class receives is decided by
[docs/dev/plugin-class-classification.md](./plugin-class-classification.md).

Everything Shirabe itself defines in the worker is internal: the classes and interfaces in the
`Shirabe\` namespace, and the members whose names start with `__shirabe` or `__entityId`. Plugin
code can see them, but they are not meant to be used from it, and they may change in any release
without notice.

TODO: Move the above notice somewhere else. It is for plugins authors, but this document is for Shirabe core developer.

## Entry points

A `CallFunction` name reaches the worker's dispatch table first (see "Entry points" in
[docs/dev/php-rpc.md](./php-rpc.md)). The table holds two composite queries,
`__shirabe_diagnose` and `__shirabe_platform`, the runtime queries `__shirabe_constant`,
`__shirabe_get_all_ini_files` and `__shirabe_xdebug_active`, and the Shirabe-internal helpers.
Every entry is named `__shirabe_<snake_case>`, so a name in the table never shadows a PHP
function.

A composite query answers everything one consumer needs about the runtime in a single round trip,
because asking one constant and one extension at a time costs a round trip each. The Rust side
sends the names to report on (the extensions, functions and ini settings for
`__shirabe_diagnose`; the constants, classes and extension info for `__shirabe_platform`) with the
query, so the lists exist only there, and decodes the answer into a cached struct (`Diagnostics`
for `__shirabe_diagnose`, `PlatformInfo` for `__shirabe_platform`).

### Records

A composite payload — the answer of a composite query, the console application handoff, a command
definition read back, the facts of a terminated process, the result of a `scripts` Command class —
is a PHP array whose keys are the field names of one Rust struct declared with
`shirabe_php_rpc::rpc_value_record!`, which derives its `ToRpcValue` / `FromRpcValue` from
those fields. The worker code reading or writing such an array uses the same snake_case names.

Notable internal helpers:

- `__shirabe_eval` — runs a PHP snippet and returns its `return` value (used by the
  `_composer_tmp` class-rename path of `PluginManager::registerPackage`, which `eval()`s the plugin
  class as Composer does).
- `__shirabe_run_command_script` — hosts a `scripts` Command class in a throwaway Symfony
  `Application` and reports how the run ended (the status, the output, and the exception with
  whether Composer would have caught it).
- `__shirabe_require` — `require_once` a file (e.g. an autoloader) into the worker, then
  re-prepends the stub autoloader so proxied FQCNs keep resolving to stubs even when the
  required file registered its own prepending autoloader (a Composer `vendor/autoload.php`
  does).
- `__shirabe_enable_script_autoloader` — registers the autoloader that resolves classes through
  the Rust-side `ClassLoader`s on the autoload stack via the `__shirabe_find_file` runtime
  service.

`php_worker::runtime::PhpRuntime` runs Composer's, a plugin's or a script's PHP code: each of its
methods loads the Composer PHP runtime with `__shirabe_require` and turns the script autoloader on
first, once per worker session.
- `__shirabe_composer_require` — the body of `\Composer\Autoload\composerRequire`, sharing
  its `$GLOBALS['__composer_autoload_files']` guard (files-autoload entries of plugin
  packages).
- `__shirabe_installed_versions_reload` — mirrors the tail of `FilesystemRepository::write`
  (the unconditional `InstalledVersions::reload($versions)` plus the reflection-based
  `selfDir`/`installedIsLocalDir` restore) into the worker.
- `__shirabe_resolve_promise` / `__shirabe_reject_promise` — the settle pushes of a Rust-owned
  promise: the worker resolves or rejects the `Deferred` behind the promise, which runs the callbacks
  plugin code chained on it before the call returns.
- `__shirabe_resolved_promise` — wraps a value in `\React\Promise\resolve()`, for a Rust method
  whose PHP signature declares `PromiseInterface` and that has the value before any promise id exists.
  The worker holds the promise under an even promise id and answers with its `PromiseHandle`,
  which the Rust method passes on as its own answer.
- `__shirabe_rejected_promise` — the failure half of the same: `\React\Promise\reject()` over
  the exception such a throwable record stands for, so a failed request reaches the caller
  as a rejection it handles rather than as a throw out of the call that started it.
- `__shirabe_sync_env` — replays the environment writes the Rust side made after the worker was
  spawned into the storage each one names (`putenv()`, `$_ENV`, `$_SERVER`); see
  [docs/dev/env-vars-porting.md](./env-vars-porting.md). The outermost `rpc_call` of a session
  issues it whenever the journal has moved on.
- `__shirabe_console_application_boot` — builds the worker-side `Composer\Console\Application`
  (the `php/runtime/` definition) from the Rust handoff: the shared `$composer`/`$io` proxies,
  the initial working directory, the `disablePluginsByDefault`/`disableScriptsByDefault` flags,
  `\Shirabe\RustCommandStub` rows mirroring the built-in commands, and the live plugin-provided
  command entities.
- `__shirabe_run_console_application` — runs one stringified command line through a booted
  worker-side application; output goes to the inherited stdio, the exit code is the return
  value, and a failure propagates as a Throw (the booted application does not catch exceptions).
- `__shirabe_read_command_definition` — reads a command's input definition (plus help text and
  extra usages) as plain data, so the Rust side mirrors it for `help`/`list` rendering.

The helpers that exist only for tests sit together at the end of the table, each commented
`For testing:`:

- `__shirabe_oracle_roundtrip` — codec oracle support.
- `__shirabe_get_property` — reads a public property of an entity in the PHP entity table.
- `__shirabe_reflection_invoke` / `__shirabe_reflection_get_property` /
  `__shirabe_reflection_set_property` — the `ReflectionMethod` / `ReflectionProperty` access
  PHPUnit tests use to reach the non-public members of an entity in the PHP entity table.

### Runtime services

The runtime services are the functions the Rust side answers when the worker sends a
`CallFunction`: `__shirabe_find_file`, which the worker's
script-class autoloader uses to ask the Rust-side `ClassLoader`s on the autoload stack where a
class file lives,
`__shirabe_run_rust_command` — the reverse half of the two-world command split: a
`\Shirabe\RustCommandStub` forwards its stringified input here and the built-in command runs in
the Rust process, against the Rust-side application state — and the promise
methods `__shirabe_resolve_promise` / `__shirabe_reject_promise` / `__shirabe_cancel_promise` /
`__shirabe_abort_jobs`
([docs/dev/plugin-async.md](./plugin-async.md)).

## By-value objects

The two halves of the by-value object codec are the `ToRpcValue` / `FromRpcValue` impls of
`php_worker::codec` (and, for the PHP built-in `\DateTimeInterface`, the `ToRpcValue` / `FromRpcValue` impls of
`shirabe-php-rpc`) and `Shirabe\ByValueObject`, whose `$classes` is the closed list of
classes that may be sent as object records. `Shirabe\ComposerEntryPoints::register()` installs the
generated `Shirabe\ByValueClasses` there when the worker starts.

`Composer\Package\Link` travels this way, together with the `composer/semver` constraint it holds
(a `Link` can be built without a pretty constraint, which no constructor call reproduces), and so
does the `\DateTimeInterface` release date, rebased on UTC because the Rust side carries no
timezone database. So does the `Composer\Util\Http\Response` that `HttpDownloader` answers with,
and the `Composer\ClassMapGenerator\ClassMap` that `AutoloadGenerator::dump()` returns: the Rust
side keeps neither after answering, so the child owns the revived instance outright.

A constraint is encoded structurally: `shirabe_semver::AnyConstraint` maps to and from the real
`Composer\Semver\Constraint\*` objects, never through a constraint string, so the pretty string
and the conjunctive flag survive.

## Proxy stubs, runtime classes and guards

Everything that knows a Composer class lives in the `shirabe` crate, under `crates/shirabe/php/`,
and reaches the worker through `WorkerConfig`: the generated stubs and guards, the runtime classes,
and the entry points. The protocol's own classes, under `crates/shirabe-php-rpc/php/runtime/`, name
no Composer class; what their codec needs to know about Composer's classes (the by-value classes,
the state of the exception classes, how a promise crosses) is installed by
`Shirabe\ComposerEntryPoints::register()`, which the worker calls on every entry-point class when
it starts.

`php/stubs/` holds the proxy stub classes for the classes whose treatment is `stub` in the
classifier report (see [docs/dev/plugin-class-classification.md](./plugin-class-classification.md)),
and `php/guards/` the guards for those whose treatment is `guard`. They are generated by
`scripts/plugin-stub-generator/generate-stubs` and must not be edited by hand; see
[docs/dev/plugin-stub-generation.md](./plugin-stub-generation.md).

`php/runtime/` holds hand-written worker-side classes that are not mechanical proxies. The ones
under `crates/shirabe-php-rpc/php/runtime/` come with the protocol and are marked (rpc) below; the
others are under `crates/shirabe/php/runtime/`.

- `Composer\Console\Application` — a same-FQCN two-world implementation (never the real class
  file): plugin-provided commands run under it inside the worker, and its Composer-specific
  surface (`getIO()`/`getComposer()`/...) answers from the Rust handoff.
- `Shirabe\RustCommandStub` — the reverse stub for built-in commands registered into that
  application.
- `Shirabe\RustPluginStub` and `Shirabe\RustCapablePluginStub` — proxy stubs for a plugin
  implemented on the Rust side, which has no class of its own here. A plugin is normally PHP
  code running in the worker; these stand in where Rust hands such a plugin to PHP code, as
  `PluginManager::getPluginCapability` does when it passes the plugin to a capability
  constructor. The Capable flavour exists because `$plugin instanceof Capable` decides whether
  Composer asks a plugin for capabilities.
- `Composer\Util\Loop` — a same-FQCN port of the real class, running in the worker over the
  `HttpDownloader` and `ProcessExecutor` proxy stubs. The instance `Composer::getLoop()` hands
  out (one per Composer entity, kept by `Shirabe\LoopRegistry`) forwards `abortJobs()` to the
  Rust-side `Loop`, its sibling over the same promise registry.
- `Shirabe\RustProcessStub` — the `Symfony\Component\Process\Process` subclass an
  `executeAsync()` promise resolves with: the child was spawned by the Rust side, so it answers
  from what the Rust-side `Process` reports about the terminated process instead of from a
  `proc_open()` resource.
- `Shirabe\ThrowableRecord` (rpc) — the PHP half of the exception codec: rebuilds the exception
  a throwable record (the payload of a `Throw` frame, a promise rejection) stands for as its own
  class, and writes the throwable record of an exception raised in the child.
- `Shirabe\ByValueObject` (rpc) — the PHP half of the by-value object codec: the closed list of
  classes `unserialize()` may revive beside the handle classes, and the hook that hands such an
  instance to `serialize()` in place of a handle.
- `Shirabe\Rpc\RustEntityHandle`, `Shirabe\Rpc\PhpEntityHandle` and `Shirabe\Rpc\PromiseHandle` (rpc) —
  the handle records (see "Values" in [docs/dev/php-rpc.md](./php-rpc.md)).
- `Shirabe\RpcRuntime` (rpc) — the PHP half of the protocol: the frame codec, the standing loop that
  serves requests, and `callRust`. `php/worker.php` only opens the socket, registers the
  autoloader for this directory and the stubs, and hands over to it.
- `Shirabe\EntryPoints` (rpc) and `Shirabe\ComposerEntryPoints` — the dispatch
  table of named entry points (see "Entry points" above).
- `Shirabe\RustStubRegistry` (rpc), `Shirabe\PhpEntityTable` (rpc) and `Shirabe\PromiseRegistry` —
  the worker's halves of the Rust entity table, the PHP entity table and the promise registry.
  `Shirabe\PromiseRegistry` maps the protocol's promise handles to react/promise promises, as the
  `Shirabe\PromiseBinding` (rpc) `Shirabe\RpcRuntime` is given.
- `Shirabe\RustStub` (rpc) — the marker interface every proxy stub implements;
  `Shirabe\UnsupportedClass` (rpc) — the error the guard classes raise; `Shirabe\PlatformRuntime`
  — the port of `Composer\Platform\Runtime` behind `__shirabe_platform`.
- `Composer\EventDispatcher\Event` — dual-mode: revived from a Rust entity handle (through
  `__shirabeBind`) it proxies like a generated stub, while a natively-constructed instance (real
  Composer code in the worker does `new PreCommandRunEvent(...)`, whose parent constructor lands
  here) is a faithful in-process port of the real base class and is sent as an entity of the
  PHP entity table.
- `Composer\Plugin\PreCommandRunEvent` — dual-mode in the same way as its parent: the event a
  built-in command dispatches on the Rust side arrives as a proxy, while the one
  `BaseCommand::initialize()` constructs here for a plugin command is the real class's port.

`php/guards/` holds the guard classes: one per Composer class whose entity lives on the Rust side
and that neither a stub nor a runtime class shadows. A guard keeps the FQCN, the hierarchy and the
constants of the real class, and raises an explicit error from its constructor and every method,
so code running here can never work on a second instance the Rust side never sees. They are
generated by the same tool as the stubs.

The three sets are written into two autoload directories at worker spawn (guards behind stubs) and
resolved with highest priority, so these FQCNs can never be shadowed by the real implementation;
`__shirabe_require` restores that priority after loading code that prepends its own autoloader.
Stubs are interned per Rust entity id so identity (`===`) holds, and
their destructors send `ReleaseHandle`. Reviving a stub for an existing entity bypasses its
constructor (`newInstanceWithoutConstructor` plus `__shirabeBind`), because the constructor
carries the real class's own signature and belongs to plugin code building a *new* entity.
`clone` on a stub calls `__shirabe_clone` on the entity and rebinds the copy to the Rust entity id
that answers, so the two stubs never share one entity.

## The Rust entity table

The Rust entity table holds the Rust-side entities. There is
no per-plugin bookkeeping: an entry lives as long as a stub for it is reachable in the worker,
which is also how long Composer keeps an object a plugin holds on to. An entity that holds a PHP
entity handle, directly or not, keeps a PHP object alive whose stub keeps the entity alive in turn;
the cycle spans both processes, so neither side collects it, and it lasts as long as the worker.

The table is part of `php_worker::context::PhpWorkerContext`, the Rust half of the worker session
(see "Sessions" in [docs/dev/php-rpc.md](./php-rpc.md)), together with the promise registry, the
adapters of the installers a plugin added, the console application handoff, the
`ErrorHandler::register()` calls and the `installed.php` waiting for the Composer PHP runtime.
Like the worker, the context is one per thread.

A kind of entity is a handle type (`Rc<dyn LockerInterface>`, `PackageInterfaceHandle`,
...) implementing `Entity`: the allocation that
is its identity, the PHP class it appears as in the worker, and optionally its clone and property semantics. An
entity is handed to the child only through `entity_value`, which registers it and builds the Rust
entity handle from the class `Entity::class` chose, and is read back as `EntityArg<H>`.

The table interns by identity (`Entity::identity`, a `shirabe_php_shim::RcIdentity` holding the
allocation), so the same shared instance is always sent with the same Rust entity id (`===` in the
child). The class is fixed when the entity is registered, as the child fixes the class of the stub
it builds for a Rust entity id.

### Forwarding classes

Every proxy stub, runtime class and guard that forwards members to the Rust side has a module in
`php_worker::rpc::forwarding`, generated from the classifier report by `generate-stubs` (see
[docs/dev/plugin-stub-generation.md](./plugin-stub-generation.md)) and laid out by the class's namespace (`Composer\Package\Locker` is
`forwarding::package::locker`). The module holds:

- `PhpClass`, a marker type standing for the class;

and the top-level `construct` and `call_static` route a `NewObject` and a `CallStaticMethod` from
the worker to the class's `ForwardedClass` impl.

What the Rust side answers is declared in the submodules of `php_worker::rpc::entities`, one
`php_entity!` per handle type (`php_statics!` for a guard forwarding static methods only), and
generated from the PHP declarations under `crates/shirabe/php-decls/` (see
[plugin-stub-generation.md](./plugin-stub-generation.md)): the `Entity` impl of the handle type,
and for each class the entities cross as, the dispatch of its methods, its `Bindings` and its
`ForwardedClass` impl. Each forwarded member is routed to the adapter `#[php_binding]` generates
next to the Rust trait or type of the PHP type declaring it, or to a hand-written function, or is
listed as `unimplemented` (the "not available over RPC yet" error) or `refused` (that error with a
reason). A forwarded member none of these covers, and a listed member no class forwards, are
compile errors. An argument is decoded with `FromRpcArg`; a value that is absent where PHP would
read null, such as an omitted argument or a missing property, decodes from `RpcValue::Null`.

To serve a new class: remove the `guard` treatment `forced.json` gives it, regenerate the
classifier report and the generated files, and declare it in an entity declaration, listing the
members the Rust side does not answer yet. A class with a constructor or static methods the
worker forwards and no declaration does not compile.

## Two-world console application

Built-in commands run on the Rust side, against the Rust-side `Application`. Commands whose
implementation lives in the worker — those a plugin's `CommandProvider` supplies, and `scripts`
entries naming a Symfony `Command` subclass — run under the worker-side
`Composer\Console\Application`. Each command always runs on the side that holds its
implementation, against that side's `HelperSet`, and a call to a command of the other side hands
the whole `run()` over as a command line that the other side parses again:

- Rust to PHP, the proxy of a worker-side command sends its input stringified, and the worker runs
  it through `__shirabe_run_console_application`.
- PHP to Rust, a `\Shirabe\RustCommandStub` forwards `(string) $input` to
  `__shirabe_run_rust_command`, which parses it with `StringInput`.

The handoff (`__shirabe_console_application_boot`) carries what the parsed command line cannot: the
`$composer`/`$io` proxies, the initial working directory and the
`disablePluginsByDefault`/`disableScriptsByDefault` flags. The verbosity, decoration and interaction
flags travel in the command line itself, and the worker, spawned after the Rust side has configured
its IO, inherits the environment and the standard streams, so both sides see the same terminal.

Whether a `scripts` entry names a `Command` subclass is decided in the worker, which first needs
the Composer PHP runtime loaded (the class extends Symfony's `Command`). The question is only asked
for a class the Rust-side `ClassLoader`s resolve to a file, so plain shell-command scripts never
load the runtime.
