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

    /** Takes the snapshot the changes made from now on are found against. */
    public static function snapshot(): void
    {
        self::$process = getenv();
        self::$env = $_ENV;
        self::$server = $_SERVER;
    }

    /**
     * Replays the writes the Rust side made to the three environment storages PHP exposes, which
     * are distinct (docs/dev/env-vars-porting.md), in order. A null value is an unset.
     *
     * @param list<array{0: string, 1: string, 2: ?string}> $env
     */
    public static function apply(array $env): void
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
        self::snapshot();
    }

    /**
     * The fields of the `SyncGlobalState` frame that carries the changes the worker made since the
     * last snapshot, or null if there are none, and takes a new snapshot.
     *
     * @return ?array{0: list<array{0: string, 1: string, 2: ?string}>}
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
        return $env === [] ? null : [$env];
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
