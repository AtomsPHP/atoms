<?php

declare(strict_types=1);

namespace Atoms\Cli\Command;

use Atoms\Cli\Build\RustPackager;
use Atoms\Cli\Cloudflare\CloudflareTarget;
use Atoms\Errors\AtomsError;
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;

#[AsCommand(name: 'stage', description: 'Stage saved Rust Atom artifacts in a Worker directory')]
final class StageCommand extends AbstractCommand
{
    public function __construct(private readonly RustPackager $packager = new RustPackager())
    {
        parent::__construct();
    }

    protected function configure(): void
    {
        parent::configure();
        $this->addArgument('artifacts', InputArgument::IS_ARRAY | InputArgument::REQUIRED, 'Rust Atom artifacts');
        $this->addOption('worker', null, InputOption::VALUE_REQUIRED, 'Worker directory (defaults to atoms-worker beside atoms.json)');
        $this->addOption('php', null, InputOption::VALUE_REQUIRED, 'Generated PHP bundle in the Worker src directory');
    }

    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        try {
            $worker = self::stringOption($input, 'worker') ?? $this->atomsJson($input)->rootDir . '/' . CloudflareTarget::DEFAULT_WORKER_DIR;
            $args = ['stage', '--worker', $worker];
            $php = self::stringOption($input, 'php');
            if ($php !== null) {
                array_push($args, '--php', $php);
            }
            /** @var list<string> $artifacts */
            $artifacts = $input->getArgument('artifacts');
            $this->packager->run([...$args, '--', ...$artifacts]);
        } catch (AtomsError $e) {
            $output->writeln($e->getMessage(), OutputInterface::OUTPUT_RAW);

            return self::FAILURE;
        }

        return self::SUCCESS;
    }
}
