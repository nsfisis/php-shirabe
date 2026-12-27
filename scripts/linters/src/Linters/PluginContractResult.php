<?php

declare(strict_types=1);

namespace Shirabe\Lint\Linters;

use Shirabe\Lint\Linter;
use Shirabe\Lint\Support\FileFinder;
use Shirabe\Lint\Support\Paths;
use Shirabe\Lint\Support\RefHeader;

/**
 * Checks that the traits standing for the interfaces a plugin can implement return
 * `anyhow::Result` from every method the PHP interface declares: a PHP implementation answers
 * over RPC, and may throw.
 *
 * The interfaces are the ones the classifier report marks as interfaces Composer calls into
 * (direction `consumed` or `both`), so the set grows with the plugin surface. The trait is found
 * through the `//! ref:` header naming the interface's file, and a PHP method through its
 * snake-case name, with an arity suffix (`write2`) or a `#[php(name = "...")]` attribute.
 */
final class PluginContractResult implements Linter
{
    /**
     * Interfaces whose trait does not return `anyhow::Result` from every PHP method yet, with the
     * reason.
     *
     * @var array<string, string>
     */
    private const PENDING = [
        'Composer\IO\IOInterface' => 'the write methods are called from too many places to fail yet',
        'Composer\Package\PackageInterface' => 'the getters are called from too many places to fail yet',
        'Composer\Package\CompletePackageInterface' => 'the getters are called from too many places to fail yet',
        'Composer\Package\RootPackageInterface' => 'the getters are called from too many places to fail yet',
    ];

    /**
     * Interfaces that are not ported as a trait, with the reason.
     *
     * @var array<string, string>
     */
    private const NOT_TRAITS = [
        'Composer\DependencyResolver\Operation\OperationInterface' => 'ported as the closed enum `AnyOperation`',
    ];

    public function name(): string
    {
        return 'plugin_contract_result';
    }

    public function failureIntro(): string
    {
        return (
            "Found a method of an interface a plugin can implement that does not return `anyhow::Result`.\n"
            . 'A PHP implementation answers over RPC and may throw:'
        );
    }

    public function check(string $rootDir, array $excludes): array
    {
        $report = json_decode(
            (string) file_get_contents("{$rootDir}/scripts/plugin-class-classifier/report.json"),
            true,
            flags: JSON_THROW_ON_ERROR,
        );
        $traitFiles = $this->traitFiles($rootDir);

        $errors = [];
        $seen = [];
        foreach ($report['classes'] as $class) {
            if (
                $class['kind'] !== 'interface'
                || !in_array($class['direction'], ['consumed', 'both'], true)
                || !str_starts_with($class['fqcn'], 'Composer\\')
            ) {
                continue;
            }
            $fqcn = $class['fqcn'];
            $seen[] = $fqcn;
            if (isset(self::NOT_TRAITS[$fqcn])) {
                continue;
            }
            $phpFile = 'composer/src/' . str_replace('\\', '/', $fqcn) . '.php';
            $rustFile = $traitFiles[$phpFile] ?? null;
            if ($rustFile === null) {
                $errors[] = "{$fqcn}: no Rust file has a `//! ref: {$phpFile}` header";
                continue;
            }
            $relative = Paths::relativeTo($rootDir, $rustFile);
            if (in_array($relative, $excludes, true)) {
                continue;
            }
            $short = substr($fqcn, strrpos($fqcn, '\\') + 1);
            $methods = $this->traitMethods((string) file_get_contents($rustFile), $short);
            if ($methods === null) {
                $errors[] = "{$relative}: no `pub trait {$short}` for {$fqcn}";
                continue;
            }
            $violations = [];
            foreach ($this->phpMethods("{$rootDir}/{$phpFile}") as $phpMethod) {
                foreach ($methods as $method) {
                    if (!$this->stands_for($method, $phpMethod)) {
                        continue;
                    }
                    if (!preg_match('/^anyhow::Result</', $method['return'])) {
                        $violations[] =
                            "{$relative}:{$method['line']}: `{$short}::{$method['name']}` (PHP `{$phpMethod}`) returns `"
                            . ($method['return'] === '' ? '()' : $method['return'])
                            . '`';
                    }
                }
            }
            if (isset(self::PENDING[$fqcn])) {
                if ($violations === []) {
                    $errors[] =
                        "{$fqcn}: every method returns `anyhow::Result`; remove it from " . self::class . '::PENDING';
                }
                continue;
            }
            array_push($errors, ...$violations);
        }

        foreach ([...array_keys(self::PENDING), ...array_keys(self::NOT_TRAITS)] as $listed) {
            if (!in_array($listed, $seen, true)) {
                $errors[] = "{$listed}: listed in " . self::class . ' but not an interface a plugin implements';
            }
        }

        return $errors;
    }

    /**
     * The Rust files porting an upstream file, keyed by the upstream file their header names.
     *
     * @return array<string, string>
     */
    private function traitFiles(string $rootDir): array
    {
        $files = [];
        foreach (FileFinder::rustFiles($rootDir) as $path) {
            $first = fgets(fopen($path, 'r')) ?: '';
            if (preg_match(RefHeader::HEADER_RE, rtrim($first, "\n"), $m) && $m[1] === '//!') {
                $files[$m[2]] = $path;
            }
        }

        return $files;
    }

    /**
     * The method names the PHP interface declares.
     *
     * @return list<string>
     */
    private function phpMethods(string $path): array
    {
        preg_match_all('/\bfunction\s+&?\s*([A-Za-z_][A-Za-z0-9_]*)\s*\(/', (string) file_get_contents($path), $m);

        return $m[1];
    }

    /**
     * The methods of `pub trait $trait`, or null when the file defines no such trait.
     *
     * @return list<array{name: string, phpName: ?string, return: string, line: int}>|null
     */
    private function traitMethods(string $source, string $trait): ?array
    {
        if (!preg_match('/^pub trait ' . preg_quote($trait, '/') . '\b[^{]*\{/m', $source, $m, PREG_OFFSET_CAPTURE)) {
            return null;
        }
        $start = $m[0][1] + strlen($m[0][0]);
        $depth = 1;
        $end = $start;
        for ($i = $start; $i < strlen($source) && $depth > 0; $i++) {
            if ($source[$i] === '{') {
                $depth++;
            } elseif ($source[$i] === '}') {
                $depth--;
            }
            $end = $i;
        }
        $body = substr($source, $start, $end - $start);
        // Bodies of default methods are blanked out, so that only the signatures are matched.
        $body = $this->blankNestedBlocks($body);

        preg_match_all(
            '/((?:#\[[^\]]*\]\s*)*)(?:async\s+)?fn\s+([a-z_][a-z0-9_]*)\b(.*?)[;{]/s',
            $body,
            $matches,
            PREG_SET_ORDER | PREG_OFFSET_CAPTURE,
        );
        $methods = [];
        foreach ($matches as $match) {
            $signature = $match[3][0];
            $return = preg_match('/->\s*(.*)$/s', $signature, $r) ? trim(preg_replace('/\s+/', ' ', $r[1])) : '';
            $phpName = preg_match('/#\[php\([^\]]*\bname\s*=\s*"([^"]+)"/', $match[1][0], $n) ? $n[1] : null;
            $methods[] = [
                'name' => $match[2][0],
                'phpName' => $phpName,
                'return' => preg_replace('/\s*where\s.*$/s', '', $return),
                'line' => substr_count($source, "\n", 0, $start + $match[2][1]) + 1,
            ];
        }

        return $methods;
    }

    private function blankNestedBlocks(string $body): string
    {
        $out = '';
        $depth = 0;
        for ($i = 0; $i < strlen($body); $i++) {
            $c = $body[$i];
            if ($c === '{') {
                $out .= $depth === 0 ? '{' : ' ';
                $depth++;
                continue;
            }
            if ($c === '}') {
                $depth--;
                $out .= ' ';
                continue;
            }
            $out .= $depth === 0 || $c === "\n" ? $c : ' ';
        }

        return $out;
    }

    /** @param array{name: string, phpName: ?string, return: string, line: int} $method */
    private function stands_for(array $method, string $phpMethod): bool
    {
        if ($method['phpName'] !== null) {
            return $method['phpName'] === $phpMethod;
        }
        $snake = strtolower((string) preg_replace('/(?<=[a-z0-9])(?=[A-Z])/', '_', $phpMethod));

        return (bool) preg_match('/^' . preg_quote($snake, '/') . '\d*$/', $method['name']);
    }
}
