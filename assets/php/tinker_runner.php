<?php

declare(strict_types=0);

$__root = $argv[1] ?? getcwd();
$__code = base64_decode($argv[2] ?? '');
chdir($__root);
define('LARAVEL_START', microtime(true));
require $__root.'/vendor/autoload.php';
$__app = require $__root.'/bootstrap/app.php';
$__app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();

$__dump = function ($value): string {
    $cloner = new Symfony\Component\VarDumper\Cloner\VarCloner();
    $cloner->setMaxItems(200);
    $dumper = new Symfony\Component\VarDumper\Dumper\CliDumper(null, null, Symfony\Component\VarDumper\Dumper\AbstractDumper::DUMP_LIGHT_ARRAY);
    $dumper->setColors(false);
    return rtrim((string) $dumper->dump($cloner->cloneVar($value), true));
};

$__factory = new PhpParser\ParserFactory();
$__parser = method_exists($__factory, 'createForNewestSupportedVersion')
    ? $__factory->createForNewestSupportedVersion()
    : $__factory->create(PhpParser\ParserFactory::PREFER_PHP7);
$__printer = new PhpParser\PrettyPrinter\Standard();

$__src = $__code;
$__offset = 1;
if (!str_starts_with(ltrim($__src), '<?php')) {
    $__src = "<?php\n".$__src;
    $__offset = 2;
}
if (!preg_match('/;\s*$|}\s*$/', $__src)) {
    $__src .= ';';
}

$__semi = function (string $src): string {
    $lines = explode("\n", $src);
    $count = count($lines);
    for ($i = 1; $i < $count; $i++) {
        $cur = rtrim($lines[$i]);
        if ($cur === '' || !preg_match('/[\w)\]\'"]$/', $cur) || str_starts_with(ltrim($cur), '//') || str_starts_with(ltrim($cur), '#')) {
            continue;
        }
        $next = '';
        for ($j = $i + 1; $j < $count; $j++) {
            if (trim($lines[$j]) !== '') {
                $next = ltrim($lines[$j]);
                break;
            }
        }
        if ($next !== '' && preg_match('/^(->|\?->|::|\.|\)|\]|\?|:|&&|\|\||\+|-|\*|\/|=|,|\{|else|catch|finally)/', $next)) {
            continue;
        }
        $lines[$i] = $cur.';';
    }
    return implode("\n", $lines);
};

try {
    $__stmts = $__parser->parse($__src) ?? [];
} catch (PhpParser\Error $__e) {
    try {
        $__stmts = $__parser->parse($__semi($__src)) ?? [];
    } catch (PhpParser\Error) {
        fwrite(STDOUT, "\x1eERR Parse error: ".$__e->getMessage()."\n");
        exit(0);
    }
}

foreach ($__stmts as $__stmt) {
    $__line = $__stmt->getStartLine() - $__offset;
    fwrite(STDOUT, "\x1eLINE ".$__line."\n");
    $__t = microtime(true);
    try {
        if ($__stmt instanceof PhpParser\Node\Stmt\Expression) {
            $__result = eval('return '.$__printer->prettyPrintExpr($__stmt->expr).';');
            $__ms = round((microtime(true) - $__t) * 1000, 1);
            fwrite(STDOUT, "\n\x1eRES ".$__ms."\n".$__dump($__result)."\n\x1eEND\n");
        } else {
            eval($__printer->prettyPrint([$__stmt]));
        }
    } catch (Throwable $__e) {
        $__where = str_contains($__e->getFile(), "eval()'d") ? '' : ' at '.str_replace($__root.'/', '', $__e->getFile()).':'.$__e->getLine();
        fwrite(STDOUT, "\n\x1eERR ".get_class($__e).': '.$__e->getMessage().$__where."\n");
        break;
    }
}
