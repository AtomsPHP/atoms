import { AtomsError, isGuestErrorCode } from './errors.js';
import { errorReply } from './bridge.js';
import { decodeInt64Deep, isTaggedInt64 } from './int64.js';
import { serviceHttp } from './http.js';

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true });
const rollback = Symbol('Rust transaction rollback');
const syncCapabilities = new Map([
	['sql.exec', 'sql'], ['config.get', 'config'], ['dispatch.enqueue', 'jobs'],
	['timer.schedule', 'timers'], ['timer.cancel', 'timers'], ['timer.get', 'timers'],
	['ws.send', 'websocket'], ['ws.close', 'websocket'], ['ws.broadcast', 'broadcast'],
]);

function matches(type, value) {
	switch (type) {
		case 'null': return value === null;
		case 'bool': return typeof value === 'boolean';
		case 'int': return Number.isSafeInteger(value) || isTaggedInt64(value);
		case 'float': return typeof value === 'number' && Number.isFinite(value);
		case 'string': return typeof value === 'string';
		case 'list': return Array.isArray(value);
		case 'map': return value !== null && typeof value === 'object' && !Array.isArray(value) && !isTaggedInt64(value);
		case 'json': return true;
		default: return false;
	}
}

function matchesModule(module, type, entry, maxBytes) {
	const sections = WebAssembly.Module.customSections(module, 'atoms.descriptor');
	if (sections.length !== 1 || sections[0].byteLength > maxBytes) return false;
	const descriptor = JSON.parse(decoder.decode(sections[0]));
	return descriptor.type === type && descriptor.rust_abi === entry.rust_abi &&
		descriptor.guest_profile === entry.guest_profile && descriptor.websocket === entry.websocket &&
		JSON.stringify(descriptor.capabilities) === JSON.stringify(entry.capabilities) &&
		JSON.stringify(descriptor.migrations.map(path => `/app/${type}/${path}`)) === JSON.stringify(entry.migrations) &&
		Object.keys(descriptor.methods).length === Object.keys(entry.methods).length &&
		Object.entries(descriptor.methods).every(([name, method]) => Object.hasOwn(entry.methods, name) &&
			entry.methods[name].result === method.result &&
			JSON.stringify(entry.methods[name].args) === JSON.stringify(method.args));
}

export class RustHost {
	constructor(owner, module, descriptor) {
		this.owner = owner;
		this.descriptor = descriptor;
		this.capabilities = new Set(descriptor.capabilities);
		this.inTurn = false;
		this.inTransaction = false;
		this.generation = owner.phpGeneration;

		if (!(module instanceof WebAssembly.Module) || descriptor.rust_abi !== 1 ||
			(descriptor.guest_profile !== undefined && descriptor.guest_profile !== 'tinygo-reactor-v1') ||
			WebAssembly.Module.imports(module).some(({ kind, module, name }) =>
				kind !== 'function' || module !== 'atoms' || !['sync', 'transaction'].includes(name))) {
			throw new AtomsError('internal', 'Incompatible Rust Atom module');
		}
		if (!matchesModule(module, owner.identity.type, descriptor, owner.config.rustMaxBufferBytes)) {
			throw new AtomsError('internal', 'Rust Atom descriptor does not match its Wasm module');
		}
		const instance = new WebAssembly.Instance(module, { atoms: {
			sync: (ptr, len) => this.sync(ptr, len),
			transaction: (token) => this.transaction(token),
		} });
		this.exports = instance.exports;
		const functions = ['atoms_abi', 'atoms_free', 'atoms_alloc', 'turn_start', 'turn_poll', 'tx_run'];
		if (!(this.exports.memory instanceof WebAssembly.Memory) ||
			functions.some((name) => typeof this.exports[name] !== 'function')) {
			throw new AtomsError('internal', 'Missing Rust Atom ABI exports');
		}
		if (descriptor.guest_profile === 'tinygo-reactor-v1') {
			if (typeof this.exports._initialize !== 'function') throw new AtomsError('internal', 'Missing TinyGo reactor initializer');
			this.exports._initialize();
		}
		if (this.exports.atoms_abi() !== 1) throw new AtomsError('internal', 'Unsupported Atom ABI version');
	}

	view(ptr, len) {
		ptr >>>= 0;
		len >>>= 0;
		const memory = this.exports.memory.buffer;
		if (len > this.owner.config.rustMaxBufferBytes || ptr + len > memory.byteLength) {
			throw new AtomsError('internal', 'Rust Atom buffer exceeds memory bounds or ATOMS_RUST_MAX_BUFFER_BYTES');
		}
		return new Uint8Array(memory, ptr, len);
	}

	write(raw) {
		const bytes = encoder.encode(raw);
		if (bytes.length > this.owner.config.rustMaxBufferBytes) {
			throw new AtomsError('internal', 'Rust Atom buffer exceeds ATOMS_RUST_MAX_BUFFER_BYTES');
		}
		const ptr = this.exports.atoms_alloc(bytes.length) >>> 0;
		this.view(ptr, bytes.length).set(bytes);
		return [ptr, bytes.length];
	}

	guard() {
		if (!this.inTurn || this.generation !== this.owner.phpGeneration) {
			throw new AtomsError('internal', 'Rust host operation outside its active turn');
		}
	}

	sync(ptr, len) {
		this.guard();
		this.inTurn = false;
		try {
			const raw = decoder.decode(this.view(ptr, len));
			const { op } = JSON.parse(raw);
			const reply = this.capabilities.has(syncCapabilities.get(op)) ?
				this.owner.bridge.handleSync(raw) : errorReply('bad_host_message', 'Undeclared Rust guest operation');
			const [p, n] = this.write(reply);
			return (BigInt(p) << 32n) | BigInt(n);
		} finally {
			this.inTurn = true;
		}
	}

	transaction(token) {
		this.guard();
		if (!this.capabilities.has('sql') || this.inTransaction) return 0;
		this.inTransaction = true;
		try {
			this.owner.ctx.storage.transactionSync(() => {
				if (this.exports.tx_run(token) !== 1) throw rollback;
			});
		} catch (e) {
			this.owner.callbacks.onTransactionRollback();
			if (e === rollback) return 0;
			throw e;
		} finally {
			this.inTransaction = false;
		}
		this.owner.callbacks.onTransactionCommit();
		return 1;
	}

	step(name, raw) {
		const [ptr, len] = this.write(raw);
		let result;
		this.inTurn = true;
		try {
			result = BigInt.asUintN(64, this.exports[name](ptr, len));
		} finally {
			this.inTurn = false;
		}
		this.exports.atoms_free(ptr, len);
		const out = Number(result >> 32n);
		const size = Number(result & 0xffff_ffffn);
		const text = decoder.decode(this.view(out, size));
		this.exports.atoms_free(out, size);
		return JSON.parse(text);
	}

	async run(event) {
		let signature;
		if (event.kind === 'invoke') {
			if (!Object.hasOwn(this.descriptor.methods, event.method)) {
				return { ok: false, error: { code: 'method_not_found', message: 'Unknown Rust Atom method' } };
			}
			signature = this.descriptor.methods[event.method];
			if (signature.args.length !== event.args.length ||
				!signature.args.every((type, i) => matches(type, event.args[i]))) {
				return { ok: false, error: { code: 'invalid_request', message: 'Arguments do not match Rust Atom signature' } };
			}
		}
		let step = this.step('turn_start', JSON.stringify({ ...event, atom: this.owner.identity }));
		for (let i = 0; Object.hasOwn(step, 'pending'); i++) {
			if (i >= this.owner.config.maxParkStepsPerTurn || this.inTransaction) {
				throw new AtomsError('internal', 'Invalid Rust pending operation');
			}
			const msg = step.pending;
			let raw;
			const parked = { msg, reply: (value) => { raw = value; } };
			const live = () => this.owner.phpGeneration === this.generation;
			if (msg.op === 'app.call' && this.capabilities.has('app')) {
				await this.owner.callbacks.serviceAppCall(parked, this.owner.turnBudget);
			} else if (msg.op === 'http.fetch' && this.capabilities.has('http')) {
				await serviceHttp(parked, this.owner.turnBudget, this.owner.config, this.owner.httpTransport, live);
			} else {
				raw = errorReply('bad_host_message', 'Undeclared pending Rust operation');
			}
			if (!live() || typeof raw !== 'string') throw new AtomsError('internal', 'Discarded Rust turn');
			step = this.step('turn_poll', raw);
		}
		if (step.ok === false && typeof step.error?.code === 'string' && typeof step.error.message === 'string') {
			const { code, message } = step.error;
			// Only the host can establish that this turn actually ran out of time.
			if (isGuestErrorCode(code) || (code === 'turn_deadline_exceeded' && this.owner.turnBudget?.exhausted)) {
				return step;
			}
			const guestClass = this.descriptor.guest_profile === 'tinygo-reactor-v1' ? 'atoms_go.Error' : 'atoms_guest::Error';
			return { ok: false, error: { code: 'atom_exception', message, class: guestClass } };
		}
		if (step.ok !== true || !Object.hasOwn(step, 'result')) {
			throw new AtomsError('internal', 'Malformed Rust Atom result');
		}
		try {
			decodeInt64Deep(step.result);
		} catch (cause) {
			throw new AtomsError('internal', 'Malformed int64 in Rust Atom result', { cause });
		}
		if (signature && !matches(signature.result, step.result)) {
			throw new AtomsError('internal', 'Malformed Rust Atom result');
		}
		return step;
	}
}
