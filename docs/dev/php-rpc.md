# PHP RPC

Composer checks platform requirements such as the PHP version and the loaded extensions, and runs
real PHP code for plugins and scripts. Shirabe needs a real PHP runtime for both, so the
`shirabe-php-rpc` crate runs the system PHP as a child process, the PHP worker, and talks to it
over a socket. A Shirabe process has exactly one worker, shared by every caller.

## Locating and spawning PHP

The PHP binary is found the same way Composer finds it. The worker is started with:

* `-d serialize_precision=-1`, so that a float is written with the shortest representation that
  reads back as the same value, on both sides;
* `-d phar.require_hash=0` (see [composer-runtime-bundle.md](./composer-runtime-bundle.md));
* the `-d` settings and environment variables the embedder registers (see [Sessions](#sessions)).
  The `shirabe` crate uses this to disable Xdebug (see [xdebug.md](./xdebug.md)).

## Transport

The two processes talk over a `socketpair(2)`; the child gets its end as file descriptor 3 and
opens it as `php://fd/3`. A socket bound to a path would be limited by the 108 bytes of `sun_path`,
which a long `TMPDIR` exceeds, and since the pair is connected from the start, a child that dies
before reading shows up as EOF on the first call instead of a wait for `accept`. Windows is not
supported.

The PHP side of the protocol and the PHP classes the worker loads (see
[php-worker.md](./php-worker.md)) are embedded in the Rust binary and written to a temporary
directory with mode `0700` at spawn time, so the two sides always come from the same commit.

### Frame layout

```
[u64 length LE]   -- number of bytes that follow (1 + 8 + payload length)
[u8  tag]         -- frame tag, see below
[u64 corr_id LE]  -- correlation id; 0 for one-way notifications
[payload]         -- the remaining fields as one PHP-serialize()d list
```

### Frame tags

Both sides send every kind of frame:

| tag | name | payload fields |
|---|---|---|
| `0x00` | `CallFunction` | `function_name`, `args` |
| `0x01` | `CallMethod` | `entity_id`, `method_name`, `args` |
| `0x02` | `CallStaticMethod` | `pclass`, `method_name`, `args` |
| `0x03` | `NewObject` | `pclass`, `ctor_args` |
| `0x04` | `Return` | `value`, `out_params` |
| `0x05` | `Throw` | `exception_class`, `message`, `code`, `properties`, `file`, `line`, `parents` |
| `0x06` | `ReleaseHandle` | `entity_id` |
| `0x07` | `SyncGlobalState` | `env`, `cwd` |

The Rust side allocates odd correlation ids and the PHP side even ones.

`NewObject`, `CallMethod` and `ReleaseHandle` create, call and drop an object in the receiver's
entity table, and their `entity_id` is always an id of the receiver's table.

* `NewObject` from the Rust side instantiates a class in the worker and answers with a PHP entity
  handle for the new object.
* `NewObject` from the PHP side is sent by the constructor of a proxy stub. The Rust side creates
  an object of `pclass` (the stub's `static::class`) and answers with the bare Rust entity id,
  since the stub being constructed binds itself to it.

`CallStaticMethod` from the PHP side is sent by the static methods of a proxy stub or a guard (see
[plugin-stub-generation.md](./plugin-stub-generation.md)).

### Values: `RpcValue` and the codec

A payload is encoded in the grammar of PHP's `serialize()`, byte for byte as PHP writes it, by a
Rust reimplementation. The decoded form is `RpcValue`. Besides the values `serialize()` writes, it
can hold a handle, which stands for something not sent by value.

#### Scalars

A string is a byte string, as in PHP. A float is written with the shortest representation that
reads back as the same value.

#### Lists and ordered maps

An `a:` record decodes as a list when its keys are exactly `0..N`, and as an ordered map otherwise.

#### Handles

Each kind of handle is the object record of a class reserved for it:

* `Shirabe\Rpc\RustEntityHandle {entityId, class}`, an object on the Rust side;
* `Shirabe\Rpc\PhpEntityHandle {entityId, class, implements}`, an object on the PHP side;
* `Shirabe\Rpc\PromiseHandle {id}`, a promise (see [Promises](#promises)).

#### Object records

Some immutable objects are sent by value instead of as handles, as the class name and property
values that `serialize()` would write. These are listed in
[php-worker.md](./php-worker.md#by-value-objects).

### Converting Rust values

Rust code converts its own values to and from `RpcValue` through the `ToRpcValue` and
`FromRpcValue` traits.

## The Rust entity table and the PHP entity table

Each side keeps a table of its own objects that the other side holds a handle to. The Rust entity
table maps a Rust entity id to a Rust object, and the PHP entity table maps a PHP entity id to a PHP
object. On both sides the same object is always sent with the same id, so `===` holds for what
arrives.

An entry of the Rust entity table lives as long as the proxy stub standing for it in the worker:
the stub's destructor sends `ReleaseHandle`.

An entry of the PHP entity table lives until the Rust side sends `ReleaseHandle`. Every object the
worker sends that is not a proxy stub, a promise or a by-value object is sent as a handle to such an
entry. On the Rust side, all handles to one PHP entity id share one reference-counted value,
whichever value they arrive in, so the worker sees at most one reference per entry and needs no
reference count of its own. When the last one is dropped, the id is queued, and the queued
`ReleaseHandle`s are written ahead of the next frame the Rust side sends.

## Calls

### Entry points

`CallFunction` from the Rust side names an entry point of the worker, or else a PHP function.
`CallFunction` from the PHP side names a runtime service of the Rust side, which answers a call
that has no receiver object.

Every name Shirabe defines on either side, including the methods an object answers beyond those of
its PHP class (such as `__shirabe_clone`), has the form `__shirabe_<snake_case>`, so it never
collides with a PHP name.

### By-ref parameters

The `Return` answering a `CallMethod` from the PHP side carries in `out_params` the final value of
each by-ref parameter of the called method, keyed by position, and the calling stub assigns them
back. The worker always answers with an empty `out_params`.

## Global state

Some state belongs to the whole process in PHP but exists separately in each of the two processes.
Each side sends the changes it made to it in a `SyncGlobalState` frame, written ahead of the next
call, `Return` or `Throw` it sends whenever there are any, and the other side applies them before it
reads that frame. So each side sees the other's changes before it runs anything that frame asks
for, whether it starts a call, a call nested in another or answers one. A side does not send back
the changes it received.

`env` lists the writes to the environment storages (see
[env-vars-porting.md](./env-vars-porting.md)) in the order they were made, each as the storage
(`process`, `_ENV` or `_SERVER`), the name and the value, or null for an unset.

`cwd` is the working directory, or null if it has not changed. A side whose working directory no
longer exists cannot tell its path, and sends null; a side that receives the path of a directory
removed since stays where it is.

## Promises

A promise stands for a computation one side started and the other side may wait on. The side that
started it allocates its id (odd on the Rust side, even on the PHP side) and pushes the outcome to
the other side once it settles. Cancelling a Rust promise from the worker asks the Rust side to drop
it. How this carries `React\Promise\PromiseInterface` across is described in
[plugin-async.md](./plugin-async.md).

## Concurrency and reentrancy

Either side can call the other while it is itself waiting for an answer: Rust calls a plugin method
in the worker, and the plugin calls a method of a Composer object, which runs in Rust. So after
sending a call, a side keeps reading frames until the `Return` or `Throw` for that call arrives, and
handles any call from the other side in the meantime. Such a call may send further calls, so calls
nest to any depth.

## Sessions

A worker belongs to the thread that first calls into it and ends when that thread ends, running its
shutdown functions as a PHP process does when its script finishes. The ids the two sides exchange
are valid only in that session and never cross to another thread.

The embedder registers, once per process, what a worker is spawned with and one handler for the
requests the worker sends. These requests do not belong to the call in flight: a promise settles,
a stub is destroyed or a class is autoloaded whenever PHP code runs.

## Error handling

A failure on the channel is a fatal error, an exception, a bug in Shirabe, or a hang.

### Fatal errors

On the Rust side, the result of a call is a nested result. The outer `anyhow::Result` carries fatal
errors: no PHP executable, a malformed or oversized frame, or an I/O failure while the worker is
still running.

If the worker has exited, Shirabe exits with its exit code, or is killed by the same signal,
because the worker stands in for the PHP process Composer runs in, which a plugin's `exit()`, a
fatal error or a signal also ends.

### Exceptions

The inner `Result` carries a PHP exception sent as a `Throw` frame.

An argument or an answer of the wrong type is not coerced, as under `declare(strict_types=1)`: the
receiver throws a `TypeError`. A value of the wrong type that only Shirabe's own code can write is
a bug in Shirabe instead.

An exception is sent by value: the sender writes its class, message, code, properties, location and
superclasses, the same record that a promise rejection carries, and the receiver rebuilds an
exception from it.

* In the worker, the exception is rebuilt as an instance of its own class, with its properties and
  location restored by reflection, so a `catch` in PHP code catches it and reads it as if it had
  been thrown there.
* On the Rust side, the exception is rebuilt as the ported type of its class, or of its nearest
  superclass that has one, still reporting the class it was thrown as. Only the state of ported
  classes is sent.

### Timeout

There is no timeout. A plugin that never returns hangs Shirabe exactly as it hangs Composer.

## Trust model

The worker runs plugin code, which Shirabe trusts exactly as Composer does, without a sandbox. The
limits on what a frame may carry, such as the closed list of classes `unserialize()` may revive,
guard against bugs in Shirabe's own code, which is the only code that writes frames, not against an
attacker. The socket has no name on the filesystem, so only the two processes holding it can reach
it.
