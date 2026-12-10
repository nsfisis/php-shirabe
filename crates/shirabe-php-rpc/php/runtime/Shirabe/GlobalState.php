<?php

namespace Shirabe;

/**
 * The process-wide state the worker shares with the Rust side in PHP's eyes, which a
 * `SyncGlobalState` frame brings up to date on either side (see "Global state" in
 * docs/dev/php-rpc.md).
 *
 * PHP has no hook on a write to this state, so the changes the worker makes are found by comparing
 * it with a snapshot taken when the worker last caught up with the Rust side.
 */
final class GlobalState
{
    /** @var array<string, string> */
    private static array $process = [];
    private static array $env = [];
    private static array $server = [];
    /** @var string|false */
    private static $cwd = false;

    /** Takes the snapshot the changes made from now on are found against. */
    public static function snapshot(): void
    {
        self::$process = getenv();
        self::$env = $_ENV;
        self::$server = $_SERVER;
        self::$cwd = getcwd();
    }

    /**
     * Replays the writes the Rust side made to the three environment storages PHP exposes, which
     * are distinct (docs/dev/env-vars-porting.md), in order, where a null value is an unset, and
     * moves to its working directory if it changed.
     *
     * @param list<array{0: string, 1: string, 2: ?string}> $env
     */
    public static function apply(array $env, ?string $cwd): void
    {
        foreach ($env as [$storage, $key, $value]) {
            switch ($storage) {
                case 'process':
                    if ($value === null) {
                        putenv($key);
                    } else {
                        putenv("{$key}={$value}");
                    }
                    break;
                case '_ENV':
                    if ($value === null) {
                        unset($_ENV[$key]);
                    } else {
                        $_ENV[$key] = $value;
                    }
                    break;
                case '_SERVER':
                    if ($value === null) {
                        unset($_SERVER[$key]);
                    } else {
                        $_SERVER[$key] = $value;
                    }
                    break;
                default:
                    RpcRuntime::fail("protocol violation: unknown env storage `{$storage}`");
            }
        }
        // A directory removed since the Rust side read its path is one it could not have sent.
        if ($cwd !== null && !@chdir($cwd) && is_dir($cwd)) {
            RpcRuntime::fail("cannot follow the Rust side into its working directory {$cwd}");
        }
        self::snapshot();
    }

    /**
     * The fields of the `SyncGlobalState` frame that carries the changes the worker made since the
     * last snapshot, or null if there are none, and takes a new snapshot.
     *
     * A working directory that no longer exists has no path to send, and the Rust side stays where
     * it is.
     *
     * @return ?array{0: list<array{0: string, 1: string, 2: ?string}>, 1: ?string}
     */
    public static function takeChanges(): ?array
    {
        $env = [];
        $process = getenv();
        if ($process !== self::$process) {
            self::diff('process', self::$process, $process, $env);
        }
        if ($_ENV !== self::$env) {
            self::diff('_ENV', self::$env, $_ENV, $env);
        }
        if ($_SERVER !== self::$server) {
            self::diff('_SERVER', self::$server, $_SERVER, $env);
        }
        self::$process = $process;
        self::$env = $_ENV;
        self::$server = $_SERVER;
        $cwd = getcwd();
        if ($cwd === false || $cwd === self::$cwd) {
            $cwd = null;
        } else {
            self::$cwd = $cwd;
        }
        return $env === [] && $cwd === null ? null : [$env, $cwd];
    }

    /**
     * Appends to `$out` the writes that turn `$old` into `$new`.
     *
     * TODO(type-model): an entry of `$_ENV` or `$_SERVER` that holds anything but a string, such as
     * `argv`, is left out, as the Rust side keeps strings only; one that a string turns into is
     * sent as an unset.
     */
    private static function diff(string $storage, array $old, array $new, array &$out): void
    {
        foreach ($new as $key => $value) {
            $key = (string) $key;
            if (self::mirrors($storage, $key, $value) && (!isset($old[$key]) || $old[$key] !== $value)) {
                $out[] = [$storage, $key, $value];
            }
        }
        foreach ($old as $key => $value) {
            $key = (string) $key;
            if (self::mirrors($storage, $key, $value) && !(isset($new[$key]) && is_string($new[$key]))) {
                $out[] = [$storage, $key, null];
            }
        }
    }

    /**
     * Whether the Rust side keeps an entry like this one: a string, under a name that `putenv()`
     * could have set if it is in the process environment.
     */
    private static function mirrors(string $storage, string $key, $value): bool
    {
        if (!is_string($value)) {
            return false;
        }
        return $storage !== 'process' || $key !== '' && strpos($key, '=') === false;
    }
}
