<?php

declare(strict_types=1);

namespace Shirabe\PluginStubGenerator;

use PhpParser\Node;
use PhpParser\Node\Expr\FuncCall;
use PhpParser\Node\Expr\Yield_;
use PhpParser\Node\Expr\YieldFrom;
use PhpParser\Node\Name;
use PhpParser\Node\Stmt\Class_;
use PhpParser\Node\Stmt\ClassLike;
use PhpParser\Node\Stmt\ClassMethod;
use PhpParser\Node\Stmt\Namespace_;
use PhpParser\Node\Stmt\Trait_;
use PhpParser\Node\Stmt\TraitUse;
use PhpParser\NodeFinder;
use PhpParser\NodeTraverser;
use PhpParser\NodeVisitor\NameResolver;
use PhpParser\ParserFactory;

/**
 * Turns the source of a dual class into the file the worker loads in its place: the real source
 * with a prologue at the start of each method that forwards the call to the Rust side when the
 * instance stands for a Rust entity (see docs/dev/dual-mode-classes.md).
 *
 * Every insertion sits on a line of the original and is wrapped in `MARK_OPEN` and `MARK_CLOSE`,
 * so line numbers stay the same and removing the marked spans gives the original back byte for
 * byte; `strip()` does that, and the build checks it against the Composer checkout.
 */
final class DualModeTransformer
{
    public const MARK_OPEN = '/*<shirabe>*/';
    public const MARK_CLOSE = '/*</shirabe>*/';

    /**
     * The property hooks a hook-mode class gets, on the line of its closing brace. On an instance
     * standing for a Rust entity, its declared properties are unset, so every access to them lands
     * here and goes to the Rust side; on a real instance, the hooks run only for an undefined or
     * inaccessible property, and reproduce what PHP does without them.
     */
    private const HOOKS =
        'public function &__get($name) { if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::get($this, $name); } \Shirabe\DualClassRuntime::checkAccess($this, $name); $value = $this->$name; return $value; } '
            . 'public function __set($name, $value) { if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::set($this, $name, $value); return; } \Shirabe\DualClassRuntime::checkAccess($this, $name); $this->$name = $value; } '
            . 'public function __isset($name) { if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::isset($this, $name); } return !\Shirabe\DualClassRuntime::declares($this, $name) && isset($this->$name); } '
            . 'public function __unset($name) { if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::unset($this, $name); return; } \Shirabe\DualClassRuntime::checkAccess($this, $name); unset($this->$name); }';

    /**
     * The methods that answer in the worker on a proxy too, with the prologue that does it.
     * `Composer::getLoop()` hands out the worker-side Loop built over the proxies of the services
     * the Rust-side Loop drives.
     */
    public const LOCAL_PROLOGUES = [
        'Composer\\PartialComposer::getLoop' => 'if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\LoopRegistry::loopFor($this, \Shirabe\DualClassRuntime::entityId($this), function () { return \Shirabe\DualClassRuntime::call($this, \'__shirabe_loop_services\', []); }); } ',
    ];

    /** Removes every insertion from a transformed file. */
    public static function strip(string $code): string
    {
        return (string) preg_replace(
            '{' . preg_quote(self::MARK_OPEN) . '.*?' . preg_quote(self::MARK_CLOSE) . '}s',
            '',
            $code,
        );
    }

    /**
     * @param string $code  the original source
     * @param string $fqcn  the class or trait it declares
     * @param bool   $hooks whether the class gets the property hooks
     * @return array{string, list<string>} the transformed source, and the traits the class uses
     */
    public static function transform(string $code, string $fqcn, bool $hooks): array
    {
        if (str_contains($code, self::MARK_OPEN) || str_contains($code, self::MARK_CLOSE)) {
            throw new GenerationError(["$fqcn: the source already holds an insertion marker"]);
        }
        $parser = (new ParserFactory())->createForNewestSupportedVersion();
        $ast = $parser->parse($code) ?? [];
        $tokens = $parser->getTokens();
        $traverser = new NodeTraverser();
        $traverser->addVisitor(new NameResolver(null, ['replaceNodes' => false]));
        $ast = $traverser->traverse($ast);
        $class = self::findClass($ast, $fqcn);
        $errors = [];
        $insertions = [];
        $finder = new NodeFinder();

        $traits = [];
        foreach ($class->stmts as $stmt) {
            if ($stmt instanceof TraitUse) {
                if ($stmt->adaptations !== []) {
                    $errors[] = "$fqcn adapts the methods of a trait, whose prologues name the methods as the trait declares them";
                }
                foreach ($stmt->traits as $trait) {
                    $traits[] = $trait->getAttribute('resolvedName')->toString();
                }
            }
        }
        $declared = [];
        foreach ($class->getMethods() as $method) {
            $name = $method->name->toString();
            $declared[strtolower($name)] = true;
            if ($method->stmts === null || !$method->isPublic() || $method->isStatic()) {
                continue;
            }
            $lname = strtolower($name);
            if ($lname === '__construct') {
                continue;
            }
            $where = "$fqcn::$name";
            if ($method->byRef) {
                $errors[] = "$where returns by reference, which cannot be forwarded";
                continue;
            }
            if (
                $finder->findFirst(
                    $method->stmts,
                    static fn(Node $n) => $n instanceof Yield_ || $n instanceof YieldFrom,
                ) !== null
            ) {
                $errors[] = "$where is a generator, which the prologue does not forward yet";
                continue;
            }
            $arityAware = false;
            foreach ($finder->findInstanceOf($method->stmts, FuncCall::class) as $call) {
                if (!$call->name instanceof Name) {
                    continue;
                }
                $function = strtolower($call->name->toString());
                if ($function === 'func_get_args') {
                    $errors[] = "$where calls func_get_args(), which the prologue does not forward yet";
                }
                if ($function === 'func_num_args') {
                    $arityAware = true;
                }
            }
            if ($lname === '__destruct') {
                $prologue = 'if (\Shirabe\DualClassRuntime::isProxy($this)) { return; }';
            } elseif (str_starts_with($lname, '__') && $lname !== '__tostring') {
                $errors[] = "$where is a magic method the prologue does not forward yet";
                continue;
            } else {
                $prologue = self::LOCAL_PROLOGUES[$where] ?? self::prologue($method, $arityAware);
            }
            $insertions[self::bodyOpen($tokens, $method, $where) + 1] = $prologue;
        }

        if ($hooks) {
            foreach (['__get', '__set', '__isset', '__unset'] as $hook) {
                if (isset($declared[$hook])) {
                    $errors[] = "$fqcn defines $hook, which a hook-mode class adds itself";
                }
            }
            $insertions[$class->getEndFilePos()] = self::HOOKS . ' ';
        }
        if ($errors !== []) {
            throw new GenerationError($errors);
        }

        krsort($insertions);
        foreach ($insertions as $position => $text) {
            $code = substr($code, 0, $position) . self::MARK_OPEN . $text . self::MARK_CLOSE . substr($code, $position);
        }

        return [$code, $traits];
    }

    /** @param array<Node> $ast */
    private static function findClass(array $ast, string $fqcn): ClassLike
    {
        foreach ($ast as $stmt) {
            if (!$stmt instanceof Namespace_) {
                continue;
            }
            $namespace = $stmt->name?->toString();
            foreach ($stmt->stmts as $inner) {
                if (($inner instanceof Class_ || $inner instanceof Trait_) && $inner->name !== null) {
                    $name = ($namespace === null ? '' : "$namespace\\") . $inner->name->toString();
                    if ($name === $fqcn) {
                        return $inner;
                    }
                }
            }
        }
        throw new GenerationError(["the source of $fqcn declares no class $fqcn"]);
    }

    /**
     * The file offset of the brace opening a method's body: the first `{` after its name, since
     * neither a parameter list nor a return type can hold one.
     *
     * @param list<\PhpParser\Token> $tokens
     */
    private static function bodyOpen(array $tokens, ClassMethod $method, string $where): int
    {
        for ($i = $method->name->getStartTokenPos(); $i <= $method->getEndTokenPos(); $i++) {
            if ($tokens[$i]->text === '{') {
                return $tokens[$i]->pos;
            }
        }
        throw new GenerationError(["$where: no body brace found"]);
    }

    private static function prologue(ClassMethod $method, bool $arityAware): string
    {
        $args = [];
        foreach ($method->params as $param) {
            $var = '$' . $param->var->name;
            $args[] = $param->variadic ? "...$var" : ($param->byRef ? "&$var" : $var);
        }
        $call =
            '\Shirabe\DualClassRuntime::call($this, '
            . var_export($method->name->toString(), true)
            . ', ['
            . implode(', ', $args)
            . ']'
            . ($arityAware ? ', \func_num_args()' : '')
            . ')';
        $returnType = $method->returnType;
        if ($returnType instanceof Node\Identifier && strtolower($returnType->toString()) === 'never') {
            throw new GenerationError(["{$method->name}: a never-returning method cannot be forwarded yet"]);
        }
        $type = $returnType instanceof Node\Identifier ? strtolower($returnType->toString()) : null;
        $forward = match ($type) {
            'void' => "$call; return;",
            default => "return $call;",
        };

        return 'if (\Shirabe\DualClassRuntime::isProxy($this)) { ' . $forward . ' } ';
    }
}
