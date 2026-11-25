<?php

namespace Shirabe;

/**
 * The worker-side `Composer\Util\Loop` of each Composer entity. The Loop is a two-world class, so
 * the one `Composer::getLoop()` hands a plugin is built here over the proxies of the two services
 * the Rust-side Loop drives.
 */
final class LoopRegistry
{
    /**
     * The Loop of each Composer entity, with the stub it was built for. Holding the stub keeps the
     * entity's handle, and with it this entry, alive for the rest of the run.
     *
     * @var array<int, array{0: object, 1: \Composer\Util\Loop}>
     */
    private static array $loops = [];

    /**
     * @param callable(): array{0: object, 1: object} $services asks the Composer entity for the
     *     proxies of its `HttpDownloader` and `ProcessExecutor`
     */
    public static function loopFor(object $composer, int $entityId, callable $services): \Composer\Util\Loop
    {
        if (!isset(self::$loops[$entityId])) {
            [$httpDownloader, $processExecutor] = $services();
            $loop = new \Composer\Util\Loop($httpDownloader, $processExecutor);
            $loop->__shirabeBindToExecution();
            self::$loops[$entityId] = [$composer, $loop];
        }
        return self::$loops[$entityId][1];
    }
}
