# Plugin boundary class classification

## Purpose

Shirabe runs Composer plugins as real PHP code in a PHP worker process, connected to the Rust core
by a bidirectional RPC channel. For every class of composer/composer and of the packages it depends
on, something has to decide what the worker defines under that class name (a generated proxy stub,
a hand-written class, the real source, or a guard that raises an explicit error) and what the Rust
side has to answer for it.

The classifier (`scripts/plugin-class-classifier/`) makes that decision for every class. It reads
only the Composer sources and a few input files, and writes the outcome to `report.json`. The proxy
stubs, the guards, the list of classes that cross by value and the Rust tables of forwarded members
are all generated from that report (see [plugin-stub-generation.md](./plugin-stub-generation.md)).
Neither the classifier nor the generator reads the implementation, PHP or Rust, to decide how a
class is treated. Because the procedure is deterministic, a class that a later Composer release
adds or rewrites is classified without anyone re-deriving the design.

## Values and treatments

Each class gets a value and a treatment.

### Value

The value says where the instances of a class would live if Shirabe were fully compatible with
Composer. Whether the Rust side implements the class, and whether the class raises an explicit
error now, do not affect it.

| Value | Where an instance lives | Default treatment |
|---|---|---|
| `rust-handle` | on the Rust side; the worker holds a handle | `stub` |
| `rust-value` | copied to both sides | `by-value` |
| `worker` | in the worker | `real` |
| `refused` | nowhere | `guard` |

Only classes, abstract ones included, and enums have a value. Interfaces and traits have none.

The value does not say whether the class works with the Rust side. The Rust side may hold a
`worker` class through a PHP entity handle (`RemoteFilesystem`), or push static state into it
(`InstalledVersions`, `ErrorHandler`). The former depends on the handlers of the members involved
(see "What the classification does not decide"), the latter is described in "Shared state".

The packages Composer depends on are classified as a whole: symfony/console is two-world, and every
other package is `worker`. `refused` records a decision to give up compatibility for a class, and
only `overrides.json` can give it.

### Treatment

The treatment says what the worker defines under the class name.

| Treatment | What the worker defines |
|---|---|
| `stub` | a generated proxy stub |
| `dual` | the real class with forwarding prologues (see [dual-mode-classes.md](./dual-mode-classes.md)) |
| `runtime` | a hand-written class under `crates/shirabe/php/runtime/` |
| `by-value` | the real class, carried as an object record |
| `real` | the real class |
| `guard` | a generated guard |

A class starts with the default treatment of its value, `forced.json` overrides it, and the guard
propagation applies last. Interfaces and traits are always `real`. A two-world class is `real` or
`runtime`, and only some of its members run in the worker.

## The decision procedure

### Inputs

The classifier parses `composer/src/Composer` and the packages named in the `require` section of
composer/composer, the latter at package granularity. `Composer\PHPStan\*` is excluded, since it is
development tooling that never runs.

### Seed set

The classification starts where Composer hands objects to plugin code:

* every type declared under `Composer\Plugin\`,
* every subclass of `Composer\EventDispatcher\Event`,
* `Composer\EventDispatcher\EventSubscriberInterface`.

Every other class is reached from these. `Composer` enters through
`PluginInterface::activate(Composer, IOInterface)`, and `InstallerInterface` through
`InstallationManager::addInstaller()` once `InstallationManager` is reached.

### Reachability closure

For every type `T` in the set, the following are added until nothing changes:

* the class types in the native parameter and return types of the public and protected methods of
  `T`, inherited ones included,
* the element types in `@param`, `@return` and `@var` docblocks where the native type is `array`,
  `iterable`, `mixed`, `object` or absent (Composer's docblocks are checked by PHPStan, so they
  are reliable),
* the types of the public and protected properties of `T` (a plugin that extends
  `LibraryInstaller` sees `$this->downloadManager`),
* the `@throws` types,
* the parent classes and interfaces of `T`,
* when `T` is an interface or an abstract class, every concrete subtype, since any of them can be
  the instance behind it.

Private members and method bodies do not extend the closure: what matters is the declared API, not
the implementation. Two-world classes do not extend it either, because the worker runs their real
implementation as a whole, so the protected fields of a `Command` subclass never cross.

### Direction marking

The closure also tracks the direction in which instances flow. On a `provided` type, plugins call
the methods, so its parameter types become `consumed` and its return and `@throws` types become
`provided`. The reverse (parameters `provided`, returns `consumed`) models Composer calling a
plugin's implementation, so it applies only to `consumed` interfaces and abstract classes. A
concrete class becomes `consumed` when it appears as a parameter type, because a plugin can
construct one and pass it in, but its methods are still Composer's own, so it is always expanded
like a `provided` type. Without this restriction, almost every type would end up `both`.

### Values of reachable classes

The first matching rule gives the value:

1. A class listed in `two-world.json` is `worker`.
2. A subclass of `\Throwable` is `worker`. An exception is thrown and caught on the side that
   raises it, and crosses as a throwable record.
3. A constants-only class (no methods, no properties and no parent or interfaces, such as
   `ScriptEvents`) is `worker`.
4. A stateless pure class is `worker`. It has no instance property anywhere in its hierarchy,
   every public and protected instance method is pure (see `purity` under "Attributes"), and its
   method bodies construct no reachable class that has state. With no state to share, the real
   code gives the same answers on both sides. `VersionParser`, `Auditor`, `Platform\Runtime` and
   `NoopInstaller` fall here.
5. A value object is `rust-value`. It meets the conditions of rule 4 except that it has at least
   one instance property, and no property (inherited ones included) and no constructor parameter
   has a type that cannot be copied: a reachable type that is neither a candidate of rules 4 and 5
   nor a throwable, or a type from react/promise or symfony/console. The candidates of rules 4 and
   5 are computed together until nothing changes. This finds only strictly immutable values, such
   as `Link` and the security advisory classes, and not `Package` or `CompletePackage`, which have
   setters and a reference back to a `RepositoryInterface`.
6. Everything else is `rust-handle`.

Abstract classes follow the same rules, and those with state end up `rust-handle` (`BaseIO`,
`BasePackage`, `SolverOperation`, `Rule`, `ArchiveDownloader`, `VcsDownloader`, `VcsDriver`). The
reachable classes of the solver and the VCS drivers are `rust-handle` by rule 6. Since plugins can
touch instances of them, that is the right value under full compatibility. Which of them gets a
stub first is not something the classification decides.

### Values of unreachable classes

A class the closure does not reach is `worker`. No instance the Rust side owns reaches plugin code
through the API, so any instance of it was made in the worker. If its real code constructs a
`rust-handle` class whose stub constructor creates a Rust-side entity, the result is the entity the
Rust side would hold, not a second, unconnected instance. A class whose real code cannot run in the
worker because of what it uses is handled by the guard propagation.

### Overrides

`overrides.json` changes the value of a class for reasons the rules cannot see:

* `Composer\Autoload\ClassLoader` is `worker`, because the worker loads the real
  `vendor/composer/ClassLoader.php` before any other class.
* `Composer\Util\Http\Response` is `rust-value`. The value object rule rejects it because
  `collect()` assigns to `$this`, but nothing keeps a response, and `collect()` only frees the copy
  each side holds.
* The classes from other packages and PHP's built-in classes that cross by value are `rust-value`,
  since the rules never look at single classes outside Composer: the four constraint classes of
  composer/semver, `ClassMap`, `DateTime` and `DateTimeImmutable`.

For an overridden Composer class, the report keeps the value the rules would give as `ruleValue`.

### Default treatment, forced treatments and the guard propagation

A class gets the default treatment of its value, unless `forced.json` gives it one (see
"forced.json"). Then the guard propagation runs until nothing changes. A class becomes `guard` when
its value is `worker`, its treatment is the default `real`, it is neither in `forced.json` nor
two-world, and its code does one of the following:

* `new X`, where `X` is a guard,
* refers statically to a class that this rule made a guard.

The real code of such a class would only get halfway before failing, so it is better to fail at the
start. The report records the reference that guarded each class.

### Forwarded members

For every class whose treatment is `stub`, `dual` or `runtime` and whose value is `rust-handle`,
the classifier lists the members that its definition in the worker forwards to the Rust side. A
dual class forwards its own public, non-static, non-abstract methods, those of the traits it uses
included, `__toString` but no other magic method, and no constructor; its parent must be dual. For
the other treatments:

* Instance methods. A class whose parent forwards nothing forwards the methods of its interfaces
  and its own public methods, including `__toString` but no other magic method. Any other class
  forwards those of them that its parent does not. An abstract class lists the methods it declares,
  although only its concrete subclasses are instantiated.
* The constructor, for a concrete stub whose `new` creates the object on the Rust side. A stub whose
  parent forwards nothing forwards its constructor, and so does a stub that declares a public
  constructor itself; any other stub inherits the constructor of its parent. A runtime class
  creates its own instance and forwards no constructor.
* The public static methods of a stub that cannot run as copies of the real code in the worker:
  those that read or write a static property, or name a guarded class, either directly or through
  the non-public static methods they call.

A guard forwards the static methods that `forced.json` lists under `statics`.

Whether the Rust side answers a forwarded member is not an input of the classifier. The entity
declarations on the Rust side list the members it does not answer as `unimplemented` or
`refused`.

## Input files

The input files are JSON objects under `scripts/plugin-class-classifier/inputs/`, keyed by
namespace prefix or class name. An entry that needs a justification has it in a `reason` field. An
entry must not repeat what the rules already give.

### two-world.json

The classes for which each side runs its own implementation: `Composer\Console\*`,
`Composer\Command\*`, symfony/console, `Composer\Util\Loop` and `Composer\Util\SyncHelper`. This
cannot be inferred from the sources.

### static-state.json

The disposition of every static property that a class writes from its method bodies. See "Shared
state".

### overrides.json

The values the rules cannot see. See "Overrides".

### forced.json

Every place where the worker or the Rust side departs from what the value calls for. An entry may
have the following fields:

* `treatment` overrides the treatment.
    * `guard`: a `rust-handle` or `rust-value` class that has no stub or codec. It takes no reason.
    * `dual`: a `rust-handle` class whose real code runs in the worker for the instances plugin
      code constructs, and whose proxies stand for the entities of the Rust side.
    * `real`: a class whose value is not `worker` but whose real code runs in the worker, or a
      `worker` class kept out of the guard propagation. A reason is required.
    * `runtime`: a class with a hand-written definition under `php/runtime/`, because no generated
      one can do the job (`Event` and `PreCommandRunEvent`, which are dual-mode) or because the
      upstream code cannot run in the worker (`Application`, `Loop`). A reason is required.
* `statics` lists the static methods of a guard that are forwarded to the Rust side instead of
  failing, each with the reason it is safe.
* `properties` classifies every property that the upstream class of a runtime class declares:
  `handoff` (copied into the instance in the worker), `rust-local` (state on the Rust side that the
  worker never needs) or `static-config` (static data for rendering).
* `staticProperties` marks as `unsynced` the shared static properties that nothing keeps in sync.

### forced.json has to become empty

An entry in `forced.json` means either that the implementation is incomplete or that the value of
the class is not settled. Nothing else records either. A class whose value is not settled keeps
the value the rules give, and its entry records its current treatment.

Changing the classifier never changes what the worker does, that is, the treatment of a class and
whether each member is forwarded or fails. When a change to a rule or a value would change a
treatment, a `forced.json` entry cancels the difference. Changing what plugins can do is a separate
change that adds or removes `forced.json` entries.

## Shared state

Besides instances, the two processes share some state, which ideally is kept in sync in both
directions.

### Static properties

The disposition of a static property that a class writes says whether its state is shared:

* `memo-cache`: memoization only, and each side computes its own copy (`Git::$version`,
  `ProcessExecutor::$executables`, `Platform::$isDocker`).
* `seed-once`: copied from the Rust side once when the worker starts.
* `needs-sync`: shared state (`ProcessExecutor::$timeout`, `InstalledVersions::$installed`,
  `ErrorHandler::$io`, `Composer::$runningCommand` and `$runningOperation`,
  `FileDownloader::$downloadMetadata` and `$responseHeaders`).

How a `needs-sync` property is kept in sync depends on the treatment of its class:

* `stub`: the stub forwards the static methods that read and write the property, so the worker
  holds no copy (`ProcessExecutor::$timeout`). PHP cannot intercept access to a public static
  property, so a public one cannot be kept in sync this way.
* `real`, `runtime` or `dual`: the worker holds the state or a copy of it, and the Rust side pushes
  it there: `InstalledVersions::$installed` after each dump of the installed packages,
  `ErrorHandler::$io` through `register()`, and `Composer::$runningCommand` and `$runningOperation`
  whenever they are set. Nothing checks that the push happens at the right moments.
* `guard`: nothing keeps it in sync. The guard copies the public static properties from the real
  source, so a plugin reads their initial values.

A property that nothing keeps in sync must be marked `unsynced` in `forced.json`. These are
`FileDownloader::$downloadMetadata` and `$responseHeaders`, which a plugin reads as empty arrays.

### Process environment

* From the Rust side to the worker, the writes made on the Rust side are replayed before the
  outermost RPC call. A write made by Rust code that PHP called is not replayed before a nested
  call back into PHP.
* From the worker to the Rust side, nothing is synced (see
  [env-vars-porting.md](./env-vars-porting.md)). A `putenv()` or a write to `$_SERVER` by a plugin,
  and `Platform::putEnv()` in the real code running in the worker, do not reach the child processes
  that the Rust side starts.

## Rust obligations

* For `stub`, `dual` and `runtime`: an answer for every forwarded member, through the entity
  declaration of the class, which routes each member to the Rust side or lists it as
  `unimplemented` or `refused`.
* For `by-value`: an encode function and a decode function.
* For a static property pushed into the worker: the function that pushes it.
* For `real`: nothing, as a rule. When the Rust side holds a `worker` class through a PHP entity
  handle (`RemoteFilesystem`), it calls the public PHP methods of the class, and nothing is
  generated for them.

## Backlog

The `backlog` of the report lists the gaps between the current treatments and full compatibility.
The classifier prints the count of each kind as a warning without failing.

The backlog judges references more strictly than the guard propagation: any static reference to a
guarded class counts as one the worker cannot follow, since a guard also fails its static methods,
except those it forwards. The backlog lists:

1. The guarded `rust-handle` and `rust-value` classes, each of which needs a stub or a codec, with
   `reachable`, `direction` and `plugin-constructible` to help set priorities.
2. For each member of a `real` class, the `new`, the static references and the `extends` of guarded
   classes that the upstream code cannot follow in the worker. Two-world classes are included only
   when reachable, which means `BaseCommand`.
3. The `worker` classes that the guard propagation guarded, with the references that did it.
4. The concrete `rust-handle` classes whose treatment is `real`. An instance the Rust side owns
   cannot cross.
5. The `unsynced` static properties.

The forwarded members that the Rust side does not answer are listed in the entity declarations on
the Rust side, not in the backlog.

## What the classification does not decide

Much of what happens at the boundary is not a property of a class, and the classification does not
record it. It is up to the handlers of the members involved:

* The method and the argument or return position. `Locker::getJsonFile()` alone raises an error,
  `AutoloadGenerator::createLoader()` alone builds its result in the worker, and an object passed to
  `InstallationManager::addInstaller()` becomes a reverse adapter.
* The concrete type on the Rust side. A handle becomes an instance of the class the Rust side writes
  into it (`Shirabe\RustProcessStub`, `Shirabe\RustPluginStub`), and a stubbed class the Rust side
  does not bind (`ArrayRepository`) never crosses.
* Where an instance came from. An `Event` or `PreCommandRunEvent` that the Rust side hands over
  forwards to the Rust side, while one constructed in the worker runs natively. The stub subclasses
  of `Event`, such as `Script\Event`, are not dual-mode.
* The class of an instance at run time. A plugin's subclass of a stub fails with the error that it
  cannot be constructed, and a subclass of `Link` fails in the decoder on the Rust side, because the
  codec accepts only the exact class.
* How promises, callables, resources and exceptions cross (see [php-rpc.md](./php-rpc.md) and
  [plugin-async.md](./plugin-async.md)).

The worker's own classes under `php/runtime/Shirabe/` (`RustPluginStub`, `RustProcessStub` and
others) stand for Rust-side objects that no Composer class describes. They are outside the
classification, and the stub generator reads what they forward from their PHP source.

### Notes on single classes

**ProcessExecutor and HttpDownloader.** No getter of `Composer` returns a `ProcessExecutor`, but
`Composer::getLoop()` makes both reachable through `Loop::getProcessExecutor()` and
`Loop::getHttpDownloader()`. Both are stubs, and an instance a plugin creates with `new` creates its
own entity on the Rust side. This keeps `ProcessExecutor::$timeout`, which Composer sets from
`process-timeout` and `RunScriptCommand` changes during a run, a single value for both sides, and
lets the classes that take an executor as a constructor argument keep doing so. Child processes are
spawned by the Rust process either way, which is also right for standard I/O, since the worker
inherits the standard streams of the Rust process. `executeAsync()` resolves its promise with a
`Symfony\Component\Process\Process`, whose state is the `proc_open()` resource of the process that
called `start()`. A process spawned on the Rust side has no such object, so the promise resolves
with a `Shirabe\RustProcessStub`, a subclass limited to the methods that inspect a terminated
process. `HttpDownloader::get()` and `copy()` return a `Response` carried by value, and the
asynchronous methods register each request as a job and return a pending promise. `Loop` is
two-world: the worker runs a port of the class on top of the two stubs, and `Composer::getLoop()`
returns it (see [plugin-async.md](./plugin-async.md)).

**AutoloadGenerator.** `Composer::getAutoloadGenerator()` returns the generator that Composer's own
dumps use, so a setter a plugin calls affects the next dump on the Rust side. `buildPackageMap()`
returns package handles, `parseAutoloads()` plain arrays, and `dump()` a `ClassMap` carried by
value. `createLoader()` returns a real `ClassLoader` built in the worker, filled with the state of
the loader on the Rust side and left unregistered as upstream does. The class is dual, so a
generator a plugin constructs is a real one running in the worker. `setPlatformRequirementFilter()`
is refused: the filters the factory creates are guarded, and a filter implemented by a plugin has
no reverse adapter.

**Locker.** `Composer::getLocker()` returns the locker through which the running command reads and
writes the lock file. The lock data a plugin reads is the cache on the Rust side, and an in-memory
`setLockData(..., false)` affects the next read on the Rust side. `getLockedRepository()` returns a
`LockArrayRepository` stub over a new repository on the Rust side, as upstream builds a new one on
each call. `getJsonFile()` and `updateHash()` are refused, since a `JsonFile` the Rust side owns
cannot cross. The class is dual: a `Locker` a plugin constructs, as `Factory::createComposer()`
does, is a real one running in the worker over a `JsonFile` of its own.

**Response.** Where Composer answers a curl request with the `CurlResponse` subclass, Shirabe turns
the answer into a plain `Response` before it leaves `HttpDownloader`.

**Package and CompletePackage.** All package classes are `rust-handle`. They are mutable, with more
than 60 setters, and Composer changes packages while it works on them (`DownloadManager::download`,
`GitDownloader::doUpdate`, `PoolBuilder`, `LockTransaction`), so carrying them by value would also
require writing changes back and invalidating copies.

**Bootstrap classes.** The worker loads the project's real
`vendor/composer/ClassLoader.php`, `installed.php` and `InstalledVersions` to autoload plugin code
before any stub can load. `ClassLoader` is therefore `worker` by override, and `InstalledVersions`
is `worker` by the rules. Plugin classes are autoloaded from the Rust side: the loaders that
`PluginManager::registerPackage()` builds live in the Rust process, and the autoloader in the
worker asks them for a file through a runtime service. `ClassLoader::register()` keeps an autoload
stack on the Rust side that mirrors PHP's, so the loader `EventDispatcher` builds for scripts is
placed after the plugin loaders, as in Composer.

**ConsoleIO.** It returns real symfony/console objects (`getTable()`, `getProgressBar()`), and its
constructor takes an `InputInterface`, an `OutputInterface` and a `HelperSet`, none of which can be
carried by value. There is no design for carrying them, so those members and the constructor are
unimplemented.

### Undecided values

For these classes, the report keeps the value the rules give and `forced.json` records the current
treatment.

* Base classes that plugins extend while the Rust side also holds instances (`FileDownloader`,
  `ArchiveDownloader`, `LibraryInstaller`, `BaseIO`, `Package` and others). Their value is
  `rust-handle`. Full compatibility might require making them `dual`, so that an instance from the
  Rust side forwards and one constructed in the worker runs the real code. Their current treatments
  differ, and each fails on one side:
    * `real` (`FileDownloader`, `LibraryInstaller`, `ArchiveDownloader`, by `forced.json`): an
      instance the Rust side owns cannot cross.
    * `stub` (`BaseIO`, `Package`, by default): a plugin's subclass cannot be constructed.
* The classes that assemble and run Composer (`Installer`, `Factory`, the solver). Their value is
  `worker`, and `rust-handle` for the reachable classes of the solver. Their real code runs in the
  worker, so a plugin that builds a Composer instance with `Factory` gets one of its own, as in
  Composer. The reachable solver classes are `real` by `forced.json`.
* The `runtime` classes: whether full compatibility still needs a hand-written definition is open
  while their `forced.json` entries remain.

## Attributes

The report also records, for every class:

* `direction`: `provided`, `consumed` or `both`, that is, whether instances flow from the Rust side
  to PHP (return values, event getters, callback arguments), from PHP to the Rust side (parameters
  of methods on shared objects, contracts that plugins implement), or both.
* `plugin-constructible`: a non-abstract class with a public constructor.
* `mutable-static`: the disposition of each static property the class writes.
* `throwable`: a subclass of `\Throwable`. Such a class always needs a real definition in the
  worker, so that `catch` and `instanceof` work.
* `public-static-properties`: PHP has no `__getStatic`, so a stub cannot intercept access to them.
* `purity` of each method. A method mutates its object if it assigns to `$this->…` (including
  compound assignment, `unset` and increment), passes an expression rooted at `$this` to a
  by-reference parameter (the signatures of PHP's built-in functions come from
  jetbrains/phpstorm-stubs), or calls, directly or not, a method that mutates the same object. A
  call that cannot be resolved statically is taken to mutate.
* `byRefParams` and `callableParams` of each method: the positions of by-reference parameters and
  of callable parameters, which the RPC protocol has to handle.
* `hardRefs` of each member: the `new X`, the static calls `X::m()` and the static property writes
  `X::$p` in its body, and the `extends` of the class.

## The classifier tool

### Layout

The classifier is written in PHP, and uses nikic/PHP-Parser to parse the sources and
jetbrains/phpstorm-stubs for the signatures of PHP's built-in functions. The input files and
`report.json` are committed.

### Running

    scripts/plugin-class-classifier/classify
    scripts/plugin-class-classifier/classify --check

The first command writes `report.json`, prints a summary and the counts of the backlog, and fails
on a violation, such as an input error, a static property missing from `static-state.json` or a
reachable type that resolves to nothing known. The report is written even then, so that the
violation can be reviewed. `--check` fails unless the committed report equals the one the inputs
give.

When Composer is upgraded, regenerate the report and review its diff. For each class whose value
changed, either accept the new value, and with it the new treatment, which changes what plugins can
do, or add a `forced.json` entry that keeps the treatment.

### Report

For each class, the report records its kind, whether it is abstract and reachable, its direction,
its value (with `ruleValue` for an overridden class), its treatment and where the treatment came
from (the default, `forced.json` or the guard propagation), the reasons, the hard references, the
attributes, the methods, the forwarded members and the static properties. It also records the
counts per value and treatment, the packages and the types from other packages that the closure
reached, the reachable built-in classes, the backlog and the violations.

### Querying a single class

    scripts/plugin-class-classifier/query <target>...

shows how a class is treated, according to `report.json`. A target is a PHP source file, a Rust
source file, or a class name, either fully qualified or short, matched case-insensitively.

### Analysis limits

The analysis errs on the safe side:

* Dynamic calls (`$this->$m()`, and `call_user_func()` and similar functions with arguments rooted
  at `$this`) are taken to mutate.
* A call to a method that the class hierarchy does not declare, such as an interface-only method,
  is taken to mutate even when every concrete implementation only reads. A call to a declared
  abstract method is taken to be pure.
* The purity of `parent::m()` is resolved against the hierarchy of the calling class rather than
  the parent that declares it.
* Of the packages Composer depends on, only composer/pcre has its by-reference parameters recorded.
* Types in docblocks are extracted by splitting into tokens rather than by fully parsing them.
  Constants, `@template` names and PHPStan type aliases are filtered out.
* The forwarded instance methods are computed only from the interfaces the classifier parses, which
  excludes interfaces from other packages. The stub generator reads every interface and checks that
  the two agree.
