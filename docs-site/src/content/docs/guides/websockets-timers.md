---
title: WebSockets and timers
description: Durable connections, broadcasts, and named one-shot timers.
---

## WebSockets

An Atom receives WebSocket events through three lifecycle handlers:
`onConnect()`, `onMessage()`, and `onDisconnect()`. They do nothing in the
base `Atom` class; override the ones your Atom needs. An Atom that only
broadcasts, such as a read-only live dashboard, needs none of them.

Client connections are grouped into channels. A client names its channels in the
`?channels=` query parameter when it connects, comma-separated when there is
more than one (`?channels=lobby,game`). The Atom can then call
`broadcast('lobby', ...)` to send a message to every connection that joined
`lobby`.

```php
public function onConnect(Connection $connection, array $params): void
{
    // $params holds every query key from the connection URL — except the
    // reserved `ticket` key — merged with any claims a verified ticket
    // carried.
}

public function onMessage(Connection $connection, Message $message): void
{
    // Runs when a message is received from a connected client
    $this->broadcast('lobby', ['message' => $message->payload()]);
}

public function onDisconnect(Connection $connection): void
{
    // You can attempt cleanup here
}
```

### Broadcast-only Atoms

Calling `publish()` sends an update to clients connected with `channels=all`:

```php title="app/Atoms/Dashboard.php"
<?php

declare(strict_types=1);

namespace App\Atoms;

use Atoms\Atom;

final class Dashboard extends Atom
{
    public function publish(): void
    {
        $this->broadcast('all', ['updated' => true]);
    }
}
```

### Connecting

A browser authenticates with a short-lived connection ticket carried in the URL. Your application mints the ticket
and builds the connection URL from it:

```php
# Laravel. Symfony and plain-PHP versions are at the end of this page.
use App\Atoms\GameRoom;
use Atoms\Laravel\Facades\Atoms;

$ticket = Atoms::ticket(GameRoom::class, $roomId, ['client_id' => (string) $user->id]);
$url = Atoms::wsUrl(GameRoom::class, $roomId, [
    'channels' => ['lobby'],
    'ticket' => (string) $ticket,
]);
```

A ticket is a signed string, scoped to one Atom instance and valid for 60
seconds by default. The Worker checks its signature and expiry before it
accepts the connection.

Ticket claims, such as `client_id` above, are merged over the browser's own
query parameters, so a browser cannot replace them in the `$params` passed to
`onConnect()`. A ticket holds at most 16 claims totaling 2048 bytes.

### Reconnecting after a browser refresh

Use a resumable grant when your app serves the page and the WebSocket upgrade
on the same origin. Route `/ws/*` on the app host to the Worker. Keep bearer
authentication enabled on a public route. Set these options in the Worker's
`wrangler.jsonc`, using your browser-facing HTTPS origin including any
non-default port. Query-string redaction also belongs on your reverse proxy.
Exclude Cookie, Set-Cookie and internal request headers from request logs.

```jsonc
"vars": { "ATOMS_WS_RESUME_ORIGIN": "https://app.example.com" },
"observability": { "enabled": true, "redact_query_string": true }
```

Create a binding once when the user signs in and retain it in their server-side
session. Send its dedicated host-only cookie with the login response. Reuse the
session value across tabs. Rotate it when the login changes. In Laravel, exempt
`__Host-atoms-resume` from cookie encryption so the Worker receives its raw value.

The application's authorized ticket endpoint issues a distinct grant for each
connection. Record the Atom, grant ID and initial ticket expiry against the
login before returning the two URLs. Mark the response `Cache-Control: no-store`.
The examples give the browser one minute to connect and a fixed one-hour window
in which to resume. Use claims for every identity or permission the guest
trusts. Query parameters and requested channels are browser input and may
need authorization in the guest's connect handler.

**PHP** (application-side, with an authenticated session and a `TicketIssuer`)

```php
use Atoms\Client\Tickets\ResumeCookie;

// During login, after session_start().
$cookie = ResumeCookie::forSession(null);
$_SESSION['atoms_binding'] = $cookie->value();
header('Set-Cookie: ' . $cookie->setCookieHeader(), false);

// In the ticket endpoint, after checking this user's access to $roomId.
$cookie = ResumeCookie::forSession($_SESSION['atoms_binding']);
$grant = $issuer->issueResumable('GameRoom', $roomId, $cookie, 3_600_000,
    ['client_id' => (string) $userId], ttlMs: 60_000);
$_SESSION['atoms_grants'][$grant->grantId] = [$roomId, $grant->expiresAtMs];
$path = '/ws/GameRoom/' . rawurlencode($roomId);
header('Cache-Control: no-store');
header('Content-Type: application/json');
echo json_encode([
    'initial' => $path . '?ticket=' . $grant->ticket . '&channels=lobby',
    'resume' => $path . '?ticket=' . $grant->resume,
], JSON_THROW_ON_ERROR);
```

**Rust** (application-side, with an `atoms_laravel::Client`)

```rust
use atoms_laravel::ResumeCookie;
use std::collections::BTreeMap;

// During login, save cookie.value() in the session and send this Set-Cookie header.
let cookie = ResumeCookie::for_session(None);
let set_cookie = cookie.set_cookie_header();

// In the authorized endpoint, load the saved binding for this login.
let cookie = ResumeCookie::for_session(Some(&saved_binding));
let claims = BTreeMap::from([("client_id".to_owned(), user_id.to_string())]);
let grant = client.keys.resumable_ticket("GameRoom", &room_id, &cookie, &claims,
    60_000, 3_600_000)?;
let initial = client.ws_url("GameRoom", &room_id, &[("ticket", &grant.ticket), ("channels", "lobby")])?;
let resume = client.ws_url("GameRoom", &room_id, &[("ticket", &grant.resume)])?;
```

Configure the URL builder with the public app origin when returning absolute
URLs. Keep `grant.grant_id` and `grant.expires_at` with the login. Return
`initial` and `resume` to the browser. A resume URL takes only the `ticket`
query key. The host restores the original claims, browser parameters and
accepted channels.

**Browser** (shared by PHP and Rust)

```js
async function connectRoom(roomId) {
  const key = 'atoms:GameRoom:' + roomId;
  let path = sessionStorage.getItem(key);
  let issued;
  if (!path) {
    // This app endpoint authenticates the login and authorizes this room.
    const response = await fetch('/rooms/' + encodeURIComponent(roomId) + '/socket', { method: 'POST' });
    if (!response.ok) throw new Error('Room authorization failed');
    issued = await response.json();
    path = issued.initial;
  }
  const url = new URL(path, location.origin);
  url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(url);
  if (issued) socket.addEventListener('open', () => sessionStorage.setItem(key, issued.resume), {once: true});
  return socket;
}
```

A refresh opens a fresh connection and runs the ordinary connect handler
again. Send current application state from that handler. A duplicated tab
holding the same resume URL replaces the earlier socket. Independently
authorized tabs each keep their own connection. The default grace period
after disconnection is 30 seconds. For a denied resume, remove that room's
saved URL and request fresh authorization when the user reconnects.
Use the normal short-lived ticket flow for an unrelated Worker origin.

On logout or a permission change, stop issuing grants for that login and revoke
each recorded grant before discarding the session. PHP uses
`$client->revokeGrant('GameRoom', $roomId, $grantId, $expiresAtMs)`.
Rust uses `client.revoke_grant("GameRoom", &room_id, &grant_id, Some(expires_at)).await?`.
The expiry argument covers issued tickets still awaiting their first connection.
Revocation closes an active socket and prevents resume across eviction.
Expire the cookie and clear tab storage on logout. Clearing browser data alone
leaves a copied cookie and credential pair usable until the grant is revoked
or expires.

### Sending and receiving messages

`Connection` exposes `id()`, `send(string $payload)`, `sendJson(array $payload)`, and `close()`.

| Call | Sends to | The client receives |
|---|---|---|
| `$connection->send($string)` | one connection | the string as is |
| `$connection->sendJson($array)` | one connection | the array as a bare JSON object |
| `$this->broadcast($channel, $array)` | every connection on the channel | `{"kind":"broadcast","channel":"lobby","payload":{...}}` |

The broadcast envelope names the channel so a client on several channels can
tell where a frame came from. To reach every connection at once, have all
clients join one shared channel, such as `channels=all`.

`send()` sends a text frame when the payload is valid UTF-8 and a binary frame
otherwise.

A client message arrives in `onMessage()` as a `Message`. `payload()` returns
its content as a string, and `json()` decodes a JSON payload to an array.

Clients may also send binary frames. `payload()` then returns the raw bytes,
and `isBinary()` tells you which kind arrived.

### Behavior

An open socket stays connected when the Atom is evicted from memory. The next
message or close event wakes the Atom back up.

A message sent inside a database transaction goes out even if the transaction
later rolls back. A message sent during `onDisconnect()` can be dropped by the
closing socket.

An inbound message over the size limit (128 KiB by default) closes the socket
with code `1009` and never reaches `onMessage()`.

`onDisconnect()` can occasionally run twice for the same connection, so make
its cleanup safe to repeat.

## Timers

A timer is a named, one-shot alarm that survives eviction. Schedule one with
a name and a `\DateTimeImmutable` due time, and handle it in `onTimer()`:

```php
$this->timers()->schedule('expire-lobby', new \DateTimeImmutable('+10 minutes'));

protected function onTimer(string $name): void
{
    if ($name === 'expire-lobby') {
        $this->db()->execute('UPDATE rooms SET expired = 1');
    }
}
```

Scheduling a name that already exists replaces its due time, and
`$this->timers()->cancel($name)` on a name that doesn't exist does nothing. Inside
`$this->db()->transaction()`, scheduling and canceling roll back with the
transaction. An Atom can have up to 10,000 scheduled timers by default; see
[Limits](/reference/limits/#configurable-runtime-limits) to change it.

A timer is removed just before `onTimer()` runs, so it is never retried. If
the handler throws or the turn fails, the failure is logged and the timer is
gone. If you need another attempt, schedule a new timer yourself.

Use a timer instead of `sleep()` or a polling loop; see
[the clock does not advance inside a turn](/reference/limits/#the-clock-does-not-advance-inside-a-turn).

## Minting tickets in Symfony

`Atoms\Client\AtomsClient` and `Atoms\Client\Tickets\TicketIssuer` are both autowireable (service ids `atoms.client` and `atoms.ticket_issuer`). `TicketIssuer::issue()` takes the wire type name — the Atom class basename — which `AtomsClient::wireType()` derives:

```php
use App\Atoms\GameRoom;
use Atoms\Client\AtomsClient;
use Atoms\Client\Tickets\TicketIssuer;

class GameRoomController
{
    public function __construct(
        private AtomsClient $atoms,
        private TicketIssuer $tickets,
    ) {}

    public function connectUrl(string $roomId, string $userId): string
    {
        $ticket = $this->tickets->issue(
            AtomsClient::wireType(GameRoom::class),
            $roomId,
            ['client_id' => $userId],
        );

        return $this->atoms->wsUrl(GameRoom::class, $roomId, [
            'channels' => ['lobby'],
            'ticket' => (string) $ticket,
        ]);
    }
}
```

## Minting tickets in plain PHP

The [plain-PHP example](https://github.com/AtomsPHP/atoms/tree/main/examples/plain-php) builds an `AtomsClient` and a `TicketIssuer` through its `AtomsBootstrap` class and exposes them as `client()` and `tickets()`:

```php
use App\Atoms\GameRoom;
use Atoms\Client\AtomsClient;

$ticket = $app->tickets()->issue(
    AtomsClient::wireType(GameRoom::class),
    $roomId,
    ['client_id' => $userId],
);

$url = $app->client()->wsUrl(GameRoom::class, $roomId, [
    'channels' => ['lobby'],
    'ticket' => (string) $ticket,
]);
```

## Minting tickets in Laravel for Rust

In a [Laravel for Rust](/getting-started/laravel-rust/) application, inject `atoms_laravel::Client`, mint the ticket through `client.keys.ticket()`, and build the URL with `client.ws_url()`:

```rust
use std::collections::BTreeMap;

let claims = BTreeMap::from([("client_id".to_owned(), user_id.to_owned())]);
let ticket = client.keys.ticket("GameRoom", &room_id, &claims, 60_000)?;
let url = client.ws_url(
    "GameRoom",
    &room_id,
    &[("channels", "lobby"), ("ticket", &ticket.value)],
)?;
```
