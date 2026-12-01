<?php

declare(strict_types=1);

use Atoms\Tests\Integration\Adapters\CallbackCases;
use Atoms\Tests\Integration\Adapters\Host\HostOptions;
use Atoms\Tests\Integration\Adapters\Host\HostRequest;
use Atoms\Tests\Integration\Adapters\Support\CallbackSigner;

require dirname(__DIR__, 3) . '/vendor/autoload.php';

$endpoint = $argv[1];
$signer = new CallbackSigner((string) getenv('ATOMS_SHARED_SECRET'));
$options = new HostOptions($endpoint, $signer->sharedSecretBase64(), '/receiver/custom-path', []);
$send = static function (HostRequest $request) use ($endpoint): array {
    $headers = ['Content-Type: application/json'];
    foreach ($request->headers as $key => $value) {
        $headers[] = "$key: $value";
    }
    $context = stream_context_create(['http' => [
        'method' => $request->method, 'header' => implode("\r\n", $headers),
        'content' => $request->body, 'ignore_errors' => true, 'timeout' => 5,
    ]]);
    $body = file_get_contents($endpoint . $request->path, false, $context);
    $responseHeaders = function_exists('http_get_last_response_headers')
        ? http_get_last_response_headers() : $http_response_header;
    if (!preg_match('/^HTTP\/\S+ (\d+)/', $responseHeaders[0], $match)) {
        throw new RuntimeException('Missing HTTP status');
    }
    return [(int) $match[1], $body];
};
foreach (CallbackCases::all() as $case) {
    $request = ($case->build)($signer, $options);
    if ($case->primeFirst && $send($request)[0] !== 200) {
        throw new RuntimeException("Replay priming failed for {$case->key}");
    }
    [$status, $body] = $send($request);
    if ($status !== $case->expectedStatus || $body !== $case->expectedBody) {
        throw new RuntimeException("{$case->key}: expected {$case->expectedStatus} {$case->expectedBody}, received $status $body");
    }
    echo "PASS {$case->key}\n";
}
