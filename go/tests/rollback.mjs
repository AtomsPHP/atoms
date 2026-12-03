// Run in the scratch counter app from cli.sh. Each CLI process uses the same
// Worker config and Wrangler persistence directory.
import assert from 'node:assert/strict';
import { spawn, execFileSync } from 'node:child_process';
import { hkdfSync, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';

const [previous] = process.argv.slice(2);
function upgrade() {
  const descriptorPath = 'atoms/counter/atom.json';
  const descriptor = JSON.parse(readFileSync(descriptorPath));
  descriptor.migrations.push('migrations/002_step.sql');
  writeFileSync(descriptorPath, JSON.stringify(descriptor));
  writeFileSync('atoms/counter/migrations/002_step.sql', 'ALTER TABLE counter ADD COLUMN scale INTEGER NOT NULL DEFAULT 2;\n');
  const guestPath = 'atoms/counter/guest.go';
  const guest = readFileSync(guestPath, 'utf8');
  assert.ok(guest.includes('value = value + ?'));
  writeFileSync(guestPath, guest.replace('value = value + ?', 'value = value + (? * scale)'));
  return execFileSync('atoms-go', ['build'], {encoding: 'utf8', stdio: ['ignore','pipe','inherit']}).trim();
}
const next = process.argv[3] || upgrade();
assert.notEqual(previous, next);
const id = randomUUID();

async function invokeVersion(artifact, by, expected) {
  const probe = createServer();
  probe.listen(0, '127.0.0.1');
  await once(probe, 'listening');
  const port = probe.address().port;
  await new Promise(resolve => probe.close(resolve));
  const proc = spawn('atoms-go', ['dev', '--bundle', artifact, '--port', String(port)],
    {stdio: ['ignore','pipe','pipe']});
  let log = '';
  for (const stream of [proc.stdout, proc.stderr]) {
    stream.on('data', chunk => { log = (log + chunk).slice(-8000); });
  }
  const exited = once(proc, 'exit');
  try {
    const url = 'http://127.0.0.1:' + port;
    let ready = false;
    for (let i = 0; i < 300; i++) {
      assert.equal(proc.exitCode, null, log);
      try { if ((await fetch(url + '/healthz')).ok) { ready = true; break; } } catch {}
      await delay(100);
    }
    assert.ok(ready, log);
    const key = readFileSync('atoms-worker/.dev.vars','utf8').match(/^ATOMS_SHARED_SECRET=(.+)$/m)?.[1];
    assert.ok(key, 'CLI must provision the local signing key');
    const authorization = 'Bearer ' + Buffer.from(hkdfSync('sha256', Buffer.from(key,'base64'), '', 'atoms/bearer/v1', 32)).toString('base64');
    const response = await fetch(url + '/invoke/Counter/' + id + '/increment', {
      method: 'POST', headers: { 'Content-Type': 'application/json', authorization },
      body: JSON.stringify({args: [by]}),
    });
    const reply = await response.json();
    assert.equal(response.status, 200, JSON.stringify(reply));
    assert.equal(reply.result, expected);
    return expected;
  } finally {
    proc.kill('SIGTERM');
    await exited;
  }
}

const values = [];
values.push(await invokeVersion(previous, 7, 7));
values.push(await invokeVersion(next, 5, 17));
values.push(await invokeVersion(next, 0, 17));
values.push(await invokeVersion(previous, 1, 18));
console.log('Local Worker rollback: ' + values.join(' → '));
