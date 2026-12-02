<?php

declare(strict_types=1);

namespace Atoms\Cli\Build;

use Atoms\Cli\Config\AtomsJson;
use Symfony\Component\Filesystem\Path;

final class BuildSources
{
    /** @param list<RustGuest> $rust */
    private function __construct(public readonly string $rootDir, public readonly ?AtomsJson $php, public readonly array $rust)
    {
    }

    public static function locate(string $startDir): self
    {
        $dir = Path::makeAbsolute($startDir, getcwd() ?: '.');
        while (!is_file($dir . '/atoms.json')) {
            $guest = RustGuest::at($dir);
            if ($guest !== null) {
                return new self($dir, null, [$guest]);
            }
            $parent = \dirname($dir);
            if ($parent === $dir) {
                break;
            }
            $dir = $parent;
        }

        return self::configured(AtomsJson::locate($dir));
    }

    public static function configured(AtomsJson $config): self
    {
        $dir = $config->atomsDir();
        $guest = RustGuest::at($dir);
        if ($guest !== null) {
            return new self($config->rootDir, null, [$guest]);
        }

        $guests = [];
        if (is_dir($dir)) {
            // A collection holds one guest crate per child directory. Only inspect
            // those roots, so Cargo's target and dependency trees are not projects.
            foreach (new \FilesystemIterator($dir) as $entry) {
                if ($entry->isDir() && ($guest = RustGuest::at($entry->getPathname())) !== null) {
                    $guests[$entry->getFilename()] = $guest;
                }
            }
        }
        ksort($guests, SORT_STRING);
        $php = $guests === [] || Discovery::phpFiles($dir) !== [] ? $config : null;

        return new self($config->rootDir, $php, array_values($guests));
    }
}
