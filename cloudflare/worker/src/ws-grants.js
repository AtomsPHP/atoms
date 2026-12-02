import { AtomsError } from './errors.js';

export const GRANTS_TABLE = '__atoms_ws_grants';

function denied() {
	return new AtomsError('ticket_invalid', 'WebSocket grant is unavailable');
}

export const WS_EPOCH_TABLE = '__atoms_ws_epoch';

/** Access only from inside the Atom turn mutex. */
export class WebSocketGrants {
	constructor(bridge, config) {
		this.bridge = bridge;
		this.sql = bridge.sql;
		this.config = config;
	}

	ensureTable() {
		this.sql.exec(`CREATE TABLE IF NOT EXISTS ${GRANTS_TABLE} (
			id TEXT PRIMARY KEY, admit_until INTEGER NOT NULL, expires_at INTEGER NOT NULL, scope TEXT,
			conn TEXT UNIQUE, grace_until INTEGER
		)`);
	}

	get(id) {
		if (!this.bridge.tableExists(GRANTS_TABLE)) return null;
		return this.sql.exec(`SELECT * FROM ${GRANTS_TABLE} WHERE id = ?`, id).toArray()[0] ?? null;
	}

	prune(now) {
		// Reclaim an ended session as soon as both forms of replay are impossible.
		// Keep the physical id of an open socket addressable for logout even after r1 expiry.
		this.sql.exec(`DELETE FROM ${GRANTS_TABLE} WHERE admit_until <= ?
			AND (conn IS NULL OR grace_until <= ?)`, now, now);
	}

	reserve(id, admitExpiresAt, expiresAt, now) {
		this.ensureTable();
		this.prune(now);
		const [{ n }] = this.sql.exec(`SELECT COUNT(*) AS n FROM ${GRANTS_TABLE}`).toArray();
		if (n >= this.config.wsResumeMaxGrants) {
			throw new AtomsError('capacity_refused', 'WebSocket grant capacity reached');
		}
		// A spent credential cannot create another grant. Its scope stays NULL until admission succeeds.
		this.sql.exec(`INSERT INTO ${GRANTS_TABLE} (id, admit_until, expires_at) VALUES (?, ?, ?)`,
			id, admitExpiresAt, expiresAt);
	}

	/** Resolve the original scope before activation, including when the first request after eviction is a resume. */
	prepare(grant, incarnation, params, channels, now) {
		if (now >= grant.expiresAt) throw denied();
		const row = this.get(grant.id);
		if (grant.mode === 'admit') {
			// A request verified at the edge can wait in the turn queue past ticket expiry.
			if (now >= grant.admitExpiresAt) throw denied();
			const cutoff = this.destructionCutoff();
			if ((row && (row.expires_at > now || row.conn !== null)) || (cutoff !== null && grant.issuedAt <= cutoff)) {
				throw denied();
			}
			this.reserve(grant.id, grant.admitExpiresAt, grant.expiresAt, now);
			return { scope: { params, channels, claims: grant.claims, binding: grant.binding }, oldConn: null };
		}
		if (grant.mode !== 'resume' || !row?.scope || incarnation === undefined || row.expires_at !== grant.expiresAt ||
			row.grace_until !== null && now >= row.grace_until) throw denied();
		const scope = JSON.parse(row.scope);
		if (scope.incarnation !== incarnation || scope.binding !== grant.binding) throw denied();
		return { scope, oldConn: row.conn };
	}

	accept(grant, scope, incarnation, connId, oldConn, now) {
		if (now >= grant.expiresAt) throw denied();
		const result = this.sql.exec(`UPDATE ${GRANTS_TABLE} SET scope = ?, conn = ?, grace_until = NULL
			WHERE id = ? AND conn IS ?`, JSON.stringify({ ...scope, incarnation }), connId, grant.id, oldConn);
		if (!result.rowsWritten) throw denied();
	}

	/** Erase authority but keep the spent id until its credential is unusable. Return the physical socket to close. */
	revoke(id, admitExpiresAt, now) {
		const row = this.get(id);
		if (!row) {
			if (!(admitExpiresAt > now)) return { revoked: false, conn: null };
			this.reserve(id, admitExpiresAt, admitExpiresAt, now);
			return { revoked: true, conn: null };
		}
		if (!row.scope) return { revoked: false, conn: null };
		const hadAuthority = row.grace_until === null || now < row.grace_until;
		this.sql.exec(`UPDATE ${GRANTS_TABLE} SET scope = NULL, conn = NULL, grace_until = NULL WHERE id = ?`, id);
		return { revoked: hadAuthority, conn: hadAuthority ? row.conn : null };
	}

	isActiveConnection(connId) {
		if (!this.bridge.tableExists(GRANTS_TABLE)) return false;
		return this.sql.exec(`SELECT 1 FROM ${GRANTS_TABLE} WHERE conn = ? AND scope IS NOT NULL AND grace_until IS NULL`,
			connId).toArray().length !== 0;
	}

	/** A guest can kick by connection id, including a disconnected socket during its grace period. */
	kick(connId) {
		if (!this.bridge.tableExists(GRANTS_TABLE)) return false;
		const result = this.sql.exec(`UPDATE ${GRANTS_TABLE} SET scope = NULL, conn = NULL, grace_until = NULL WHERE conn = ?`, connId);
		return result.rowsWritten > 0;
	}

	disconnect(connId, now) {
		if (!this.bridge.tableExists(GRANTS_TABLE)) return;
		// The conn predicate makes duplicate, revoked and superseded closes harmless. A second event cannot extend grace.
		this.sql.exec(`UPDATE ${GRANTS_TABLE} SET grace_until = MIN(expires_at, ?)
			WHERE conn = ? AND grace_until IS NULL`, now + this.config.wsResumeGraceMs, connId);
	}

	destructionCutoff() {
		if (!this.bridge.tableExists(WS_EPOCH_TABLE)) return null;
		const row = this.sql.exec(`SELECT destroyed_at FROM ${WS_EPOCH_TABLE} WHERE singleton = 1`).toArray()[0];
		if (!Number.isSafeInteger(row?.destroyed_at) || row.destroyed_at < 0) {
			throw new AtomsError('internal', 'Missing or invalid WebSocket destruction cutoff');
		}
		return row.destroyed_at;
	}

	/** Persist the signed iat cutoff so a later configuration change cannot shorten an existing fence. */
	writeFence(now) {
		const cutoff = Math.min(Number.MAX_SAFE_INTEGER, now + this.config.wsResumeClockSkewMs);
		this.sql.exec(`CREATE TABLE IF NOT EXISTS ${WS_EPOCH_TABLE} (singleton INTEGER PRIMARY KEY, destroyed_at INTEGER NOT NULL)`);
		this.sql.exec(`INSERT INTO ${WS_EPOCH_TABLE} VALUES (1, ?)
			ON CONFLICT(singleton) DO UPDATE SET destroyed_at = MAX(destroyed_at, excluded.destroyed_at)`, cutoff);
	}
}
