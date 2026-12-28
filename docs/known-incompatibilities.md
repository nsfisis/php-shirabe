# Known incompatibilities

NOTE: This is not an exhaustive list. Shirabe is in early development and there are still a number of significant incompatibilities with Composer that are not documented here yet.


## Platform support

We plan to support all platforms that Composer does, but currently:

* Linux: fully supported and tested
* macOS: unsupported, but builds and passes the test suite in CI. It has not been tested in
  actual use.
* Windows: unsupported

Unlike Composer, Shirabe does not support the following and never will. It aborts as soon as it
starts the PHP process.

* PHP 7: Composer supports PHP 7.2.5 and later, but Shirabe requires PHP 8.0 or later. This is
  about the PHP that runs Shirabe's plugins and scripts; packages that support PHP 7 can be
  installed as usual.
* 32-bit builds of PHP


## Commands

The `self-update` command is intentionally disabled because Shirabe is still in early development
and not yet stable.


## Default home, cache and data directories

To avoid conflicting with an existing Composer installation, Shirabe's default system directories
use `shirabe`/`Shirabe` instead of `composer`/`Composer`.

| Purpose   | OS            | Composer default                | Shirabe default                |
| --------- | ------------- | ------------------------------- | ------------------------------ |
| Home dir  | Unix, XDG     | `$XDG_CONFIG_HOME/composer`     | `$XDG_CONFIG_HOME/shirabe`     |
| Home dir  | Unix, non-XDG | `$HOME/.composer`               | `$HOME/.shirabe`               |
| Home dir  | Windows       | `%APPDATA%/Composer`            | `%APPDATA%/Shirabe`            |
| Cache dir | Unix, XDG     | `$XDG_CACHE_HOME/composer`      | `$XDG_CACHE_HOME/shirabe`      |
| Cache dir | macOS         | `$HOME/Library/Caches/composer` | `$HOME/Library/Caches/shirabe` |
| Cache dir | Windows       | `%LOCALAPPDATA%/Composer`       | `%LOCALAPPDATA%/Shirabe`       |
| Data dir  | Unix, XDG     | `$XDG_DATA_HOME/composer`       | `$XDG_DATA_HOME/shirabe`       |

The following are intentionally left unchanged for ecosystem compatibility:

* `composer.json` and `composer.lock`
* `vendor/composer/` directory


## Error messages

Error messages, in particular those from PHP built-in functions, are not
intended to be mapped exactly. Plugins or external tools that rely on error
messages may break.


## Version reporting

Shirabe has its own version, separate from the Composer version it is ported
from. `shirabe --version`, `shirabe about` and `shirabe diagnose` report the
Shirabe version and show the Composer version alongside it.

The pseudo-packages `composer` and `composer-runtime-api` keep the original
Composer version so as not to break version resolution.


## Xdebug

Composer disables Xdebug on startup. Shirabe emulates this, but the exact
behavior differs slightly. See [docs/dev/xdebug.md](./dev/xdebug.md)
for details.


## Signals

Composer runs its abort handler almost immediately after the signal arrives.
Shirabe, however, runs it at the next checkpoint instead, so stopping a `shirabe`
command with `Ctrl+C` may take longer than with Composer.

Signal handling in plugins and scripts is undefined behavior: it may or may not
work. See [docs/dev/signals.md](./dev/signals.md) for details.


## Plugins and scripts

Plugins and scripts in Shirabe are executed in a separate PHP process that
communicates with Shirabe. This architecture has some limitations.

### Reflection

Reflection on Composer's own objects (`$composer`, `$io`, and everything reachable from them) is
not supported. Their properties are invisible to `ReflectionClass::getProperties()` and cannot be
read or written through `ReflectionProperty`; only the public methods reach the real values.
`ReflectionClass::getFileName()` and the method bodies do not describe Composer's sources either.

Reflection on objects a plugin creates itself works as usual.

### Asynchronous jobs

Requests and processes a plugin starts through `HttpDownloader::add()`, `HttpDownloader::addCopy()`
and `ProcessExecutor::executeAsync()` run in the Shirabe process, and their promises settle inside
`wait()` / `countActiveJobs()` / `Loop::wait()` as in Composer. The following differ:

* The `Process` an `executeAsync()` promise resolves with is a subclass of
  `Symfony\Component\Process\Process` that describes a terminated process. Its exit code, output
  and status are available; `start()`, `wait()`, `signal()`, `getIterator()`, the setters and
  `getLastOutputTime()` throw.
* Cancelling the promise of a running process stops the child with `SIGTERM` (then `SIGKILL`),
  where Composer sends `SIGINT` first.
* `countActiveJobs()` reports only the jobs plugin code started, never the ones Shirabe has in
  flight for itself, and a `wait()` called while Shirabe is downloading or installing returns as
  soon as the plugin's own jobs are done.
* `Loop::abortJobs()` cancels the requests Shirabe has in flight for itself, but not its processes.
* Shirabe fails an installation whose plugin-provided installer returns a promise that nothing can
  settle any more. Composer waits forever in that situation.
* With `COMPOSER_DISABLE_NETWORK` set, the callbacks of an `add()` promise run at the next wait
  rather than inside `add()`.

### Output buffering functions

`ob_*()` functions work as usual in PHP, but cannot capture any output from
the Rust side.


## Misc.

### INI settings

Shirabe does not read php.ini, which causes incompatibilities. This section
lists some of them.

Plugins and scripts run in the PHP worker, where INI settings are applied as
usual.

#### Default timezone

Shirabe uses the system's local timezone instead of `date.timezone`, and falls
back to UTC when no tz database is available.

Only dates and times shown to humans are affected, such as the reset time of
the GitHub API rate limit. Machine-readable times, e.g. timestamps written to
`composer.lock` or `vendor/composer/installed.json`, are recorded in UTC by both
Composer and Shirabe.

#### Multibyte encodings

The `mbstring.language` and `mbstring.detect_order` settings add encodings,
such as Shift_JIS or EUC-JP, to those that PHP detects in a string. Shirabe
always detects ASCII and UTF-8 only, as PHP does by default.

Only the console output is affected.

### Memory usage

The memory usage that Shirabe reports, in the `--profile` output and in the
`%memory%` placeholder of progress bars, is measured in the PHP worker that
runs plugins and scripts. The memory of the Shirabe process itself is not
included; use a profiling tool to measure it.

For the same reason, `memory_get_usage()` and `memory_get_peak_usage()` called
from plugins and scripts report only the memory of the PHP worker, not that of
the Shirabe process.
