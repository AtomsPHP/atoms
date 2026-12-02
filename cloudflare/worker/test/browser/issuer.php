<?php

declare(strict_types=1);

use Atoms\Client\AtomsConfig;
use Atoms\Client\Tickets\ResumeCookie;
use Atoms\Client\Tickets\TicketIssuer;

require dirname(__DIR__, 4) . '/vendor/autoload.php';

[$script, $type, $id, $ttl, $resumeTtl] = $argv;
$config = new AtomsConfig('http://localhost', (string) getenv('ATOMS_SHARED_SECRET'));
$cookie = ResumeCookie::forSession(getenv('TEST_SESSION_BINDING') ?: null);
$grant = (new TicketIssuer($config))->issueResumable(
    $type, $id, $cookie, (int) $resumeTtl, ['player' => 'alice'], (int) $ttl
);
echo json_encode([
    'ticket' => $grant->ticket, 'resume' => $grant->resume, 'grantId' => $grant->grantId,
    'expiresAt' => $grant->expiresAtMs, 'setCookie' => $cookie->setCookieHeader(), 'binding' => $cookie->value(),
], JSON_THROW_ON_ERROR);
