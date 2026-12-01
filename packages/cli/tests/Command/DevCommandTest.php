<?php

declare(strict_types=1);

namespace Atoms\Cli\Tests\Command;

use Atoms\Cli\Cloudflare\BundleStager;
use Atoms\Cli\Cloudflare\RuntimeStamp;
use Atoms\Cli\Command\DevCommand;
use Atoms\Cli\Process\ProcessResult;
use Atoms\Cli\Release\RuntimeVersion;
use Atoms\Cli\Tests\Support\FakeProcessRunner;
use Atoms\Cli\Tests\Support\FakeWrangler;
use Atoms\Cli\Tests\TestCase;
use Symfony\Component\Console\Tester\CommandTester;

/**
 * `atoms dev` guarantees a per-machine ATOMS_SHARED_SECRET in the Worker
 * project's .dev.vars before starting wrangler dev (docs/shared-secret.md).
 *
 * It must also agree with `atoms deploy` on what atoms.json's
 * `debug_endpoints` means: one declaration, forwarded to Wrangler as a
 * `--var` on both paths. The deploy half lives in {@see DeployCommandTest}.
 */
final class DevCommandTest extends TestCase
{
    /**
     * A Worker project that looks real enough for CloudflareTarget's checks: a
     * wrangler config and the release stamp. Nothing is executed — Wrangler
     * itself is faked.
     */
    private function workerDir(): string
    {
        $dir = $this->freshDir();
        file_put_contents($dir . '/wrangler.jsonc', json_encode(['name' => 'w'], JSON_THROW_ON_ERROR));
        mkdir($dir . '/src', 0777, true);
        file_put_contents($dir . '/src/config.js', '');
        file_put_contents($dir . '/' . BundleStager::OUTPUT, "// Atoms Worker PHP 8.3.32\n");
        self::stamp($dir);

        return $dir;
    }

    /**
     * The stamp `atoms-runtime-cloudflare init` writes; deploy and dev refuse
     * a directory whose stamp names another release (ATOMS-E108), so a test
     * Worker directory carries the current one.
     */
    private static function stamp(string $dir, string $version = RuntimeVersion::VERSION): void
    {
        file_put_contents(
            $dir . '/' . RuntimeStamp::FILE,
            json_encode(['package' => RuntimeVersion::PACKAGE, 'version' => $version], JSON_THROW_ON_ERROR),
        );
    }

    private function execute(string $workerDir, FakeWrangler $wrangler, ?FakeProcessRunner $runner = null): CommandTester
    {
        $tester = new CommandTester(new DevCommand($wrangler, processRunner: $runner ?? new FakeProcessRunner()));
        $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $workerDir,
            '--no-build' => true,
        ]);

        return $tester;
    }

    public function testNoBuildRequiresAStagedBundleThatRecordsItsPhpVersion(): void
    {
        $dir = $this->workerDir();
        $bundle = $dir . '/' . BundleStager::OUTPUT;
        unlink($bundle);
        foreach ([null, 'export default { manifest: {}, files: {} };'] as $legacy) {
            if ($legacy !== null) {
                file_put_contents($bundle, $legacy);
            }
            $wrangler = new FakeWrangler();
            $tester = $this->execute($dir, $wrangler);

            self::assertSame(1, $tester->getStatusCode());
            self::assertStringContainsString('ATOMS-E115', $tester->getDisplay());
            self::assertStringContainsString(BundleStager::OUTPUT, $tester->getDisplay());
            self::assertStringContainsString('without `--no-build`', $tester->getDisplay());
            self::assertFileDoesNotExist($dir . '/.dev.vars');
            self::assertSame([], $wrangler->calls);
        }
    }

    public function testNoBuildChecksRustAndOptionalPhpVersionsBeforeStartingWrangler(): void
    {
        foreach ([
            ['1', '1', '', true],
            ['1', '1', "// Atoms Worker PHP 8.3.32\n", true],
            ['1', '1', "// Atoms Worker PHP 8.4.23\n", false],
            ['1', '2', '', false],
            ['2', '2', '', false],
            ['1', null, '', false],
        ] as [$stagedAbi, $installedAbi, $phpHeader, $compatible]) {
            $dir = $this->workerDir();
            mkdir($dir . '/release');
            if ($installedAbi !== null) {
                file_put_contents($dir . '/release/rust-abi', $installedAbi);
            }
            file_put_contents($dir . '/' . BundleStager::OUTPUT, "// Atoms Worker Rust ABI {$stagedAbi}\n" . $phpHeader);
            $wrangler = new FakeWrangler();
            $tester = $this->execute($dir, $wrangler);
            self::assertSame($compatible ? 0 : 1, $tester->getStatusCode(), $tester->getDisplay());
            if ($compatible) {
                self::assertStringContainsString('Worker Rust ABI: 1 (staged bundle)', $tester->getDisplay());
                if ($phpHeader !== '') {
                    self::assertStringContainsString('Worker PHP: 8.3.32 (staged bundle)', $tester->getDisplay());
                }
            } else {
                self::assertStringContainsString('ATOMS-E115', $tester->getDisplay());
                self::assertFileDoesNotExist($dir . '/.dev.vars');
                self::assertSame([], $wrangler->calls);
            }
        }
    }

    public function testActiveOwnerIsRefusedBeforeCreatingSecrets(): void
    {
        $dir = $this->workerDir();
        mkdir($dir . '/.wrangler/deploy', 0777, true);
        file_put_contents($dir . '/.wrangler/deploy/config.json', 'existing');
        $lock = fopen($dir . '/.wrangler/deploy/atoms.lock', 'c');
        self::assertTrue(flock($lock, LOCK_EX | LOCK_NB));
        $wrangler = new FakeWrangler();
        $tester = $this->execute($dir, $wrangler);
        self::assertSame(1, $tester->getStatusCode());
        self::assertStringContainsString('ATOMS-E076', $tester->getDisplay());
        self::assertSame('existing', file_get_contents($dir . '/.wrangler/deploy/config.json'));
        fclose($lock);
        self::assertFileDoesNotExist($dir . '/.dev.vars');
        self::assertSame([], $wrangler->calls);
    }

    public function testGeneratesADevSecretWhenDevVarsIsAbsent(): void
    {
        $dir = $this->workerDir();
        $wrangler = new FakeWrangler();

        $tester = $this->execute($dir, $wrangler);

        $path = $dir . '/.dev.vars';
        self::assertFileExists($path);
        $contents = (string) file_get_contents($path);
        self::assertMatchesRegularExpression('/^ATOMS_SHARED_SECRET=([A-Za-z0-9+\/]{43}=)$/m', $contents);

        preg_match('/^ATOMS_SHARED_SECRET=([A-Za-z0-9+\/]{43}=)$/m', $contents, $m);
        $decoded = base64_decode($m[1], true);
        self::assertNotFalse($decoded);
        self::assertSame(32, \strlen($decoded));

        self::assertStringContainsString('Generated a per-machine dev secret at ' . $path, $tester->getDisplay());
        self::assertStringContainsString('Worker PHP: 8.3.32 (staged bundle)', $tester->getDisplay());
        self::assertStringNotContainsString($m[1], $tester->getDisplay(), 'the generated secret must never be printed');

        $dev = $wrangler->lastCall('dev');
        self::assertNotNull($dev, 'wrangler dev must still run once the secret is guaranteed');
        self::assertFileDoesNotExist($dev['args']['configPath']);
        self::assertFileDoesNotExist($dir . '/.wrangler/deploy/config.json');
        self::assertArrayNotHasKey(
            'ATOMS_SHARED_SECRET',
            $dev['args']['vars'],
            'the secret must reach the Worker only via .dev.vars, never as a --var/argv value',
        );
    }

    public function testWranglerFailureRemovesOnlyTheInvocationConfig(): void
    {
        $dir = $this->workerDir();
        $wrangler = new FakeWrangler();
        $wrangler->devResult = FakeWrangler::failed(['dev'], 'Cannot start Worker');

        $tester = $this->execute($dir, $wrangler);

        self::assertSame(1, $tester->getStatusCode());
        self::assertFileDoesNotExist($wrangler->lastCall('dev')['args']['configPath']);
        self::assertFileExists($dir . '/.dev.vars');
        self::assertFileExists($dir . '/wrangler.jsonc');
        self::assertFileDoesNotExist($dir . '/.wrangler/deploy/config.json');
    }

    public function testNewDevVarsFileIsCreatedWithMode0600(): void
    {
        $dir = $this->workerDir();
        $this->execute($dir, new FakeWrangler());

        $mode = fileperms($dir . '/.dev.vars') & 0777;
        self::assertSame(0600, $mode);
    }

    public function testLeavesAnExistingDevVarsSecretUntouched(): void
    {
        $dir = $this->workerDir();
        $existing = base64_encode(str_repeat("\x11", 32));
        file_put_contents($dir . '/.dev.vars', "ATOMS_CALLBACK_URL=http://example.com\nATOMS_SHARED_SECRET={$existing}\n");

        $tester = $this->execute($dir, new FakeWrangler());

        self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
        $contents = (string) file_get_contents($dir . '/.dev.vars');
        self::assertSame(
            "ATOMS_CALLBACK_URL=http://example.com\nATOMS_SHARED_SECRET={$existing}\n",
            $contents,
            'an existing secret line must be left byte-for-byte untouched',
        );
        self::assertStringContainsString('Using the dev secret at ' . $dir . '/.dev.vars', $tester->getDisplay());
    }

    /**
     * Outside a git work tree there is nothing a commit could expose, so
     * generation proceeds without the gitignore gate. FakeProcessRunner's
     * default result (exit 0, empty stdout) already models this: `rev-parse
     * --is-inside-work-tree` returning anything other than exactly "true"
     * means "not a work tree" here.
     */
    public function testProceedsOutsideAGitWorkTree(): void
    {
        $dir = $this->workerDir();
        $tester = $this->execute($dir, new FakeWrangler());

        self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
        self::assertFileExists($dir . '/.dev.vars');
    }

    /**
     * A `git` that cannot be run at all (missing binary, exits non-zero) is
     * treated the same as "not a work tree" — there is no repository this
     * process can prove would ever commit the file.
     */
    public function testProceedsWhenGitItselfFails(): void
    {
        $dir = $this->workerDir();
        $runner = new FakeProcessRunner();
        $runner->resultFor = static fn (array $command): ?ProcessResult => ($command[0] ?? null) === 'git'
            ? new ProcessResult(127, '', 'git: command not found')
            : null;

        $tester = $this->execute($dir, new FakeWrangler(), $runner);

        self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
        self::assertFileExists($dir . '/.dev.vars');
    }

    public function testProceedsWhenDevVarsIsGitignored(): void
    {
        $dir = $this->workerDir();
        $runner = new FakeProcessRunner();
        // Both `git rev-parse --is-inside-work-tree` and `git check-ignore -q`
        // need exit 0 here; check-ignore ignores stdout, and "true\n" trims to
        // exactly what rev-parse must answer — one canned result satisfies both.
        $runner->result = new ProcessResult(0, "true\n", '');

        $tester = $this->execute($dir, new FakeWrangler(), $runner);

        self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
        self::assertFileExists($dir . '/.dev.vars');
    }

    public function testRefusesToGenerateWhenDevVarsIsNotGitignored(): void
    {
        $dir = $this->workerDir();
        $runner = new FakeProcessRunner();
        $runner->resultFor = static function (array $command) {
            if (\in_array('rev-parse', $command, true)) {
                return new ProcessResult(0, "true\n", '');
            }
            if (\in_array('check-ignore', $command, true)) {
                // Exit 1: git check-ignore says the path is NOT ignored.
                return new ProcessResult(1, '', '');
            }

            return null;
        };

        $tester = $this->execute($dir, new FakeWrangler(), $runner);

        self::assertSame(1, $tester->getStatusCode());
        self::assertFileDoesNotExist($dir . '/.dev.vars', 'a secret must never be written before the gate passes');
        $display = $tester->getDisplay();
        self::assertStringContainsString('ATOMS-E105', $display);
        self::assertStringContainsString('.gitignore', $display);
    }

    public function testDebugEndpointsDefaultOffInDevToo(): void
    {
        $wrangler = new FakeWrangler();
        $tester = $this->execute($this->workerDir(), $wrangler);

        self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
        $dev = $wrangler->lastCall('dev');
        self::assertNotNull($dev);
        self::assertArrayNotHasKey('ATOMS_DEBUG_ENDPOINTS', $dev['args']['vars']);
    }

    /**
     * `dev` runs the committed runtime locally, so it makes the same skew
     * check deploy does: a directory from another release is refused before
     * a dev secret is provisioned or wrangler dev starts.
     */
    public function testAWorkerDirectoryFromAnotherReleaseIsE108BeforeWranglerDevStarts(): void
    {
        $dir = $this->workerDir();
        self::stamp($dir, '0.0.1-other');
        $wrangler = new FakeWrangler();

        $tester = $this->execute($dir, $wrangler);

        self::assertSame(1, $tester->getStatusCode());
        self::assertStringContainsString('ATOMS-E108', $tester->getDisplay());
        self::assertStringContainsString('atoms-runtime-cloudflare upgrade', $tester->getDisplay());
        self::assertSame([], $wrangler->calls, 'the refusal comes before Wrangler is invoked');
        // The refusal also comes before the dev secret is provisioned: the
        // directory holds exactly what the test put there.
        self::assertSame(['atoms-runtime.json', 'src', 'wrangler.jsonc'], array_values(array_diff(scandir($dir), ['.', '..'])));
    }

    /**
     * The one supported, re-scaffold-proof way to turn the Worker's /debug
     * routes on — atoms.json's per-environment `debug_endpoints` — must reach
     * `wrangler dev` as a --var, without displacing the callback var.
     */
    public function testDebugEndpointsInAtomsJsonReachWranglerDevAlongsideTheCallbackVar(): void
    {
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true);
        $config['environments']['staging']['debug_endpoints'] = true;
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));

        $wrangler = new FakeWrangler();
        $tester = new CommandTester(new DevCommand($wrangler, processRunner: new FakeProcessRunner()));
        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'staging',
            '--worker-dir' => $this->workerDir(),
            '--no-build' => true,
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        $dev = $wrangler->lastCall('dev');
        self::assertNotNull($dev);
        self::assertSame(
            [
                'ATOMS_DEBUG_ENDPOINTS' => '1',
                // The fixture's atoms.json declares a staging callback_url, and
                // enabling debug endpoints must not displace it.
                DevCommand::CALLBACK_VAR => 'https://staging.acme.example.com',
            ],
            $dev['args']['vars'],
        );
        // Enabling a debug surface must be visible at startup.
        self::assertStringContainsString('Debug routes: enabled', $tester->getDisplay());
    }

    public function testDevStartsWithoutACallbackWhenTheFileReferenceIsUnsetHere(): void
    {
        // The file may name a variable only CI holds. Deploy warns rather than
        // failing when it resolves no callback; dev must not be stricter.
        putenv(DevCommand::CALLBACK_VAR);
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true);
        $config['environments']['staging']['callback_url'] = '${CI_ONLY_CALLBACK_URL}';
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));
        putenv('CI_ONLY_CALLBACK_URL');

        $wrangler = new FakeWrangler();
        $tester = new CommandTester(new DevCommand($wrangler, processRunner: new FakeProcessRunner()));
        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'staging',
            '--worker-dir' => $this->workerDir(),
            '--no-build' => true,
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        $dev = $wrangler->lastCall('dev');
        self::assertNotNull($dev);
        self::assertArrayNotHasKey(DevCommand::CALLBACK_VAR, $dev['args']['vars']);
        // Silence would leave E080 at runtime unexplained.
        self::assertStringContainsString('No callback URL configured', $tester->getDisplay());
        self::assertStringContainsString('CI_ONLY_CALLBACK_URL', $tester->getDisplay());
    }

    /**
     * Local development may use a machine-specific callback URL. A local flag
     * and environment value are both accepted; the flag wins when both are
     * present, and the file callback remains the fallback when neither is.
     */
    public function testLocalCallbackUrlUsesFlagOrEnvironmentAndTheFlagWinsWhenBothAreSet(): void
    {
        putenv(DevCommand::CALLBACK_VAR . '=https://tunnel.example.test/atoms/callback');
        try {
            $wrangler = new FakeWrangler();
            $tester = $this->execute($this->workerDir(), $wrangler);

            self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
            $dev = $wrangler->lastCall('dev');
            self::assertNotNull($dev);
            self::assertSame(
                [DevCommand::CALLBACK_VAR => 'https://tunnel.example.test/atoms/callback'],
                $dev['args']['vars'],
            );
            // Printed with the source that won, so a surprising callback URL
            // is one line of output rather than a bisection.
            self::assertStringContainsString(
                'Callback:     https://tunnel.example.test/atoms/callback',
                $tester->getDisplay(),
            );
            self::assertStringContainsString(
                '(caller environment: ' . DevCommand::CALLBACK_VAR . ')',
                $tester->getDisplay(),
            );

            // The flag outranks the environment value: same order as deploy,
            // flag then environment then file, nearest source wins.
            $wrangler = new FakeWrangler();
            $tester = new CommandTester(new DevCommand($wrangler, processRunner: new FakeProcessRunner()));
            $tester->execute([
                '--root' => $this->fixtureDir('sample-app'),
                '--env' => 'production',
                '--worker-dir' => $this->workerDir(),
                '--no-build' => true,
                '--callback-url' => 'http://127.0.0.1:8000/atoms/callback',
            ]);

            self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
            self::assertSame(
                [DevCommand::CALLBACK_VAR => 'http://127.0.0.1:8000/atoms/callback'],
                $wrangler->lastCall('dev')['args']['vars'],
            );

            $wrangler = new FakeWrangler();
            $tester = new CommandTester(new DevCommand($wrangler, processRunner: new FakeProcessRunner()));
            $tester->execute([
                '--root' => $this->fixtureDir('sample-app'),
                '--env' => 'production',
                '--worker-dir' => $this->workerDir(),
                '--no-build' => true,
                '--callback-url' => 'https://tunnel.example.test/atoms/callback',
            ]);
            self::assertSame(0, $tester->getStatusCode(), $tester->getDisplay());
            self::assertSame(
                [DevCommand::CALLBACK_VAR => 'https://tunnel.example.test/atoms/callback'],
                $wrangler->lastCall('dev')['args']['vars'],
            );
        } finally {
            putenv(DevCommand::CALLBACK_VAR);
        }
    }

    public function testLocalCallbackConfigurationFailureHappensBeforeDevSecretProvisioning(): void
    {
        // A malformed reference is a file-shape error and still fails locally,
        // which is what keeps this ordering guarantee testable: no other
        // combination of sources fails, since the nearest one simply wins.
        $dir = $this->workerDir();
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true);
        $config['environments']['production']['callback_url'] = 'https://${HOST}/atoms/callback';
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));
        $runner = new FakeProcessRunner();
        $wrangler = new FakeWrangler();
        $tester = new CommandTester(new DevCommand($wrangler, processRunner: $runner));

        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $dir,
            '--no-build' => true,
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E070', $tester->getDisplay());
        self::assertFileDoesNotExist($dir . '/.dev.vars');
        self::assertSame([], $runner->runs);
        self::assertSame([], $wrangler->calls);
    }
    /**
     * Environment names are the user's to choose, so no command invents one.
     * `dev` used to default to `staging`, which meant a project that happened
     * to have an environment by that name silently handed the *local* Worker
     * that *deployed* environment's callback URL — `$this->app()` from an Atom
     * running on this machine POSTed signed callbacks, carrying method
     * arguments, at the deployed app. A project with no `staging` got a bare
     * ATOMS-E070 instead, naming an environment the user never asked for.
     */
    public function testDevRequiresAnExplicitEnvironmentRatherThanGuessingOne(): void
    {
        $wrangler = new FakeWrangler();
        $tester = new CommandTester(new DevCommand($wrangler, processRunner: new FakeProcessRunner()));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--worker-dir' => $this->workerDir(),
            '--no-build' => true,
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('--env is required', $tester->getDisplay());
        self::assertNull($wrangler->lastCall('dev'), 'nothing may start without a named environment');
    }

    public function testInvalidCallbackUrlFailsBeforeDevSecretProvisioning(): void
    {
        $dir = $this->workerDir();
        $runner = new FakeProcessRunner();
        $runner->resultFor = static fn (array $command): ?ProcessResult => ($command[0] ?? null) === '/usr/bin/node'
            ? new ProcessResult(2, '', 'ATOMS_CALLBACK_URL "missing-scheme" is not a valid absolute URL')
            : null;
        $wrangler = new FakeWrangler();
        $tester = new CommandTester(new DevCommand($wrangler, processRunner: $runner));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $dir,
            '--no-build' => true,
            '--callback-url' => 'missing-scheme',
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E070', $tester->getDisplay());
        self::assertStringContainsString('--callback-url', $tester->getDisplay());
        self::assertFileDoesNotExist($dir . '/.dev.vars');
        self::assertCount(1, $runner->runs);
        self::assertSame('missing-scheme', $runner->runs[0]['env']['ATOMS_VALIDATE_CALLBACK_URL']);
        self::assertSame([], $wrangler->calls);
    }
}
