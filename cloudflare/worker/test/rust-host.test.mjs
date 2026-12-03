import assert from 'node:assert/strict';
import test from 'node:test';
import { RustHost } from '../src/rust-host.js';
import { retryableFor, statusFor } from '../src/errors.js';

function runWithReply(reply, result = 'json', profile) {
	const host = Object.create(RustHost.prototype);
	host.owner = { identity: { type: 'Test', id: 'one' }, turnBudget: { exhausted: false } };
	host.descriptor = { guest_profile: profile, methods: { read: { args: [], result } } };
	host.step = () => reply;
	return host.run({ kind: 'invoke', method: 'read', args: [] });
}

test('guest-defined and platform error codes become non-retryable domain errors', async () => {
	for (const code of ['custom', 'internal', 'rate_limited', 'turn_deadline_exceeded', 'constructor', '__proto__']) {
		const reply = await runWithReply({ ok: false, error: { code, message: 'guest failed' } });
		assert.deepEqual(reply.error, { code: 'atom_exception', class: 'atoms_guest::Error', message: 'guest failed' });
		assert.equal(retryableFor(reply.error.code), false);
	}
	assert.equal(statusFor('constructor'), statusFor('internal'));
	assert.equal(retryableFor('__proto__'), retryableFor('internal'));
});

test('an unrecognized TinyGo error uses the Go domain error class', async () => {
	const step = await runWithReply({ ok: false, error: { code: 'custom', message: 'failed' } }, 'json', 'tinygo-reactor-v1');
	assert.deepEqual(step.error, { code: 'atom_exception', class: 'atoms_go.Error', message: 'failed' });
});

test('callback, dispatch and HTTP failures keep their non-retryable wire codes', async () => {
	for (const code of [
		'callback_not_configured', 'callback_unsigned', 'callback_body_invalid', 'callback_too_large',
		'callback_timeout', 'callback_transport', 'dispatch_limit',
		'ATOMS-E117', 'ATOMS-E118', 'ATOMS-E119', 'ATOMS-E120', 'ATOMS-E121', 'ATOMS-E122', 'ATOMS-E123', 'ATOMS-E124',
	]) {
		const reply = await runWithReply({ ok: false, error: { code, message: 'host operation failed' } });
		assert.equal(reply.error.code, code);
		assert.equal(retryableFor(code), false);
	}
});

test('Rust results validate int64 tags and preserve valid wire values', async () => {
	const invalid = { $atoms_int64: '9223372036854775808' };
	const valid = { $atoms_int64: '9223372036854775807' };
	for (const [type, wrap] of [
		['int', tag => tag],
		['list', tag => [{ n: tag }]],
		['map', tag => ({ list: [tag] })],
		['json', tag => [{ list: [tag] }]],
	]) {
		await assert.rejects(runWithReply({ ok: true, result: wrap(invalid) }, type),
			error => error.code === 'internal' && error.cause.code === 'int64_range');
		const reply = { ok: true, result: wrap(valid) };
		assert.deepEqual(await runWithReply(reply, type), reply);
	}
});

test('a trapped Rust export leaves the turn without re-entering the guest allocator', () => {
	const host = Object.create(RustHost.prototype);
	const trap = new WebAssembly.RuntimeError('trapped during turn');
	host.write = () => [0, 1];
	host.exports = {
		turn_start: () => { throw trap; },
		atoms_free: () => assert.fail('freed an input after a trap'),
	};
	assert.throws(() => host.step('turn_start', '{}'), error => error === trap);
	assert.equal(host.inTurn, false);
});
