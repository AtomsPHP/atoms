<?php

declare(strict_types=1);

namespace Atoms\Cli\Tests\Command;

use Atoms\Cli\Cloudflare\BundleStager;
use Atoms\Cli\Cloudflare\CloudflareTarget;
use Atoms\Cli\Cloudflare\RuntimeStamp;
use Atoms\Cli\Cloudflare\ProcessWrangler;
use Atoms\Cli\Cloudflare\Wrangler;
use Atoms\Cli\Command\DeployCommand;
use Atoms\Cli\Process\ProcessResult;
use Atoms\Cli\Release\RuntimeVersion;
use Atoms\Cli\Tests\Support\FakeProcessRunner;
use Atoms\Cli\Tests\Support\FakeWrangler;
use Atoms\Cli\Tests\TestCase;
use Atoms\Errors\ErrorCatalog;
use Atoms\Errors\ErrorCode;
use Symfony\Component\Console\Tester\CommandTester;

final class DeployCommandTest extends TestCase
{
    private function bundleFile(): string
    {
        $path = $this->freshDir() . '/bundle.tar.gz';
        file_put_contents($path, (string) gzencode('dummy'));
        file_put_contents(\dirname($path) . '/manifest.json', '{"schema":1,"atoms":[]}');

        return $path;
    }

    /**
     * A Worker project that looks real enough for CloudflareTarget's checks: a
     * wrangler config, the staging script, and the release stamp. Nothing is
     * executed — the process runner is faked — so the files may be empty.
     */
    private function workerDir(): string
    {
        $dir = $this->freshDir();
        file_put_contents($dir . '/wrangler.jsonc', '{}');
        mkdir($dir . '/scripts', 0777, true);
        file_put_contents($dir . '/' . BundleStager::SCRIPT, '');
        mkdir($dir . '/src', 0777, true);
        file_put_contents($dir . '/' . CloudflareTarget::WORKER_CONFIG_MODULE, '');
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

    private function stager(?FakeProcessRunner $runner = null): BundleStager
    {
        return new BundleStager($runner ?? new FakeProcessRunner());
    }

    private function deployCommand(
        Wrangler $wrangler,
        ?FakeProcessRunner $stagerRunner = null,
        ?FakeProcessRunner $processRunner = null,
    ): DeployCommand {
        return new DeployCommand(
            $wrangler,
            $this->stager($stagerRunner),
            processRunner: $processRunner ?? new FakeProcessRunner(),
        );
    }

    protected function setUp(): void
    {
        parent::setUp();
        // These must not leak in from the ambient environment: several tests
        // assert on their absence.
        // There is no --api-token option: a credential in argv is visible to
        // every process on the machine. The environment is the only inlet.
        putenv('CLOUDFLARE_API_TOKEN=cf-token');
        putenv('CLOUDFLARE_ACCOUNT_ID');
        putenv(CloudflareTarget::CALLBACK_VAR);
    }

    protected function tearDown(): void
    {
        putenv('CLOUDFLARE_API_TOKEN');
        putenv(CloudflareTarget::CALLBACK_VAR);
        parent::tearDown();
    }

    public function testRustArtifactIsValidatedBeforeWranglerAndCredentialsStayOutOfThePackager(): void
    {
        $root = $this->tempCopy('sample-app');
        $dir = $this->workerDir();
        $artifact = $root . '/counter.atmr';
        $runner = new FakeProcessRunner(onPath: ['atoms-packager' => '/tools/atoms-packager']);
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));
        $options = ['--root' => $root, '--env' => 'production', '--worker-dir' => $dir, '--rust-bundle' => $artifact, '--dry-run' => true];

        $diagnostic = ErrorCatalog::format(ErrorCode::BundleRejected, ['reason' => 'artifact SHA-256 mismatch']);
        $runner->result = new ProcessResult(1, '', "\n" . $diagnostic . "\n");
        self::assertSame(1, $tester->execute($options));
        self::assertContains($diagnostic, explode("\n", $tester->getDisplay(true)));
        self::assertSame([], $wrangler->calls);

        $runner->result = new ProcessResult(0, '', '');
        self::assertSame(0, $tester->execute($options), $tester->getDisplay());
        self::assertSame(['/tools/atoms-packager', 'stage', $artifact, '--worker', $dir], $runner->runs[1]['command']);
        self::assertArrayNotHasKey('CLOUDFLARE_API_TOKEN', $runner->runs[1]['env']);
        self::assertSame('cf-token', $wrangler->lastCall('deploy')['target']->credentialEnv()['CLOUDFLARE_API_TOKEN']);
    }

    public function testMixedStagingKeepsThePreviousEntryUntilEveryGuestIsValidated(): void
    {
        $root = $this->tempCopy('sample-app');
        $dir = $this->workerDir();
        $entry = $dir . '/' . BundleStager::OUTPUT;
        $previous = (string) file_get_contents($entry);
        $phpBundle = $this->bundleFile();
        $manifest = $root . '/php-manifest.json';
        $one = $root . '/first.atmr';
        $two = $root . '/second.atmr';
        $runner = new FakeProcessRunner(onPath: ['node' => '/tools/node', 'atoms-packager' => '/tools/atoms-packager']);
        $temporary = null;
        $runner->resultFor = static function (array $command) use ($one, $two, $phpBundle, $manifest, $entry, $previous, $dir, &$temporary): ProcessResult {
            if ($command[0] === '/tools/node') {
                self::assertSame([$phpBundle, $manifest], \array_slice($command, 2, 2));
                $temporary = $command[4];
                self::assertSame($dir . '/src', \dirname($temporary));
                self::assertNotSame($entry, $temporary);
                file_put_contents($temporary, "// Atoms Worker PHP 8.3.32\n// Atoms types []\n");

                return new ProcessResult(0, '', '');
            }
            self::assertSame(['/tools/atoms-packager', 'stage', $one, $two, '--worker', $dir, '--php', $temporary], $command);
            self::assertFileExists($temporary);
            self::assertSame($previous, file_get_contents($entry));

            return new ProcessResult(1, '', 'incompatible second guest');
        };
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));
        $status = $tester->execute([
            '--root' => $root, '--env' => 'production', '--worker-dir' => $dir,
            '--bundle' => $phpBundle, '--manifest' => $manifest, '--rust-bundle' => [$one, $two], '--dry-run' => true,
        ]);
        self::assertSame(1, $status);
        self::assertContains(
            ErrorCatalog::format(ErrorCode::BundleRejected, ['reason' => 'incompatible second guest']),
            explode("\n", $tester->getDisplay(true)),
        );
        self::assertSame([], $wrangler->calls);
        self::assertSame($previous, file_get_contents($entry));
        self::assertIsString($temporary);
        self::assertFileDoesNotExist($temporary);
        foreach ($runner->runs as $run) {
            self::assertArrayNotHasKey('CLOUDFLARE_API_TOKEN', $run['env']);
            self::assertArrayNotHasKey('CLOUDFLARE_ACCOUNT_ID', $run['env']);
            self::assertArrayNotHasKey('ATOMS_SHARED_SECRET', $run['env']);
            self::assertArrayNotHasKey('ATOMS_SHARED_SECRET_PREVIOUS', $run['env']);
        }
    }

    public function testDryRunUsesTheSameResolvedTargetAndConfigurationAsDeploy(): void
    {
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true, 512, JSON_THROW_ON_ERROR);
        $config['environments']['production']['debug_endpoints'] = true;
        $config['environments']['production']['custom_domains'] = ['atoms.example.com'];
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));
        file_put_contents($root . '/.env.atoms.production', "CLOUDFLARE_ACCOUNT_ID=selected-account\n");
        $dir = $this->workerDir();
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));
        $options = [
            '--root' => $root, '--env' => 'production', '--worker-dir' => $dir,
            '--bundle' => $this->bundleFile(), '--callback-url' => 'https://override.example.com/callback',
        ];
        self::assertSame(0, $tester->execute($options), $tester->getDisplay());
        $deploy = $wrangler->lastCall('deploy');
        self::assertFalse($deploy['args']['dryRun']);
        self::assertSame(0, $tester->execute([...$options, '--dry-run' => true, '--outdir' => 'review output']), $tester->getDisplay());
        $dryRun = $wrangler->lastCall('deploy');
        self::assertTrue($dryRun['args']['dryRun']);
        self::assertSame(getcwd() . '/review output', $dryRun['args']['outdir']);
        self::assertEquals($deploy['target'], $dryRun['target']);
        self::assertSame($deploy['args']['config'], $dryRun['args']['config']);
        self::assertFileDoesNotExist($deploy['args']['configPath']);
        self::assertFileDoesNotExist($dryRun['args']['configPath']);
        self::assertSame('selected-account', $dryRun['target']->credentialEnv()['CLOUDFLARE_ACCOUNT_ID']);
        self::assertSame('acme-games', $dryRun['args']['config']['name']);
        self::assertSame([['pattern' => 'atoms.example.com', 'custom_domain' => true]], $dryRun['args']['config']['routes']);
        self::assertSame(['ATOMS_DEBUG_ENDPOINTS' => '1', 'ATOMS_CALLBACK_URL' => 'https://override.example.com/callback'], $dryRun['args']['config']['vars']);
        self::assertStringContainsString('Dry run complete. Nothing was deployed.', $tester->getDisplay());
        self::assertStringNotContainsString('Deployed acme-games', $tester->getDisplay());
        self::assertStringNotContainsString('propagates', $tester->getDisplay());
        self::assertStringNotContainsString('cf-token', $tester->getDisplay());
        self::assertFileDoesNotExist($dir . '/.wrangler/deploy/config.json');
        self::assertFileDoesNotExist($dir . '/.wrangler/deploy/wrangler.json');
    }

    public function testDryRunAlwaysPassesTheWranglerFlagAndCleansUpOnFailure(): void
    {
        putenv('ATOMS_WRANGLER_BIN');
        foreach ([null, '/tmp/review output'] as $outdir) {
            foreach ([0, 1] as $status) {
                $runner = new FakeProcessRunner(new ProcessResult($status, '', $status ? 'packaging failed' : ''), ['wrangler' => '/usr/bin/wrangler']);
                $dir = $this->workerDir();
                $tester = new CommandTester($this->deployCommand(new ProcessWrangler($runner)));
                $options = [
                    '--root' => $this->fixtureDir('sample-app'), '--env' => 'production',
                    '--worker-dir' => $dir, '--bundle' => $this->bundleFile(), '--dry-run' => true,
                ];
                if ($outdir !== null) {
                    $options['--outdir'] = $outdir;
                }
                self::assertSame($status, $tester->execute($options), $tester->getDisplay());
                self::assertCount(1, $runner->runs);
                self::assertSame(
                    ['/usr/bin/wrangler', 'deploy', '--config', $runner->runs[0]['command'][3], '--dry-run', ...($outdir === null ? [] : ['--outdir', $outdir])],
                    $runner->runs[0]['command'],
                );
                self::assertSame($dir, \dirname($runner->runs[0]['command'][3]));
                self::assertFileDoesNotExist($runner->runs[0]['command'][3]);
                self::assertSame($dir, $runner->runs[0]['cwd']);
                self::assertSame('cf-account-1234', $runner->runs[0]['env']['CLOUDFLARE_ACCOUNT_ID']);
                self::assertFileDoesNotExist($dir . '/.wrangler/deploy/config.json');
                self::assertFileDoesNotExist($dir . '/.wrangler/deploy/wrangler.json');
                if ($status !== 0) {
                    self::assertStringContainsString('ATOMS-E074', $tester->getDisplay());
                    self::assertStringNotContainsString('Dry run complete', $tester->getDisplay());
                }
            }
        }
    }

    public function testActiveOwnerRefusesBeforeBuildingOrStagingAndPreservesState(): void
    {
        foreach ([false, true] as $dryRun) {
            $dir = $this->workerDir();
            mkdir($dir . '/.wrangler/deploy', 0777, true);
            file_put_contents($dir . '/.wrangler/deploy/config.json', '{"configPath":"existing.json"}');
            file_put_contents($dir . '/.wrangler/deploy/wrangler.json', 'existing config');
            $lock = fopen($dir . '/.wrangler/deploy/atoms.lock', 'c');
            self::assertTrue(flock($lock, LOCK_EX | LOCK_NB));
            mkdir($dir . '/.wrangler/state');
            file_put_contents($dir . '/.wrangler/state/local.sqlite', 'local state');
            $root = $this->tempCopy('sample-app');
            $runner = new FakeProcessRunner();
            $wrangler = new FakeWrangler();
            $tester = new CommandTester($this->deployCommand($wrangler, $runner));
            self::assertSame(1, $tester->execute([
                '--root' => $root, '--env' => 'production', '--worker-dir' => $dir, '--dry-run' => $dryRun,
            ]));
            self::assertStringContainsString('ATOMS-E076', $tester->getDisplay());
            self::assertStringContainsString('another atoms dev or deploy', $tester->getDisplay());
            self::assertSame([], $runner->runs);
            self::assertSame([], $wrangler->calls);
            self::assertDirectoryDoesNotExist($root . '/.atoms/build');
            self::assertSame('{"configPath":"existing.json"}', file_get_contents($dir . '/.wrangler/deploy/config.json'));
            self::assertSame('existing config', file_get_contents($dir . '/.wrangler/deploy/wrangler.json'));
            self::assertSame('local state', file_get_contents($dir . '/.wrangler/state/local.sqlite'));
            fclose($lock);
        }
    }

    public function testSuccessfulDeployStagesThenRunsWrangler(): void
    {
        $root = $this->tempCopy('sample-app');

        $runner = new FakeProcessRunner();
        $wrangler = new FakeWrangler();
        $wrangler->deployResult = FakeWrangler::ok(['deploy'], "Published https://live.example.workers.dev\n");
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));

        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        self::assertStringContainsString('Deployed acme-games to production', $tester->getDisplay());
        // The one URL reported is Wrangler's own; the CLI never composes one.
        self::assertStringContainsString('https://live.example.workers.dev', $tester->getDisplay());

        // Staged before deployed, and staged by the Worker tree's own script.
        self::assertCount(1, $runner->runs);
        self::assertSame('/usr/bin/node', $runner->runs[0]['command'][0]);
        self::assertStringEndsWith(BundleStager::SCRIPT, $runner->runs[0]['command'][1]);
        self::assertSame(BundleStager::OUTPUT, $runner->runs[0]['command'][4]);

        $deploy = $wrangler->lastCall('deploy');
        self::assertNotNull($deploy);
        self::assertSame('acme-games', $deploy['target']->workerName);
        // The fixture does not enable debug endpoints, so the only var the
        // generated config adds is the callback URL atoms.json declares for
        // production. Before this was forwarded, `callback_url.production`
        // was inert: a value the user believed configured, and ATOMS-E080 at
        // runtime.
        self::assertSame(
            [CloudflareTarget::CALLBACK_VAR => 'https://acme.example.com'],
            $deploy['args']['vars'],
        );
        // The config is passed directly, and removed once Wrangler exits.
        self::assertFileDoesNotExist($deploy['target']->workerDir . '/.wrangler/deploy/config.json');
        self::assertSame('acme-games', $deploy['args']['config']['name']);
        self::assertFileDoesNotExist($deploy['args']['configPath']);
        self::assertStringContainsString('Generated config: ', $tester->getDisplay());
        self::assertStringContainsString(
            'Callback:     https://acme.example.com',
            $tester->getDisplay(),
            'the deploy log must show which callback URL shipped',
        );
        self::assertStringContainsString(
            '(atoms.json "environments.production.callback_url")',
            $tester->getDisplay(),
            'and which source supplied it',
        );
    }

    public function testDeployTakesTheEnvironmentCallbackOverTheFile(): void
    {
        putenv(CloudflareTarget::CALLBACK_VAR . '=https://app.example.test/atoms/callback');
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));
        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        self::assertSame(
            'https://app.example.test/atoms/callback',
            $wrangler->lastCall('deploy')['args']['vars'][CloudflareTarget::CALLBACK_VAR],
        );
    }

    public function testDeployShipsTheCallbackVariableDeclaredByAFileReference(): void
    {
        // Two routes lead to the same value here, and both are correct: the
        // process environment outranks the file, and the file's reference
        // names that very variable.

        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true, 512, JSON_THROW_ON_ERROR);
        $config['environments']['production']['callback_url'] = '${ATOMS_CALLBACK_URL}';
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));
        putenv(CloudflareTarget::CALLBACK_VAR . '=https://ci.example.test/atoms/callback');

        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));
        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        self::assertSame(
            [CloudflareTarget::CALLBACK_VAR => 'https://ci.example.test/atoms/callback'],
            $wrangler->lastCall('deploy')['args']['vars'],
        );
    }

    public function testUnsetCallbackEnvironmentReferenceFailsBeforeStaging(): void
    {
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true, 512, JSON_THROW_ON_ERROR);
        $config['environments']['production']['callback_url'] = '${UNSET_DEPLOY_CALLBACK}';
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));
        putenv('UNSET_DEPLOY_CALLBACK');

        $runner = new FakeProcessRunner();
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));
        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E070', $tester->getDisplay());
        self::assertSame([], $runner->runs);
        self::assertSame([], $wrangler->calls);
    }

    public function testDeployAcceptsCallbackUrlAsTheOperatorsFinalSay(): void
    {
        $command = $this->deployCommand(new FakeWrangler());

        self::assertTrue($command->getDefinition()->hasOption('callback-url'));
    }

    /**
     * A deploy with no callback URL anywhere still deploys — the Worker var
     * may be set on the Cloudflare side — but says so, naming the error the
     * first `$this->app()` would otherwise raise out of nowhere.
     */
    public function testDeployWithNoCallbackUrlWarnsAndForwardsNothing(): void
    {
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true);
        foreach (array_keys($config['environments']) as $name) {
            $config['environments'][$name]['callback_url'] = '';
        }
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));

        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));
        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        $deploy = $wrangler->lastCall('deploy');
        self::assertNotNull($deploy);
        self::assertSame([], $deploy['args']['vars']);
        self::assertStringContainsString('ATOMS-E080', $tester->getDisplay());
        // The advice names all four sources, nearest first — the file entry
        // is the committed default, not the only way to supply a callback.
        self::assertStringContainsString('--callback-url', $tester->getDisplay());
        self::assertStringContainsString('ATOMS_CALLBACK_URL', $tester->getDisplay());
        self::assertStringContainsString('.env.atoms.production', $tester->getDisplay());
        self::assertStringContainsString('"environments"."production"."callback_url"', $tester->getDisplay());
    }

    /**
     * The one supported way to turn the Worker's /debug routes on for ONE
     * environment: atoms.json's per-environment `debug_endpoints`, forwarded
     * as a Wrangler `--var`. The committed wrangler.jsonc is shared by every
     * environment, so a var living there would enable it everywhere.
     */
    public function testDebugEndpointsInAtomsJsonAreForwardedAsAVar(): void
    {
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true);
        $config['environments']['production']['debug_endpoints'] = true;
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));

        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        $deploy = $wrangler->lastCall('deploy');
        self::assertNotNull($deploy);
        self::assertSame(
            ['ATOMS_DEBUG_ENDPOINTS' => '1', CloudflareTarget::CALLBACK_VAR => 'https://acme.example.com'],
            $deploy['args']['vars'],
        );
        // Enabling a debug surface must be visible in the deploy log, and the
        // resolved-configuration table is where it is now stated.
        self::assertStringContainsString('Debug routes: enabled', $tester->getDisplay());
        self::assertStringContainsString('/debug is reachable on this Worker', $tester->getDisplay());
    }

    /**
     * The Worker directory is committed and co-versioned with the CLI, so a
     * CLI that moved on without it must refuse before anything is built or
     * shipped — naming both releases and the exact upgrade command.
     */
    public function testAWorkerDirectoryFromAnotherReleaseIsE108BeforeAnythingIsStagedOrDeployed(): void
    {
        $dir = $this->workerDir();
        self::stamp($dir, '0.0.1-other');
        $runner = new FakeProcessRunner();
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $dir,
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(1, $exit);
        $display = $tester->getDisplay();
        self::assertStringContainsString('ATOMS-E108', $display);
        self::assertStringContainsString('0.0.1-other', $display);
        self::assertStringContainsString(RuntimeVersion::VERSION, $display);
        self::assertStringContainsString('atoms-runtime-cloudflare upgrade', $display);
        self::assertSame([], $runner->runs, 'the refusal comes before staging');
        self::assertSame([], $wrangler->calls, 'the refusal comes before Wrangler is invoked');
    }

    /**
     * A directory with no stamp at all was scaffolded before stamps existed:
     * the same finding, with the version reported as unknown rather than
     * guessed.
     */
    public function testAnUnstampedWorkerDirectoryIsE108Too(): void
    {
        $dir = $this->workerDir();
        unlink($dir . '/' . RuntimeStamp::FILE);
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $dir,
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E108', $tester->getDisplay());
        self::assertStringContainsString('unknown release', $tester->getDisplay());
        self::assertSame([], $wrangler->calls);
    }

    /**
     * A successful deploy is not a deploy that is in force. This caveat is the
     * whole fix for the convergence finding — measured on a real account,
     * /healthz reached the new Worker while the first invocation still 404'd —
     * so dropping or rewording it away must fail the suite rather than pass it.
     */
    public function testSuccessSaysThatPropagationIsNotInstant(): void
    {
        $tester = new CommandTester($this->deployCommand(new FakeWrangler()));

        $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        $display = $tester->getDisplay();
        self::assertStringContainsString('propagates', $display);
        self::assertStringContainsString('previous', $display, 'the warning must name what is still being served');
        self::assertStringContainsString('atoms status', $display, 'and point at how to check');
    }

    public function testCredentialsReachOnlyTheChildEnvironment(): void
    {
        putenv('CLOUDFLARE_API_TOKEN=cf-secret-token');
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));

        $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        $deploy = $wrangler->lastCall('deploy');
        self::assertNotNull($deploy);
        self::assertSame(
            ['CLOUDFLARE_API_TOKEN' => 'cf-secret-token', 'CLOUDFLARE_ACCOUNT_ID' => 'cf-account-1234'],
            $deploy['target']->credentialEnv(),
        );
        self::assertStringNotContainsString(
            'cf-secret-token',
            $tester->getDisplay(),
            'the API token must never be echoed',
        );
    }

    public function testWranglerFailureMapsToE074AndShowsWranglerOutput(): void
    {
        $wrangler = new FakeWrangler();
        // A Cloudflare rejection that is not about credentials: those are
        // ATOMS-E072 now, and this test is about everything else.
        $wrangler->deployResult = FakeWrangler::failed(
            ['deploy'],
            "✘ [ERROR] A request to the Cloudflare API failed.\n  Script size too large [code: 10027]\n",
        );
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        $display = $tester->getDisplay();
        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E074', $display);
        self::assertStringContainsString('Script size too large', $display, "wrangler's own diagnosis must survive");
        self::assertFileDoesNotExist($wrangler->lastCall('deploy')['args']['configPath']);
    }

    public function testStagingFailureMapsToE074AndNeverDeploys(): void
    {
        $runner = new FakeProcessRunner(new ProcessResult(1, '', 'Error: atom Counter declares /app/Counter.php, which is not in the bundle'));
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        $display = $tester->getDisplay();
        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E074', $display);
        self::assertStringContainsString('not in the bundle', $display);
        self::assertSame([], $wrangler->calls, 'a bundle that will not stage must never be deployed');
    }

    public function testUnsupportedCoreStagingFailureMapsToE043AndNeverDeploys(): void
    {
        $runner = new FakeProcessRunner(new ProcessResult(
            1,
            '',
            'Error: ATOMS-E043: Bundle was built against atoms/core 0.2.0, but this runtime supports ^0.1.',
        ));
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        $display = $tester->getDisplay();
        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E043', $display);
        self::assertStringContainsString('0.2.0', $display);
        self::assertStringContainsString('^0.1', $display);
        self::assertStringNotContainsString('ATOMS-E074', $display);
        self::assertSame([], $wrangler->calls);
    }

    public function testMissingApiTokenDefersToWranglersOwnLoginSession(): void
    {
        putenv('CLOUDFLARE_API_TOKEN');
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        self::assertStringNotContainsString('ATOMS-E072', $tester->getDisplay());

        $call = $wrangler->lastCall('deploy');
        self::assertNotNull($call, 'a token-less deploy must still reach Wrangler');
        // Nothing injected: the absence is what lets Wrangler use the OAuth
        // session `wrangler login` maintains, which Atoms never sees.
        self::assertArrayNotHasKey('CLOUDFLARE_API_TOKEN', $call['target']->credentialEnv());
    }

    public function testWranglerHavingNoCredentialsEitherMapsToE072(): void
    {
        putenv('CLOUDFLARE_API_TOKEN');
        $wrangler = new FakeWrangler();
        $wrangler->deployResult = FakeWrangler::failed(
            ['deploy'],
            "✘ [ERROR] In a non-interactive environment, it's necessary to set a CLOUDFLARE_API_TOKEN "
            . "environment variable for wrangler to work.\n",
        );
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        $display = $tester->getDisplay();
        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E072', $display);
        self::assertStringNotContainsString('ATOMS-E074', $display);
        // Wrangler's own diagnosis is printed, not summarised away.
        self::assertStringContainsString('non-interactive environment', $display);
    }

    public function testMissingAccountIdAlsoDefersToWrangler(): void
    {
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $this->rootWithoutAccountId(),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        // A login that reaches exactly one account resolves it without being
        // told, so an absent account id cannot be an error before Wrangler runs.
        self::assertSame(0, $exit, $tester->getDisplay());
        $call = $wrangler->lastCall('deploy');
        self::assertNotNull($call);
        self::assertArrayNotHasKey('CLOUDFLARE_ACCOUNT_ID', $call['target']->credentialEnv());
    }

    public function testWranglerUnableToChooseAnAccountMapsToE075(): void
    {
        $wrangler = new FakeWrangler();
        $wrangler->deployResult = FakeWrangler::failed(
            ['deploy'],
            "✘ [ERROR] More than one account available but unable to select one in non-interactive mode.\n"
            . "  Please set the appropriate `account_id` or assign it to the CLOUDFLARE_ACCOUNT_ID "
            . "environment variable.\n",
        );
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $this->rootWithoutAccountId(),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        $display = $tester->getDisplay();
        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E075', $display);
        self::assertStringNotContainsString('ATOMS-E074', $display);
        // Wrangler lists the accounts it can see; that list is the fix.
        self::assertStringContainsString('More than one account available', $display);
    }

    /** A copy of the fixture whose atoms.json carries no account_id. */
    private function rootWithoutAccountId(): string
    {
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true);
        unset($config['environments']['production']['account_id']);
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));

        return $root;
    }

    public function testUnusableWorkerDirectoryMapsToE076(): void
    {
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));

        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            // Exists, but holds no wrangler config: the "you forgot npm ci /
            // pointed at the wrong tree" case.
            '--worker-dir' => $this->freshDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E076', $tester->getDisplay());
        self::assertSame([], $wrangler->calls);
    }
    /**
     * The per-environment hostnames land in the generated config's `routes`,
     * each flagged as a custom domain, so the user's own file never has to
     * decide them for every environment at once.
     */
    public function testCustomDomainsAreWrittenIntoTheGeneratedConfig(): void
    {
        $root = $this->tempCopy('sample-app');
        $config = json_decode((string) file_get_contents($root . '/atoms.json'), true);
        $config['environments']['production']['custom_domains'] = ['atoms.example.com'];
        file_put_contents($root . '/atoms.json', json_encode($config, JSON_THROW_ON_ERROR));

        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));
        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        $deploy = $wrangler->lastCall('deploy');
        self::assertNotNull($deploy);
        self::assertSame(['atoms.example.com'], $deploy['target']->customDomains);
        self::assertSame(
            [['pattern' => 'atoms.example.com', 'custom_domain' => true]],
            $deploy['args']['config']['routes'],
        );
        self::assertStringContainsString('Serving:', $tester->getDisplay());
        self::assertStringContainsString('atoms.example.com', $tester->getDisplay());
    }

    /**
     * Noticed, not refused, and not shipped.
     *
     * Routing in the user's file is dropped from the generated config, and
     * the environment's own routing takes its place. A hostname someone wrote
     * there would otherwise go quietly unserved, so the deploy says what it
     * ignored; a project that put its hostname there is not wrong, and this
     * command must not start failing for it.
     */
    public function testTopLevelRoutingInTheWorkerConfigIsNoticedAndReplaced(): void
    {
        $dir = $this->workerDir();
        file_put_contents($dir . '/wrangler.jsonc', json_encode([
            'name' => 'atoms-worker',
            'main' => 'src/index.js',
            'compatibility_date' => '2026-08-01',
            'routes' => [['pattern' => 'atoms.example.com', 'custom_domain' => true]],
        ], JSON_THROW_ON_ERROR));

        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));
        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $dir,
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(0, $exit, $tester->getDisplay());
        $deploy = $wrangler->lastCall('deploy');
        self::assertNotNull($deploy, 'the deploy still happens');
        $display = $tester->getDisplay();
        self::assertStringContainsString('declares routes or a custom domain at the top level', $display);
        self::assertStringContainsString('ignored', $display);
        self::assertStringContainsString('"custom_domains"', $display);
        // The fixture environment declares no routing, so none ships — the
        // file's custom domain in particular does not.
        self::assertArrayNotHasKey('routes', $deploy['args']['config']);
        // The rest of the file travels through with paths relative to the
        // same Worker directory as the original config.
        self::assertSame('src/index.js', $deploy['args']['config']['main']);
        self::assertSame('2026-08-01', $deploy['args']['config']['compatibility_date']);
    }

    public function testAWranglerTomlIsRefusedBeforeAnythingIsBuilt(): void
    {
        $dir = $this->workerDir();
        unlink($dir . '/wrangler.jsonc');
        file_put_contents($dir . '/wrangler.toml', "name = \"atoms-worker\"\n");

        $wrangler = new FakeWrangler();
        $runner = new FakeProcessRunner();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));
        $exit = $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $dir,
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E076', $tester->getDisplay());
        self::assertStringContainsString('convert it to wrangler.jsonc', $tester->getDisplay());
        self::assertSame([], $runner->runs, 'nothing is staged');
        self::assertSame([], $wrangler->calls);
    }

    public function testAWorkerConfigWithoutRoutingSaysNothing(): void
    {
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler));
        $tester->execute([
            '--root' => $this->fixtureDir('sample-app'),
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--bundle' => $this->bundleFile(),
        ]);

        self::assertStringNotContainsString('top level', $tester->getDisplay());
    }

    public function testRelativeBundlePathResolvesAgainstCurrentDirectoryAndDefaultsManifestBesideIt(): void
    {
        $callerDir = $this->freshDir();
        mkdir($callerDir . '/dist/nested', 0777, true);
        file_put_contents($callerDir . '/dist/nested/bundle.tar.gz', (string) gzencode('dummy'));
        file_put_contents($callerDir . '/dist/nested/manifest.json', '{"schema":1,"atoms":[]}');
        file_put_contents($callerDir . '/bundle.tar.gz', (string) gzencode('dummy'));
        file_put_contents($callerDir . '/manifest.json', '{"schema":1,"atoms":[]}');

        $previousCwd = getcwd();
        self::assertIsString($previousCwd);
        chdir($callerDir);
        try {
            $resolvedCallerDir = (string) getcwd();
            $dir = $this->workerDir();

            foreach ([
                ['dist/nested/bundle.tar.gz', $resolvedCallerDir . '/dist/nested/bundle.tar.gz', $resolvedCallerDir . '/dist/nested/manifest.json'],
                ['bundle.tar.gz', $resolvedCallerDir . '/bundle.tar.gz', $resolvedCallerDir . '/manifest.json'],
            ] as [$relativeBundle, $expectedBundle, $expectedManifest]) {
                $runner = new FakeProcessRunner();
                $wrangler = new FakeWrangler();
                $tester = new CommandTester($this->deployCommand($wrangler, $runner));

                $exit = $tester->execute([
                    '--root' => $this->fixtureDir('sample-app'),
                    '--env' => 'production',
                    '--worker-dir' => $dir,
                    '--bundle' => $relativeBundle,
                ]);

                self::assertSame(0, $exit, $tester->getDisplay());
                self::assertCount(1, $runner->runs);
                self::assertSame($dir, $runner->runs[0]['cwd']);
                self::assertSame($expectedBundle, $runner->runs[0]['command'][2]);
                self::assertSame($expectedManifest, $runner->runs[0]['command'][3]);
            }
        } finally {
            chdir($previousCwd);
        }
    }

    public function testRelativeManifestPathResolvesAgainstCurrentDirectory(): void
    {
        $callerDir = $this->freshDir();
        mkdir($callerDir . '/bundles', 0777, true);
        mkdir($callerDir . '/manifests', 0777, true);
        file_put_contents($callerDir . '/bundles/bundle.tar.gz', (string) gzencode('dummy'));
        file_put_contents($callerDir . '/manifests/custom.json', '{"schema":1,"atoms":[]}');

        $previousCwd = getcwd();
        self::assertIsString($previousCwd);
        chdir($callerDir);
        try {
            $resolvedCallerDir = (string) getcwd();
            $runner = new FakeProcessRunner();
            $wrangler = new FakeWrangler();
            $tester = new CommandTester($this->deployCommand($wrangler, $runner));

            $exit = $tester->execute([
                '--root' => $this->fixtureDir('sample-app'),
                '--env' => 'production',
                '--worker-dir' => $this->workerDir(),
                '--bundle' => 'bundles/bundle.tar.gz',
                '--manifest' => 'manifests/custom.json',
            ]);

            self::assertSame(0, $exit, $tester->getDisplay());
            self::assertCount(1, $runner->runs);
            self::assertSame($resolvedCallerDir . '/bundles/bundle.tar.gz', $runner->runs[0]['command'][2]);
            self::assertSame($resolvedCallerDir . '/manifests/custom.json', $runner->runs[0]['command'][3]);
        } finally {
            chdir($previousCwd);
        }
    }

    public function testManifestWithoutBundleIsRejectedBeforeBuildingOrStaging(): void
    {
        $root = $this->tempCopy('sample-app');
        $runner = new FakeProcessRunner();
        $wrangler = new FakeWrangler();
        $tester = new CommandTester($this->deployCommand($wrangler, $runner));

        $exit = $tester->execute([
            '--root' => $root,
            '--env' => 'production',
            '--worker-dir' => $this->workerDir(),
            '--manifest' => '.atoms/build/manifest.json',
        ]);

        self::assertSame(1, $exit);
        self::assertStringContainsString('ATOMS-E114', $tester->getDisplay());
        self::assertStringContainsString('--manifest cannot be used without --bundle.', $tester->getDisplay());
        self::assertStringContainsString('Fix: Pass --bundle <path> together with --manifest <path>', $tester->getDisplay());
        self::assertDirectoryDoesNotExist($root . '/.atoms/build');
        self::assertSame([], $runner->runs);
        self::assertSame([], $wrangler->calls);
    }

    public function testInvalidCallbackUrlFailsBeforeBuildingStagingOrPackaging(): void
    {
        foreach ([
            ['missing-scheme', 'ATOMS_CALLBACK_URL "missing-scheme" is not a valid absolute URL'],
            ['https://service.123/callback', 'ATOMS_CALLBACK_URL "https://service.123/callback" is not a valid absolute URL'],
            ['http://example.com/atoms/callback', 'ATOMS_CALLBACK_URL must use "https:", or "http:" only for a loopback host (127.0.0.1, localhost, [::1]); got "http://example.com"'],
        ] as [$badUrl, $workerError]) {
            foreach ([false, true] as $dryRun) {
                $root = $this->tempCopy('sample-app');
                $stagerRunner = new FakeProcessRunner();
                $validatorRunner = new FakeProcessRunner(new ProcessResult(2, '', $workerError));
                $wrangler = new FakeWrangler();
                $tester = new CommandTester($this->deployCommand($wrangler, $stagerRunner, $validatorRunner));

                $exit = $tester->execute([
                    '--root' => $root,
                    '--env' => 'production',
                    '--worker-dir' => $this->workerDir(),
                    '--callback-url' => $badUrl,
                    '--dry-run' => $dryRun,
                ]);

                self::assertSame(1, $exit);
                self::assertStringContainsString('ATOMS-E070', $tester->getDisplay());
                self::assertStringContainsString('--callback-url', $tester->getDisplay());
                self::assertStringContainsString($workerError, $tester->getDisplay());
                self::assertCount(1, $validatorRunner->runs);
                self::assertSame($badUrl, $validatorRunner->runs[0]['env']['ATOMS_VALIDATE_CALLBACK_URL']);
                self::assertDirectoryDoesNotExist($root . '/.atoms/build');
                self::assertSame([], $stagerRunner->runs);
                self::assertSame([], $wrangler->calls);
            }
        }
    }
}
