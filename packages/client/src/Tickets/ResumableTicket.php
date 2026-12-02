<?php

declare(strict_types=1);

namespace Atoms\Client\Tickets;

/** Credentials for the initial upgrade and subsequent refreshes of one browser grant. */
final readonly class ResumableTicket
{
    public function __construct(
        public string $ticket,
        public string $resume,
        public string $grantId,
        public int $expiresAtMs,
        public int $resumeExpiresAtMs,
    ) {
    }

    /** @return array{expiresAtMs: int, resumeExpiresAtMs: int} */
    public function __debugInfo(): array
    {
        return ['expiresAtMs' => $this->expiresAtMs, 'resumeExpiresAtMs' => $this->resumeExpiresAtMs];
    }
}
