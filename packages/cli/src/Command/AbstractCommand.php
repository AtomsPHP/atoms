<?php

declare(strict_types=1);

namespace Atoms\Cli\Command;

use Atoms\Cli\Build\BuildSources;
use Atoms\Cli\Build\RustGuest;
use Atoms\Cli\Cloudflare\CloudflareTarget;
use Atoms\Cli\Config\AtomsJson;
use Atoms\Errors\AtomsError;
use Atoms\Errors\ErrorCatalog;
use Atoms\Errors\ErrorCode;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Filesystem\Path;

/**
 * Base for every `atoms` command: resolves the repo root (an explicit --root, or
 * the current working directory) and loads the atoms.json anchor from it.
 */
abstract class AbstractCommand extends Command
{
    protected function configure(): void
    {
        $this->addOption('root', null, InputOption::VALUE_REQUIRED, 'Repository root (defaults to the current directory)');
    }

    protected function configureBundleOptions(): void
    {
        $this->addOption('bundle', null, InputOption::VALUE_REQUIRED, 'Use a prebuilt PHP bundle');
        $this->addOption('manifest', null, InputOption::VALUE_REQUIRED, 'Manifest for --bundle (default: manifest.json beside it)');
        $this->addOption('rust-bundle', null, InputOption::VALUE_REQUIRED | InputOption::VALUE_IS_ARRAY, 'Include a precompiled Rust Atom artifact (repeat for each type)');
    }

    /** @return array{?string, ?string, list<string>} Absolute PHP bundle, PHP manifest and Rust artifact paths. */
    protected static function bundlePaths(InputInterface $input): array
    {
        $cwd = getcwd() ?: '.';
        $bundle = self::stringOption($input, 'bundle');
        $manifest = self::stringOption($input, 'manifest');
        if ($manifest !== null && $bundle === null) {
            throw new AtomsError(ErrorCode::ManifestWithoutBundle, ErrorCatalog::format(ErrorCode::ManifestWithoutBundle));
        }
        if ($bundle !== null) {
            $bundle = Path::makeAbsolute($bundle, $cwd);
            $manifest = $manifest !== null ? Path::makeAbsolute($manifest, $cwd) : Path::join(\dirname($bundle), 'manifest.json');
        }
        $artifacts = [];
        foreach ((array) $input->getOption('rust-bundle') as $path) {
            if (!\is_string($path) || $path === '') {
                throw new AtomsError(ErrorCode::BundleRejected, ErrorCatalog::format(ErrorCode::BundleRejected, [
                    'reason' => '--rust-bundle requires an artifact path',
                ]));
            }
            $artifacts[] = Path::makeAbsolute($path, $cwd);
        }

        return [$bundle, $manifest, $artifacts];
    }

    protected function rootDir(InputInterface $input): string
    {
        $root = $input->getOption('root');
        if (\is_string($root) && $root !== '') {
            return Path::makeAbsolute($root, getcwd() ?: '.');
        }

        $cwd = getcwd();

        return $cwd === false ? '.' : $cwd;
    }

    protected function atomsJson(InputInterface $input): AtomsJson
    {
        return AtomsJson::locate($this->rootDir($input));
    }

    protected function buildSources(InputInterface $input): BuildSources
    {
        $source = BuildSources::locate($this->rootDir($input));
        if ($input->getOption('wasm') !== null && \count($source->rust) !== 1) {
            throw RustGuest::error('--wasm requires one Rust Atom crate with atom.json and Cargo.toml. Select the crate with --root');
        }

        return $source;
    }

    /**
     * Print the resolved configuration and where each value came from, before
     * the command does anything with it.
     *
     * Four sources can supply a setting — a flag, the caller's environment,
     * `.env.atoms.<environment>`, atoms.json — and the nearest one wins
     * silently. Silently is the right behaviour and the wrong thing to leave
     * invisible: this table is what turns "why did it deploy that callback
     * URL" into a line of output rather than a bisection. Values are shown;
     * the API token is represented by its source alone.
     */
    /**
     * $path shown relative to the atoms.json directory when it lies under
     * it, so output names `atoms-worker/...` rather than a machine path.
     */
    protected static function relativeToRoot(string $rootDir, string $path): string
    {
        $root = rtrim($rootDir, '/') . '/';

        return str_starts_with($path, $root) ? substr($path, \strlen($root)) : $path;
    }

    protected static function writeResolvedConfiguration(OutputInterface $output, CloudflareTarget $target): void
    {
        $rows = $target->report();
        $labelWidth = max(array_map(static fn (array $row): int => \strlen($row[0]), $rows));
        $valueWidth = max(array_map(static fn (array $row): int => \strlen($row[1]), $rows));

        $output->writeln('Environment: ' . $target->environment);
        foreach ($rows as [$label, $value, $source]) {
            $output->writeln(sprintf(
                '  %-' . ($labelWidth + 1) . 's %-' . $valueWidth . 's  <comment>(%s)</comment>',
                $label . ':',
                $value,
                $source,
            ));
        }
    }

    /**
     * An option's value when it is a non-empty string, else null — so an
     * unset option and an explicitly empty one resolve the same way, and
     * callers can fall back with `??`.
     */
    protected static function stringOption(InputInterface $input, string $name): ?string
    {
        $value = $input->getOption($name);

        return \is_string($value) && $value !== '' ? $value : null;
    }
}
