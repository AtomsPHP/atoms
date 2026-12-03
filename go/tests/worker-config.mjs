// Run with the npm-installed Worker scaffold produced by cli.sh.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const worker = resolve(process.argv[2]);
const dir = mkdtempSync(join(tmpdir(), 'atoms-go-wrangler-'));
const helper = readFileSync(new URL('../cmd/atoms-go/worker-config.cjs', import.meta.url), 'utf8');
function config(vars = {}) {
  writeFileSync(join(dir, 'wrangler.jsonc'), '// A committed Wrangler config\n' + JSON.stringify({
    name: 'base', vars, route: 'old.test/*', env: {staging: {}},
  }));
}
function run(mode, input, expected = 0) {
  const result = spawnSync(process.execPath, ['-e', helper, mode], {cwd: dir, input: JSON.stringify(input), encoding: 'utf8'});
  assert.equal(result.status, expected, result.stderr);
  return result.stdout;
}
try {
  for (const file of ['package.json', 'package-lock.json']) copyFileSync(join(worker, file), join(dir, file));
  for (const path of ['node_modules', 'src']) symlinkSync(join(worker, path), join(dir, path), 'dir');
  config({ATOMS_CALLBACK_URL: 'https://old.test', ATOMS_DEBUG_ENDPOINTS: '1', KEEP: 'yes'});
  const settings = {worker_name: 'game-staging', custom_domains: ['game.test'], callback_url: 'https://app.test/atoms/callback'};
  const generated = JSON.parse(run('config', settings));
  assert.equal(generated.name, 'game-staging');
  assert.equal(generated.env, undefined);
  assert.equal(generated.route, undefined);
  assert.deepEqual(generated.routes, [{pattern: 'game.test', custom_domain: true}]);
  assert.deepEqual(generated.vars, {ATOMS_CALLBACK_URL: settings.callback_url, KEEP: 'yes'});
  assert.deepEqual(JSON.parse(run('config', {worker_name: 'local', debug_endpoints: true})).vars, {ATOMS_DEBUG_ENDPOINTS:'1', KEEP:'yes'});
  run('config', {...settings, callback_url:'http://example.test/cb'}, 70);
  run('config', {...settings, callback_url:'http://127.0.0.1:8000/cb'});
  config({ATOMS_CONFIG_ENV_PREFIX:'ROOM_', ATOMS_CONFIG_ENV_DENY_KEYS:'ROOM_REVOKED'});
  for (const name of ['ATOMS_CONFIG_ENV_PREFIX','ATOMS_CONFIG_ENV_KEYS','ATOMS_CONFIG_ENV_DENY_KEYS','ROOM_REVOKED','ATOMS_CONFIG_ATOMS_SHARED_SECRET','ROOM_ATOMS_SHARED_SECRET_PREVIOUS']) {
    run('secret', name, 77);
  }
  run('secret', 'ROOM_PAYMENTS_API_KEY');
  for (const key of ['ATOMS_SHARED_SECRET','ATOMS_CONFIG_ATOMS_SHARED_SECRET_PREVIOUS','ROOM_ATOMS_SHARED_SECRET','CLOUDFLARE_API_TOKEN']) {
    config({ATOMS_CONFIG_ENV_PREFIX:'ROOM_', [key]:'fixture'});
    run('config', settings, 1);
  }
} finally {
  rmSync(dir, {recursive: true, force: true});
}
