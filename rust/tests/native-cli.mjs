// Exercise the published entry points with no PHP, Composer or project vendor tree.
// npm ci is offline and uses the cache populated by the Worker CI setup.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { stageRuntimePackage } from '../../cloudflare/worker/scripts/pack-runtime.mjs';

const rust = fileURLToPath(new URL('../', import.meta.url));
const target = resolve(process.env.CARGO_TARGET_DIR ?? join(rust, 'target'));
const temp = mkdtempSync(join(tmpdir(), 'atoms-native-'));
const project = join(temp, 'app');
const bin = join(temp, 'bin');
const worker = join(project, 'atoms-worker');
const env = { PATH: bin, HOME: temp, CARGO_TARGET_DIR: target, CI: 'true', WRANGLER_SEND_METRICS: 'false', CLOUDFLARE_CF_FETCH_ENABLED: 'false' };
const installed = (name) => process.env.PATH.split(':').map(dir => join(dir, name)).find(existsSync);
const npm = installed('npm');

function run(program, args, cwd = project) {
	const result = spawnSync(program, args, { cwd, env, encoding: 'utf8', timeout: 120_000 });
	assert.equal(result.status, 0, `${program} ${args.join(' ')}\n${result.error ?? ''}\n${result.stdout}\n${result.stderr}`);
	return result.stdout.trim();
}
let dev;
try {
	mkdirSync(bin);
	symlinkSync(process.execPath, join(bin, 'node'));
	symlinkSync('/bin/sh', join(bin, 'sh'));
	symlinkSync(installed('git'), join(bin, 'git'));
	symlinkSync(join(target, 'debug', 'atoms'), join(bin, 'atoms'));
	mkdirSync(join(project, 'guests'), { recursive: true });
	cpSync(join(rust, 'counter'), join(project, 'guests/counter'), { recursive: true });
	run('git', ['init', '--quiet']);
	writeFileSync(join(project,'.gitignore'), '.env\n');
	writeFileSync(join(project, '.env'), '');
	run('atoms', ['init', '--path', 'guests']);
	run('atoms', ['build']);
	assert.equal(JSON.parse(run('atoms', ['validate', '--json'])).ok, true);
	const artifact = join(project, '.atoms/build/counter.atmr');
	run('atoms', ['validate', artifact]);
	const native = join(temp, 'direct.atmr');
	run(join(target, 'debug', 'atoms-packager'), ['pack', 'guests/counter/atom.json', join(target,'wasm32-unknown-unknown/release/atoms_counter.wasm'), native]);
	assert.deepEqual(readFileSync(artifact), readFileSync(native));

	const pkg = join(temp, 'runtime-package');
	stageRuntimePackage(pkg);
	const scaffold = join(pkg, 'bin/atoms-runtime-cloudflare.mjs');
	const existing = join(temp, 'previous-worker');
	run('node', [scaffold, 'init', existing]);
	run('node', [scaffold, 'upgrade', existing, '--rust']);
	assert.ok(!existsSync(join(existing, 'php')));
	run('node', [scaffold, 'init', worker, '--rust']);
	run('node', [scaffold, 'upgrade', worker]);
	assert.equal(JSON.parse(readFileSync(join(worker, 'atoms-runtime.json'))).profile, 'rust');
	const lock = JSON.parse(readFileSync(join(worker, 'package-lock.json')));
	assert.ok(Object.keys(lock.packages).every(name => !name.includes('@php-wasm/')));
	const cache = spawnSync(npm, ['config', 'get', 'cache'], {encoding:'utf8'});
	assert.equal(cache.status, 0);
	run(npm, ['ci', '--offline', '--cache', cache.stdout.trim(), '--no-audit', '--no-fund'], worker);
	assert.ok(!existsSync(join(worker, 'node_modules/@php-wasm')));
	assert.ok(!existsSync(join(worker, '.php-wasm')));

	run('atoms', ['deploy', '--env', 'local', '--dry-run', '--outdir', 'upload']);
	assert.ok(existsSync(join(project, 'upload/index.js')));
	const wasm = readdirSync(join(project, 'upload')).filter(name => name.endsWith('.wasm'));
	assert.equal(wasm.length, 1);
	assert.ok(wasm[0].includes('rust-'));

	const socket = createServer();
	socket.listen(0, '127.0.0.1');
	await once(socket, 'listening');
	const port = socket.address().port;
	await new Promise(resolve => socket.close(resolve));
	dev = spawn('atoms', ['dev', '--env', 'local', '--port', String(port)], { cwd: project, env, detached: true, stdio: ['ignore', 'pipe', 'pipe'] });
	let log = '';
	dev.stdout.on('data', chunk => { log += chunk; });
	dev.stderr.on('data', chunk => { log += chunk; });
	const origin = `http://127.0.0.1:${port}`;
	const deadline = Date.now() + 45_000;
	while (true) {
		if (dev.exitCode !== null || Date.now() >= deadline) throw new Error(`Native dev startup failed\n${log}`);
		try { if ((await fetch(origin + '/healthz')).ok) break; } catch { /* still starting */ }
		await delay(150);
	}
	const token = run('atoms', ['token']);
	const response = await fetch(origin + '/invoke/RustCounter/native/increment', { method: 'POST',
		headers: { authorization: 'Bearer ' + token, 'content-type': 'application/json' }, body: JSON.stringify({args:[7]}) });
	assert.equal(response.status, 200);
	assert.equal((await response.json()).result, 7);
	assert.ok(!existsSync(join(project,'vendor')));
	console.log('Native atoms initialized, built, validated, served RustCounter.increment(7), and packaged a Rust-only deployment.');
} finally {
	if (dev && dev.exitCode === null && dev.signalCode === null) {
		process.kill(-dev.pid, 'SIGTERM');
		await once(dev, 'exit');
		assert.ok(!readdirSync(worker).some(name => name.startsWith('.wrangler.atoms-')));
	}
	rmSync(temp, { recursive: true, force: true });
}
