<?php

declare(strict_types=1);

namespace Shirabe\Lint\Linters;

use Shirabe\Lint\Linter;

/**
 * Checks that the lists both halves of the PHP worker boundary keep agree:
 *
 * - the frame tags of `crates/shirabe-php-rpc/src/frame.rs` and of `Shirabe\RpcRuntime`;
 * - the state of the exception classes: what `Shirabe\ComposerEntryPoints::THROWABLE_PROPERTIES`
 *   records of a class is what `revive` in `crates/shirabe/src/php_worker/throwable.rs` reads
 *   back, and a class `revive` reads state of inherits it from a class the list names.
 */
final class RpcSharedLists implements Linter
{
    private const FRAME_RS = 'crates/shirabe-php-rpc/src/frame.rs';
    private const RPC_RUNTIME_PHP = 'crates/shirabe-php-rpc/php/runtime/Shirabe/RpcRuntime.php';
    private const ENTRY_POINTS_PHP = 'crates/shirabe/php/runtime/Shirabe/ComposerEntryPoints.php';
    private const THROWABLE_RS = 'crates/shirabe/src/php_worker/throwable.rs';

    /** Where the sources of a namespace's classes are in the Composer checkout. */
    private const SOURCE_ROOTS = [
        'Composer\\' => 'composer/src/Composer/',
        'Symfony\\Component\\Console\\' => 'composer/vendor/symfony/console/',
    ];

    public function name(): string
    {
        return 'rpc_shared_lists';
    }

    public function failureIntro(): string
    {
        return 'Found a list the two sides of the PHP worker boundary disagree on:';
    }

    public function check(string $rootDir, array $excludes): array
    {
        return [...$this->checkFrameTags($rootDir), ...$this->checkThrowableProperties($rootDir)];
    }

    /** @return list<string> */
    private function checkFrameTags(string $rootDir): array
    {
        preg_match_all(
            '/^pub const TAG_([A-Z_]+): u8 = (0x[0-9a-fA-F]+);/m',
            (string) file_get_contents("{$rootDir}/" . self::FRAME_RS),
            $rust,
            PREG_SET_ORDER
        );
        preg_match_all(
            '/^\s*private const TAG_([A-Z_]+) = (0x[0-9a-fA-F]+);/m',
            (string) file_get_contents("{$rootDir}/" . self::RPC_RUNTIME_PHP),
            $php,
            PREG_SET_ORDER
        );
        $rustTags = array_column($rust, 2, 1);
        $phpTags = array_column($php, 2, 1);
        $errors = [];
        foreach ($rustTags + $phpTags as $name => $_) {
            $r = isset($rustTags[$name]) ? hexdec($rustTags[$name]) : null;
            $p = isset($phpTags[$name]) ? hexdec($phpTags[$name]) : null;
            if ($r !== $p) {
                $errors[] =
                    "frame tag TAG_{$name}: "
                    . self::FRAME_RS
                    . ' has '
                    . ($r === null ? 'none' : $rustTags[$name])
                    . ', '
                    . self::RPC_RUNTIME_PHP
                    . ' has '
                    . ($p === null ? 'none' : $phpTags[$name]);
            }
        }

        return $errors;
    }

    /** @return list<string> */
    private function checkThrowableProperties(string $rootDir): array
    {
        $recorded = $this->recordedProperties((string) file_get_contents("{$rootDir}/" . self::ENTRY_POINTS_PHP));
        $read = $this->readProperties((string) file_get_contents("{$rootDir}/" . self::THROWABLE_RS));
        $errors = [];
        foreach ($recorded as $class => $names) {
            if (!isset($read[$class])) {
                $errors[] =
                    "{$class}: " . self::ENTRY_POINTS_PHP . ' records its state, but `revive` does not rebuild it';
                continue;
            }
            $missing = array_diff($names, $read[$class]);
            if ($missing !== []) {
                $errors[] = "{$class}: `revive` does not read " . implode(', ', $missing);
            }
        }
        foreach ($read as $class => $names) {
            $inherited = [];
            foreach ($this->classAndAncestors($rootDir, $class) as $ancestor) {
                array_push($inherited, ...$recorded[$ancestor] ?? []);
            }
            $unrecorded = array_diff($names, $inherited);
            if ($unrecorded !== []) {
                $errors[] =
                    "{$class}: `revive` reads "
                    . implode(', ', $unrecorded)
                    . ', which '
                    . self::ENTRY_POINTS_PHP
                    . ' does not record for it or a class it extends';
            }
        }

        return $errors;
    }

    /**
     * The property names `THROWABLE_PROPERTIES` lists for each class.
     *
     * @return array<string, list<string>>
     */
    private function recordedProperties(string $source): array
    {
        if (!preg_match('/const THROWABLE_PROPERTIES = \[(.*?)\n\s*\];/s', $source, $m)) {
            return [];
        }
        preg_match_all("/'([^']+)' => \[([^\]]*)\]/", $m[1], $entries, PREG_SET_ORDER);
        $recorded = [];
        foreach ($entries as [, $class, $names]) {
            preg_match_all("/'([^']+)'/", $names, $n);
            $recorded[str_replace('\\\\', '\\', $class)] = $n[1];
        }

        return $recorded;
    }

    /**
     * The property names each arm of `revive`'s match on the class name reads.
     *
     * @return array<string, list<string>>
     */
    private function readProperties(string $source): array
    {
        $start = strpos($source, 'fn revive(');
        if ($start === false) {
            return [];
        }
        $read = [];
        $class = null;
        foreach (explode("\n", substr($source, $start)) as $line) {
            if (preg_match('/^\s{8}br?"([^"]+)" =>/', $line, $m)) {
                $class = $m[1];
                $read[$class] ??= [];
            } elseif (preg_match('/^\s{4}\}\)$/', $line) || preg_match('/^\}$/', $line)) {
                break;
            }
            if ($class !== null && preg_match_all('/(?:property|byte_strings)\(BStr::new\("([^"]+)"\)\)/', $line, $n)) {
                array_push($read[$class], ...$n[1]);
            }
        }

        return array_filter($read, static fn(array $names): bool => $names !== []);
    }

    /**
     * `$class` and the classes it extends, as far as the Composer checkout holds their sources.
     *
     * @return list<string>
     */
    private function classAndAncestors(string $rootDir, string $class): array
    {
        $chain = [];
        while ($class !== null && !in_array($class, $chain, true)) {
            $chain[] = $class;
            $class = $this->parentOf($rootDir, $class);
        }

        return $chain;
    }

    private function parentOf(string $rootDir, string $class): ?string
    {
        foreach (self::SOURCE_ROOTS as $prefix => $dir) {
            if (!str_starts_with($class, $prefix)) {
                continue;
            }
            $path = "{$rootDir}/{$dir}" . str_replace('\\', '/', substr($class, strlen($prefix))) . '.php';
            $source = is_file($path) ? (string) file_get_contents($path) : '';
            if (!preg_match('/\bclass\s+\w+\s+extends\s+\\\\?([\w\\\\]+)/', $source, $m)) {
                return null;
            }
            $parent = $m[1];
            if (str_contains($parent, '\\')) {
                return $parent;
            }
            if (preg_match('/^use\s+([\w\\\\]+\\\\' . preg_quote($parent, '/') . ');/m', $source, $u)) {
                return $u[1];
            }
            if (preg_match('/^namespace\s+([\w\\\\]+);/m', $source, $ns)) {
                return "{$ns[1]}\\{$parent}";
            }

            return $parent;
        }

        return null;
    }
}
