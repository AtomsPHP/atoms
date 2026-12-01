// Exercise the artifact and schema across successive local Worker versions.
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { createHash, hkdfSync, randomBytes } from 'node:crypto';
import { cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { setTimeout as delay } from 'node:timers/promises';
import { basename, delimiter, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { unstable_dev } from 'wrangler';
import { stageRuntimePackage } from '../scripts/pack-runtime.mjs';

const worker = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const repo = resolve(worker, '../..');
const rust = join(repo, 'rust');
const target = resolve(process.env.CARGO_TARGET_DIR ?? join(rust, 'target'));
const packager = join(target, 'debug/atoms-packager');
const guest = 'wasm32-unknown-unknown/release/atoms_counter.wasm';
const temp = mkdtempSync(join(tmpdir(), 'atoms-rust-package-'));
const originalCwd = process.cwd();
process.chdir(temp);
const staged = join(temp, 'package/template');
const original = join(rust, 'counter/atom.json');
const v1 = join(temp, 'v1.atmr');
const v2 = join(temp, 'v2.atmr');
const env = { ...process.env, PATH: dirname(packager) + delimiter + process.env.PATH, WRANGLER_SEND_METRICS: 'false' };
const secret = randomBytes(32);
const bearer = Buffer.from(hkdfSync('sha256', secret, '', 'atoms/bearer/v1', 32)).toString('base64');
let active;

function pack(descriptor, wasm, out) {
    execFileSync(packager, ['pack', descriptor, wasm, out]);
}

function reject(args, message) {
    const result = spawnSync(packager, args, { encoding: 'utf8' });
    assert.equal(result.status, 1, result.error?.message);
    assert.match(result.stderr, message);
}

async function start(artifact, phpControl = false) {
    await active?.stop();
    active = undefined;
    if (phpControl) {
        // Switch the same wire type to PHP for a control call on a fresh ID.
        // The persisted ID from the Rust run must refuse the change.
        const fixture = join(temp, 'php-control');
        cpSync(join(worker, 'fixtures/counter'), fixture, { recursive: true });
        const manifest = JSON.parse(readFileSync(join(fixture, 'manifest.json')));
        manifest.atoms = { RustCounter: manifest.atoms.Counter };
        writeFileSync(join(fixture, 'manifest.json'), JSON.stringify(manifest));
        execFileSync(process.execPath, [join(worker, 'scripts/build-bundle.mjs'), fixture, join(staged, 'src/bundle.generated.js')]);
    } else if (artifact) {
        execFileSync(packager, ['stage', artifact, '--worker', staged]);
    }
    active = await unstable_dev(join(staged, 'src/index.js'), {
        config: join(staged, 'wrangler.jsonc'), ip: '127.0.0.1', port: 0, inspectorPort: 0,
        local: true, persist: true, persistTo: join(temp, 'state'), logLevel: 'error',
        experimental: { disableExperimentalWarning: true },
        vars: { ATOMS_SHARED_SECRET: secret.toString('base64'), ATOMS_BEARER_AUTH: 'required' },
    });
}

async function call(method, args = [], id = 'upgrade', type = 'RustCounter') {
    const response = await active.fetch('/invoke/' + type + '/' + id + '/' + method, {
        method: 'POST', headers: { authorization: 'Bearer ' + bearer, 'content-type': 'application/json' },
        body: JSON.stringify({ args }),
    });
    return response.json();
}

async function loopbackPort() {
    const socket = createServer();
    socket.listen(0, '127.0.0.1');
    await once(socket, 'listening');
    const { port } = socket.address();
    await new Promise(resolve => socket.close(resolve));
    return port;
}

async function runExample() {
    const childEnv = { ...env, ATOMS_CLI_BIN: join(repo, 'packages/cli/bin/atoms') };
    // Exercise the first-run case, with the secret provisioned by atoms:dev.
    delete childEnv.ATOMS_SHARED_SECRET;
    delete childEnv.ATOMS_SHARED_SECRET_PREVIOUS;
    const binary = join(target, 'debug/atoms-example');
    const children = [];
    const launch = (args, vars) => {
        const child = spawn(binary, args, { cwd: temp, env: vars, detached: true, stdio: ['ignore', 'pipe', 'pipe'] });
        let output = '';
        for (const stream of [child.stdout, child.stderr]) {
            stream.on('data', chunk => { output = (output + chunk).slice(-4000); });
        }
        children.push(child);
        return () => assert.equal(child.exitCode, null, output);
    };
    const ready = async (url, alive) => {
        for (let i = 0; i < 200; i++) {
            alive();
            try { await fetch(url); return; } catch { await delay(100); }
        }
        assert.fail('Startup timeout at ' + url);
    };
    try {
        const port = await loopbackPort();
        const base = 'http://127.0.0.1:' + port;
        const dev = launch(['atoms:dev', '--env', 'local', '--worker-dir', staged,
            '--rust-bundle', v1, '--port', String(port)], childEnv);
        await ready(base + '/healthz', dev);
        const appPort = await loopbackPort();
        const app = 'http://127.0.0.1:' + appPort;
        const server = launch(['serve', '--host', '127.0.0.1', '--port', String(appPort)], {
            ...childEnv, APP_URL: app, ATOMS_BASE_URL: base, ATOMS_COUNTER_TYPE: 'RustCounter',
        });
        await ready(app, server);
        for (const value of [7, 14]) {
            const response = await fetch(app + '/counters/example/7', { method: 'POST', headers: { accept: 'application/json' } });
            if (response.status !== 200) assert.fail('Laravel consumer request ' + response.status + ': ' + (await response.text()).slice(0, 600));
            assert.deepEqual(await response.json(), { increment: value, value });
        }
        console.log('Local CLI dev and Laravel serve: 7, then 14.');
    } finally {
        await Promise.all(children.reverse().map(async child => {
            if (child.exitCode !== null || child.signalCode !== null) return;
            const closed = once(child, 'exit');
            process.kill(-child.pid, 'SIGTERM');
            await closed;
        }));
    }
}

try {
    stageRuntimePackage(join(temp, 'package'));
    symlinkSync(join(worker, 'node_modules'), join(staged, 'node_modules'), 'dir');
    const wasm = join(target, guest);
    pack(original, wasm, v1);
    pack(original, wasm, v2);
    assert.deepEqual(readFileSync(v1), readFileSync(v2));
    console.log('Identical independent packages, SHA-256', createHash('sha256').update(readFileSync(v1)).digest('hex'));

    const damaged = readFileSync(v1);
    damaged[damaged.length - 1] ^= 1;
    writeFileSync(v2, damaged);
    const output = join(staged, 'src/bundle.generated.js');
    writeFileSync(output, 'previous bundle');
    reject(['stage', v2, '--worker', staged], /SHA-256 mismatch/);
    assert.equal(readFileSync(output, 'utf8'), 'previous bundle');
    reject(['pack', original, join(temp, 'missing.wasm'), v2], /reading precompiled Wasm/);
    const badDescriptor = join(temp, 'atom.json');
    const descriptor = JSON.parse(readFileSync(original));
    writeFileSync(badDescriptor, JSON.stringify({ ...descriptor, rust_abi: 2 }));
    reject(['pack', badDescriptor, wasm, v2], /unsupported rust_abi/);
    writeFileSync(badDescriptor, JSON.stringify({ ...descriptor, migrations: ['migrations/002_first.sql'] }));
    reject(['pack', badDescriptor, wasm, v2], /ordered migration/);
    writeFileSync(badDescriptor, JSON.stringify({ ...descriptor, type: 'Renamed' }));
    reject(['pack', badDescriptor, wasm, v2], /embedded atoms.descriptor/);
    writeFileSync(join(staged, 'release/rust-abi'), '0\n');
    reject(['stage', v1, '--worker', staged], /does not support Rust guest ABI/);
    writeFileSync(join(staged, 'release/rust-abi'), '1\n');

    // The customer's native Laravel CLI forwards to the installed Atoms CLI.
    // A dry-run uses the same generated config and lock as a live deployment.
    cpSync(join(rust, 'example/atoms.json'), join(temp, 'atoms.json'));
    execFileSync(join(target, 'debug/atoms-example'), [
        'atoms:deploy', '--root', temp, '--env', 'local', '--worker-dir', staged,
        '--rust-bundle', v1, '--dry-run', '--outdir', join(temp, 'dry-run'),
    ], { cwd: temp, env: { ...env, ATOMS_CLI_BIN: join(repo, 'packages/cli/bin/atoms') }, stdio: 'inherit' });

    // The installed CLI also translates a saved PHP bundle and the Rust
    // artifact together. Both types must be reachable in that exact graph.
    symlinkSync(join(worker, '.php-wasm'), join(staged, '.php-wasm'), 'dir');
    const phpBuild = join(temp, 'php-build');
    const cliBin = join(repo, 'packages/cli/bin/atoms');
    execFileSync(cliBin, ['build', '--fast', '--root', join(repo, 'packages/cli/tests/Fixtures/ws-app'), '--out', phpBuild]);
    const phpBundle = readdirSync(phpBuild).find(name => name.endsWith('.tar.gz'));
    assert.ok(phpBundle);
    execFileSync(join(target, 'debug/atoms-example'), ['atoms:deploy', '--root', temp, '--env', 'local',
        '--worker-dir', staged, '--bundle', join(phpBuild, phpBundle), '--manifest', join(phpBuild, 'manifest.json'),
        '--rust-bundle', v1, '--dry-run', '--outdir', join(temp, 'dry-run-mixed')],
        { cwd: temp, env: { ...env, ATOMS_CLI_BIN: cliBin }, stdio: 'inherit' });
    await start(null);
    assert.equal((await call('ping', [], 'control', 'Plain')).result, 'pong');
    assert.equal((await call('getValue', [], 'control')).result, 0);
    await active.stop();
    active = undefined;

    const src = join(staged, 'src');
    const phpBase = readdirSync(src).find(name => /^rust-php-[a-f0-9]{64}\.generated\.js$/.test(name));
    const v1Module = join(src, 'rust-' + createHash('sha256').update(readFileSync(wasm)).digest('hex') + '.wasm');
    assert.ok(phpBase);
    const mixedEntry = readFileSync(output);
    reject(['stage', v2, '--worker', staged], /SHA-256 mismatch/);
    assert.deepEqual(readFileSync(output), mixedEntry);
    assert.ok(existsSync(join(src, phpBase)) && existsSync(v1Module), 'failed stage preserves live imports');
    const userModule = join(src, 'rust-custom.wasm');
    cpSync(wasm, userModule);

    writeFileSync(join(temp, '.env'), '', { mode: 0o600 });
    await runExample();
    await start(v1);
    assert.ok(!existsSync(join(src, phpBase)), 'Rust-only stage prunes the previous PHP module');
    assert.ok(existsSync(v1Module), 'unchanged Wasm stays available');
    assert.equal((await call('increment', [7])).result, 7);

    // Compile the next version explicitly, outside the packager. A separate
    // counter directory avoids modifying customer sources or their built module.
    const upgrade = join(temp, 'rust');
    const catalog = 'packages/core/resources/errors.json';
    cpSync(join(repo, catalog), join(temp, catalog));
    cpSync(rust, upgrade, { recursive: true, verbatimSymlinks: true, filter: (path) =>
        !['target', '.atoms', 'atoms-worker', '.wrangler'].includes(basename(path)) && !basename(path).startsWith('.env') });
    const next = join(upgrade, 'counter/atom.json');
    const migration = 'migrations/002_note.sql';
    writeFileSync(next, JSON.stringify({ ...descriptor, migrations: [...descriptor.migrations, migration] }));
    const migrationFile = join(upgrade, 'counter', migration);
    const expand = 'ALTER TABLE counter ADD COLUMN note TEXT; UPDATE counter SET value = value + 10;';
    writeFileSync(migrationFile, expand + ' INSERT INTO missing_table VALUES (1);');
    const nextTarget = join(temp, 'target');
    const nextWasm = join(nextTarget, guest);
    execFileSync('cargo', ['build', '--offline', '--locked', '--release', '-p', 'atoms-counter', '--target', 'wasm32-unknown-unknown'],
        { cwd: upgrade, env: { ...env, CARGO_TARGET_DIR: nextTarget }, stdio: 'inherit' });
    pack(next, nextWasm, v2);
    await start(v2);
    assert.ok(!existsSync(v1Module), 'replacement Wasm supersedes the previous module');
    assert.deepEqual(readFileSync(userModule), readFileSync(wasm), 'preserves user-named modules');
    assert.ok((await call('getValue')).error, 'a failing migration refuses activation');
    writeFileSync(migrationFile, expand);
    pack(next, nextWasm, v2);
    await start(v2);
    assert.equal((await call('getValue')).result, 17, 'failed migration rolled back');
    await start(v2);
    assert.equal((await call('getValue')).result, 17, 'migration applied once');
    await start(v1);
    assert.equal((await call('getValue')).result, 17, 'previous code reads expanded schema');
    await start(v1, true);
    assert.equal((await call('getValue')).error.code, 'identity_conflict', 'existing Rust data rejects PHP');
    assert.equal((await call('increment', [2], 'php-id')).result, 2, 'the PHP control serves a fresh ID');
    await start(v1);
    assert.equal((await call('getValue', [], 'php-id')).error.code, 'identity_conflict', 'existing PHP data rejects Rust');
    assert.equal((await call('getValue')).result, 17, 'runtime mismatch preserves original data');
    console.log('Schema rollback verified: v1=7, v2=17, v2 restart=17, v1 rollback=17.');
} finally {
    await active?.stop();
    process.chdir(originalCwd);
    rmSync(temp, { recursive: true, force: true });
}
