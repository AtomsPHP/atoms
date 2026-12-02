// Run against the mixed PHP/Rust stage built by rust/tests/check.sh.
// Loopback HTTP is a trustworthy origin in Chrome and supports Secure cookies.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { hkdfSync, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { connect as connectTcp } from 'node:net';
import { resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual, promisify } from 'node:util';
import { chromium } from 'playwright-core';
import { unstable_dev } from 'wrangler';

const run = promisify(execFile);
const stage = resolve(process.argv[2]);
const rustIssuer = resolve(process.argv[3]);
const phpIssuer = fileURLToPath(new URL('issuer.php', import.meta.url));
const html = await readFile(new URL('page.html', import.meta.url));
const root = randomBytes(32);
const bearer = Buffer.from(hkdfSync('sha256', root, '', 'atoms/bearer/v1', 32)).toString('base64');
const evictionWait = Number(process.env.ATOMS_EVICTION_WAIT_MS ?? 12500);
const grace = evictionWait + 20000;
const primaryTicketTtl = 10000;
const clockSkew = 1000;
const sessions = new Map();
const grants = new Map();
const mints = new Map();
const offline = new Set();
let worker, browser, workerOrigin;

// Each language's application fixture starts with an authenticated player and
// the binding saved in that player's login session. Only the two URLs go to JS.
const app = createServer(async (req, res) => {
    try {
        const url = new URL(req.url, 'http://localhost');
        res.setHeader('Cache-Control', 'no-store');
        if (url.pathname !== '/mint') {
            res.setHeader('Content-Type', 'text/html');
            return res.end(html);
        }
        const type = url.searchParams.get('type'), id = url.searchParams.get('id');
        assert.ok(['Room', 'RustCounter'].includes(type));
        const key = type + '/' + id;
        mints.set(type, (mints.get(type) ?? 0) + 1);
        if (offline.has(type)) { res.writeHead(503); return res.end(); }
        const args = [type, id, String(id === 'primary' ? primaryTicketTtl : 60000), '180000'];
        const env = { ...process.env, ATOMS_SHARED_SECRET: root.toString('base64') };
        if (sessions.has(type)) env.TEST_SESSION_BINDING = sessions.get(type);
        const {stdout} = type === 'Room' ? await run('php', [phpIssuer, ...args], {env}) : await run(rustIssuer, args, {env});
        const issued = JSON.parse(stdout);
        sessions.set(type, issued.binding);
        const path = '/ws/' + key + '?ticket=';
        const initial = path + issued.ticket + '&channels=room&probe=resume&player=spoofed';
        const admission = url.searchParams.get('admission');
        const paths = {
            initial: initial + (admission ? '&admission=' + admission : ''),
            replacement: path + issued.resume,
        };
        grants.set(key, { ...paths, grantId: issued.grantId, expiresAt: issued.expiresAt });
        res.setHeader('Set-Cookie', issued.setCookie);
        res.setHeader('Content-Type', 'application/json');
        res.end(JSON.stringify(paths));
    } catch (error) {
        console.error('Local issuer failed:', error.code ?? 'unexpected error');
        res.writeHead(500).end();
    }
});

// Route the browser's actual upgrade, Origin and cookies to workerd. HTTP
// traffic for the test page and its issuer stays on this same origin.
app.on('upgrade', (req, client, head) => {
    const upstream = connectTcp(worker.port, '127.0.0.1', () => {
        const lines = [req.method + ' ' + req.url + ' HTTP/1.1'];
        for (let i = 0; i < req.rawHeaders.length; i += 2) lines.push(req.rawHeaders[i] + ': ' + req.rawHeaders[i + 1]);
        upstream.write(lines.join('\r\n') + '\r\n\r\n');
        if (head.length) upstream.write(head);
        upstream.pipe(client).pipe(upstream);
    });
    client.on('error', () => upstream.destroy()).on('close', () => upstream.destroy());
    upstream.on('error', () => client.destroy()).on('close', () => client.destroy());
});
app.listen(0, '127.0.0.1');
await once(app, 'listening');
const appOrigin = 'http://127.0.0.1:' + app.address().port;

async function request(path, method = 'GET', args) {
    const response = await fetch(workerOrigin + path, {
        method, headers: {authorization: 'Bearer ' + bearer, 'content-type': 'application/json'},
        body: args && JSON.stringify({args}),
    });
    assert.ok(response.ok, method + ' ' + path.split('?')[0] + ' returned ' + response.status);
    return response.json();
}
async function openPage(context, path = '/') {
    const page = await context.newPage();
    await page.goto(appOrigin + path);
    return page;
}
const welcome = page => page.evaluate(() => window.welcome);
const reconnect = (page, path) => page.evaluate(p => connect(p), path);
async function refused(page, path) {
    // Keep the signed URL out of assertions and error reporting.
    const result = await page.evaluate(p => new Promise((resolve, reject) => {
        const ws = socketFor(p);
        const timeout = setTimeout(() => reject(new Error('Upgrade did not settle')), 15000);
        ws.onopen = () => { clearTimeout(timeout); ws.close(); resolve(true); };
        ws.onerror = () => { clearTimeout(timeout); resolve(false); };
    }), path);
    assert.equal(result, false, 'unexpected admission');
}
const closed = page => page.waitForFunction(() => window.peer.readyState === WebSocket.CLOSED);
const issuePath = (type, id) => '/join?type=' + type + '&id=' + id;
async function exercise(type) {
    const context = await browser.newContext();
    const copied = await browser.newContext();
    try {
        const key = type + '/primary';
        const page = await openPage(context, issuePath(type, 'primary'));
        const first = await welcome(page);
        const grant = grants.get(key);
        const params = {channels:'room', probe:'resume', player:'alice'};
        assert.ok(isDeepStrictEqual(first.params, params), 'initial guest parameters');
        assert.equal(first.state, 0);
        const binding = (await context.cookies()).find(c => c.name === '__Host-atoms-resume');
        assert.ok(binding && binding.secure && binding.httpOnly && binding.sameSite === 'Strict');
        assert.ok(await page.evaluate(() => document.cookie === ''), 'binding hidden from JavaScript');
        const outsider = await openPage(copied);
        const unusedPair = await context.request.post(appOrigin + '/mint?type=' + type + '&id=copied');
        assert.equal(unusedPair.status(), 200);
        const pair = await unusedPair.json();
        await refused(outsider, pair.initial);
        const holder = await openPage(context);
        const admitted = await reconnect(holder, pair.initial);
        assert.ok(admitted.params.player === 'alice', 'authorized player');
        await refused(outsider, pair.replacement);

        // Independently authorized tabs can stay open together in one login.
        const sibling = await openPage(context, issuePath(type, 'primary'));
        const other = await welcome(sibling);
        const otherGrant = grants.get(key);
        assert.ok(grant.grantId !== otherGrant.grantId, 'independently issued grants');
        assert.notEqual(first.conn, other.conn);
        assert.ok((await context.cookies()).find(c => c.name === binding.name).value === binding.value, 'same login cookie');
        const before = (await request('/debug/' + key + '/info')).info;
        assert.equal(before.ws.connections.length, 2);

        if (type === 'Room') {
            await page.evaluate(() => new Promise(resolve => {
                peer.addEventListener('message', resolve, {once:true});
                peer.send('echo:mark');
            }));
        } else {
            await request('/invoke/' + key + '/increment', 'POST', [1]);
        }
        const parkedKey = type + '/parked';
        const parked = await openPage(context, issuePath(type, 'parked'));
        const parkedFirst = await welcome(parked);
        const parkedBefore = (await request('/debug/' + parkedKey + '/info')).info.constructions;
        await parked.evaluate(() => peer.close());
        await closed(parked);

        offline.add(type);
        const count = mints.get(type);
        console.log(type + ' admitted two tabs; waiting for DO hibernation');
        await delay(evictionWait);
        assert.ok(Date.now() >= grant.expiresAt);
        await page.reload();
        const after = await welcome(page);
        assert.notEqual(after.conn, first.conn);
        assert.ok(isDeepStrictEqual(after.params, params), 'restored guest parameters');
        assert.equal(after.state, 1);
        assert.equal(mints.get(type), count);
        const woken = (await request('/debug/' + key + '/info')).info;
        assert.ok(woken.constructions > before.constructions, 'DO did not hibernate');
        assert.deepEqual(woken.ws.connections.map(c => c.id).sort(), [after.conn, other.conn].sort());
        assert.deepEqual(woken.ws.connections.find(c => c.id === after.conn).channels, ['room']);

        // A disconnected grant survives a distinct DO eviction inside grace.
        console.log(type + ' reloaded with its original identity and state');
        const parkedNext = await reconnect(parked, grants.get(parkedKey).replacement);
        assert.notEqual(parkedNext.conn, parkedFirst.conn);
        assert.ok((await request('/debug/' + parkedKey + '/info')).info.constructions > parkedBefore);
        await parked.evaluate(() => peer.close());
        await closed(parked);

        // Duplicating a tab presents the same grant before the old socket has
        // closed. Its eventual close must never start grace for this new peer.
        const duplicate = await openPage(context);
        const takeover = await reconnect(duplicate, grant.replacement);
        assert.notEqual(takeover.conn, after.conn);
        await closed(page);
        await refused(page, grant.initial);
        await refused(page, grant.replacement + '&channels=admin&player=mallory');
        await sibling.evaluate(() => new Promise(resolve => {
            peer.addEventListener('message', () => resolve(), {once:true});
            peer.send('echo:live');
        }));
        console.log(type + ' replaced a live socket; waiting out the old socket’s grace');
        await delay(grace + 500);
        await refused(parked, grants.get(parkedKey).replacement);
        const replacement = await reconnect(duplicate, grant.replacement);
        assert.notEqual(replacement.conn, takeover.conn);
        assert.ok(isDeepStrictEqual(replacement.params, params), 'replacement guest parameters');
        const activeIds = (await request('/debug/' + key + '/info')).info.ws.connections.map(c => c.id).sort();
        const siblingClose = await sibling.evaluate(() => window.lastSocketClose?.code);
        assert.deepEqual(activeIds, [other.conn, replacement.conn].sort(), 'sibling close code: ' + siblingClose);

        await request('/atoms/' + key + '/grants?grantId=' + grant.grantId, 'DELETE');
        await closed(duplicate);
        await refused(duplicate, grant.replacement);
        // Confirm independently issued authority still works after logout of
        // the first grant, then revoke that freshly opened socket in the guest.
        const siblingReplacement = await reconnect(sibling, otherGrant.replacement);
        assert.notEqual(siblingReplacement.conn, other.conn);
        const kick = await sibling.evaluate(() => new Promise((resolve, reject) => {
            const timer = setTimeout(() => reject(new Error('Guest kick timed out')), 10000);
            peer.addEventListener('close', event => { clearTimeout(timer); resolve(event.code); }, {once:true});
            peer.send('kick');
        }));
        assert.equal(kick, 1008);

        await refused(sibling, otherGrant.replacement);
        assert.equal(mints.get(type), count);

        const refreshMintRequests = mints.get(type) - count;
        offline.delete(type);

        for (const mode of ['throw','close']) {
            const deniedKey = type + '/' + mode;
            const denied = await openPage(context, issuePath(type, mode) + '&admission=' + mode);
            await assert.rejects(welcome(denied));
            await refused(denied, grants.get(deniedKey).replacement);
        }
        // Logout while the issued initial credential is still in flight.
        const unused = await context.request.post(appOrigin + '/mint?type=' + type + '&id=unused');
        assert.equal(unused.status(), 200);
        const pending = grants.get(type + '/unused');
        const revoked = await request('/atoms/' + type + '/unused/grants?grantId=' + pending.grantId +
            '&admitExpiresAt=' + pending.expiresAt, 'DELETE');
        assert.equal(revoked.revoked, true);
        await refused(page, pending.initial);
        assert.ok(Date.now() < pending.expiresAt);
        await refused(page, pending.replacement);
        const destroyed = await openPage(context, issuePath(type, 'destroy'));
        await welcome(destroyed);
        const old = grants.get(type + '/destroy');
        const unspent = await context.request.post(appOrigin + '/mint?type=' + type + '&id=destroy');
        assert.equal(unspent.status(), 200);
        const pendingAtDestroy = await unspent.json();
        await request('/atoms/' + type + '/destroy', 'DELETE');
        const deletedAt = Date.now();
        await closed(destroyed);
        await refused(destroyed, old.initial);
        await refused(destroyed, pendingAtDestroy.initial);
        await refused(destroyed, old.replacement);
        const empty = (await request('/debug/' + type + '/destroy/info')).info;
        assert.equal(empty.storage.exists, false);
        await request('/invoke/' + type + '/destroy/' + (type === 'Room' ? 'stats' : 'getValue'), 'POST', []);
        await refused(destroyed, old.initial);
        await refused(destroyed, pendingAtDestroy.initial);
        assert.ok(Date.now() < old.expiresAt, 'destroyed initial credential still within its TTL');
        await refused(destroyed, old.replacement);
        await delay(Math.max(0, deletedAt + clockSkew + 1 - Date.now()));
        const recreated = await openPage(context, issuePath(type, 'destroy'));
        const fresh = await welcome(recreated);
        assert.ok(fresh.params.player === 'alice', 'fresh grant after destruction');
        assert.equal(fresh.state, 0);
        console.log(JSON.stringify({type, browser:browser.version(), initialConnection:first.conn, refreshedConnection:after.conn,
            constructions:[before.constructions,woken.constructions], refreshMintRequests,
            restoredIdentity:after.params.player, state:after.state}));
    } finally {
        await copied.close();
        await context.close();
    }
}

try {
    process.chdir(stage);
    worker = await unstable_dev(resolve(stage, 'src/index.js'), {
        config:resolve(stage,'wrangler.jsonc'), local:true, persist:false, port:0, inspectorPort:0, logLevel:'error',
        vars:{ATOMS_SHARED_SECRET:root.toString('base64'), ATOMS_BEARER_AUTH:'required', ATOMS_DEBUG_ENDPOINTS:'1',
            ATOMS_WS_RESUME_ORIGIN:appOrigin, ATOMS_WS_RESUME_GRACE_MS:String(grace), ATOMS_WS_RESUME_CLOCK_SKEW_MS:String(clockSkew)},
        experimental:{watch:false, disableExperimentalWarning:true, disableDevRegistry:true},
    });
    workerOrigin = 'http://127.0.0.1:' + worker.port;
    browser = await chromium.launch({channel:'chrome', executablePath:process.env.ATOMS_CHROME_BIN});
    await Promise.all([exercise('Room'), exercise('RustCounter')]);
} finally {
    await browser?.close();
    app.closeAllConnections();
    await new Promise(resolve => app.close(resolve));
    await worker?.stop();
}
