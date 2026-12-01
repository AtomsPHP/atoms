// Start the published Laravel application and the production PHP fixture under local workerd.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { hkdfSync, randomBytes, randomUUID } from 'node:crypto';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
const worker = join(repo, 'cloudflare/worker');
const target = resolve(process.env.CARGO_TARGET_DIR || join(repo, 'rust/target'));
const fixture = join(target, 'debug/examples/callback_fixture');
const storage = await mkdtemp(join(tmpdir(), 'atoms-rust-callbacks-'));
const root = randomBytes(32);
const env = { ...process.env, ATOMS_SHARED_SECRET: root.toString('base64'), WRANGLER_SEND_METRICS: 'false' };
const processes = [];
async function port() {
    const server = createServer();
    await new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(0, '127.0.0.1', resolve);
    });
    const port = server.address().port;
    await new Promise(resolve => server.close(resolve));
    return port;
}
function start(command, args, options) {
    const child = spawn(command, args, { ...options, detached: true, stdio: ['ignore', 'pipe', 'pipe'] });
    const state = { child, log: '', error: null };
    processes.push(state);
    child.on('error', e => { state.error = e; });
    for (const stream of [child.stdout, child.stderr]) {
        stream.on('data', line => { state.log = (state.log + line).slice(-6000); });
    }
}
async function until(check, message) {
    for (let attempt = 0; attempt < 300; attempt++) {
        for (const { child, log, error } of processes) {
            if (error || child.exitCode !== null || child.signalCode !== null) {
                throw new Error(String(error || log).replaceAll(env.ATOMS_SHARED_SECRET, '[redacted]'));
            }
        }
        if (await check()) return;
        await delay(100);
    }
    throw new Error(message);
}
function signalChildren(signal) {
    for (const { child } of processes) {
        if (!child.pid) continue;
        try {
            process.kill(-child.pid, signal);
        } catch (error) {
            if (error.code !== 'ESRCH') throw error;
        }
    }
}

const ready = url => until(async () => {
    try { return (await fetch(url)).ok; } catch { return false; }
}, 'Startup timeout for ' + url);

try {
    const appPort = await port();
    const app = 'http://127.0.0.1:' + appPort;
    start(fixture, [], { env: { ...env, ATOMS_CALLBACK_PORT: String(appPort) } });
    await ready(app + '/observed-jobs');
    execFileSync('php', [join(repo, 'rust/callbacks/tests/corpus.php'), app], { env, stdio: 'inherit' });
    const workerPort = await port();
    const base = 'http://127.0.0.1:' + workerPort;
    start(join(worker, 'node_modules/.bin/wrangler'), [
        'dev', '--local', '--ip', '127.0.0.1', '--port', String(workerPort), '--persist-to', storage,
        '--var', 'ATOMS_BEARER_AUTH:required',
        '--var', 'ATOMS_SHARED_SECRET:' + env.ATOMS_SHARED_SECRET,
        '--var', 'ATOMS_CALLBACK_URL:' + app + '/receiver/custom-path',
    ], { cwd: worker, env });
    await ready(base + '/healthz');
    for (const test of ['handler_calls_php_worker', 'rust_ticket_opens_a_php_room_websocket']) {
        execFileSync('cargo', ['test', '--locked', '--offline', '-p', 'atoms-example', '--test', 'interop', test, '--', '--ignored', '--exact'], {
            cwd: join(repo, 'rust'), env: { ...env, ATOMS_BASE_URL: base }, stdio: 'inherit',
        });
    }
    const bearer = Buffer.from(hkdfSync('sha256', root, '', 'atoms/bearer/v1', 32)).toString('base64');
    const headers = { Authorization: 'Bearer ' + bearer, 'Content-Type': 'application/json' };
    const id = randomUUID();
    const invoke = async (type, method, args) => {
        const response = await fetch(base + '/invoke/' + type + '/' + id + '/' + method, {
            method: 'POST', headers, body: JSON.stringify({ args }),
        });
        const body = await response.text();
        assert.equal(response.status, 200, body);
        return JSON.parse(body);
    };
    const integer = { $atoms_int64: '9223372036854775807' };
    assert.deepEqual((await invoke('Vault', 'echoViaApp', [integer])).result, integer);
    assert.equal((await invoke('Counter', 'notify', ['delivered'])).result, 'notified:delivered');
    await until(async () => {
        const response = await fetch(app + '/observed-jobs');
        return (await response.text()).split('\n').includes(id + '/delivered');
    }, 'Typed job was not delivered');
    console.log('PASS Worker-signed Methods and typed job, signed i64 callback round trip, Rust-issued WebSocket ticket');
} finally {
    signalChildren('SIGTERM');
    const exits = processes.map(({ child }) => {
        if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
        return new Promise(resolve => child.once('exit', resolve));
    });
    await Promise.race([Promise.all(exits), delay(1500)]);
    signalChildren('SIGKILL');
    await rm(storage, { recursive: true, force: true });
}
