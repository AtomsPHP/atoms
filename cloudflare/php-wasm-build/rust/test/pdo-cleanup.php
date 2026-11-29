<?php
declare(strict_types=1);

namespace Atoms\Cf {
    // Controlled return values exercise the driver's cleanup of a rejected
    // reply. The separate DO test loads the production NativePdo function.
    function native_pdo(string $op, int $handle, ?string $sql = null): mixed
    {
        if ($GLOBALS['fetching'] ?? false) {
            throw new \LogicException("Reading a buffered row called the PHP bridge: $op");
        }
        if ($op === 'check') {
            return true;
        }
        if ($op === 'execute' && $sql === 'rows') {
            return ['columns' => ['a', 'b'], 'rows' => [['a' => 1, 'b' => 2], ['a' => 3, 'b' => 4]], 'rows_written' => 0];
        }
        if (isset($GLOBALS['leavingRequest'])) {
            echo 'PDO callback during shutdown: ', $op, "\n";
        }
        if ($sql === 'outer' || $sql === 'inner') {
            if ($sql === 'outer') {
                $GLOBALS['db']->exec('inner');
            }
            $error = new \PDOException('fixture');
            $error->errorInfo = ['HY000', 1, $sql === 'inner' ? $GLOBALS['message'] : 'outer failure'];
            throw $error;
        }
        return match ($op) {
            'open' => 1,
            'owns' => true,
            'begin', 'rollback' => \post_message_to_js('~' . $op),
            'exec' => new \InvalidReply($GLOBALS['db']),
        };
    }
}
namespace {
    final class InvalidReply
    {
        public function __construct(private PDO $db) {}
        public function __destruct()
        {
            $this->db->beginTransaction();
            echo 'resumed in destructor', "\n";
            $mode = file_get_contents('/fixture/mode');
            if ($mode === 'compile') {
                require '/fixture/compile.php';
            }
            if ($mode === 'oom') {
                ini_set('memory_limit', '8M');
                post_message_to_js('!large');
            }
            $this->db->rollBack();
        }
    }
    $db = new PDO('atoms:');
    $mode = file_get_contents('/fixture/mode');
    if ($mode === 'fetch') {
        $stmt = $db->query('rows');
        $GLOBALS['fetching'] = true;
        if ($stmt->fetch(PDO::FETCH_NUM) !== [1, 2]) {
            throw new LogicException('Incorrect buffered row');
        }
        Atoms\Cf\native_pdo_close_cursors();
        if ($stmt->fetchColumn() !== false) {
            throw new LogicException('Closed cursor exposed a buffered row');
        }
        $GLOBALS['fetching'] = false;
        echo 'fetched without a bridge callback', "\n";
        return;
    }
    if ($mode === 'diagnostics') {
        $message = str_repeat('xyz', 4); // Use a refcounted string so debug_zval_dump exposes ownership.
        $inspect = static function () use ($message): string {
            ob_start();
            debug_zval_dump($message);
            return ob_get_clean();
        };
        $db->setAttribute(PDO::ATTR_ERRMODE, PDO::ERRMODE_SILENT);
        $before = $inspect();
        $db->exec('outer');
        if ($db->errorInfo() !== ['HY000', 1, 'outer failure'] || $inspect() !== $before) {
            throw new LogicException('Replacing a nested SQL error retained its message.');
        }
        echo 'released nested diagnostic', "\n";
        return;
    }
    if ($mode === 'shutdown') {
        $db->beginTransaction();
        $GLOBALS['leavingRequest'] = true;
        echo 'leaving an open transaction', "\n";
        return;
    }
    try {
        $db->exec('invalid return fixture');
    } catch (PDOException $exception) {
        echo $exception->getMessage(), "\n";
    }
    echo 'returned to caller', "\n";
}
