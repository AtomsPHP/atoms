<?php
declare(strict_types=1);

// Leave an unread host allocation before each kind of exchange. A short read
// can be caught by PHP. Subsequent exchanges must still receive their own data.
foreach (['!' => 'sync', '~' => 'park'] as $tag => $expected) {
    $stream = fopen('/dev/atoms-reply', 'rb');
    $length = atoms_exchange_length('!partial');
    if ($length !== 64000 || fread($stream, 1) !== 'x') {
        throw new LogicException('Expected a partial host reply');
    }
    fclose($stream);
    if (post_message_to_js($tag . 'next') !== $expected) {
        throw new LogicException('Read a stale host reply');
    }
}

trigger_error('loader warning', E_USER_WARNING);
function failWithTrace(int $depth): never
{
    if ($depth > 0) {
        failWithTrace($depth - 1);
    }
    throw new RuntimeException('loader failure');
}
failWithTrace(30);
