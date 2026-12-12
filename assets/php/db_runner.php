<?php

$__root = $argv[1] ?? getcwd();
$__req = json_decode(base64_decode($argv[2] ?? ''), true) ?: [];
chdir($__root);
define('LARAVEL_START', microtime(true));
require $__root.'/vendor/autoload.php';
$__app = require $__root.'/bootstrap/app.php';
$__app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();

use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

function tusk_out(array $data): void
{
    fwrite(STDOUT, "\x1eJSON\n".json_encode($data, JSON_INVALID_UTF8_SUBSTITUTE | JSON_PARTIAL_OUTPUT_ON_ERROR | JSON_UNESCAPED_UNICODE)."\n");
}

function tusk_cell($v)
{
    if ($v === null || is_bool($v) || is_int($v) || is_float($v)) {
        return $v;
    }
    if (is_resource($v)) {
        $v = stream_get_contents($v);
    }
    $s = (string) $v;
    if (!mb_check_encoding($s, 'UTF-8')) {
        return '0x'.bin2hex(substr($s, 0, 64)).(strlen($s) > 64 ? '…' : '');
    }
    return mb_strlen($s) > 2000 ? mb_substr($s, 0, 2000).'…' : $s;
}

function tusk_rows(array $rows): array
{
    $columns = [];
    $out = [];
    foreach ($rows as $row) {
        $row = (array) $row;
        if (!$columns) {
            $columns = array_keys($row);
        }
        $out[] = array_map('tusk_cell', array_values($row));
    }
    return [$columns, $out];
}

try {
    $conn = DB::connection($__req['connection'] ?? null);
    $op = $__req['op'] ?? 'tables';
    $info = ['connection' => $conn->getName(), 'driver' => $conn->getDriverName(), 'database' => $conn->getDatabaseName()];
    if ($op === 'tables') {
        $tables = [];
        if (method_exists(Schema::connection($conn->getName()), 'getTables')) {
            foreach (Schema::connection($conn->getName())->getTables() as $t) {
                $name = $t['name'];
                if (!empty($t['schema']) && !in_array($t['schema'], ['public', 'main', $info['database']], true)) {
                    $name = $t['schema'].'.'.$t['name'];
                }
                $tables[] = ['name' => $name, 'size' => $t['size'] ?? null, 'comment' => $t['comment'] ?? null];
            }
        } else {
            foreach (Schema::connection($conn->getName())->getAllTables() as $t) {
                $tables[] = ['name' => array_values((array) $t)[0], 'size' => null, 'comment' => null];
            }
        }
        usort($tables, fn ($a, $b) => strcmp($a['name'], $b['name']));
        tusk_out(['ok' => true, 'info' => $info, 'tables' => $tables]);
    } elseif ($op === 'rows') {
        $table = $__req['table'];
        $limit = (int) ($__req['limit'] ?? 100);
        $offset = (int) ($__req['offset'] ?? 0);
        $columns = [];
        try {
            foreach (Schema::connection($conn->getName())->getColumns($table) as $c) {
                $columns[] = ['name' => $c['name'], 'type' => $c['type'] ?? ($c['type_name'] ?? ''), 'nullable' => (bool) ($c['nullable'] ?? false), 'default' => $c['default'] ?? null];
            }
        } catch (Throwable) {
        }
        $q = $conn->table($table);
        if (!empty($__req['order'])) {
            $q->orderBy($__req['order'], ($__req['desc'] ?? false) ? 'desc' : 'asc');
        }
        $total = (clone $q)->count();
        $t = microtime(true);
        [$names, $rows] = tusk_rows($q->offset($offset)->limit($limit)->get()->all());
        if (!$names) {
            $names = array_column($columns, 'name');
        }
        tusk_out(['ok' => true, 'info' => $info, 'columns' => $names, 'schema' => $columns, 'rows' => $rows, 'total' => $total, 'ms' => round((microtime(true) - $t) * 1000, 1)]);
    } elseif ($op === 'query') {
        $sql = trim($__req['sql'] ?? '');
        $t = microtime(true);
        if (preg_match('/^\s*(select|with|show|explain|pragma|describe|desc|values|table)\b/i', $sql)) {
            [$names, $rows] = tusk_rows($conn->select($sql));
            $more = count($rows) > 1000;
            tusk_out(['ok' => true, 'info' => $info, 'columns' => $names, 'rows' => array_slice($rows, 0, 1000), 'total' => count($rows), 'truncated' => $more, 'ms' => round((microtime(true) - $t) * 1000, 1)]);
        } else {
            $affected = $conn->affectingStatement($sql);
            tusk_out(['ok' => true, 'info' => $info, 'affected' => $affected, 'ms' => round((microtime(true) - $t) * 1000, 1)]);
        }
    }
} catch (Throwable $e) {
    tusk_out(['ok' => false, 'error' => get_class($e).': '.$e->getMessage()]);
}
