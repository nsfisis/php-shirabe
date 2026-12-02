<?php

namespace Shirabe;

/**
 * Maps the promise handles of the protocol (`Rpc\PromiseHandle`) to the promise objects of the
 * PHP code the worker runs. The embedder installs one in `RpcRuntime::$promiseRegistry`; without one, no
 * value crosses as a promise.
 */
interface PromiseRegistryInterface
{
    /** The handle `$value` crosses as, or null when it is not a promise. */
    public function handleFor(object $value): ?Rpc\PromiseHandle;

    /** The promise standing for a promise id that arrived in a frame. */
    public function promiseFor(int $id): object;
}
