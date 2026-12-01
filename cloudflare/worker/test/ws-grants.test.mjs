import test from 'node:test';
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import { registerHooks } from 'node:module';
import { WebSocketGrants, GRANTS_TABLE } from '../src/ws-grants.js';
import { WebSocketHost, buildAttachment } from '../src/websockets.js';

registerHooks({
	resolve(specifier, context, next) {
		if (specifier === 'cloudflare:workers') return { url: 'data:text/javascript,export class DurableObject {}', shortCircuit: true };
		if (specifier.endsWith('/bundle.generated.js')) return { url: 'data:text/javascript,export default {}', shortCircuit: true };
		return next(specifier, context);
	}
});
const { AtomDurableObject } = await import('../src/atom-do.js');
const { Bridge } = await import('../src/bridge.js');

function setup(cap = 3) {
	const db = new DatabaseSync(':memory:');
	const sql = {
		exec(query, ...params) {
			const stmt = db.prepare(query);
			if (stmt.columns().length) return { toArray: () => stmt.all(...params) };
			return { rowsWritten: stmt.run(...params).changes, toArray: () => [] };
		}
	};
	const storage = {
		sql, deleteAlarm: async () => {},
		transactionSync(fn) {
			db.exec('BEGIN');
			try { fn(); db.exec('COMMIT'); }
			catch (error) { db.exec('ROLLBACK'); throw error; }
		}
	};
	const bridge = new Bridge({ ctx: { storage } });
	const config = { wsResumeGraceMs: 50, wsResumeMaxGrants: cap };
	const grants = new WebSocketGrants(bridge, config);
	return { db, sql, bridge, grants, config, ctx: { storage } };
}

const grant = { id: 'a', mode: 'admit', binding: 'cookie digest', admitExpiresAt: 100, expiresAt: 900, issuedAt: 5, claims: { user: 'member' } };
const resume = { ...grant, mode: 'resume', claims: {} };
const params = { user: 'browser', lang: 'fr' };
const channels = ['room'];
const invalid = { code: 'ticket_invalid' };
const capacity = { code: 'capacity_refused' };

test('missing resumes are read-only, successful admission saves the original signed and browser scope', () => {
	const { grants, bridge } = setup();
	assert.throws(() => grants.prepare(resume, undefined, {}, [], 10), invalid);
	assert.equal(bridge.tableExists(GRANTS_TABLE), false);
	const { scope } = grants.prepare(grant, undefined, params, channels, 10);
	assert.equal(grants.get(grant.id).scope, null);
	assert.throws(() => grants.prepare(resume, 'inc', {}, [], 10), invalid);
	grants.accept(grant, scope, 'inc', 'first', null, 11);
	assert.throws(() => grants.prepare(grant, 'inc', {}, [], 12), invalid);
	for (const [credential, incarnation] of [[resume, undefined], [resume, 'other'], [{ ...resume, binding: 'other' }, 'inc'],
		[{ ...resume, expiresAt: 901 }, 'inc']]) {
		assert.throws(() => grants.prepare(credential, incarnation, {}, [], 20), invalid);
	}
	const next = grants.prepare(resume, 'inc', { user: 'someone else' }, ['admin'], 20);
	assert.deepEqual(next, { scope: { params, channels, claims: grant.claims, binding: grant.binding, incarnation: 'inc' }, oldConn: 'first' });
	grants.accept(resume, next.scope, 'inc', 'second', next.oldConn, 20);
	grants.disconnect('first', 30);
	assert.equal(grants.get(grant.id).grace_until, null);
	assert.equal(grants.kick('first'), false);
	assert.equal(grants.prepare(resume, 'inc', {}, [], 200).oldConn, 'second');
	assert.throws(() => grants.prepare(resume, 'inc', {}, [], 900), invalid);
	// Absolute resume expiry does not prevent logout from closing a still-connected socket.
	assert.deepEqual(grants.revoke(grant.id, undefined, 901), { revoked: true, conn: 'second' });
});

test('disconnect grace and tombstones survive eviction; duplicate close cannot extend grace', () => {
	const { grants, bridge, config } = setup();
	const { scope } = grants.prepare(grant, 'inc', {}, [], 10);
	grants.accept(grant, scope, 'inc', 'first', null, 10);
	grants.disconnect('first', 20);
	const cold = new WebSocketGrants(bridge, config);
	cold.disconnect('first', 40);
	assert.equal(cold.prepare(resume, 'inc', {}, [], 69).oldConn, 'first');
	assert.throws(() => cold.prepare(resume, 'inc', {}, [], 70), invalid);
	assert.throws(() => cold.prepare(grant, 'inc', {}, [], 70), invalid);
	assert.equal(cold.kick('first'), true);
	assert.throws(() => cold.prepare(resume, 'inc', {}, [], 25), invalid);
});

test('stale physical attachments cannot receive broadcasts, turn messages, or resolve to a guest socket', async () => {
	const { grants } = setup();
	const { scope } = grants.prepare(grant, 'inc', {}, [], 10);
	grants.accept(grant, scope, 'inc', 'old', null, 10);
	const sent = [];
	const old = {
		deserializeAttachment: () => buildAttachment('old', ['room'], 'inc', true),
		// Simulate interrupted retirement after changing the active SQL row.
		serializeAttachment: () => { throw Error('already closed'); },
		close: () => { throw Error('already closed'); },
		send: data => sent.push(data),
	};
	const ws = new WebSocketHost({
		ctx: { getWebSockets: () => [old] }, incarnationRef: () => 'inc', log: () => {},
		config: { wsConnTagPrefix: 'c:', wsChannelTagPrefix: 'ch:', wsMaxSendBytes: 100, wsMaxBroadcastSockets: 3 },
		activeGrantConnection: id => grants.isActiveConnection(id),
	});
	ws.noteSocket('old', old);
	assert.equal(ws.socketFor('old'), old);
	grants.accept(resume, scope, 'inc', 'replacement', 'old', 11);
	AtomDurableObject.prototype.closeGrantSocket.call({ ws }, 'old', 'Connection replaced');
	assert.equal(ws.physicalSocketFor('old'), old);
	assert.equal(ws.socketFor('old'), null);
	assert.equal(JSON.parse(ws.opBroadcast({ channel: 'room', frame: 'frame' })).delivered, 0);
	assert.deepEqual(sent, []);
	const guest = {
		ws, enqueue: async fn => fn(), identityFromMeta: () => ({ type: 'Room', id: 'id' }),
		activeIncarnation: () => 'inc', ensureActive: () => assert.fail('stale frame reached the guest'),
	};
	await AtomDurableObject.prototype.wsEvent.call(guest, old, () => assert.fail('stale frame was delivered'));
});

test('new admissions reclaim rows once both grace and the original admission deadline have elapsed', () => {
	const { grants } = setup(1);
	const { scope } = grants.prepare(grant, 'inc', {}, [], 10);
	grants.accept(grant, scope, 'inc', 'first', null, 10);
	grants.disconnect('first', 20); // grace ends at 70, v2 remains valid until 100
	const other = { ...grant, id: 'new', admitExpiresAt: 200 };
	assert.throws(() => grants.prepare(other, 'inc', {}, [], 80), capacity);
	assert.throws(() => grants.prepare(grant, 'inc', {}, [], 80), invalid);
	grants.prepare(other, 'inc', {}, [], 100);
	assert.equal(grants.get(grant.id), null);
	assert.throws(() => grants.prepare(grant, 'inc', {}, [], 100), invalid); // queued edge-verified admission
	assert.throws(() => grants.prepare(resume, 'inc', {}, [], 100), invalid);
});

test('an application kick during a replacement connect turn cannot be undone by its admission', () => {
	const { grants } = setup();
	const { scope } = grants.prepare(grant, 'inc', {}, [], 10);
	grants.accept(grant, scope, 'inc', 'first', null, 10);
	const replacement = grants.prepare(resume, 'inc', {}, [], 11);
	assert.equal(grants.kick('first'), true);
	assert.throws(() => grants.accept(resume, replacement.scope, 'inc', 'second', replacement.oldConn, 12), invalid);
	assert.throws(() => grants.prepare(resume, 'inc', {}, [], 13), invalid);
});

test('pre-admission logout and failed admissions consume bounded slots without creating a logical Atom', () => {
	const { grants, bridge } = setup(2);
	assert.deepEqual(grants.revoke('unknown', undefined, 10), { revoked: false, conn: null });
	assert.deepEqual(grants.revoke(grant.id, 500, 10), { revoked: true, conn: null });
	assert.throws(() => grants.prepare(grant, undefined, {}, [], 11), invalid);
	grants.prepare({ ...grant, id: 'denied' }, undefined, {}, [], 11);
	assert.throws(() => grants.prepare({ ...grant, id: 'third' }, undefined, {}, [], 12), capacity);
	assert.throws(() => grants.revoke('new', 500, 10), capacity);
	assert.equal(bridge.inspectStorage().hasAtomData, false);
	grants.prepare({ ...grant, id: 'third', admitExpiresAt: 550 }, undefined, {}, [], 500);
	assert.equal(grants.get(grant.id), null);
});

test('destruction commits dropping user tables, relationships, indexes, views and triggers with its permanent cutoff', async () => {
	const host = setup();
	const { db, grants, bridge } = host;
	db.exec(`CREATE TABLE a (id INTEGER PRIMARY KEY, b INTEGER REFERENCES b(id) ON DELETE RESTRICT);
		CREATE TABLE b (id INTEGER PRIMARY KEY, a INTEGER REFERENCES a(id) ON DELETE RESTRICT);
		CREATE TABLE "quoted""table" (name TEXT);
		CREATE VIEW recent AS SELECT id FROM a;
		CREATE TRIGGER observed AFTER INSERT ON a BEGIN SELECT 1; END;
		CREATE INDEX by_a ON b(a);
		INSERT INTO a VALUES (1,NULL); INSERT INTO b VALUES (2,1); UPDATE a SET b=2`);
	const { scope } = grants.prepare(grant, 'inc', {}, [], 10);
	grants.accept(grant, scope, 'inc', 'first', null, 10);
	const writeFence = grants.writeFence;
	grants.writeFence = () => { throw Error('storage failure'); };
	await assert.rejects(AtomDurableObject.prototype.wipeStorage.call(host, true, true), /storage failure/);
	assert.equal(db.prepare('SELECT b FROM a').get().b, 2);
	assert.equal(grants.get(grant.id).conn, 'first');
	grants.writeFence = writeFence;
	await AtomDurableObject.prototype.wipeStorage.call(host, true, true);
	assert.deepEqual(bridge.inspectStorage().userTables, []);
	assert.equal(bridge.inspectStorage().hasAtomData, false);
	const cutoff = grants.destructionCutoff();
	assert.ok(cutoff > 0);
	assert.throws(() => grants.prepare({ ...grant, admitExpiresAt: cutoff + 5, expiresAt: cutoff + 10, issuedAt: cutoff }, undefined, {}, [], cutoff + 1), invalid);
	assert.throws(() => grants.prepare({ ...resume, expiresAt: cutoff + 10 }, 'new incarnation', {}, [], cutoff + 1), invalid);
	grants.prepare({ ...grant, id: 'new', admitExpiresAt: cutoff + 5, expiresAt: cutoff + 10, issuedAt: cutoff + 1 }, undefined, {}, [], cutoff + 1);
});
