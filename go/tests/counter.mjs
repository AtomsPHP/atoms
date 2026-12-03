import assert from 'node:assert/strict';
import { hkdfSync, randomUUID } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';

const pageBytes = 64 * 1024;
const type = 'GoCounter';

function residency(frame) {
  return {
    doID: frame.do_id,
    constructions: frame.constructions,
    activations: frame.activations_this_residency,
    turns: frame.turns_this_residency,
    booted: frame.rust_booted,
    pages: frame.guest_memory_bytes === null ? null : frame.guest_memory_bytes / pageBytes,
    sqlCalls: frame.sql_calls_this_residency,
    transactionOpen: frame.transaction_open,
    schemaVersion: frame.user_version,
  };
}

function assertWarm(before, after) {
  assert.equal(after.doID, before.doID);
  assert.equal(after.constructions, before.constructions);
  assert.equal(after.activations, before.activations);
  assert.equal(after.booted, true);
  assert.equal(after.transactionOpen, false);
}

async function responseJSON(url, init) {
  const response = await fetch(url, { ...init, redirect: 'error', signal: AbortSignal.timeout(15000) });
  const text = await response.text();
  try {
    return { status: response.status, body: JSON.parse(text) };
  } catch (cause) {
    throw new Error(`HTTP ${response.status} at ${url}: ${text.slice(0, 300)}`, { cause });
  }
}

export async function verify({ workerURL, appURL, bearer }) {
  const namespace = randomUUID();
  const key = id => namespace + '-' + id;
  const headers = { authorization: 'Bearer ' + bearer, 'content-type': 'application/json' };
  const invoke = (id, method, args = [], auth = headers) => responseJSON(
    new URL(`/invoke/${type}/${key(id)}/${method}`, workerURL),
    { headers: auth, method: 'POST', body: JSON.stringify({ args }) },
  );
  async function call(id, method, args) {
    const { status, body } = await invoke(id, method, args);
    assert.equal(status, 200, `${id}/${method}: ${JSON.stringify(body.error)}`);
    assert.ok(Object.hasOwn(body, 'result'), `${id}/${method} returned no result`);
    return body.result;
  }
  async function info(id) {
    const { status, body } = await responseJSON(new URL(`/debug/${type}/${key(id)}/info`, workerURL), { headers });
    assert.equal(status, 200, JSON.stringify(body.error));
    return residency(body.info);
  }
  async function route(path, expectedValue) {
    const capture = await responseJSON(new URL(path.replace('/counters/', '/counters/' + namespace + '-'), appURL), { method: 'POST' });
    assert.equal(capture.status, 200, JSON.stringify(capture.body));
    assert.deepEqual(capture.body, { value: expectedValue });
    return { path, method: 'POST', ...capture };
  }
  async function rejected(id, method, code, status = 500, retryable = false) {
    const frame = await invoke(id, method);
    assert.equal(frame.status, status, JSON.stringify(frame));
    assert.equal(frame.body.error.code, code, JSON.stringify(frame));
    assert.equal(frame.body.error.retryable, retryable, JSON.stringify(frame));
    return frame;
  }

  const report = { atom: type };
  let phase = 'Laravel commit and rollback';
  try {
    const throughApp = report.laravel = {};
    const invalid = await fetch(new URL('/counters/' + key('demo') + '/invalid', appURL), {
      method: 'POST', signal: AbortSignal.timeout(15000),
    });
    assert.equal(invalid.status, 400);
    await invalid.arrayBuffer();
    throughApp.invalidInputStatus = invalid.status;
    throughApp.first = await route('/counters/demo/2', 2);
    throughApp.beforeRollback = await info('demo');
    assert.equal(throughApp.beforeRollback.booted, true);
    assert.equal(throughApp.beforeRollback.schemaVersion, 1);
    assert.equal(throughApp.beforeRollback.activations, 1);
    throughApp.rollback = await rejected('demo', 'rollback', 'atom_exception');
    throughApp.valueAfterRollback = await call('demo', 'getValue');
    assert.equal(throughApp.valueAfterRollback, 2);
    throughApp.afterRollback = await info('demo');
    assertWarm(throughApp.beforeRollback, throughApp.afterRollback);
    throughApp.second = await route('/counters/demo/2', 4);
    console.error('Laravel GoCounter committed 2, retained 2 through rollback, then committed 4.');

    phase = 'concurrent SQLite transactions and isolated IDs';
    const tx = report.transactions = {};
    tx.start = await call('primary', 'getValue');
    assert.equal(tx.start, 0);
    tx.initial = await info('primary');
    assert.equal(tx.initial.activations, 1);
    const received = await Promise.all(Array.from({length:24}, () => call('primary', 'increment', [2])));
    tx.sortedResults = received.sort((a,b) => a-b);
    assert.deepEqual(tx.sortedResults, Array.from({length:24}, (_,i) => (i+1)*2));
    assert.equal(await call('second', 'getValue'), 0);
    tx.secondID = await call('second', 'increment', [3]);
    assert.equal(tx.secondID, 3);
    assert.equal(await call('primary', 'getValue'), 48);
    tx.rollback = await rejected('primary', 'rollback', 'atom_exception');
    assert.equal(await call('primary', 'getValue'), 48);
    tx.nested = await rejected('primary', 'nested', 'tx_state');
    assert.equal(await call('primary', 'getValue'), 48);
    tx.failAfterWrite = await rejected('primary', 'failAfterWrite', 'atom_exception');
    tx.afterFailedWrite = await call('primary', 'getValue');
    assert.equal(tx.afterFailedWrite, 49);
    tx.beforeTrap = await info('primary');
    assertWarm(tx.initial, tx.beforeTrap);

    phase = 'trap rollback and guest reactivation';
    tx.trap = await rejected('primary', 'trap', 'internal', 500, true);
    tx.poisoned = await info('primary');
    assert.equal(tx.poisoned.booted, false);
    assert.equal(tx.poisoned.transactionOpen, false);
    tx.recoveredValue = await call('primary', 'getValue');
    assert.equal(tx.recoveredValue, 49);
    tx.nextTransaction = await call('primary', 'increment', [0]);
    assert.equal(tx.nextTransaction, 49);
    tx.recovered = await info('primary');
    assert.equal(tx.recovered.constructions, tx.beforeTrap.constructions);
    assert.equal(tx.recovered.activations, tx.beforeTrap.activations + 1);
    assert.equal(tx.recovered.booted, true);

    phase = 'SQLite integer fidelity and bearer authentication';
    const integers = report.integers = {};
    integers.storageClass = await call('primary', 'storageClass');
    assert.equal(integers.storageClass, 'integer');
    integers.wideText = await call('primary', 'wideText');
    assert.equal(integers.wideText, '9223372036854775807');
    integers.wideRead = await rejected('primary', 'wideRead', 'int64_precision');
    integers.seed = await route('/counters/exact/-2', -2);
    integers.wideDelta = await route('/counters/exact/9007199254740993', 9007199254740991);
    report.invalidBearer = await invoke('demo', 'getValue', [], {
      'content-type':'application/json', authorization:'Bearer invalid',
    });
    assert.equal(report.invalidBearer.status, 401);
    assert.equal(report.invalidBearer.body.error.code, 'unauthenticated');
    assert.equal(report.invalidBearer.body.error.retryable, false);

    phase = 'warm SQLite buffers';
    assert.equal(await call('memory', 'getValue'), 0);
    const sizes = [4096, 8192, 16384];
    const memory = report.warmMemory = {
      initial: await info('memory'), pageBytes, turnsPerBatch: 200, cyclesPerBatch: 50,
      sqlEchoBytesPerCycle: sizes, batches: [],
    };
    assert.equal(memory.initial.activations, 1);
    let expectedValue = 0;
    for (let batch = 0; batch < 5; batch++) {
      for (let cycle = 0; cycle < 50; cycle++) {
        phase = `warm memory batch ${batch+1}, cycle ${cycle+1}`;
        expectedValue += 2;
        assert.equal(await call('memory', 'increment', [2]), expectedValue);
        for (const size of sizes) {
          // A distinct pattern per turn catches stale results and overwritten SQL reply buffers.
          const pattern = `batch${batch}/cycle${cycle}/len${size}|aB09"\\~.`;
          const data = pattern.repeat(Math.ceil(size / pattern.length)).slice(0, size);
          const echo = await call('memory', 'echoSQL', [data]);
          assert.ok(echo === data, `SQL round trip corrupted ${size} bytes at ${phase}`);
        }
      }
      const current = await info('memory');
      const previous = memory.batches.at(-1) ?? memory.initial;
      memory.batches.push(current);
      console.error(`GoCounter warm batch ${batch+1}: ${current.pages} Wasm pages, ${current.sqlCalls-previous.sqlCalls} SQL calls.`);
      assertWarm(memory.initial, current);
      assert.equal(current.turns - previous.turns, memory.turnsPerBatch);
      assert.equal(current.sqlCalls - previous.sqlCalls, 250);
      assert.ok(Number.isSafeInteger(current.pages) && current.pages > 0);
    }
    memory.batchPages = memory.batches.map(batch => batch.pages);
    memory.peakBytes = Math.max(...memory.batchPages) * pageBytes;
    memory.plateau = new Set(memory.batchPages.slice(-3)).size === 1;

    phase = 'idle eviction and persisted SQLite state';
    const eviction = report.eviction = {};
    assert.equal(await call('primary', 'getValue'), 49);
    eviction.before = await info('primary');
    assert.equal(eviction.before.booted, true);
    const idle = Number(process.env.ATOMS_EVICTION_WAIT_MS ?? 12500);
    assert.ok(Number.isSafeInteger(idle) && idle >= 12500, 'ATOMS_EVICTION_WAIT_MS must be at least 12500');
    eviction.requestedIdleMs = idle;
    const started = performance.now();
    await delay(idle);
    eviction.observedIdleMs = Math.round(performance.now()-started);
    eviction.cold = await info('primary');
    assert.equal(eviction.cold.doID, eviction.before.doID);
    assert.ok(eviction.cold.constructions > eviction.before.constructions);
    assert.equal(eviction.cold.booted, false);
    assert.equal(eviction.cold.activations, 0);
    eviction.value = await call('primary', 'getValue');
    assert.equal(eviction.value, 49);
    eviction.reactivated = await info('primary');
    assert.equal(eviction.reactivated.activations, 1);
    assert.equal(eviction.reactivated.booted, true);
    assert.equal(eviction.reactivated.constructions, eviction.cold.constructions);
    phase = 'warm memory limits';
    assert.ok(memory.plateau, `Warm memory grew in the last three batches: ${memory.batchPages}`);
    assert.ok(memory.peakBytes < 16 * 1024 * 1024, 'Warm Wasm memory reached 16 MiB');
    return report;
  } catch (error) {
    console.error('Verification failed during', phase, JSON.stringify(report, null, 2));
    throw error;
  }
}

const workerURL = new URL(process.env.ATOMS_ENDPOINT ?? process.env.ATOMS_BASE_URL);
const appURL = new URL(process.env.APP_URL);
for (const url of [appURL, workerURL]) {
  assert.ok(['localhost', '127.0.0.1', '[::1]'].includes(url.hostname), 'The counter suite requires loopback URLs');
}
const secret = Buffer.from(process.env.ATOMS_SHARED_SECRET, 'base64');
assert.equal(secret.length, 32);
const bearer = Buffer.from(hkdfSync('sha256', secret, '', 'atoms/bearer/v1', 32)).toString('base64');
console.log(JSON.stringify(await verify({workerURL, appURL, bearer}), null, 2));
