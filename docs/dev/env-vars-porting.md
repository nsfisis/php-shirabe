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
was started with, and PHP code running in it, such as a plugin calling `Platform::putEnv()`, writes
to its own three storages. Each side sends the writes the other has not seen yet before the next
frame crosses (see [php-rpc.md](./php-rpc.md#global-state)), so a call nested in another sees them
too.

Shirabe records every write to the three storages in order and replays them. Replaying the writes,
rather than sending a whole copy, leaves intact the `$_SERVER` entries that belong to the worker
itself, such as `argv` and `SCRIPT_NAME`. PHP has no hook on these writes, so the worker finds its
own by comparing the storages with a snapshot taken when it last caught up with Shirabe.

## TODOs

An entry of `$_ENV` or `$_SERVER` that PHP code in the worker sets to anything but a string is not
reflected into Shirabe, which keeps strings only: it stays absent there, or is removed if it held a
string before.
