# Async at the plugin boundary

Plugin code can reach Composer's three asynchronous classes, `Composer\Util\HttpDownloader`,
`Composer\Util\ProcessExecutor` and `Composer\Util\Loop`, and the first two hand out
`React\Promise\PromiseInterface`. The RPC channel ([php-rpc.md](./php-rpc.md)) is synchronous
request/response, so a pending promise has no obvious representation on it. This document describes
how Shirabe carries these classes across the boundary, and why.

## How Composer's async actually works

Composer has no event loop. Nothing runs on the PHP side between the call that starts a job and the
call that waits for it, and a promise settles, running its `then` callbacks, only inside the waiting
call. `Loop::wait()` is a `while (true)` over `HttpDownloader::countActiveJobs()` and
`ProcessExecutor::countActiveJobs()`, and these two methods are the scheduler: each starts as many
queued jobs as the job budget allows, advances the transport, resolves whatever has finished, and
reports how many jobs remain. This is what Composer calls a tick.

* An `HttpDownloader` tick is `curl_multi_exec()`, then `curl_multi_select()`, which blocks until a
  socket moves or 5 seconds elapse, then a drain of `curl_multi_info_read()`. The 5-second cap lets
  `Loop::wait()` get back to the process jobs and to the progress bar.
* A `ProcessExecutor` tick polls `isRunning()` on every started process and does not block.
  `ProcessExecutor::wait()` sleeps 1 millisecond between ticks; `Loop::wait()` does not, so with
  only process jobs left it is a hot loop.

A job starts inside `add()` / `executeAsync()` when the job budget has room, and inside a later
`countActiveJobs()` otherwise. Starting an HTTP job only registers a curl handle; the transfer
advances only inside ticks. A request curl does not take (a `file://` URL, `allow_self_signed`, PHP
without the curl extension) is downloaded synchronously while `add()` builds the promise, so that
promise has already settled and never counts against the budget. Starting a process job is
`proc_open()`: the child runs from then on regardless of ticks, and a tick only notices that it has
exited. If starting it throws, the promise `executeAsync()` returns is already rejected.

React settles synchronously, so everything a plugin observes happens inside a `countActiveJobs()`
call, or inside the starting call for the two cases that settle on the spot. A promise is pending
only between `add()` and the next wait.

Also, `Loop::wait($promises)` does not wait for `$promises`. It waits until both services have no
active jobs, and uses `all($promises)` only to pick up a rejection. A promise a plugin got from
`add()` and dropped therefore settles the next time anyone waits.

So Shirabe needs no pending promise sent across the boundary, no event loop in the worker, and no way
for Rust to wake the worker. It only needs to run ticks on the Rust side.

## Decision

Rust owns the jobs, PHP owns the promise objects, and only promise ids cross the boundary.

All promise machinery (`then` chains, `React\Promise\all()`, rejection propagation, cancellation)
runs in the worker on the real react/promise from the Composer runtime bundle. A promise object is
never an entity and never crosses. What crosses is a promise handle, an integer naming an entry that
both sides keep in a promise registry. The worker-side entry for a Rust-owned promise is a
`React\Promise\Deferred`, which plays the role of the `$job['resolve']` / `$job['reject']` pair
Composer keeps in its job table: the worker hands the plugin its `promise()` and settles it when Rust
reports that the job has finished.

1. A Rust-owned promise is backed by a job, a Rust future registered under the promise id. A stub
   method answering with `PromiseInterface` builds the future, registers it without polling it, and
   answers with the promise handle. The future must not borrow the entity; everything it needs is
   moved or cloned into it.
    * An `HttpDownloader` request the native downloader does not take (a local file, or anything
      handed to the real `RemoteFilesystem` in the worker) is not a job. It runs inside `add()` /
      `addCopy()`, and the call answers with an already settled promise, as in Composer.
    * A process job is polled once before it is registered. This poll acquires the job budget and
      starts the child, as `executeAsync()` calls `proc_open()` on the spot; without room in the
      budget it stops waiting, which corresponds to Composer's `STATUS_QUEUED`. The poll never
      settles the promise: a failed start registers no job and answers with an already rejected
      promise, and a child that already exited is registered with its result and settled on the
      next tick.
    * Each job records whether it has started, the counterpart of `STATUS_STARTED`, for the
      canceller. A process job has started once it acquires the budget. An HTTP job counts as started
      if the budget has room when it is registered, because Composer starts it inside `add()`.
2. A job finishes, and its promise settles, only inside a tick, because only a tick polls the
   registered futures. This is Composer's rule.
3. A tick blocks until a job settles or a time cap elapses. It polls the jobs counted against its
   entity, waits for a waker or the cap if none settled, polls once more, and returns the remaining
   count. The cap is Composer's: 5 seconds for `HttpDownloader`, 1 millisecond for
   `ProcessExecutor`. An entity with no jobs answers `0` immediately.
4. The tick settles finished promises in the worker before it returns, by calling
   `__shirabe_resolve_promise` / `__shirabe_reject_promise`. The plugin's callbacks run synchronously
   there, where Composer runs them.
5. Futures that Rust code itself awaits are recorded but not ticked. A future the Rust-side
   `InstallationManager` or `ComposerRepository` gets from `add()` is awaited by its caller, but
   `add()` also registers an entry that can cancel it, removed when the future settles, so that
   `abortJobs()` reaches it. `executeAsync()` registers an entry the same way, without the means to
   cancel. The Rust-side `Loop::wait()` counts these entries with the plugin's jobs to drive the
   progress bar, as Composer's `countActiveJobs()` counts both.
    * A tick neither polls nor counts these entries. Whenever plugin code runs, every future Rust is
      awaiting is suspended below it on the call stack and cannot advance until the plugin returns,
      so counting them would make every `wait()` a plugin calls spin forever.
6. The reverse direction is symmetric. A promise a plugin hands to Rust, such as the return value of
   a custom `InstallerInterface::install()`, is registered by the worker as a PHP-owned promise, and
   the worker pushes `__shirabe_resolve_promise` / `__shirabe_reject_promise` to Rust when it
   settles. No Composer job stands behind it. Rust awaits it by ticking the whole registry until the
   id is recorded as settled, because settling a Rust-owned promise is what lets PHP code run.

### Why not the alternatives

* Promises as entities. Proxying `PromiseInterface` makes every `then()` a round trip and puts the
  chain state on the wrong side. A chain such as `$d->add($url)->then(...)` yields a derived promise
  Rust knows nothing about, so Rust would still have to drive the job, not the promise. Composer
  never asks whether a promise has settled either, only whether jobs are active.
* Settling outside ticks. The worker would receive the call, but advancing jobs between waits needs
  an executor independent of the wait points, and the Composer object graph is
  `Rc<RefCell<_>>`, hence not `Send`, so it cannot be spawned. A `then` running while the plugin
  sleeps after `add()` would also differ from Composer.
* Settling before the starting call returns. `countActiveJobs()` could then only answer `0`,
  `abortJobs()` would have nothing to cancel, the progress bar nothing to advance, and ten downloads
  a plugin starts would run one after another.

## RPC protocol

The additions to [php-rpc.md](./php-rpc.md) add no frame tag and no message direction.

### A third handle kind

A promise travels as a record of its own reserved class, alongside `RustEntityHandle` and
`PhpEntityHandle`:

```
Shirabe\Rpc\PromiseHandle {id: <int>}
```

The parity of the id encodes the owner, as for correlation ids: Rust allocates odd ids, the worker
even ones. An even id names a PHP-owned promise, or an already settled promise the worker built and
holds until its id comes back. The worker interns a `Deferred` per odd id, so one id always maps to
the same promise object, and keeps it until it settles even if the plugin drops the promise, as
Composer's job table keeps `resolve`. When the worker sends a `PromiseInterface` to Rust, it assigns
an even id and attaches a callback that reports the settlement.

### Worker functions (Rust → PHP)

* `__shirabe_resolve_promise(id, value)` / `__shirabe_reject_promise(id, exception)` settle the
  `Deferred` of a Rust-owned promise and run the plugin's callbacks. `exception` is the throwable
  record a `Throw` frame carries.
* `__shirabe_resolved_promise(value)` / `__shirabe_rejected_promise(exception)` build an already
  settled promise and answer with its handle, which the Rust method returns as its own answer. They
  are for a method that has its result before building a future.

### Runtime services (PHP → Rust, `CallFunction`)

The worker calls these whatever call is in flight:

* `__shirabe_resolve_promise(id, value)` / `__shirabe_reject_promise(id, exception)` report that a
  PHP-owned promise settled.
* `__shirabe_cancel_promise(id)` is called by the canceller of a Rust-owned promise. It drops the job's
  future and everything the future owns; for a process job, dropping the `Process` stops the child.
  For a started job it returns the exception the canceller throws, as a throwable record, and
  otherwise `null`, matching Composer's canceller, which throws only for `STATUS_STARTED`.
* `__shirabe_abort_jobs()` forwards `Loop::abortJobs()` so that the entries of rule 5 are cancelled
  too.

### Reentrancy is the load-bearing constraint

Under rule 4 a tick calls into PHP in the middle of its work, and the callback running there may call
back into Rust: starting another job with `add()` is the ordinary case, and a callback calling
`SyncHelper::await()` runs a tick inside a tick, a nesting Composer explicitly allows (see the
`$currentPromises` comment in `Loop`). The registry is written for this.

* The registry is a per-thread cell of its own, not part of the `HttpDownloader` or `ProcessExecutor`
  being called, and each job records which entity's `countActiveJobs()` counts it. A nested `add()`
  during a tick would otherwise hit a double borrow.
* A tick never holds a collection of futures on its stack. It takes one future out of the registry,
  releases the borrow, polls it, and then either puts it back or removes it and settles the promise.
  Nothing is held while settling, so a nested tick can advance every other job. If the outer tick held
  the futures, the two ticks would each wait for the other to return.
* Cancelling a job removes its future from the registry, which is possible whenever a tick is not
  polling it.

## Per-class decisions

Treatments are those of [plugin-class-classification.md](./plugin-class-classification.md).

* `Composer\Util\HttpDownloader` (`stub`): `add()` / `addCopy()` register a job and answer with a
  pending promise; `wait()` / `countActiveJobs()` tick.
* `Composer\Util\ProcessExecutor` (`stub`): `executeAsync()` starts the child on the spot when the job
  budget has room and registers a job that resolves with a `Shirabe\RustProcessStub`; `wait()` /
  `countActiveJobs()` tick.
* `Symfony\Component\Process\Process` (`real`): a plugin running `new Process([...])->run()` works
  unchanged.
* `Composer\Downloader\DownloadManager` (`stub`): `download()`, `prepare()`, `install()`, `update()`,
  `remove()` and `cleanup()` register their future as a job counted against the `HttpDownloader` the
  `Composer` instance holds.
* `Composer\Util\Filesystem` (`stub`): `removeDirectoryAsync()` registers a job counted against the
  entity's `ProcessExecutor`, unless the removal settled inside the call.
* `Composer\Util\Loop` (`runtime`, two-world) and `Composer\Util\SyncHelper` (`real`, two-world): see
  below.
* `React\Promise\*` (`real`): never crosses the boundary.

Every job is counted against an `HttpDownloader` or a `ProcessExecutor`, because `Loop::wait()` ends
when the two `countActiveJobs()` sum to zero, and an uncounted job would let it return while the job
is pending. In Composer, the promise of `DownloadManager::download()` is a `then` chain whose root job
sits in the table of the `Composer` instance's `HttpDownloader`. On the Rust side the
`DownloadManager` future awaits its download internally, so the outer future is the registered job,
and counting it against that same `HttpDownloader` keeps the number a plugin observes the same.

### HttpDownloader

`add()` and `addCopy()` build the future, register it, and answer with its promise handle. The
synchronous checks stay before a promise exists, as in PHP: an empty URL and a disabled async mode
still throw out of the call, and only a failed request becomes a rejection. The `$index` that
`wait()` and `countActiveJobs()` take is Composer's job id, and the promise id serves as that id.

The job budget (`COMPOSER_MAX_PARALLEL_HTTP`, 12 by default) is a semaphore of the Rust-side
downloader, shared by Rust's own requests and those a plugin starts.

### ProcessExecutor and the Process object

`executeAsync()` resolves with a `Symfony\Component\Process\Process`, whose state is the
`proc_open()` resource and pipes of the process that started it. Here that is the Rust process, which
has no PHP object to hand back.

The promise therefore resolves with `Shirabe\RustProcessStub`, a runtime class that extends
`Process`. Like a generated stub it is bound to a Rust entity and overrides every public method. A
terminated process no longer changes, so the stub fetches everything in one round trip and answers
from that. `Process` itself is not replaced by a stub of the same name, because symfony/process runs
as real code in the worker and plugins use it directly; with a subclass, `instanceof Process` holds
and the real class is untouched.

Composer resolves the promise only once the process is no longer running, whatever its exit code
(only a failed start rejects it), so the object a plugin receives always describes a terminated
process. The stub therefore answers the methods that query a finished process (exit code, output,
status, command line, environment, timeouts, signals; `getPid()` returns `null` as Symfony does for a
finished process, and `stop()` only reports the exit code) and throws on the methods that control or
reconfigure a process (`start()`, `run()`, `wait()`, `signal()`, `getIterator()`, cloning, setters
and the like). `getLastOutputTime()` throws too, because the Rust-side `Process` does not track it.

When the job budget (`COMPOSER_MAX_PARALLEL_PROCESSES`, 10 by default) has room, the child starts
before `executeAsync()` returns, so it runs while the plugin does other work before waiting. A
disabled async mode throws out of the call, as for `HttpDownloader`.

`ProcessExecutor` stays a stub for the reasons in
[plugin-class-classification.md](./plugin-class-classification.md).

Cancellation follows the branches of Composer's canceller. A started job is dropped, which stops its
child, and the canceller throws the `RuntimeException('Aborted process')` that
`__shirabe_cancel_promise` returns; for an `HttpDownloader` job it is an
`IrrecoverableDownloadException`. A job not yet started is dropped silently. A `DownloadManager` job
stands for a whole chain whose root is unknown at the boundary, so cancelling it throws an
`IrrecoverableDownloadException` naming the method, rather than the exception of the request or
process at the root.

### Loop and SyncHelper are two-world

`Loop::wait()` is about thirty lines over `HttpDownloader::countActiveJobs()`,
`ProcessExecutor::countActiveJobs()`, `ProgressBar`, `React\Promise\all()` and a `$currentPromises`
table that only `abortJobs()` uses. All of that is promise state or console state, which belongs to
PHP. `SyncHelper::await()` is just `$loop->wait([$promise])`.

The worker therefore runs `SyncHelper` as the real class, and `Loop` as a runtime class that ports the
real one with the same FQCN (a subclass would change `get_class()`), adding only the forward in
`abortJobs()`. Both run on top of the proxy stubs of the services. As a result:

* The `ProgressBar` a plugin passes is advanced in the worker by the real code. symfony/console is
  already implemented separately on each side, so nothing crosses. The update interval is the tick's
  time cap, as in Composer.
* `React\Promise\all()` and the rethrow of a rejection are the real code.
* `Composer::getLoop()` builds a worker-side `Loop` over the two proxied services
  (`__shirabe_loop_services` answers with both) and memoizes it per `Composer` entity, so
  `$composer->getLoop() === $composer->getLoop()` holds. The `Loop` itself never crosses; only the
  services it is built from do. The `PartialComposer` stub is generated, so this method is an explicit
  exception in the stub generator ([plugin-stub-generation.md](./plugin-stub-generation.md)).
* `ArchiveManager::__construct()` and `Factory::createArchiveManager()` take a `Loop`, so a plugin
  could pass a worker-side `Loop` to Rust. Rust would have to rebuild its own `Loop` from the services
  behind it, but neither method has a proxy stub, so a plugin cannot reach them and this is not
  implemented.

The Rust side keeps its own `Loop` for its own work. Both loops share the one promise registry.

* The Rust-side `Loop::wait()` awaits the futures it is given. In addition, while the registry holds
  jobs of Rust-owned promises counted against its two services, such as ones a plugin started and
  dropped, it polls those in the same wait and does not return until they are done. In Composer such
  a promise settles inside the next wait of `InstallationManager`.
* `abortJobs()` called by a plugin cancels what the worker's `Loop` is waiting on, and reaches the
  Rust side only through `__shirabe_abort_jobs`, which only the `Loop` returned by
  `Composer::getLoop()` sends. (In Composer a `Loop` the plugin built itself shares no
  `$currentPromises` with Composer either.) The forward cancels the entries of rule 5, each failing
  with the `IrrecoverableDownloadException` Composer's canceller throws, as the Rust-side
  `Loop::abort_jobs()` does. Unlike Composer, the two sides are cancelled in two steps, which is
  observable only when a plugin callback running inside a Rust-side wait calls `abortJobs()`, and
  only requests are recorded, so processes Rust is awaiting are not cancelled.

## Failure model

The rejection of a Rust-owned promise carries the throwable record of a `Throw` frame, which the
worker rebuilds into the original exception class, so `catch (TransportException $e)` and its status
code keep working.

A PHP-owned promise settles only when PHP code runs, and PHP code runs only when Rust calls into PHP.
So when everything left in a Rust-side `Loop::wait()` is awaiting PHP-owned promises and no Rust-owned
job remains for the loop's services, nothing can settle those promises. Rust fails them with an error
naming the promise instead of spinning. The check covers the whole group of futures, because while
any other future, such as one calling another package's installer, can still call PHP, that call may
settle the promise. Composer loops forever in this situation.

## What this does not buy

I/O overlaps only where a job's future does not block. HTTP(S) requests and child processes a plugin
starts do not, and neither does a `DownloadManager` job for a dist package. A job wrapping ported
synchronous code does: a `DownloadManager` job for a VCS source runs its commands with the
synchronous `ProcessExecutor::execute()`, and the metadata fetches of `ComposerRepository` block on a
synchronous bridge. One poll of such a future runs until that work completes, so a
tick drains such jobs one at a time. What a plugin can observe (pending promises, real
`countActiveJobs()` values, a progress bar that advances, working cancellation) is the same either
way.

The worker has no event loop, promises never cross as entities, and the stub cannot control a running
process.

## Where it lives

The jobs and the Rust half of the promise registry are in the `php_worker::job` module. The
synchronous bridges that keep a job from overlapping with others are listed in the documentation of
the `util::sync_executor` module.

## Deviations to record

The differences a plugin author can notice are listed in
[known-incompatibilities.md](../known-incompatibilities.md). Besides those:

* Cancelling a `DownloadManager` promise rejects it with an `IrrecoverableDownloadException` naming the
  method, not the exception of the request or process at the root of the chain.
* `Filesystem::removeDirectoryAsync()` throws out of the call whatever it finds wrong before a job
  exists. Composer does the same for the edge cases, but turns a process that fails to start into a
  rejection.
* `ProcessExecutor::countActiveJobs()` blocks until a child exits or 1 millisecond elapses, where
  Composer returns immediately. The count is the same.
* In Composer, `HttpDownloader::get()` waits through `wait($id)` and thus also advances other pending
  jobs; here it completes only its own request.
* A request the native downloader does not take never touches the job budget. In Composer it never
  counts as running either, but `markJobDone()` still decrements the running count when it settles.
