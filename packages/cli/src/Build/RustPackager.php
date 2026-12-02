<?php

declare(strict_types=1);

namespace Atoms\Cli\Build;

use Atoms\Cli\Process\ProcessRunner;
use Atoms\Cli\Process\SymfonyProcessRunner;
use Atoms\Errors\AtomsError;
use Atoms\Errors\ErrorCode;

final class RustPackager
{
    public function __construct(private readonly ProcessRunner $runner = new SymfonyProcessRunner())
    {
    }

    public function build(RustGuest $guest, ?string $wasm, string $outDir): string
    {
        $module = $guest->wasm($wasm);
        if (!is_dir($outDir) && !@mkdir($outDir, 0777, true) && !is_dir($outDir)) {
            throw RustGuest::error("could not create output directory {$outDir}");
        }
        $artifact = $outDir . '/' . basename($guest->crateDir) . '.atmr';
        $this->run(['pack', '--', $guest->crateDir . '/atom.json', $module, $artifact]);

        return $artifact;
    }

    /** Run the packager's source checks against current inputs without replacing a saved artifact. */
    public function check(RustGuest $guest, ?string $wasm): void
    {
        $module = $guest->wasm($wasm);
        $scratch = tempnam(sys_get_temp_dir(), 'atoms-validate-');
        if ($scratch === false) {
            throw RustGuest::error('could not create temporary artifact for validation');
        }
        try {
            $this->run(['pack', '--', $guest->crateDir . '/atom.json', $module, $scratch]);
        } finally {
            unlink($scratch);
        }
    }

    /** @param list<string> $arguments */
    public function run(array $arguments, ?string $cwd = null): void
    {
        $binary = $this->runner->which('atoms-packager');
        if ($binary === null) {
            throw RustGuest::error('atoms-packager is missing from PATH. Install the matching atoms-packager release');
        }

        $result = $this->runner->run([$binary, ...$arguments], $cwd, [], 120.0);
        if (!$result->ok()) {
            $diagnostic = trim($result->stderr);
            if (str_starts_with($diagnostic, ErrorCode::BundleRejected->value . ':')) {
                throw new AtomsError(ErrorCode::BundleRejected, $diagnostic);
            }
            throw RustGuest::error($diagnostic !== '' ? $diagnostic : 'atoms-packager exited with status ' . $result->exitCode);
        }
    }
}
