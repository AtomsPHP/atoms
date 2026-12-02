<?php

declare(strict_types=1);

namespace Atoms\Cli\Cloudflare;

use Atoms\Cli\Build\Builder;
use Atoms\Cli\Build\BuildSources;
use Atoms\Cli\Build\RustPackager;
use Atoms\Cli\Config\AtomsJson;
use Atoms\Cli\Process\ProcessRunner;
use Atoms\Cli\Process\SymfonyProcessRunner;
use Atoms\Errors\AtomsError;
use Atoms\Errors\ErrorCatalog;
use Atoms\Errors\ErrorCode;

/**
 * Stage an `atoms build` bundle into the Worker project, ready for
 * `wrangler deploy`.
 *
 * The translation itself lives in the Worker tree
 * (`scripts/bundle-from-cli.mjs`) rather than here, deliberately: composing the
 * guest filesystem needs the `Atoms\Cf` runtime and the verbatim `atoms/core`
 * sources, which are the Worker's own and version with it. A PHP CLI that
 * carried its own copy of those would be a second source of truth for the
 * runtime — and the first thing to drift.
 */
final class BundleStager
{
    public const SCRIPT = 'scripts/bundle-from-cli.mjs';
    public const OUTPUT = 'src/bundle.generated.js';

    private const TIMEOUT_SECONDS = 120.0;

    private readonly ProcessRunner $runner;

    public function __construct(?ProcessRunner $runner = null)
    {
        $this->runner = $runner ?? new SymfonyProcessRunner();
    }

    /** Read the version header written by writeBundleModule() without loading the customer bundle. */
    public static function stagedPhpVersion(CloudflareTarget $target): ?string
    {
        $header = @file_get_contents($target->workerDir . '/' . self::OUTPUT, false, null, 0, 160);
        if ($header === false || preg_match('~\A(?:// Atoms Worker Rust ABI 1\r?\n)?// Atoms Worker PHP (\d+\.\d+\.\d+)\r?\n~', $header, $matches) !== 1) {
            return null;
        }

        return $matches[1];
    }

    /** @return array<string, string> Runtime labels and exact versions recorded by the staged entry. */
    public static function stagedRuntimeVersions(CloudflareTarget $target, string $selectedPhp): array
    {
        $header = (string) @file_get_contents($target->workerDir . '/' . self::OUTPUT, false, null, 0, 160);
        $versions = [];
        $reason = null;
        if (preg_match('~\A// Atoms Worker Rust ABI (\d+)\r?\n~', $header, $abi) === 1) {
            $installed = @file_get_contents($target->workerDir . '/release/rust-abi');
            if ($abi[1] !== '1' || $installed === false || trim($installed) !== $abi[1]) {
                $reason = 'The staged Rust ABI ' . $abi[1] . ' is incompatible with the installed Worker.';
            }
            $versions['Rust ABI'] = $abi[1];
            $header = substr($header, \strlen($abi[0]));
        }
        if (preg_match('~\A// Atoms Worker PHP (\d+\.\d+\.\d+)\r?\n~', $header, $php) === 1) {
            $versions['PHP'] = $php[1];
            if (!str_starts_with($php[1], $selectedPhp . '.')) {
                $reason = "It runs PHP {$php[1]} and atoms.json selects PHP {$selectedPhp}.";
            }
        } elseif ($versions === [] || str_starts_with($header, '// Atoms Worker PHP ')) {
            $reason = self::OUTPUT . ' is missing or has no supported Worker version header.';
        }
        if ($reason !== null) {
            throw new AtomsError(ErrorCode::StagedBundleIncompatible, ErrorCatalog::format(
                ErrorCode::StagedBundleIncompatible, ['reason' => $reason],
            ));
        }

        return $versions;
    }

    /** @return array{?string, ?string, list<string>} Saved inputs for Rust-only or mixed staging. */
    public function buildRustSources(AtomsJson $config, Builder $builder): array
    {
        $sources = BuildSources::configured($config);
        if ($sources->rust === []) {
            return [null, null, []];
        }
        $outDir = $config->rootDir . '/.atoms/build';
        $packager = new RustPackager($this->runner);
        $artifacts = [];
        foreach ($sources->rust as $guest) {
            $artifacts[] = $packager->build($guest, null, $outDir);
        }
        $php = $sources->php !== null ? $builder->build($sources->php, $outDir) : null;

        return [$php?->bundlePath, $php?->manifestPath, $artifacts];
    }

    /**
     * Stage a new graph under the Worker lock held by the command.
     *
     * @param non-empty-list<string> $artifacts
     */
    public function stageRust(CloudflareTarget $target, array $artifacts, ?string $bundlePath, ?string $manifestPath): void
    {
        $command = ['stage', ...$artifacts, '--worker', $target->workerDir];
        $temporary = null;
        try {
            if ($bundlePath !== null && $manifestPath !== null) {
                $directory = realpath($target->workerDir . '/src');
                if ($directory === false || !is_dir($directory)) {
                    throw new AtomsError(ErrorCode::WorkerDirectoryInvalid, ErrorCatalog::format(ErrorCode::WorkerDirectoryInvalid, [
                        'environment' => $target->environment, 'reason' => 'Worker src directory is missing',
                    ]));
                }
                $temporary = @tempnam($directory, '.atoms-php-');
                if ($temporary === false || \dirname($temporary) !== $directory) {
                    throw new AtomsError(ErrorCode::BundleRejected, ErrorCatalog::format(ErrorCode::BundleRejected, [
                        'reason' => 'could not create a temporary PHP bundle in the Worker src directory',
                    ]));
                }
                // Generate next to the final module to preserve relative loader imports.
                // The packager installs the entry only after all artifacts validate.
                $this->stagePhp($target, $bundlePath, $manifestPath, $temporary);
                $command[] = '--php';
                $command[] = $temporary;
            }
            (new RustPackager($this->runner))->run($command, $target->workerDir);
        } finally {
            if (\is_string($temporary) && is_file($temporary)) {
                unlink($temporary);
            }
        }
    }

    /**
     * @return string the absolute path of the generated Worker bundle module
     *
     * @throws AtomsError E076 when the Worker project cannot stage a bundle,
     *                    E074 when the staging script itself fails
     */
    public function stage(CloudflareTarget $target, string $bundlePath, string $manifestPath): string
    {
        $this->stagePhp($target, $bundlePath, $manifestPath, self::OUTPUT);

        return $target->workerDir . '/' . self::OUTPUT;
    }

    private function stagePhp(CloudflareTarget $target, string $bundlePath, string $manifestPath, string $output): void
    {
        $target->assertWorkerDir();

        $script = $target->workerDir . '/' . self::SCRIPT;
        if (!is_file($script)) {
            throw new AtomsError(
                ErrorCode::WorkerDirectoryInvalid,
                ErrorCatalog::format(ErrorCode::WorkerDirectoryInvalid, [
                    'environment' => $target->environment,
                    'reason' => self::SCRIPT . " is missing from {$target->workerDir}",
                ]),
            );
        }

        $node = $this->runner->which('node');
        if ($node === null) {
            throw new AtomsError(
                ErrorCode::WorkerDirectoryInvalid,
                ErrorCatalog::format(ErrorCode::WorkerDirectoryInvalid, [
                    'environment' => $target->environment,
                    'reason' => 'node was not found on PATH, and the Worker bundle is built by a Node script',
                ]),
            );
        }

        $result = $this->runner->run(
            [$node, $script, $bundlePath, $manifestPath, $output],
            $target->workerDir,
            [],
            self::TIMEOUT_SECONDS,
        );

        if (!$result->ok()) {
            $diagnostic = trim($result->stderr . "\n" . $result->stdout);
            if (preg_match(
                '/ATOMS-E043: Bundle was built against atoms\/core (?<built>[^,\s]+), but this runtime supports (?<supported>\^\d+\.\d+(?:\.\d+)?)\./',
                $diagnostic,
                $match,
            ) === 1) {
                throw new AtomsError(
                    ErrorCode::CoreVersionUnsupported,
                    ErrorCatalog::format(ErrorCode::CoreVersionUnsupported, [
                        'built' => trim($match['built'], '"'),
                        'supported' => $match['supported'],
                    ]),
                );
            }

            // The script reports precisely what it could not reconcile
            // (a manifest/bundle mismatch, a missing file); surface that rather
            // than replacing it with a generic message.
            throw new AtomsError(
                ErrorCode::WranglerFailed,
                ErrorCatalog::format(ErrorCode::WranglerFailed, [
                    'command' => 'bundle-from-cli',
                    'status' => (string) $result->exitCode,
                ]) . "\n" . $diagnostic,
            );
        }
    }
}
