<?php

namespace Shirabe;

final class RpcRuntime
{
    private const TAG_CALL_FUNCTION = 0x00;
    private const TAG_CALL_METHOD = 0x01;
    private const TAG_CALL_STATIC_METHOD = 0x02;
    private const TAG_NEW_OBJECT = 0x03;
    private const TAG_RETURN = 0x04;
    private const TAG_THROW = 0x05;
    private const TAG_RELEASE_HANDLE = 0x06;
    private const TAG_SYNC_GLOBAL_STATE = 0x07;

    private const MAX_FRAME_LEN = 268435456; // 256 MiB, mirrored on the Rust side.

    /** @var resource */
    public static $socket;
    /** @var ?callable(string): void */
    public static $stubAutoloader = null;
    /** @var array<string, callable(array): mixed> */
    public static array $dispatch = [];
    /** Even correlation ids; the Rust side allocates odd ones. */
    private static int $nextCorrId = 2;
    private static bool $shuttingDown = false;
    /** The registry of the promises that cross, installed by the embedder. */
    public static ?PromiseRegistryInterface $promiseRegistry = null;

    public static function fail(string $message): void
    {
        // A malformed frame means the Rust side and this script disagree about the protocol,
        // which is a bug in Shirabe itself (both halves ship in the same commit). Dying makes
        // the Rust side observe EOF and report a fatal error.
        fwrite(STDERR, "shirabe php worker: {$message}\n");
        exit(1);
    }

    private static function readExact(int $len): ?string
    {
        $buf = '';
        while (strlen($buf) < $len) {
            $chunk = fread(self::$socket, $len - strlen($buf));
            if ($chunk === false || $chunk === '') {
                // A socket stream gives up a read after default_socket_timeout, which is not the
                // end of the channel: the parent may leave the worker idle for any length of time.
                if (stream_get_meta_data(self::$socket)['timed_out']) {
                    continue;
                }
                return null;
            }
            $buf .= $chunk;
        }
        return $buf;
    }

    /** @return ?array{0: int, 1: int, 2: string} [tag, corrId, payload], null on clean EOF */
    public static function readFrame(): ?array
    {
        $header = self::readExact(8);
        if ($header === null) {
            return null;
        }
        $len = unpack('P', $header)[1];
        if ($len < 9 || $len > self::MAX_FRAME_LEN) {
            self::fail("invalid frame length {$len}");
        }
        $rest = self::readExact($len);
        if ($rest === null) {
            self::fail('connection lost mid-frame');
        }
        $tag = ord($rest[0]);
        $corrId = unpack('P', substr($rest, 1, 8))[1];
        return [$tag, $corrId, substr($rest, 9)];
    }

    public static function writeFrame(int $tag, int $corrId, string $payload): void
    {
        $frame = pack('P', 9 + strlen($payload)) . chr($tag) . pack('P', $corrId) . $payload;
        if (fwrite(self::$socket, $frame) === false) {
            // Cannot report an error over a broken channel; die and let Rust observe EOF.
            exit(1);
        }
    }

    /**
     * Writes a frame of a call or its answer, preceded by the `SyncGlobalState` frame that carries
     * the changes the worker made to its global state since the last one it sent, if any.
     */
    private static function send(int $tag, int $corrId, string $payload): void
    {
        $changes = GlobalState::takeChanges();
        if ($changes !== null) {
            self::writeFrame(self::TAG_SYNC_GLOBAL_STATE, 0, serialize($changes));
        }
        self::writeFrame($tag, $corrId, $payload);
    }

    public static function notifyReleaseHandle(int $entityId): void
    {
        if (self::$shuttingDown) {
            // Destructors run after the socket may already be closed at shutdown; the whole
            // process is going away, so there is nothing left to release remotely.
            return;
        }
        self::writeFrame(self::TAG_RELEASE_HANDLE, 0, serialize([$entityId]));
    }

    /**
     * Converts a value about to be serialized into a frame payload: a proxy stub, a promise and any
     * other object that is not a by-value object become handles; scalars and arrays pass through.
     * Every object crosses as a handle or a by-value object, so a handle record in a payload never
     * stands for an object of plugin code, even one of a handle class.
     */
    public static function toRpcValue(mixed $value): mixed
    {
        if ($value instanceof RustStub) {
            $handle = $value->__shirabeRustEntityHandle();
            if ($handle !== null) {
                return $handle;
            }

            // A natively-constructed dual-mode instance falls through to the PHP entity table
            // below.
        }
        if (is_object($value)) {
            $entityId = DualClassRuntime::entityId($value);
            if ($entityId !== null) {
                return new Rpc\RustEntityHandle($entityId, get_class($value));
            }
        }
        if (is_object($value) && self::$promiseRegistry !== null) {
            $promise = self::$promiseRegistry->handleFor($value);
            if ($promise !== null) {
                return $promise;
            }
        }
        if (is_object($value)) {
            // A by-value object needs no handle: it crosses as the object record
            // serialize() writes for it, which the Rust side decodes into its own value.
            $byValue = ByValueObject::of($value);
            if ($byValue !== null) {
                return $byValue;
            }
            return PhpEntityTable::handle($value);
        }
        if (is_resource($value)) {
            throw new \RuntimeException('a PHP resource cannot cross the RPC boundary');
        }
        if (is_array($value)) {
            return array_map([self::class, 'toRpcValue'], $value);
        }
        return $value;
    }

    /**
     * Converts a decoded RPC value: handles become live objects. A by-value object
     * arrives as a real instance already, revived by unserialize().
     */
    public static function fromRpcValue(mixed $value): mixed
    {
        if ($value instanceof Rpc\RustEntityHandle) {
            if (DualClassRuntime::isDual($value->class)) {
                return DualClassRuntime::proxyFor($value->entityId, $value->class);
            }
            return RustStubRegistry::stubFor($value->entityId, $value->class);
        }
        if ($value instanceof Rpc\PhpEntityHandle) {
            return PhpEntityTable::get($value->entityId);
        }
        if ($value instanceof Rpc\PromiseHandle) {
            if (self::$promiseRegistry === null) {
                self::fail("promise {$value->id} arrived, but no promise binding is installed");
            }
            return self::$promiseRegistry->promiseFor($value->id);
        }
        if (is_array($value)) {
            return array_map([self::class, 'fromRpcValue'], $value);
        }
        return $value;
    }

    /**
     * Decodes a frame payload. The handle records and the by-value objects are the only
     * classes a payload may name.
     */
    public static function unserializePayload(string $payload): mixed
    {
        return unserialize($payload, ['allowed_classes' => array_merge(
            [Rpc\RustEntityHandle::class, Rpc\PhpEntityHandle::class, Rpc\PromiseHandle::class],
            ByValueObject::$classes,
        )]);
    }

    /**
     * Sends a CallFunction request: the runtime services the Rust side answers without a
     * receiver entity (autoload lookups, the built-in commands, the promise registry).
     */
    public static function callRustFunction(string $name, array $args): mixed
    {
        return self::request(self::TAG_CALL_FUNCTION, [$name, self::toRpcValue($args)]);
    }

    /**
     * Sends a CallMethod request and waits for its Return, serving the requests that arrive in
     * the meantime.
     *
     * For a method with by-ref parameters, the Rust side answers with the value each of them
     * holds afterwards, keyed by position, and the caller (a generated stub) assigns those back
     * to its own by-ref parameters.
     *
     * @param array<int, mixed>|null $outParams
     */
    public static function callRust(int $entityId, string $method, array $args, ?array &$outParams = null): mixed
    {
        return self::request(self::TAG_CALL_METHOD, [$entityId, $method, self::toRpcValue($args)], $outParams);
    }

    /**
     * Sends a CallStaticMethod request: the static methods a proxy stub or a guard forwards
     * instead of running them here, because their real bodies reach state the Rust side owns or
     * classes the worker has no code for.
     */
    public static function callRustStatic(string $class, string $method, array $args): mixed
    {
        return self::request(self::TAG_CALL_STATIC_METHOD, [$class, $method, self::toRpcValue($args)]);
    }

    /**
     * Sends a NewObject request: the Rust side builds a fresh entity of `$class` (the
     * `static::class` of a stub's constructor) and answers with its Rust entity id, which the stub
     * under construction binds itself to.
     */
    public static function newRust(string $class, array $ctorArgs): int
    {
        return self::request(self::TAG_NEW_OBJECT, [$class, self::toRpcValue($ctorArgs)]);
    }

    /**
     * Sends a request and waits for its Return, serving the requests that arrive in the meantime.
     *
     * @param array<int, mixed>|null $outParams
     */
    private static function request(int $tag, array $fields, ?array &$outParams = null): mixed
    {
        DualClassRuntime::beforeLeavingWorker();
        $corrId = self::$nextCorrId;
        self::$nextCorrId += 2;
        self::send($tag, $corrId, serialize($fields));
        while (true) {
            $frame = self::readFrame();
            if ($frame === null) {
                self::fail('connection lost while waiting for a Return from Rust');
            }
            [$tag, $inId, $payload] = $frame;
            if ($tag === self::TAG_RETURN || $tag === self::TAG_THROW) {
                if ($inId !== $corrId) {
                    self::fail("protocol violation: response for unexpected corr_id {$inId}");
                }
                $fields = self::unserializePayload($payload);
                if (!is_array($fields)) {
                    self::fail('protocol violation: unparseable response payload');
                }
                if ($tag === self::TAG_RETURN) {
                    $outParams = self::fromRpcValue($fields[1] ?? []);
                    return self::fromRpcValue($fields[0]);
                }
                throw ThrowableRecord::revive(self::fromRpcValue($fields));
            }
            self::dispatchRequest($tag, $inId, $payload);
        }
    }

    /** The top-level standing loop: serve incoming requests until the Rust side goes away. */
    public static function serveForever(): void
    {
        while (($frame = self::readFrame()) !== null) {
            self::dispatchRequest(...$frame);
        }
        self::$shuttingDown = true;
    }

    public static function dispatchRequest(int $tag, int $corrId, string $payload): void
    {
        $fields = self::unserializePayload($payload);
        if (!is_array($fields)) {
            self::fail('protocol violation: unparseable frame payload');
        }
        switch ($tag) {
            case self::TAG_CALL_FUNCTION:
                [$name, $args] = $fields;
                self::replyWith($corrId, static function () use ($name, $args) {
                    $args = RpcRuntime::fromRpcValue($args);
                    if (isset(RpcRuntime::$dispatch[$name])) {
                        return RpcRuntime::$dispatch[$name]($args);
                    }
                    if (function_exists($name)) {
                        return $name(...$args);
                    }
                    throw new \RuntimeException("PHP function `{$name}` does not exist");
                });
                break;
            case self::TAG_CALL_METHOD:
                [$entityId, $method, $args] = $fields;
                self::replyWith($corrId, static function () use ($entityId, $method, $args) {
                    $obj = PhpEntityTable::get((int) $entityId);
                    $args = RpcRuntime::fromRpcValue($args);
                    if (!is_callable([$obj, $method])) {
                        throw new \RuntimeException(get_class($obj) . "::{$method} is not callable");
                    }
                    return $obj->$method(...$args);
                });
                break;
            case self::TAG_CALL_STATIC_METHOD:
                [$class, $method, $args] = $fields;
                self::replyWith($corrId, static function () use ($class, $method, $args) {
                    $args = RpcRuntime::fromRpcValue($args);
                    if (!is_callable([$class, $method])) {
                        throw new \RuntimeException("{$class}::{$method} is not callable");
                    }
                    return $class::$method(...$args);
                });
                break;
            case self::TAG_NEW_OBJECT:
                [$class, $ctorArgs] = $fields;
                self::replyWith($corrId, static function () use ($class, $ctorArgs) {
                    $ctorArgs = RpcRuntime::fromRpcValue($ctorArgs);
                    if (!class_exists($class)) {
                        throw new \RuntimeException("PHP class `{$class}` does not exist");
                    }
                    return new $class(...$ctorArgs);
                });
                break;
            case self::TAG_RELEASE_HANDLE:
                [$entityId] = $fields;
                PhpEntityTable::release((int) $entityId);
                break;
            case self::TAG_SYNC_GLOBAL_STATE:
                [$env, $cwd] = $fields;
                GlobalState::apply($env, $cwd);
                break;
            default:
                self::fail("protocol violation: unexpected frame tag {$tag}");
        }
    }

    /** Runs a handler and sends its result as Return, or the raised Throwable as Throw. */
    private static function replyWith(int $corrId, callable $handler): void
    {
        try {
            $result = $handler();
            DualClassRuntime::beforeLeavingWorker();
            self::send(self::TAG_RETURN, $corrId, serialize([self::toRpcValue($result), []]));
        } catch (\Throwable $e) {
            DualClassRuntime::beforeLeavingWorker();
            self::send(self::TAG_THROW, $corrId, serialize(self::toRpcValue(ThrowableRecord::fromThrowable($e))));
        }
    }

    /** Re-prepends the stub autoloader so it precedes any autoloader registered since. */
    public static function ensureStubAutoloaderPriority(): void
    {
        if (self::$stubAutoloader === null) {
            return;
        }
        spl_autoload_unregister(self::$stubAutoloader);
        spl_autoload_register(self::$stubAutoloader, true, true);
    }
}
