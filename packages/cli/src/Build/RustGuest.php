<?php

declare(strict_types=1);

namespace Atoms\Cli\Build;

use Atoms\Errors\AtomsError;
use Atoms\Errors\ErrorCatalog;
use Atoms\Errors\ErrorCode;
use Symfony\Component\Filesystem\Path;

/** Inputs for the native packager. Compilation is a separate Cargo operation. */
final class RustGuest
{
    private function __construct(public readonly string $crateDir)
    {
    }

    public static function at(string $directory): ?self
    {
        if (!is_file($directory . '/atom.json') || !is_file($directory . '/Cargo.toml')) {
            return null;
        }

        return new self(Path::canonicalize($directory));
    }

    public function wasm(?string $explicit): string
    {
        if ($explicit !== null) {
            return Path::makeAbsolute($explicit, getcwd() ?: '.');
        }

        // A workspace member can share its enclosing workspace's target directory.
        // An explicit path also works with custom profiles and target directories.
        $customTarget = getenv('CARGO_TARGET_DIR');
        if (\is_string($customTarget) && $customTarget !== '') {
            return $this->releaseModule(Path::makeAbsolute($customTarget, getcwd() ?: '.') . '/wasm32-unknown-unknown/release');
        }

        $dir = realpath($this->crateDir) ?: $this->crateDir;
        while (true) {
            if (is_file($dir . '/Cargo.toml')) {
                $release = $dir . '/target/wasm32-unknown-unknown/release';
                if (is_dir($release)) {
                    return $this->releaseModule($release);
                }
            }
            $parent = \dirname($dir);
            if ($parent === $dir || file_exists($dir . '/.git')) {
                break;
            }
            $dir = $parent;
        }

        throw self::error('no release Wasm module found for ' . $this->crateDir
            . '. Compile the guest with cargo build --release --target wasm32-unknown-unknown, or select a compiled module with atoms build --wasm PATH');
    }

    private function releaseModule(string $release): string
    {
        $modules = [];
        if (is_dir($release)) {
            foreach (new \FilesystemIterator($release) as $file) {
                if ($file->isFile() && $file->getExtension() === 'wasm') {
                    $modules[] = $file->getPathname();
                }
            }
        }
        if (\count($modules) > 1) {
            // The guest macro embeds the exact descriptor bytes. Use them only
            // to select a workspace output. The packager validates the section and ABI.
            $descriptor = @file_get_contents($this->crateDir . '/atom.json');
            if ($descriptor === false || $descriptor === '') {
                throw self::error("could not read the Rust Atom descriptor in {$this->crateDir}");
            }
            $modules = array_filter($modules, static fn (string $path): bool => self::containsDescriptor($path, $descriptor));
        }
        if (\count($modules) === 1) {
            return array_values($modules)[0];
        }

        throw self::error("could not select one compiled Wasm module for {$this->crateDir} in {$release}. Compile the guest or use atoms build --root <crate> --wasm PATH");
    }

    private static function containsDescriptor(string $path, string $descriptor): bool
    {
        $stream = @fopen($path, 'rb');
        if ($stream === false) {
            throw self::error("could not read {$path}");
        }
        try {
            $tail = '';
            while (!feof($stream)) {
                $block = fread($stream, 65536);
                if ($block === false) {
                    throw self::error("could not read {$path}");
                }
                $window = $tail . $block;
                if (str_contains($window, $descriptor)) {
                    return true;
                }
                $tail = substr($window, -\strlen($descriptor));
            }
        } finally {
            fclose($stream);
        }

        return false;
    }

    public static function error(string $reason): AtomsError
    {
        return new AtomsError(ErrorCode::BundleRejected, ErrorCatalog::format(ErrorCode::BundleRejected, ['reason' => $reason]));
    }
}
