<?php

declare(strict_types=1);

namespace Atoms\Client\Tickets;

/** Host-only WebSocket binding, retained in the app's server-side login session. */
final class ResumeCookie
{
    public const NAME = '__Host-atoms-resume';

    private function __construct(private readonly string $value)
    {
    }

    /** Create once on login and reuse the saved value for this session's grants. */
    public static function forSession(#[\SensitiveParameter] ?string $savedValue): self
    {
        if ($savedValue === null || preg_match('/\A[0-9a-f]{64}\z/', $savedValue) !== 1) {
            return new self(bin2hex(random_bytes(32)));
        }

        return new self($savedValue);
    }

    public function value(): string
    {
        return $this->value;
    }

    public function setCookieHeader(): string
    {
        return self::NAME . '=' . $this->value . '; Path=/; Secure; HttpOnly; SameSite=Strict';
    }

    /** @return array{} */
    public function __debugInfo(): array
    {
        return [];
    }
}
