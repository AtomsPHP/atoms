<?php

declare(strict_types=1);

namespace Atoms\Cli\Process;

use Symfony\Component\Process\ExecutableFinder;
use Symfony\Component\Process\Process;

/**
 * Real process execution via symfony/process. Ordinary children inherit the
 * caller environment with platform credentials removed. Wrangler supplies
 * its credentials explicitly.
 */
final class SymfonyProcessRunner implements ProcessRunner
{
    private const CHILD_ENV = [
        ...ProcessRunner::CLOUDFLARE_AUTH_ENV,
        'ATOMS_SHARED_SECRET' => false,
        'ATOMS_SHARED_SECRET_PREVIOUS' => false,
    ];

    public function run(array $command, ?string $cwd = null, array $env = [], ?float $timeout = null, ?string $stdin = null): ProcessResult
    {
        $process = new Process($command, $cwd, [...self::CHILD_ENV, ...$env], $stdin, $timeout);
        $process->run();

        return new ProcessResult(
            $process->getExitCode() ?? 1,
            $process->getOutput(),
            $process->getErrorOutput(),
        );
    }

    public function runForeground(array $command, ?string $cwd = null, array $env = []): ProcessResult
    {
        // No timeout: the caller ends this by interrupting it.
        $process = new Process($command, $cwd, [...self::CHILD_ENV, ...$env], null, null);
        $process->run(static function (string $type, string $buffer): void {
            fwrite($type === Process::ERR ? \STDERR : \STDOUT, $buffer);
        });

        return new ProcessResult($process->getExitCode() ?? 1, '', '');
    }

    public function which(string $binary): ?string
    {
        return (new ExecutableFinder())->find($binary);
    }
}
