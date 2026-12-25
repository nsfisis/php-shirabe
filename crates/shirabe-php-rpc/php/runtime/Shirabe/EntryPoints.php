<?php

namespace Shirabe;

/**
 * The protocol's own part of the dispatch table a `CallFunction` name reaches before the PHP
 * functions (see "Entry points" in docs/dev/php-worker.md). The embedder adds the rest through
 * `WorkerConfig::entry_point_classes`.
 */
final class EntryPoints
{
    /** @return array<string, callable(array): mixed> */
    public static function table(): array
    {
        return [
            '__shirabe_constant' => static fn($args) => defined($args[0]) ? constant($args[0]) : null,
            '__shirabe_eval' => static fn($args) => eval($args[0]),
            '__shirabe_require' => static function ($args) {
                require_once $args[0];
                // The required file may have registered further prepending autoloaders (a Composer
                // vendor/autoload.php prepends its ClassLoader); proxied FQCNs must stay resolvable to
                // the stub classes, so the stub autoloader is moved back to the front of the stack.
                RpcRuntime::ensureStubAutoloaderPriority();
                return true;
            },
            // For testing: round-trips raw serialize() bytes through the PHP core codec, for the codec
            // oracle tests.
            '__shirabe_oracle_roundtrip' => static fn($args) => serialize(RpcRuntime::unserializePayload($args[0])),
            // For testing: reads a public property of a PHP entity (PHPUnit asserts like
            // `$plugins[0]->version` have no method to call).
            '__shirabe_get_property' => static function ($args) {
                $obj = RpcRuntime::fromRpcValue($args[0]);
                if (!is_object($obj)) {
                    throw new \RuntimeException('__shirabe_get_property expects a handle argument');
                }
                return $obj->{$args[1]};
            },
        ];
    }
}
