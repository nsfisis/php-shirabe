<?php

namespace Shirabe;

/**
 * The process-wide state the worker shares with the Rust side in PHP's eyes, which a
 * `SyncGlobalState` frame brings up to date (see "Global state" in docs/dev/php-rpc.md).
 */
final class GlobalState
{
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
    }
}
