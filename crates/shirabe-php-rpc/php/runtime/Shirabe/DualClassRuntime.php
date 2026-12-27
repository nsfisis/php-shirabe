<?php

namespace Shirabe;

/**
 * The worker side of the dual classes: classes the worker loads from their real source, with a
 * prologue in each method that forwards the call to the Rust side when the instance stands for a
 * Rust entity (a proxy), and runs the real body otherwise. Which instances are proxies is kept
 * here rather than on the instances, so that a proxy holds no property its class does not
 * declare.
 *
 * A proxy of a hook-mode class has its declared properties unset, so that every access to them
 * reaches the property hooks of the class and goes to the Rust side. A property read through
 * `__get` is held in a slot, which in-place changes (`$proxy->list[] = $x`) and references write
 * to; the slots are written back and dropped whenever control leaves the worker.
 */
final class DualClassRuntime
{
    public const MODE_HOOK = 'hook';

    /** @var array<string, string> the dual classes, with their mode */
    public static array $modes = [];

    /** @var ?\WeakMap<object, int> proxy => Rust entity id, null until the first proxy is made */
    private static ?\WeakMap $entityIds = null;

    /** @var array<int, \WeakReference> Rust entity id => proxy */
    private static array $proxies = [];

    /** @var array<int, array<string, mixed>> Rust entity id => property => value */
    private static array $slots = [];

    /** @var array<int, array<string, mixed>> the slot values as last read from or sent to Rust */
    private static array $slotOrigins = [];

    public static function isDual(string $class): bool
    {
        return isset(self::$modes[$class]);
    }

    public static function isProxy(object $object): bool
    {
        return self::entityId($object) !== null;
    }

    /** The Rust entity a proxy stands for, or null for an instance that is not one. */
    public static function entityId(object $object): ?int
    {
        return self::$entityIds[$object] ?? null;
    }

    /** The proxy standing for a Rust entity, made the first time the entity crosses. */
    public static function proxyFor(int $entityId, string $class): object
    {
        $existing = (self::$proxies[$entityId] ?? null)?->get();
        if ($existing !== null) {
            return $existing;
        }
        $mode = self::$modes[$class] ?? null;
        if ($mode !== self::MODE_HOOK) {
            throw new \LogicException("{$class} is not a dual class");
        }
        $reflection = new \ReflectionClass($class);
        $proxy = $reflection->newInstanceWithoutConstructor();
        for ($scope = $reflection; $scope !== false; $scope = $scope->getParentClass()) {
            $names = [];
            foreach ($scope->getProperties() as $property) {
                if (!$property->isStatic() && $property->getDeclaringClass()->getName() === $scope->getName()) {
                    $names[] = $property->getName();
                }
            }
            if ($names !== []) {
                (function () use ($names) {
                    foreach ($names as $name) {
                        unset($this->$name);
                    }
                })->call($proxy);
            }
        }
        self::$entityIds ??= new \WeakMap();
        self::$entityIds[$proxy] = $entityId;
        self::$proxies[$entityId] = \WeakReference::create($proxy);

        return $proxy;
    }

    /**
     * Forwards a method call of a proxy. A by-ref parameter arrives as a reference in `$args`,
     * which gets the value the Rust side leaves in it. `$numArgs` is set for a method whose body
     * asks how many arguments it was called with, and drops the ones the caller left out.
     *
     * @param array<int, mixed> $args
     */
    public static function call(object $proxy, string $method, array $args, ?int $numArgs = null): mixed
    {
        if ($numArgs !== null) {
            for ($i = count($args) - 1; $i >= $numArgs; $i--) {
                unset($args[$i]);
            }
        }
        $out = null;
        $result = RpcRuntime::callRust(self::requireEntityId($proxy), $method, $args, $out);
        foreach ($out ?? [] as $position => $value) {
            $args[$position] = $value;
        }

        return $result;
    }

    public static function &get(object $proxy, string $name): mixed
    {
        $id = self::requireEntityId($proxy);
        if (!isset(self::$slots[$id]) || !array_key_exists($name, self::$slots[$id])) {
            $value = RpcRuntime::callRust($id, '__get', [$name]);
            self::$slots[$id][$name] = $value;
            self::$slotOrigins[$id][$name] = $value;
        }

        return self::$slots[$id][$name];
    }

    public static function set(object $proxy, string $name, mixed $value): void
    {
        $id = self::requireEntityId($proxy);
        RpcRuntime::callRust($id, '__set', [$name, $value]);
        if (isset(self::$slots[$id]) && array_key_exists($name, self::$slots[$id])) {
            self::$slots[$id][$name] = $value;
            self::$slotOrigins[$id][$name] = $value;
        }
    }

    public static function isset(object $proxy, string $name): bool
    {
        $id = self::requireEntityId($proxy);
        if (isset(self::$slots[$id]) && array_key_exists($name, self::$slots[$id])) {
            return isset(self::$slots[$id][$name]);
        }

        return RpcRuntime::callRust($id, '__isset', [$name]);
    }

    public static function unset(object $proxy, string $name): void
    {
        $id = self::requireEntityId($proxy);
        unset(self::$slots[$id][$name], self::$slotOrigins[$id][$name]);
        RpcRuntime::callRust($id, '__unset', [$name]);
    }

    /** Whether the class of an object declares an instance property of this name. */
    public static function declares(object $object, string $name): bool
    {
        return self::declaredProperty($object, $name) !== null;
    }

    /**
     * Throws the `Error` PHP raises for an access to a declared property the caller cannot see.
     * A property hook of a real instance runs only for an undefined or inaccessible property,
     * so a declared one is an inaccessible one.
     */
    public static function checkAccess(object $object, string $name): void
    {
        $property = self::declaredProperty($object, $name);
        if ($property === null) {
            return;
        }
        $visibility = $property->isPrivate() ? 'private' : 'protected';
        throw new \Error(sprintf('Cannot access %s property %s::$%s', $visibility, get_class($object), $name));
    }

    /**
     * Runs whenever control is about to leave the worker: writes back the slots that changed,
     * drops every slot, since the Rust side may change the properties behind them, and releases
     * the entities whose proxies are gone.
     */
    public static function beforeLeavingWorker(): void
    {
        if (self::$slots !== []) {
            $slots = self::$slots;
            $origins = self::$slotOrigins;
            self::$slots = [];
            self::$slotOrigins = [];
            foreach ($slots as $id => $values) {
                if ((self::$proxies[$id] ?? null)?->get() === null) {
                    continue;
                }
                foreach ($values as $name => $value) {
                    if ($value !== $origins[$id][$name]) {
                        RpcRuntime::callRust($id, '__set', [$name, $value]);
                    }
                }
            }
        }
        foreach (self::$proxies as $entityId => $reference) {
            if ($reference->get() === null) {
                unset(self::$proxies[$entityId]);
                RpcRuntime::notifyReleaseHandle($entityId);
            }
        }
    }

    private static function requireEntityId(object $proxy): int
    {
        $entityId = self::entityId($proxy);
        if ($entityId === null) {
            throw new \LogicException(get_class($proxy) . ' instance is not a proxy');
        }

        return $entityId;
    }

    private static function declaredProperty(object $object, string $name): ?\ReflectionProperty
    {
        $class = new \ReflectionClass($object);
        if (!$class->hasProperty($name)) {
            return null;
        }
        $property = $class->getProperty($name);

        return $property->isStatic() ? null : $property;
    }
}
