<?php
declare(strict_types=1);

use Atoms\Cf\NativePdo;
use Atoms\Cf\SqlBridge;

foreach (['host', 'int64', 'BridgeSqlException', 'NamedParams', 'FetchMode', 'NativePdo', 'SqlBridge'] as $name) {
    require "/fixture/$name.php";
}

function park(mixed $result): string
{
    return post_message_to_js('~' . json_encode($result, JSON_THROW_ON_ERROR));
}

function failWithTrace(int $depth): never
{
    if ($depth > 0) {
        failWithTrace($depth - 1);
    }
    throw new RuntimeException('benchmark uncaught exception');
}

$bridge = new SqlBridge();
NativePdo::enter($bridge);
$pdo = new PDO('atoms:');
$result = PHP_VERSION;
while (true) {
    NativePdo::leave();
    $mode = park($result);
    NativePdo::enter($bridge);
    if ($mode === 'prepare') {
        $stmt = $pdo->query(
            'WITH RECURSIVE nums(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM nums WHERE i<256)
             SELECT i, i+1 AS b, i+2 AS c, i+3 AS d, i+4 AS e, i+5 AS f, i+6 AS g, i+7 AS h FROM nums ORDER BY i'
        );
        // Keep this turn and its cursor live. The client times only the subsequent fetch.
        if (park('prepared') !== 'fetch') {
            throw new LogicException('Expected fetch after prepare.');
        }
        $rows = 0;
        $sum = 0;
        while (($row = $stmt->fetch(PDO::FETCH_NUM)) !== false) {
            if (count($row) !== 8) {
                throw new LogicException('Incorrect column count.');
            }
            $sum += array_sum($row);
            ++$rows;
        }
        $result = [$rows, $sum];
    } elseif ($mode === 'warnings') {
        for ($i = 0; $i < 64; ++$i) {
            trigger_error('benchmark warning ' . $i, E_USER_WARNING);
        }
        $result = 'warned';
    } elseif ($mode === 'fatal') {
        failWithTrace(80);
    } else {
        throw new LogicException('Unknown benchmark operation.');
    }
}
