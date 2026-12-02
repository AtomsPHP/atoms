import assert from 'node:assert/strict';
import { createHash, createHmac, hkdfSync } from 'node:crypto';
import { registerHooks } from 'node:module';
import test from 'node:test';
import { loadConfig } from '../src/config.js';
import { verifyTicket } from '../src/tickets.js';

registerHooks({
	resolve(specifier, context, next) {
		if (specifier === './atom-do.js') {
			return { url: 'data:text/javascript,export class AtomDurableObject {}', shortCircuit: true };
		}
		if (specifier === './bundle.generated.js') {
			return { url: 'data:text/javascript,export default {asyncifyLoader:{},phpHost:{},manifest:{atoms:{Room:{}}}}', shortCircuit: true };
		}
		return next(specifier, context);
	},
});
const { default: worker } = await import('../src/index.js');

const root = Buffer.alloc(32, 1);
const previous = Buffer.alloc(32, 2);
const origin = 'https://app.test';
const cookie = 'ab'.repeat(32);
const binding = createHash('sha256').update(cookie).digest('hex');
const grantId = '09'.repeat(16);
const now = Date.now();
const headers = { Upgrade: 'websocket', Origin: origin, Cookie: '__Host-atoms-resume=' + cookie };
const env = { ATOMS_SHARED_SECRET: root.toString('base64'), ATOMS_WS_RESUME_ORIGIN: origin };
const admit = { t: 'Room', i: 'room', iat: now, exp: now + 60000, jti: grantId, b: binding,
	rExp: now + 120000, claims: { user: '42' } };
const resume = { t: 'Room', i: 'room', exp: admit.rExp, jti: grantId, b: binding };

function sign(version, payload, secret = root, purpose = version === 'r1' ? 'ws-resume' : 'ws-ticket') {
	const data = Buffer.from(JSON.stringify(payload)).toString('base64url');
	const key = hkdfSync('sha256', secret, '', 'atoms/' + purpose + '/v1', 32);
	const mac = createHmac('sha256', key).update(version + '\n' + data).digest('base64url');
	return [version, data, mac].join('.');
}

async function request(ticket, overrides = {}) {
	const path = overrides.path ?? '/ws/Room/room';
	const url = new URL(path, origin);
	url.searchParams.set('ticket', ticket);
	for (const [k, v] of Object.entries(overrides.params ?? {})) url.searchParams.set(k, v);
	let addressed = 0;
	let internal;
	const response = await worker.fetch(new Request(url, { headers: overrides.headers ?? headers }), {
		...env, ...overrides.env,
		ATOMS: { idFromName(name) { addressed++; return name; }, get() { return {
			fetch(req) { internal = req; return new Response(null, { status: 204 }); },
		}; } },
	});
	return { status: response.status, addressed, internal, response };
}

for (const [version, payload] of [['v2', admit], ['r1', resume]]) {
	test(version + ' checks the credential, exact origin and cookie before touching a DO', async () => {
		const valid = sign(version, payload);
		for (const overrides of [
			{ headers: { Upgrade: 'websocket', Origin: origin } },
			{ headers: { ...headers, Cookie: '__Host-atoms-resume=' + 'ac'.repeat(32) } },
			{ headers: { ...headers, Cookie: headers.Cookie + '; ' + headers.Cookie } },
			{ headers: { Upgrade: 'websocket', Cookie: headers.Cookie } },
			{ headers: { ...headers, Origin: 'https://other.test' } },
			{ headers: { ...headers, Origin: origin + ':444' } },
			{ headers: { ...headers, Origin: 'null' } },
			{ env: { ATOMS_WS_RESUME_ORIGIN: '' } },
			{ env: { ATOMS_WS_RESUME_ORIGIN: 'http://app.test' }, headers: { ...headers, Origin: 'http://app.test' } },
			{ path: '/ws/Room/other' }, { path: '/ws/Other/room' },
		]) {
			const result = await request(valid, overrides);
			assert.equal(result.status, 401);
			assert.equal(result.addressed, 0);
		}
		for (const rejected of [
			sign(version, { ...payload, exp: now - 1 }), sign(version, payload, previous),
			sign(version, payload, root, version === 'r1' ? 'ws-ticket' : 'ws-resume'),
		]) {
			const result = await request(rejected);
			assert.equal(result.status, 401);
			assert.equal(result.addressed, 0);
		}
	});

	test(version + ' accepts a previous signature only during overlap', async () => {
		const ticket = sign(version, payload, previous);
		assert.equal((await request(ticket, { env: { ATOMS_SHARED_SECRET_PREVIOUS: previous.toString('base64') } })).status, 204);
		assert.equal((await request(ticket)).addressed, 0);
	});

	test(version + ' reports expiry only for a well-formed credential from the bound browser', async () => {
		const expired = { ...payload, exp: now - 1 };
		if (version === 'v2') expired.iat = now - 2000;
		const ticket = sign(version, expired);
		const malformed = version === 'v2' ? { ...expired, iat: expired.exp } : { ...expired, claims: null };
		for (const [credential, overrides, code] of [
			[ticket, {}, 'ticket_expired'],
			[ticket, { env: { ATOMS_WS_RESUME_ORIGIN: '' } }, 'ticket_invalid'],
			[ticket, { headers: { ...headers, Origin: 'https://other.test' } }, 'ticket_invalid'],
			[ticket, { headers: { Upgrade: 'websocket', Origin: origin } }, 'ticket_invalid'],
			[ticket, { headers: { ...headers, Cookie: '__Host-atoms-resume=' + 'ff'.repeat(32) } }, 'ticket_invalid'],
			[sign(version, malformed), {}, 'ticket_invalid'],
		]) {
			const result = await request(credential, overrides);
			assert.equal(result.status, 401);
			assert.equal((await result.response.json()).error.code, code);
			assert.equal(result.addressed, 0);
		}
	});
}

test('issuer clock tolerance applies to v2 issuance only, including the boundary', async () => {
	const verify = (version, payload, at, config) =>
		verifyTicket(config, sign(version, payload), 'Room', 'room', at, new Headers(headers));
	for (const [overrides, maxLead] of [[{}, 1000], [{ ATOMS_WS_RESUME_CLOCK_SKEW_MS: '75' }, 75],
		[{ ATOMS_WS_RESUME_CLOCK_SKEW_MS: '0' }, 0]]) {
		const config = loadConfig({ ...env, ...overrides });
		await verify('v2', { ...admit, iat: now + maxLead }, now, config);
		await assert.rejects(verify('v2', { ...admit, iat: now + maxLead + 1 }, now, config), { code: 'ticket_invalid' });
		for (const [version, payload] of [['v1', admit], ['v2', admit], ['r1', resume]]) {
			await verify(version, payload, payload.exp - 1, config);
			await assert.rejects(verify(version, payload, payload.exp, config), { code: 'ticket_expired' });
		}
	}
});

test('only host-verified grant data is forwarded on admission, with claims separate from params', async () => {
	const result = await request(sign('v2', admit), { params: { user: 'browser', channels: 'lobby' },
		headers: { ...headers, 'x-atoms-ws-call': 'from browser', Authorization: 'Bearer invalid' } });
	assert.equal(result.status, 204);
	assert.equal(result.internal.url, 'https://atoms.internal/ws');
	assert.equal(result.internal.headers.get('cookie'), null);
	assert.equal(result.internal.headers.get('authorization'), null);
	const call = JSON.parse(decodeURIComponent(result.internal.headers.get('x-atoms-ws-call')));
	assert.deepEqual(call.params, { user: 'browser', channels: 'lobby' });
	assert.deepEqual(call.channels, ['lobby']);
	assert.deepEqual(call.grant, { mode: 'admit', id: grantId, binding, expiresAt: admit.rExp, issuedAt: now, admitExpiresAt: admit.exp, claims: { user: '42' } });
});

test('resume accepts no replacement parameters', async () => {
	for (const params of [{ user: '42' }, { channels: 'lobby' }, { role: 'write' }]) {
		const result = await request(sign('r1', resume), { params });
		assert.equal(result.status, 400);
		assert.equal(result.addressed, 0);
	}
});

test('the grant administration route always requires an actual server bearer', async () => {
	const path = '/atoms/Room/room/grants?grantId=' + grantId;
	for (const posture of ['disabled', 'required']) {
		const result = await worker.fetch(new Request(origin + path, { method: 'DELETE', headers }),
			{ ...env, ATOMS_BEARER_AUTH: posture });
		assert.equal(result.status, 401);
	}
});

test('invalid signed grant fields cannot address a DO', async () => {
	const malformed = [
		sign('v2', { ...admit, iat: admit.exp + 1 }),
		sign('v2', { ...admit, rExp: admit.exp - 1 }),
		sign('v2', { ...admit, b: 'invalid' }),
		sign('v2', { ...admit, claims: null }),
		sign('r1', { ...resume, claims: { user: 'replacement' } }),
		sign('r1', { ...resume, jti: 'invalid' }),
	];
	for (const token of malformed) {
		const result = await request(token);
		assert.equal(result.status, 401);
		assert.equal(result.addressed, 0);
	}
});

test('the attachment budget includes the grant socket marker before dispatch', async () => {
	const { buildAttachment, attachmentByteLength, WS_CONN_ID_PLACEHOLDER: id } = await import('../src/websockets.js');
	const legacyBytes = attachmentByteLength(buildAttachment(id, [], id));
	const overrides = { env: { ATOMS_WS_MAX_ATTACHMENT_BYTES: legacyBytes } };
	assert.equal((await request(sign('v1', admit), overrides)).status, 204);
	const result = await request(sign('v2', admit), overrides);
	assert.equal(result.status, 400);
	assert.equal(result.addressed, 0);
});
