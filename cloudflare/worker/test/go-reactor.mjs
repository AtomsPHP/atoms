// Run against a staged sdk/testdata/reactor guest; the HTTP transport is mapped
// to loopback by http-worker.js. All other requests use the production runtime.
import assert from 'node:assert/strict';
import { createHmac, hkdfSync, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { resolve } from 'node:path';
import { unstable_dev } from 'wrangler';

const directory = resolve(process.argv[2]);
const secret = randomBytes(32);
const signKey = Buffer.from(hkdfSync('sha256', secret, '', 'atoms/callback/v1', 32));
const calls = [];
const server = createServer(async (req, res) => {
  if (req.url === '/http') {
    calls.push('http');
    return res.end('hello');
  }
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const body = Buffer.concat(chunks);
  const signature = createHmac('sha256', signKey)
    .update(`v1\n${req.headers['x-atoms-timestamp']}\n${req.headers['x-atoms-nonce']}\n`)
    .update(body).digest('base64');
  assert.equal(req.headers['x-atoms-signature'], signature);
  const message = JSON.parse(body);
  calls.push(message.method ?? message.job);
  if (message.method === 'add') return res.end(JSON.stringify({result: message.args[0] + 2}));
  if (message.method === 'unavailable') { res.writeHead(503); return res.end('unavailable'); }
  assert.deepEqual(message, {job: 'Observe', args: {value: 14}});
  res.end('{}');
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const recorderPort = String(server.address().port);
let worker;
try {
  worker = await unstable_dev(resolve(directory, 'test/http-worker.js'), {
    config: resolve(directory, 'wrangler.jsonc'), local: true, ip: '127.0.0.1', port: 0, inspectorPort: 0,
    persist: false, logLevel: 'error',
    vars: { RECORDER_PORT: recorderPort, ATOMS_SHARED_SECRET: secret.toString('base64'),
      ATOMS_BEARER_AUTH: 'disabled', ATOMS_CALLBACK_URL: `http://127.0.0.1:${recorderPort}/callback` },
    experimental: {watch:false, disableExperimentalWarning:true, disableDevRegistry:true}
  });
  const invoke = async (method, args = []) => {
    const res = await worker.fetch('/invoke/ResumeProbe/one/' + method, {
      method:'POST', headers:{'content-type':'application/json'}, body: JSON.stringify({args})
    });
    return res.json();
  };
  assert.deepEqual(await invoke('run', [7]), {result:21,atom:{type:'ResumeProbe',id:'one'}});
  assert.deepEqual(calls, ['add', 'http', 'Observe']);
  const failure = await invoke('failure');
  assert.equal(failure.error.code, 'atom_exception');
  assert.match(failure.error.message, /ATOMS-E083.*503/);
  assert.equal((await invoke('txAwait')).error.code, 'tx_state');
  assert.deepEqual(await invoke('run', [7]), {result:21,atom:{type:'ResumeProbe',id:'one'}});
  assert.deepEqual(calls, ['add', 'http', 'Observe', 'unavailable', 'add', 'http', 'Observe']);
  assert.equal((await invoke('concurrent')).result, 513);
  assert.equal((await invoke('saveContext')).result,null);
  assert.equal((await invoke('usePrevious')).error.code,'tx_state');
  assert.deepEqual(calls.slice(7), ['add', 'add']);
  console.log('TinyGo reactor resumed app and HTTP calls, committed SQLite and delivered the signed job in order.');
} finally {
  await worker?.stop();
  await new Promise(resolve => server.close(resolve));
}
