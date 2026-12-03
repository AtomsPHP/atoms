// Run with the npm-installed Worker scaffold produced by cli.sh.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const worker = resolve(process.argv[2]);
const dir = mkdtempSync(join(tmpdir(), 'atoms-go-wrangler-'));
const helper = readFileSync(new URL('../cmd/atoms-go/worker-config.cjs', import.meta.url), 'utf8');
function config(vars = {}, routing = {}) {
  writeFileSync(join(dir, 'wrangler.jsonc'), '// A committed Wrangler config\n' + JSON.stringify({
    name: 'base', vars, env: {staging: {}}, ...routing,
  }));
}
function run(mode, input, expected = 0) {
  const result = spawnSync(process.execPath, ['-e', helper, mode], {cwd: dir, input: JSON.stringify(input), encoding: 'utf8'});
  assert.equal(result.status, expected, result.stderr);
  return result;
}
try {
  for (const file of ['package.json', 'package-lock.json']) copyFileSync(join(worker, file), join(dir, file));
  for (const path of ['node_modules', 'src']) symlinkSync(join(worker, path), join(dir, path), 'dir');
  const vars = {ATOMS_CALLBACK_URL: 'https://old.test', ATOMS_DEBUG_ENDPOINTS: '1', KEEP: 'yes'};
  const settings = {worker_name: 'game-staging', custom_domains: ['game.test'], callback_url: 'https://app.test/atoms/callback'};
  for (const routing of [{route: 'old.test/*'}, {routes: ['old.test/*']}, {}]) {
    config(vars, routing);
    const {stdout, stderr} = run('deploy', settings);
    if (Object.keys(routing).length > 0) {
      assert.ok(stderr.includes(join(dir, 'wrangler.jsonc')), stderr);
      assert.match(stderr, /custom_domains/);
    } else {
      assert.doesNotMatch(stderr, /Ignoring top-level routing/);
    }
    const generated = JSON.parse(stdout);
    assert.equal(generated.name, 'game-staging');
    assert.equal(generated.env, undefined);
    assert.equal(generated.route, undefined);
    assert.deepEqual(generated.routes, [{pattern: 'game.test', custom_domain: true}]);
    assert.deepEqual(generated.vars, {ATOMS_CALLBACK_URL: settings.callback_url, KEEP: 'yes'});
  }
  config(vars, {routes: ['old.test/*']});
  const dev = run('dev', {worker_name: 'local', debug_endpoints: true});
  assert.doesNotMatch(dev.stderr, /Ignoring top-level routing/);
  assert.deepEqual(JSON.parse(dev.stdout).vars, {ATOMS_DEBUG_ENDPOINTS:'1', KEEP:'yes'});
  run('deploy', {...settings, callback_url:'http://example.test/cb'}, 70);
  run('deploy', {...settings, callback_url:'http://127.0.0.1:8000/cb'});
  config({ATOMS_CONFIG_ENV_PREFIX:'ROOM_', ATOMS_CONFIG_ENV_DENY_KEYS:'ROOM_REVOKED'});
  for (const name of ['ATOMS_CONFIG_ENV_PREFIX','ATOMS_CONFIG_ENV_KEYS','ATOMS_CONFIG_ENV_DENY_KEYS','ROOM_REVOKED','ATOMS_CONFIG_ATOMS_SHARED_SECRET','ROOM_ATOMS_SHARED_SECRET_PREVIOUS']) {
    run('secret', name, 77);
  }
  run('secret', 'ROOM_PAYMENTS_API_KEY');
  for (const key of ['ATOMS_SHARED_SECRET','ATOMS_CONFIG_ATOMS_SHARED_SECRET_PREVIOUS','ROOM_ATOMS_SHARED_SECRET','CLOUDFLARE_API_TOKEN']) {
    config({ATOMS_CONFIG_ENV_PREFIX:'ROOM_', [key]:'fixture'});
    run('deploy', settings, 1);
  }
} finally {
  rmSync(dir, {recursive: true, force: true});
}
