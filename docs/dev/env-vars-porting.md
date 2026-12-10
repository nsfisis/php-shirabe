# Environment variable porting

PHP reads and writes environment variables in three ways: `getenv()`/`putenv()`, `$_ENV` and
`$_SERVER`. Shirabe ports each to its own construct, and the port uses the same one as the Composer
code at each call site.

## The three are not interchangeable

`getenv()` and `putenv()` read and write the real environment of the process, which child processes
inherit. `$_ENV` and `$_SERVER` are separate copies taken at startup: a later `putenv()` does not
appear in them, writing to them changes neither the real environment nor the other copy, and child
processes do not see them.

## Mapping

| PHP | Shirabe |
| --- | --- |
| `getenv()` | `getenv()`/`getenv_all()` |
| `putenv("K=V")`, `putenv("K")` | `putenv()` |
| `$_ENV` | `PHP_ENV` |
| `$_SERVER` | `PHP_SERVER` |

## Reaching the PHP runtime

The PHP worker ([php-rpc.md](./php-rpc.md)) is a long-lived process that keeps the environment it
was started with. Shirabe records every write to the three storages in order, and replays the writes
the worker has not seen yet before the next frame crosses to it (see
[php-rpc.md](./php-rpc.md#global-state)), so a call nested in another sees them too. Replaying the
writes, rather than sending a whole copy, leaves intact the `$_SERVER` entries that belong to the
worker itself, such as `argv` and `SCRIPT_NAME`.

## TODOs

Writes that PHP code makes in the worker, through `putenv()` or to `$_ENV`/`$_SERVER`, are not
reflected back into Shirabe.
