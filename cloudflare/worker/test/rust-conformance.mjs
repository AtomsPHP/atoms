// Run against a Worker staged by atoms-packager. The test entry redirects outgoing
// HTTP to this process's recorder while exercising the production HTTP policy.
import assert from 'node:assert/strict';
import { createHmac, hkdfSync, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { createServer } from 'node:http';
import { readFileSync, statSync } from 'node:fs';
import { arch, platform } from 'node:os';
import { dirname, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { unstable_dev } from 'wrangler';
import { phpRuntime } from '../scripts/lib/php-runtimes.mjs';

const directory = resolve(process.argv[2]);
process.chdir(directory);
const mixed = process.argv.includes('--mixed');
const type = 'RustCounter';
const evictionWait = Number(process.env.ATOMS_EVICTION_WAIT_MS ?? 12500);
const secret = randomBytes(32);
const key = domain => Buffer.from(hkdfSync('sha256', secret, '', domain, 32));
const bearer = key('atoms/bearer/v1').toString('base64');
const jobs = [];
const recorder = createServer(async (req, res) => {
	if (req.url === '/http') return res.end('loopback response');
	if (req.url === '/large') return res.end('x'.repeat(1024));
	const chunks = [];
	for await (const chunk of req) chunks.push(chunk);
	const body = Buffer.concat(chunks);
	const h = req.headers;
	const mac = createHmac('sha256', key('atoms/callback/v1')).update(
		'v1\n' + h['x-atoms-timestamp'] + '\n' + h['x-atoms-nonce'] + '\n').update(body).digest('base64');
	assert.equal(h['x-atoms-signature'], mac);
	const call = JSON.parse(body);
	if (call.job) {
		jobs.push(body.toString());
		return res.end('{}');
	}
	if (call.method === 'timeout') return;
	if (call.method === 'unavailable') {
		res.writeHead(503);
		return res.end('{"error":{"code":"ATOMS-E112"}}');
	}
	if (call.method === 'missingResult') return res.end('{}');
	assert.equal(call.atom.type, type);
	assert.match(body.toString(), /9223372036854775807/);
	return res.end('{"result":{"n":9223372036854775807}}');
});
recorder.listen(0, '127.0.0.1');
await once(recorder, 'listening');
const port = String(recorder.address().port);
const vars = {
	RECORDER_PORT: port, ATOMS_BEARER_AUTH: 'required', ATOMS_SHARED_SECRET: secret.toString('base64'),
	ATOMS_CALLBACK_URL: 'http://127.0.0.1:' + port + '/callback', ATOMS_CALLBACK_TIMEOUT_MS: '400',
	ATOMS_TIMERS_MAX: '1', ATOMS_HTTP_MAX_RESPONSE_BYTES: '512', ATOMS_DEBUG_ENDPOINTS: '1', ATOMS_WS_MAX_SEND_BYTES: '128', ATOMS_CONFIG_COLOR: 'blue',
};
function startWorker(overrides = {}) {
	return unstable_dev(resolve(directory, 'test/http-worker.js'), {
		config: resolve(directory, 'wrangler.jsonc'), local: true, persist: false, port: 0, inspectorPort: 0,
		logLevel: 'error', vars: {...vars, ...overrides}, experimental: { watch: false, disableExperimentalWarning: true, disableDevRegistry: true },
	});
}

let worker;
try {
	worker = await startWorker();
	const base = 'http://127.0.0.1:' + worker.port;
	const request = async (path, options={}) => {
		const response = await fetch(base + path, { ...options, headers: { authorization:'Bearer ' + bearer, 'content-type':'application/json' } });
		const frame = await response.json();
		if (frame.error) throw Object.assign(new Error(frame.error.message), frame.error);
		return frame;
	};
	const call = async (id, method, args=[], atom=type) => (
		await request('/invoke/' + atom + '/' + id + '/' + method, {method:'POST',body:JSON.stringify({args})})
	).result;
	const info = async (id, atom=type) => (await request('/debug/' + atom + '/' + id + '/info')).info;
	const destroy = async id => (await request('/atoms/' + type + '/' + id, {method:'DELETE'})).destroyed;
	const failed = async (promise, code) => assert.rejects(promise, error => error.code === code,
		'Expected ' + code);

	assert.equal((await fetch(base + '/invoke/RustCounter/new/getValue', {method:'POST',body:'{"args":[]}'})).status, 401);
	const warm = await call('first', 'getValue');
	assert.equal(warm, 0);
	const initial = await info('first');
	assert.equal(initial.activations_this_residency, 1);
	const increments = await Promise.all(Array.from({length:24}, () => call('first', 'increment', [2])));
	assert.deepEqual(increments.sort((a,b)=>a-b), Array.from({length:24}, (_,i) => 2*(i+1)));
	assert.equal(await call('first','getValue'), 48);
	assert.equal(await call('second','increment',[3]), 3);
	assert.equal(await call('first','getValue'), 48);
	await assert.rejects(call('first','rollback'), {code:'atom_exception', class:'atoms_guest::Error'});
	assert.equal(await call('first','getValue'), 48);
	await assert.rejects(call('first','failAfterWrite'), {
		code: 'atom_exception', class: 'atoms_guest::Error', message: 'Failed after commit', retryable: false,
	});
	assert.equal(await call('first','getValue'), 49);
	assert.equal((await info('first')).activations_this_residency, 1);
	await failed(call('first','trap'), 'internal');
	assert.equal((await info('first')).rust_booted, false);
	assert.equal(await call('first','getValue'),49);
	assert.equal((await info('first')).activations_this_residency,2);
	await failed(call('first','reserved'),'reserved_table');
	await failed(call('first','wideRead'),'int64_precision');
	assert.equal(await call('first','wideText'),'9223372036854775807');
	await failed(call('first','increment',['4']), 'invalid_request');
	await failed(call('first','undeclared'), 'method_not_found');
	assert.equal(await call('first','config',['color']),'blue');
	const wide = {$atoms_int64:'9223372036854775807'};
	assert.deepEqual(await call('first','app',['echo',[wide]]), {n:wide});
	await assert.rejects(call('first','app',['timeout',[]]), { code: 'callback_timeout', retryable: false });
	await assert.rejects(call('first','app',['unavailable',[]]), error =>
		error.code === 'atom_exception' && /ATOMS-E083.*HTTP 503.*ATOMS-E112/.test(error.message));
	await assert.rejects(call('first','app',['missingResult',[]]), error =>
		error.code === 'atom_exception' && /ATOMS-E083.*result envelope/.test(error.message));
	await failed(call('first','job',['ExampleJob',{n:wide},false]),'atom_exception');
	assert.equal(jobs.length,0);
	assert.equal(await call('first','job',['ExampleJob',{n:wide},true]),null);
	assert.equal(jobs.length,1);
	assert.match(jobs[0],/9223372036854775807/);
	const response = await call('first','http',['https://example.org/http']);
	assert.equal(response.status,200);
	assert.equal(Buffer.from(response.body).toString(),'loopback response');
	await assert.rejects(call('first','http',['https://example.org/large']), { code: 'ATOMS-E121', retryable: false });

	const ticket = id => {
		const payload = Buffer.from(JSON.stringify({t:type,i:id,exp:Date.now()+120000,jti:randomBytes(16).toString('hex'),claims:{}})).toString('base64url');
		const signature = createHmac('sha256',key('atoms/ws-ticket/v1')).update('v1\n'+payload).digest('base64url');
		return 'v1.'+payload+'.'+signature;
	};
	const connect = () => new WebSocket(base.replace('http:','ws:') + '/ws/' + type + '/socket?channels=room&ticket=' + ticket('socket'));
	const socket = connect();
	socket.binaryType = 'arraybuffer';
	const nextFrame = (peer = socket) => new Promise((resolve,reject) => {
		const timer = setTimeout(() => { peer.removeEventListener('message',onMessage); reject(new Error('WebSocket frame timeout')); },5000);
		function onMessage(event) { clearTimeout(timer); resolve(event.data); }
		peer.addEventListener('message',onMessage,{once:true});
	});
	assert.equal(await nextFrame(),'connected');
	const beforeSocket = await info('socket');
	const due = Date.now() + evictionWait + 2500;
	await call('alarm','schedule',['wake',due]);
	assert.equal(await call('alarm','scheduledAt',['wake']),due);
	await failed(call('alarm','schedule',['second',due]), 'timer_limit');
	const beforeAlarm = await info('alarm');
	const before = await info('first');
	await delay(evictionWait);
	const cold = await info('first');
	assert.ok(cold.constructions > before.constructions);
	assert.equal(cold.rust_booted,false);
	assert.equal(await call('first','getValue'),49);
	assert.equal(await call('second','getValue'),3);

	let frame = nextFrame();
	socket.send('wide');
	assert.equal(await frame,'{"wide":9223372036854775807}');
	const raw = '{"z": 9223372036854775807, "n":1.00}';
	frame = nextFrame();
	socket.send('json:' + raw);
	assert.equal(await frame, raw);
	frame = nextFrame();
	socket.send('broadcast:' + raw);
	assert.equal(await frame,'{"kind":"broadcast","channel":"room","payload":' + raw + '}');
	// Direct sends require an object. Broadcast wraps the payload in its own
	// object and preserves the shape of the nested PHP-array equivalent.
	for (const [message, expected] of [
		['json:{}', '{}'],
		['json:[  ]', '{}'],
		['json:[1]', 'atom_exception'],
		['json:null', 'atom_exception'],
		['json:7', 'atom_exception'],
		['json:"text"', 'atom_exception'],
		['broadcast:[]', '{"kind":"broadcast","channel":"room","payload":[]}'],
		['broadcast:[1, 2]', '{"kind":"broadcast","channel":"room","payload":[1, 2]}'],
		['broadcast:{}', '{"kind":"broadcast","channel":"room","payload":{}}'],
		['broadcast:null', 'atom_exception'],
		['broadcast:false', 'atom_exception'],
	]) {
		frame = nextFrame();
		socket.send(message);
		assert.equal(await frame, expected, message);
	}
	const wake = await info('socket');
	assert.ok(wake.constructions > beforeSocket.constructions);
	assert.equal(wake.ws.connects_this_residency,0);
	frame = nextFrame();
	socket.send('binary');
	assert.deepEqual(new Uint8Array(await frame),Uint8Array.of(0,255));
	frame = nextFrame();
	await call('socket','broadcast',['room',{n:wide}]);
	assert.equal(await frame,'{"kind":"broadcast","channel":"room","payload":{"n":9223372036854775807}}');
	await failed(call('socket','broadcast',['room',42]), 'atom_exception');
	await failed(call('socket','broadcast',['room',{data:'x'.repeat(128)}]), 'invalid_request');
	const closed = once(socket,'close');
	assert.equal(await destroy('socket'),true);
	const [close] = await closed;
	assert.equal(close.code,1000);
	assert.equal(close.reason,'Atom destroyed');
	assert.equal(await destroy('socket'),false);
	assert.equal(await call('socket','getValue'),0);
	assert.equal((await info('socket')).ws.connections.length,0);
	const replacement = connect();
	assert.equal(await nextFrame(replacement), 'connected');
	const recreated = await info('socket');
	assert.notEqual(recreated.ws.connections[0].id, beforeSocket.ws.connections[0].id);
	frame = nextFrame(replacement);
	await call('socket','broadcast',['room',{generation:2}]);
	assert.equal(await frame,'{"kind":"broadcast","channel":"room","payload":{"generation":2}}');
	replacement.close();
	await delay(Math.max(0, due-Date.now()) + 1000);
	const awakened = await info('alarm');
	assert.ok(awakened.constructions > beforeAlarm.constructions && awakened.rust_booted);
	assert.equal(await call('alarm','getValue'),1);
	assert.equal(await call('alarm','scheduledAt',['wake']),null);
	assert.equal(await destroy('first'),true);
	assert.equal(await destroy('first'),false);
	assert.equal(await call('first','getValue'),0);

	const staged = readFileSync(resolve(directory, 'src/bundle.generated.js'), 'utf8');
	const [, guestFile] = staged.match(/import guest0 from ['"]\.\/(rust-[a-f0-9]+\.wasm)['"]/);
	const timings = {
		platform:platform() + '-' + arch(), node:process.version,
		wrangler:JSON.parse(readFileSync(resolve(directory,'node_modules/wrangler/package.json'))).version,
		workerd:JSON.parse(readFileSync(resolve(directory,'node_modules/workerd/package.json'))).version,
		rust_wasm_bytes:statSync(resolve(directory,'src',guestFile)).size,
		rust_boot_ms:initial.rust_boot_ms, rust_memory_bytes:initial.guest_memory_bytes,
	};
	if (mixed) {
		assert.equal(await call('control','increment',[2],'Counter'),2);
		assert.equal(await call('control','getValue',[],'Counter'),2);
		const php = await info('control','Counter');
		assert.equal(php.php_booted,true);
		const interpreter = phpRuntime('8.3');
		timings.php_wasm_bytes = statSync(resolve(directory, 'node_modules', interpreter.package, interpreter.wasm.path)).size;
		timings.php_boot_ms = php.php_boot_ms;
		timings.php_memory_bytes = php.guest_memory_bytes;
		const manifest = fileURLToPath(new URL('../../../rust/Cargo.toml', import.meta.url));
		const typed = await promisify(execFile)('cargo', ['test','--locked','--offline','--manifest-path',manifest,
			'-p','atoms-example','--test','interop','handler_calls_rust_counter','--','--ignored','--exact'], {
			cwd: dirname(manifest), cwd:fileURLToPath(new URL('../../../rust/', import.meta.url)),
			env: {...process.env, ATOMS_BASE_URL:base, ATOMS_SHARED_SECRET:secret.toString('base64')},
		});
		assert.match(typed.stdout, /test handler_calls_rust_counter \.\.\. ok/);
	}
	await worker.stop();
	worker = await startWorker({ ATOMS_TURN_DEADLINE_MS:'180', ATOMS_CALLBACK_TIMEOUT_MS:'3000' });
	const expired = await fetch('http://127.0.0.1:' + worker.port + '/invoke/RustCounter/budget/app', {
		method:'POST', headers:{authorization:'Bearer ' + bearer, 'content-type':'application/json'},
		body:JSON.stringify({args:['timeout',[]]}),
	});
	assert.equal((await expired.json()).error.code,'turn_deadline_exceeded');
	console.log(JSON.stringify({concurrent_calls:24,total:48,first_value_after_eviction:49,
		independent_id_value:3,constructions_before:before.constructions,constructions_after:cold.constructions,
		alarm_woke:true,socket_woke:true,...timings}));
} finally {
	await worker?.stop();
	recorder.closeAllConnections();
	await new Promise(resolve => recorder.close(resolve));
}
