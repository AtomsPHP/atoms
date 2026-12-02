<?php

declare(strict_types=1);

namespace Atoms\Cli\Tests\Command;

use Atoms\Cli\Build\RustPackager;
use Atoms\Cli\Cloudflare\BundleStager;
use Atoms\Cli\Cloudflare\RuntimeStamp;
use Atoms\Cli\Command\BuildCommand;
use Atoms\Cli\Command\DeployCommand;
use Atoms\Cli\Command\DevCommand;
use Atoms\Cli\Command\InitCommand;
use Atoms\Cli\Command\StageCommand;
use Atoms\Cli\Command\ValidateCommand;
use Atoms\Cli\Process\ProcessResult;
use Atoms\Cli\Release\RuntimeVersion;
use Atoms\Cli\Tests\Support\FakeProcessRunner;
use Atoms\Cli\Tests\Support\FakeWrangler;
use Atoms\Cli\Tests\TestCase;
use Symfony\Component\Console\Tester\CommandTester;
use Symfony\Component\Filesystem\Path;

final class RustToolchainTest extends TestCase
{
    private FakeProcessRunner $runner;
    private RustPackager $packager;
    private string $root;
    private string $release;
    private string|false $targetDir;

    protected function setUp(): void
    {
        parent::setUp();
        $this->root = $this->freshDir();
        $this->targetDir = getenv('CARGO_TARGET_DIR');
        putenv('CARGO_TARGET_DIR');
        $this->release = $this->root . '/target/wasm32-unknown-unknown/release';
        mkdir($this->release, 0777, true);
        touch($this->root . '/Cargo.toml');
        $this->runner = new FakeProcessRunner(onPath: ['atoms-packager' => '/tools/atoms-packager']);
        $this->packager = new RustPackager($this->runner);
    }

    protected function tearDown(): void
    {
        putenv($this->targetDir === false ? 'CARGO_TARGET_DIR' : 'CARGO_TARGET_DIR=' . $this->targetDir);
        parent::tearDown();
    }

    private function guest(string $name): string
    {
        $dir = $this->root . '/guests/' . $name;
        mkdir($dir . '/src', 0777, true);
        touch($dir . '/Cargo.toml');
        $descriptor = json_encode(['type' => $name], JSON_THROW_ON_ERROR);
        file_put_contents($dir . '/atom.json', $descriptor);
        file_put_contents($this->release . '/' . $name . '.wasm', "test module\0" . $descriptor);

        return $dir;
    }

    public function testInitBuildAndValidateUseTheGuestEvenFromASubdirectory(): void
    {
        $dir = $this->guest('Counter');
        $init = new CommandTester(new InitCommand());
        self::assertSame(0, $init->execute(['--root' => $dir]));
        self::assertSame('.', json_decode((string) file_get_contents($dir . '/atoms.json'), true)['paths']['atoms']);

        $build = new CommandTester(new BuildCommand(packager: $this->packager));
        self::assertSame(0, $build->execute(['--root' => $dir . '/src']));
        $expected = ['/tools/atoms-packager', 'pack', '--', $dir . '/atom.json', $this->release . '/Counter.wasm'];
        self::assertSame([...$expected, $dir . '/.atoms/build/Counter.atmr'], $this->runner->runs[0]['command']);
        self::assertFileDoesNotExist($dir . '/.atoms/build/manifest.json');

        $validate = new CommandTester(new ValidateCommand(packager: $this->packager));
        self::assertSame(0, $validate->execute(['--root' => $dir, '--json' => true]));
        self::assertTrue(json_decode($validate->getDisplay(), true)['ok']);
        $command = $this->runner->runs[1]['command'];
        $temporary = array_pop($command);
        self::assertSame($expected, $command);
        self::assertFileDoesNotExist($temporary);
    }

    public function testAmbiguousWasmNeedsAnExplicitModuleAndAPlainCargoHostKeepsPhp(): void
    {
        $dir = $this->guest('Counter');
        copy($this->release . '/Counter.wasm', $this->release . '/alternate.wasm');
        $build = new CommandTester(new BuildCommand(packager: $this->packager));
        self::assertSame(1, $build->execute(['--root' => $dir]));
        self::assertStringContainsString('--wasm', $build->getDisplay());
        self::assertSame([], $this->runner->runs);
        self::assertSame(0, $build->execute(['--root' => $dir, '--wasm' => $this->release . '/alternate.wasm']));
        self::assertSame($this->release . '/alternate.wasm', $this->runner->runs[0]['command'][4]);

        $php = $this->tempCopy('ws-app');
        touch($php . '/Cargo.toml');
        self::assertSame(0, $build->execute(['--root' => $php, '--fast' => true]));
        self::assertFileExists($php . '/.atoms/build/manifest.json');
        self::assertCount(1, $this->runner->runs);
    }

    public function testMixedProjectBuildsPhpAndSkipsFilesInsideRustCrates(): void
    {
        $crate = $this->guest('Counter');
        (new CommandTester(new InitCommand()))->execute(['--root' => $this->root, '--path' => 'guests']);
        copy($this->fixtureDir('ws-app') . '/app/Atoms/Plain.php', $this->root . '/guests/Plain.php');
        mkdir($crate . '/target');
        file_put_contents($crate . '/target/generated.php', '<?php invalid {');

        $build = new CommandTester(new BuildCommand(packager: $this->packager));
        self::assertSame(0, $build->execute(['--root' => $this->root, '--fast' => true]), $build->getDisplay());
        $manifest = json_decode((string) file_get_contents($this->root . '/.atoms/build/manifest.json'), true, flags: JSON_THROW_ON_ERROR);
        self::assertSame(['Plain'], array_column($manifest['atoms'], 'type'));
        self::assertSame($this->root . '/.atoms/build/Counter.atmr', $this->runner->runs[0]['command'][5]);

        file_put_contents($this->root . '/guests/Plain.php', '<?php invalid {');
        $validate = new CommandTester(new ValidateCommand(packager: $this->packager));
        self::assertSame(1, $validate->execute(['--root' => $this->root, '--json' => true]));
        self::assertFalse(json_decode($validate->getDisplay(), true, flags: JSON_THROW_ON_ERROR)['ok']);
    }

    public function testDevAndDeployPackageAllConfiguredGuestsBeforeStartingWrangler(): void
    {
        $this->guest('Counter');
        $this->guest('Ledger');
        (new CommandTester(new InitCommand()))->execute(['--root' => $this->root, '--path' => 'guests']);
        $worker = $this->root . '/atoms-worker';
        mkdir($worker . '/src', 0777, true);
        touch($worker . '/src/config.js');
        file_put_contents($worker . '/wrangler.jsonc', '{}');
        file_put_contents($worker . '/' . RuntimeStamp::FILE, json_encode(['package' => RuntimeVersion::PACKAGE, 'version' => RuntimeVersion::VERSION]));
        $wrangler = new FakeWrangler();
        $stager = new BundleStager($this->runner);
        $dev = new DevCommand($wrangler, $stager);
        $deploy = new DeployCommand($wrangler, $stager);
        foreach ([$dev, $deploy] as $command) {
            $this->runner->runs = [];
            $tester = new CommandTester($command);
            $args = ['--root' => Path::makeRelative($this->root, (string) getcwd()), '--env' => 'staging'];
            if ($command === $deploy) {
                $args['--dry-run'] = true;
            }
            self::assertSame(0, $tester->execute($args), $tester->getDisplay());
            $runs = array_column($this->runner->runs, 'command');
            self::assertSame(['pack', 'pack', 'stage'], array_column($runs, 1));
            self::assertSame([$this->release . '/Counter.wasm', $this->release . '/Ledger.wasm'], [$runs[0][4], $runs[1][4]]);
            self::assertSame([$runs[0][5], $runs[1][5], '--worker', $worker], array_slice($runs[2], 2));
            self::assertFileDoesNotExist($this->root . '/.atoms/build/manifest.json');
        }
    }

    public function testSavedArtifactsUseThePackagersValidationAndStaging(): void
    {
        $validate = new CommandTester(new ValidateCommand(packager: $this->packager));
        $this->runner->result = new ProcessResult(1, '', 'artifact SHA-256 mismatch');
        self::assertSame(1, $validate->execute(['artifact' => 'saved artifact.atmr', '--json' => true]));
        $error = json_decode($validate->getDisplay(), true)['error'];
        self::assertSame('ATOMS-E042', $error['code']);
        self::assertStringContainsString('SHA-256 mismatch', $error['message']);
        self::assertSame(['/tools/atoms-packager', 'validate', '--', 'saved artifact.atmr'], $this->runner->runs[0]['command']);

        $this->runner->result = new ProcessResult(0, '', '');
        $stage = new CommandTester(new StageCommand($this->packager));
        self::assertSame(0, $stage->execute(['artifacts' => ['a.atmr', 'b.atmr'], '--worker' => 'worker dir', '--php' => 'worker dir/src/php.js']));
        self::assertSame(['/tools/atoms-packager', 'stage', '--worker', 'worker dir', '--php', 'worker dir/src/php.js', '--', 'a.atmr', 'b.atmr'], $this->runner->runs[1]['command']);
    }
}
