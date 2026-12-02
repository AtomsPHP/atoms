/**
 * WebSocket connection tickets (spec §Routing and auth, docs/ws-ticket-protocol.md).
 *
 * A ticket is the browser's credential for `GET /ws/:type/:id`: browsers
 * cannot set an `Authorization` header on `new WebSocket(url)`, so the
 * application issues one and the browser presents it as `?ticket=`.
 * Short-lived, scoped to exactly one atom, and a carrier for server-asserted
 * claims that merge over the browser's own query params.
 *
 * **This Worker only verifies.** Issuance is the application's, in process,
 * with no HTTP: it already holds `ATOMS_SHARED_SECRET` and derives the same
 * signing key, so a mint endpoint here was a round trip to compute something
 * the caller could compute itself. `Atoms\Client\Tickets\TicketIssuer` is the
 * reference issuer; the format below is the contract between the two.
 *
 * Default wire form, always signed in every auth posture:
 *
 *   v1.<base64url(payload)>.<base64url(HMAC-SHA256 sig)>
 *
 * Payload: {"t": type, "i": id, "exp": epoch-ms, "jti": <32 hex>, "claims": {...}}.
 * The signature covers `"v1\n" + <payload base64url segment>` — the same
 * versioned, newline-delimited signing-string idiom as the callback channel's
 * `signRequest()`. The key is derived from `ATOMS_SHARED_SECRET` (HKDF-SHA256,
 * empty salt, info `atoms/ws-ticket/v1` — a protocol constant, the same
 * category as `WS_ATTACHMENT_VERSION`; see `derive.js`), so there is no second
 * secret. Note the signature covers the payload segment exactly as presented:
 * nothing here re-serializes the JSON, so an issuer's byte-level choices are
 * its own determinism problem, never a verification input.
 *
 * Tickets take the same rotation overlap as the bearer: the signature is
 * verified under the current secret, then under `ATOMS_SHARED_SECRET_PREVIOUS`
 * while one is configured. Try-both, never a key selector — the previous
 * secret is an operator-provisioned fallback tried unconditionally, never
 * chosen by anything in the ticket. A verifier accepts both, an issuer emits
 * only the current value, which is what keeps a rotation zero-downtime now
 * that the issuers are application instances rolling out on their own
 * schedule: mid-rollout, an instance that still holds the old secret signs
 * with it, and re-issuing would not help it. Deleting the previous secret
 * still invalidates every outstanding ticket signed under it, at once.
 *
 * Cryptographic verification here is stateless. A v1
 * ticket is deliberately reusable until it expires, and the short lifetime
 * is the entire defense against a leaked URL (spec §Routing and auth).
 * The `jti` is a per-issue identifier for logs and any future revocation
 * contract; nothing consumes a v1 jti. For opt-in v2/r1 the same field
 * identifies a durable grant. See docs/ws-ticket-protocol.md.
 */

import { deriveResumeKey, deriveTicketKey } from './derive.js';
import { AtomsError } from './errors.js';

const encoder = new TextEncoder();

/**
 * @param {Uint8Array} bytes
 * @returns {string}
 */
function base64UrlEncode(bytes) {
	let binary = '';
	for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
	return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/**
 * Non-canonical rejecting: a base64(url) group's unused low-order "wasted"
 * bits (present whenever the encoded byte count is not a multiple of 3) are
 * conventionally zero and simply discarded on decode — meaning two distinct
 * strings can decode to the identical byte string if they differ only in
 * those wasted bits. Left unchecked, that turns `verifyTicket`'s signature
 * check into a malleability hole: flipping the ticket's last character can
 * decode to the same signature bytes and still verify, so a "tampered"
 * ticket is silently accepted. Requiring the round trip to reproduce the
 * exact input closes it for both the signature and payload segments.
 *
 * @param {string} s
 * @returns {Uint8Array|null} null on anything that is not canonical base64url
 */
function base64UrlDecode(s) {
	if (!/^[A-Za-z0-9_-]*$/.test(s)) return null;
	const b64 = s.replace(/-/g, '+').replace(/_/g, '/');
	try {
		const binary = atob(b64 + '='.repeat((4 - (b64.length % 4)) % 4));
		const bytes = new Uint8Array(binary.length);
		for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
		if (base64UrlEncode(bytes) !== s) return null;
		return bytes;
	} catch {
		return null;
	}
}

/**
 * The keys a presented ticket may be verified under: the current secret's,
 * followed by the previous secret's while a rotation overlap is configured.
 * `derive.js` memoizes each derivation per secret for the life of the isolate,
 * and keeps a slot per secret precisely so an overlap costs no re-derivation.
 *
 * @param {import('./config.js').AtomsConfig} config with `sharedSecret.ok`
 * @param {typeof deriveTicketKey} derive
 * @returns {Promise<CryptoKey[]>} non-extractable HMAC-SHA256 keys, current first
 */
async function ticketKeys(config, derive) {
	// Unreachable past the configuration gate; byte-identical with the other
	// internal throws (index.js checkAuth, callbacks.js signingKey).
	if (!config.sharedSecret.ok) {
		throw new AtomsError('internal', 'ATOMS_SHARED_SECRET is not configured');
	}

	const keys = [await derive(config.sharedSecret.bytes)];
	const previous = config.sharedSecret.previousBytes;
	if (previous !== null) {
		keys.push(await derive(previous));
	}
	return keys;
}

/**
 * @typedef {object} VerifiedGrant
 * @property {'admit'|'resume'} mode
 * @property {string} id
 * @property {string} binding
 * @property {number} expiresAt
 * @property {Record<string,string>} claims
 * @property {number} [issuedAt] Initial credential only.
 * @property {number} [admitExpiresAt] Initial credential only.
 */

/**
 * Verify a presented ticket against the atom it claims to be for. Stateless:
 * everything here runs at the edge, before any DO is addressed, so a forged,
 * expired or mis-scoped ticket never costs an activation.
 *
 * Browser credentials must also pass their shape and binding checks before expiry is reported.
 * The signature is checked under the current shared secret and then, while a
 * rotation overlap is configured, under `ATOMS_SHARED_SECRET_PREVIOUS`; a
 * ticket signed under neither is `ticket_invalid`.
 *
 * Expiry is absolute and allows no clock skew: the ticket is expired the
 * moment this Worker's clock reaches `exp`. The v2 issuer clock allowance applies only to `iat`.
 *
 * @param {import('./config.js').AtomsConfig} config
 * @param {string} raw the `?ticket=` value
 * @param {string} type decoded path segment
 * @param {string} id decoded path segment
 * @param {number} nowMs
 * @param {Headers} headers upgrade headers for the cookie-bound formats
 * @returns {Promise<{claims: Record<string,string>, jti: string, exp: number, grant?: VerifiedGrant}>}
 * @throws {AtomsError} `ticket_invalid` | `ticket_expired`
 */
export async function verifyTicket(config, raw, type, id, nowMs, headers) {
	if (raw.length > config.wsTicketMaxBytes) {
		throw new AtomsError(
			'ticket_invalid',
			`the ticket is ${raw.length} characters, over ATOMS_WS_TICKET_MAX_BYTES (${config.wsTicketMaxBytes})`
		);
	}

	const segments = raw.split('.');
	const version = segments[0];
	if (!['v1', 'v2', 'r1'].includes(version) || segments.length !== 3) {
		throw new AtomsError('ticket_invalid', 'the ticket is not a supported connection credential');
	}
	const payloadB64 = segments[1];

	const sig = base64UrlDecode(segments[2]);
	const signed = encoder.encode(version + '\n' + payloadB64);
	let ok = false;
	if (sig !== null) {
		for (const key of await ticketKeys(config, version === 'r1' ? deriveResumeKey : deriveTicketKey)) {
			if (await crypto.subtle.verify('HMAC', key, sig, signed)) {
				ok = true;
				break;
			}
		}
	}
	if (!ok) {
		throw new AtomsError('ticket_invalid', 'the ticket signature does not verify');
	}

	const payloadBytes = base64UrlDecode(payloadB64);
	/** @type {any} */
	let payload;
	try {
		payload = payloadBytes === null ? null : JSON.parse(new TextDecoder().decode(payloadBytes));
	} catch {
		payload = null;
	}
	if (
		payload === null ||
		typeof payload !== 'object' ||
		Array.isArray(payload) ||
		typeof payload.t !== 'string' ||
		typeof payload.i !== 'string' ||
		typeof payload.exp !== 'number' ||
		!Number.isFinite(payload.exp) ||
		typeof payload.jti !== 'string' ||
		payload.jti === ''
	) {
		throw new AtomsError('ticket_invalid', 'the ticket payload is malformed');
	}

	if (payload.t !== type || payload.i !== id) {
		throw new AtomsError(
			'ticket_invalid',
			`the ticket is scoped to ${JSON.stringify(payload.t)}/${JSON.stringify(payload.i)}, ` +
				`not to this atom`
		);
	}

	if (version === 'v1') checkExpiry(payload.exp, nowMs);

	// Claims: a flat string map, copied onto a null prototype so a forged
	// payload's `__proto__` key (legal JSON, and JSON.parse writes it as an
	// own property) cannot pollute the merged params object downstream.
	/** @type {Record<string, string>} */
	const claims = Object.create(null);
	const rawClaims = payload.claims;
	if (rawClaims !== undefined && rawClaims !== null) {
		if (typeof rawClaims !== 'object' || Array.isArray(rawClaims)) {
			throw new AtomsError('ticket_invalid', 'the ticket payload is malformed');
		}
		for (const key of Object.keys(rawClaims)) {
			const value = rawClaims[key];
			if (typeof value !== 'string' || key === 'ticket' || key === 'channels') {
				throw new AtomsError('ticket_invalid', 'the ticket payload is malformed');
			}
			claims[key] = value;
		}
	}

	const verified = { claims, jti: payload.jti, exp: payload.exp };
	if (version === 'v1') return verified;

	if (!Number.isSafeInteger(payload.exp) || payload.exp <= 0 || !/^[0-9a-f]{32}$/.test(payload.jti) ||
		typeof payload.b !== 'string' || !/^[0-9a-f]{64}$/.test(payload.b)) {
		throw new AtomsError('ticket_invalid', 'the browser credential is malformed');
	}
	const common = { id: payload.jti, binding: payload.b, claims };
	/** @type {VerifiedGrant} */
	let grant;
	if (version === 'r1') {
		if (rawClaims !== undefined) throw new AtomsError('ticket_invalid', 'a resume credential cannot carry claims');
		grant = { ...common, mode: 'resume', expiresAt: payload.exp };
	} else {
		if (rawClaims == null || !Number.isSafeInteger(payload.iat) || payload.iat < 0 ||
			payload.iat - nowMs > config.wsResumeClockSkewMs || payload.iat >= payload.exp ||
			!Number.isSafeInteger(payload.rExp) || payload.rExp < payload.exp) {
			throw new AtomsError('ticket_invalid', 'the admission credential is malformed');
		}
		grant = { ...common, mode: 'admit', expiresAt: payload.rExp, issuedAt: payload.iat, admitExpiresAt: payload.exp };
	}
	await verifyBrowserBinding(headers, config.wsResumeOrigin, payload.b);
	checkExpiry(payload.exp, nowMs);
	return { ...verified, grant };
}

/** @param {number} exp @param {number} nowMs */
function checkExpiry(exp, nowMs) {
	if (nowMs >= exp) throw new AtomsError('ticket_expired', 'the ticket has expired; issue a fresh one');
}

/** @param {Headers} headers @param {string} allowedOrigin @param {string} binding */
async function verifyBrowserBinding(headers, allowedOrigin, binding) {
	// Match the externally routed app origin, never a forwarded Host header.
	let origin;
	try {
		origin = new URL(allowedOrigin);
	} catch {
		throw new AtomsError('ticket_invalid', 'browser resumption is not configured');
	}
	const loopback = ['localhost', '127.0.0.1', '[::1]'].includes(origin.hostname);
	if (origin.origin !== allowedOrigin || headers.get('origin') !== allowedOrigin ||
		!(origin.protocol === 'https:' || (loopback && origin.protocol === 'http:'))) {
		throw new AtomsError('ticket_invalid', 'the browser origin is not allowed');
	}

	const cookies = (headers.get('cookie') ?? '').split(';').map(part => part.trim())
		.filter(part => part.startsWith('__Host-atoms-resume='));
	const value = cookies[0]?.slice('__Host-atoms-resume='.length);
	if (cookies.length === 1 && /^[0-9a-f]{64}$/.test(value)) {
		const digest = await crypto.subtle.digest('SHA-256', encoder.encode(value));
		const expected = Uint8Array.from(binding.match(/../g), pair => parseInt(pair, 16));
		const bytes = new Uint8Array(digest);
		let diff = 0;
		for (let i = 0; i < bytes.length; i++) diff |= bytes[i] ^ expected[i];
		if (diff === 0) return;
	}
	throw new AtomsError('ticket_invalid', 'the browser cookie does not match the credential');
}
