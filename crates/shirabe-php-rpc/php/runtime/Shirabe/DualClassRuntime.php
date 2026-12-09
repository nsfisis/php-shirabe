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

    /** @var array<int, array{\WeakReference, int}> spl_object_id => (proxy, Rust entity id) */
    private static array $proxiesByObjectId = [];

    /** @var array<int, array{\WeakReference, int}> Rust entity id => (proxy, spl_object_id) */
    private static array $proxiesByEntityId = [];

    /** @var array<int, array<string, mixed>> spl_object_id => property => value */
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
        $entry = self::$proxiesByObjectId[spl_object_id($object)] ?? null;
        if ($entry === null || $entry[0]->get() !== $object) {
            return null;
        }

        return $entry[1];
    }

    /** The proxy standing for a Rust entity, made the first time the entity crosses. */
    public static function proxyFor(int $entityId, string $class): object
    {
        $existing = self::$proxiesByEntityId[$entityId][0] ?? null;
        if ($existing !== null) {
            $proxy = $existing->get();
            if ($proxy !== null) {
                return $proxy;
            }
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
        $id = spl_object_id($proxy);
        $reference = \WeakReference::create($proxy);
        self::$proxiesByObjectId[$id] = [$reference, $entityId];
        self::$proxiesByEntityId[$entityId] = [$reference, $id];

        return $proxy;
    }

    /**
     * Forwards a method call of a proxy. A by-ref parameter arrives as a reference in `$args`,
     * which gets the value the Rust side leaves in it. `$numArgs` is set for a method whose body
     * asks how many arguments it was called with, and drops the ones the caller left out.
     *
     * @param array<int, mixed> $args
     * @return mixed
     */
    public static function call(object $proxy, string $method, array $args, ?int $numArgs = null)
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

    /** @return mixed */
    public static function &get(object $proxy, string $name)
    {
        $id = spl_object_id($proxy);
        if (!isset(self::$slots[$id]) || !array_key_exists($name, self::$slots[$id])) {
            $value = RpcRuntime::callRust(self::requireEntityId($proxy), '__get', [$name]);
            self::$slots[$id][$name] = $value;
            self::$slotOrigins[$id][$name] = $value;
        }

        return self::$slots[$id][$name];
    }

    /** @param mixed $value */
    public static function set(object $proxy, string $name, $value): void
    {
        RpcRuntime::callRust(self::requireEntityId($proxy), '__set', [$name, $value]);
        $id = spl_object_id($proxy);
        if (isset(self::$slots[$id]) && array_key_exists($name, self::$slots[$id])) {
            self::$slots[$id][$name] = $value;
            self::$slotOrigins[$id][$name] = $value;
        }
    }

    public static function isset(object $proxy, string $name): bool
    {
        $id = spl_object_id($proxy);
        if (isset(self::$slots[$id]) && array_key_exists($name, self::$slots[$id])) {
            return isset(self::$slots[$id][$name]);
        }

        return RpcRuntime::callRust(self::requireEntityId($proxy), '__isset', [$name]);
    }

    public static function unset(object $proxy, string $name): void
    {
        $id = spl_object_id($proxy);
        unset(self::$slots[$id][$name], self::$slotOrigins[$id][$name]);
        RpcRuntime::callRust(self::requireEntityId($proxy), '__unset', [$name]);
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
                $entry = self::$proxiesByObjectId[$id] ?? null;
                if ($entry === null || $entry[0]->get() === null) {
                    continue;
                }
                foreach ($values as $name => $value) {
                    if ($value !== $origins[$id][$name]) {
                        RpcRuntime::callRust($entry[1], '__set', [$name, $value]);
                    }
                }
            }
        }
        foreach (self::$proxiesByEntityId as $entityId => [$reference, $id]) {
            if ($reference->get() === null) {
                unset(self::$proxiesByEntityId[$entityId]);
                if ((self::$proxiesByObjectId[$id][1] ?? null) === $entityId) {
                    unset(self::$proxiesByObjectId[$id]);
                }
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
