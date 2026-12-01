<?php

declare(strict_types=1);

namespace Atoms\Cli\Tests\Process;

use Atoms\Cli\Process\ProcessRunner;
use Atoms\Cli\Process\SymfonyProcessRunner;
use Atoms\Cli\Tests\TestCase;

final class SymfonyProcessRunnerTest extends TestCase
{
    public function testCredentialsReachOnlyTheChildThatExplicitlyReceivesThem(): void
    {
        $private = [...array_keys(ProcessRunner::CLOUDFLARE_AUTH_ENV), 'ATOMS_SHARED_SECRET', 'ATOMS_SHARED_SECRET_PREVIOUS'];
        $originals = [];
        foreach ([...$private, 'ATOMS_TEST_INHERITED'] as $key) {
            $originals[$key] = [getenv($key), $_SERVER[$key] ?? null];
            putenv($key . '=caller');
            $_SERVER[$key] = 'caller';
        }

        try {
            $runner = new SymfonyProcessRunner();
            // The child reports only success or failure, including on the foreground path.
            $check = <<<'PHP'
                $allowed = $argv[1];
                $keys = array_slice($argv, 2);
                foreach ($keys as $key) {
                    if (getenv($key) !== ($key === $allowed ? 'explicit' : false)) {
                        exit(1);
                    }
                }
                exit(getenv('ATOMS_TEST_INHERITED') === 'caller' ? 0 : 2);
                PHP;
            foreach (['run', 'runForeground'] as $method) {
                self::assertTrue($runner->$method([PHP_BINARY, '-r', $check, '--', '', ...$private])->ok());
                self::assertTrue($runner->$method(
                    [PHP_BINARY, '-r', $check, '--', 'CLOUDFLARE_API_TOKEN', ...$private],
                    env: ['CLOUDFLARE_API_TOKEN' => 'explicit'],
                )->ok());
            }
        } finally {
            foreach ($originals as $key => [$value, $serverValue]) {
                putenv($value === false ? $key : $key . '=' . $value);
                if ($serverValue === null) {
                    unset($_SERVER[$key]);
                } else {
                    $_SERVER[$key] = $serverValue;
                }
            }
        }
    }
}
