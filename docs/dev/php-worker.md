# PHP worker runtime

The RPC protocol ([php-rpc.md](./php-rpc.md)) carries calls, values and handles between the Rust
process and the PHP worker without knowing any class or function by name. This document describes
what Shirabe builds on top of it. Which Composer class is treated in which way is decided as
described in [plugin-class-classification.md](./plugin-class-classification.md).

Everything Shirabe itself defines in the worker is internal: the classes and interfaces in the
`Shirabe\` namespace, and the members whose names start with `__shirabe` or `__entityId`. Plugin
code can see them but must not use them, and they may change in any release.

## Entry points

The entry points are the functions the worker answers for the Rust side, named
`__shirabe_<snake_case>`.

The entry points that report on the PHP runtime answer everything one consumer needs in one round
trip, since a round trip per constant or extension is slow. The Rust side sends the names to report
on with the query, so the lists exist only on the Rust side, and caches the answer.

Running the PHP code of Composer, a plugin or a script in the worker needs Composer's PHP runtime
and an autoloader that asks the Rust side's class loaders for class files. The Rust side loads both
once per worker, before the first such call.

The entry points that exist only for tests are placed at the end of the dispatch table, each
commented `For testing:`.

### Records

A structured payload, such as the answer of a query on the PHP runtime, is a PHP array whose keys
are the field names of a Rust struct declared with `shirabe_php_rpc::rpc_value_record!`. The PHP
code reading or writing it uses the same snake_case names.

### Runtime services

The runtime services are the functions the Rust side answers for the worker, also named
`__shirabe_<snake_case>`. They find a class file through the Rust side's class loaders, run a
built-in command for the worker (see
[Two-world console application](#two-world-console-application)), and settle, cancel or abort the
jobs behind promises (see [plugin-async.md](./plugin-async.md)).

## By-value objects

The following immutable objects are sent by value rather than as handles:

* `Composer\Package\Link`, with the `composer/semver` constraint it holds, since a `Link` can be
  built without a pretty constraint, which no constructor call reproduces. A constraint is sent as
  the real `Composer\Semver\Constraint\*` objects, never as a constraint string, so that the pretty
  string and the conjunctive flag survive.
* The `\DateTimeInterface` release date of a package, converted to UTC because the Rust side has
  no timezone database.
* `Composer\Util\Http\Response`, as `HttpDownloader` answers with it, and
  `Composer\ClassMapGenerator\ClassMap`, as `AutoloadGenerator::dump()` returns it. The Rust side
  keeps neither after answering, so the worker owns the rebuilt object.
* `Composer\Policy\PolicyConfig` with the list configurations and ignore rules it holds, and the
  `Composer\FilterList\FilterListEntry` and `Composer\FilterList\Source\UrlSource` values of the
  filter lists, which hold nothing but configuration and data.

These are the classes classified as by-value (see
[plugin-class-classification.md](./plugin-class-classification.md)), and the worker revives no
other class from a payload.

## Proxy stubs, runtime classes and guards

The worker loads four sets of classes that take precedence over the real Composer classes:

* proxy stubs, which forward to an object on the Rust side;
* dual classes, the real classes with a prologue in each public method, whose instances are real
  when plugin code constructs them and forward to an object on the Rust side when they stand for
  one (see [dual-mode-classes.md](./dual-mode-classes.md));
* guards, for a Composer class whose objects live on the Rust side and which no proxy stub or
  runtime class covers. A guard keeps the name, the class hierarchy and the constants of the real
  class, and raises an error from its constructor and every method, so that PHP code never works
  on an object the Rust side does not know about;
* runtime classes, written by hand.

Proxy stubs, dual classes and guards are generated (see [plugin-stub-generation.md](./plugin-stub-generation.md))
and must not be edited by hand.

These classes are autoloaded before any other autoloader, so that the real implementation never
shadows them. Loading a file into the worker that prepends its own autoloader, as a Composer
`vendor/autoload.php` does, restores that order afterwards.

A proxy stub is created once per Rust entity id, so `===` holds. A stub for an existing object is
created without calling its constructor, because the constructor has the real class's signature
and is called by plugin code to create a new object. Cloning a stub clones the object on the Rust
side and binds the copy to the new Rust entity id, so the two stubs never share an object.

The runtime classes whose behavior is not evident from the real class are:

* `Composer\Console\Application`, an implementation of its own rather than the real class (see
  [Two-world console application](#two-world-console-application)).
* `Shirabe\RustPluginStub` and `Shirabe\RustCapablePluginStub`, which stand for a plugin
  implemented on the Rust side when it is passed to PHP code, as `PluginManager` does when it passes
  a plugin to a capability constructor. There are two because `$plugin instanceof Capable` decides
  whether Composer asks a plugin for capabilities.
* `Composer\Util\Loop`, a port of the real class running in the worker over the proxy stubs of
  `HttpDownloader` and `ProcessExecutor`. `Composer::getLoop()` returns one per `Composer` object,
  and its `abortJobs()` is forwarded to the Rust side's `Loop`.
* `Shirabe\RustProcessStub`, the `Symfony\Component\Process\Process` that an `executeAsync()`
  promise resolves with. The process was run by the Rust side, so it answers from what the Rust
  side reports about it rather than from a `proc_open()` resource.
* `Composer\EventDispatcher\Event` and `Composer\Plugin\PreCommandRunEvent`, which work in two
  modes. An event created on the Rust side, such as the one a built-in command dispatches, arrives
  as a proxy. An event created in the worker, such as the `PreCommandRunEvent` that
  `BaseCommand::initialize()` creates for a plugin command, is a port of the real class and is sent
  to the Rust side as a PHP entity.

## The Rust entity table

An entry of the Rust entity table lives as long as a proxy stub for it is reachable in the worker,
which is as long as Composer would keep an object that a plugin holds on to. A Rust object that
holds a PHP entity handle, directly or indirectly, keeps a PHP object alive, which can keep the
stub, and so the Rust object, alive in turn. Such a cycle spans both processes, so neither side
collects it, and it lasts as long as the worker.

A kind of entity is a handle type implementing `Entity`. It is sent to the worker through
`entity_value` and read back as `EntityArg<H>`. The table identifies an entity by the address of
its shared allocation, so the same object always gets the same Rust entity id. The PHP class an
entity appears as is fixed when it is first sent.

### Forwarding classes

What the Rust side answers for a class is declared with `php_entity!` per handle type, or with
`php_statics!` for a guard that forwards only static methods, and is generated from the PHP
declarations under `crates/shirabe/php-decls/` (see
[plugin-stub-generation.md](./plugin-stub-generation.md)). Each forwarded member is answered by the
adapter that `#[php_binding]` generates, by a function written by hand, or with an error, listed as
`unimplemented` (not yet answered) or `refused` (with a reason). A value that PHP would read as null
because it is absent, such as an omitted argument or a missing property, is decoded from null.

To make the Rust side answer a class that is currently a guard, remove its `guard` treatment from
`scripts/plugin-class-classifier/inputs/forced.json`, regenerate the classification and the
generated files, and declare the class, listing the members the Rust side does not answer yet.

## Two-world console application

Built-in commands run on the Rust side. Commands implemented in PHP, namely those a plugin's
`CommandProvider` supplies and `scripts` entries that name a Symfony `Command` subclass, run in the
worker under its own `Composer\Console\Application`. A command always runs on the side that has its
implementation, with that side's `HelperSet`. Running a command of the other side passes the whole
`run()` over as a command line, which the other side parses again.

When the worker's application is created, the Rust side passes it what the command line cannot
carry: the shared `$composer` and `$io` proxies, the initial working directory, and whether plugins
and scripts are disabled by default. The verbosity, decoration and interaction options travel in
the command line. The worker is spawned after the Rust side has configured its IO and inherits the
environment and the standard streams, so both sides see the same terminal. The worker's application
does not catch exceptions; they propagate to the Rust side.

Whether a `scripts` entry names a `Command` subclass is decided in the worker, which first loads
Composer's PHP runtime, since the class extends Symfony's `Command`. The worker is asked only when
the Rust side's class loaders resolve the class to a file, so a script that is a shell command
never loads the runtime.
