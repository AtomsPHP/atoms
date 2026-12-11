// Run in the installed Worker directory. Use its Wrangler to parse its JSONC.
const fs = require('node:fs');
const { pathToFileURL } = require('node:url');
const path = require('node:path');

async function main() {
  const read = (name) => JSON.parse(fs.readFileSync(name, 'utf8'));
  const settings = read(0);
  const lock = read('package-lock.json');
  const pin = lock.packages['node_modules/wrangler'].version;
  if (typeof pin !== 'string' || !pin || pin !== read('node_modules/wrangler/package.json').version ||
      pin !== read('package.json').devDependencies.wrangler) {
    throw new Error('Install the pinned Wrangler with npm ci in the Worker directory');
  }
  const mode = process.argv[1];
  if (mode === 'pin') return;
  const config = ['wrangler.jsonc', 'wrangler.json'].find(name => fs.existsSync(name));
  if (!config) throw new Error('Missing wrangler.jsonc or wrangler.json');
  const { experimental_readRawConfig } = require('wrangler');
  const { rawConfig } = experimental_readRawConfig({config});
  const vars = rawConfig.vars ??= {};
  const credentials = [
    'ATOMS_SHARED_SECRET', 'ATOMS_SHARED_SECRET_PREVIOUS',
    'CLOUDFLARE_API_TOKEN', 'CLOUDFLARE_API_KEY', 'CF_API_TOKEN', 'CF_API_KEY',
  ];
  const prefix = vars.ATOMS_CONFIG_ENV_PREFIX || 'ATOMS_CONFIG_';
  const protectedNames = new Set(credentials.flatMap(key => [key, 'ATOMS_CONFIG_' + key, prefix + key]));
  if (mode === 'secret') {
    const controls = ['ATOMS_CONFIG_ENV_PREFIX', 'ATOMS_CONFIG_ENV_KEYS', 'ATOMS_CONFIG_ENV_DENY_KEYS'];
    const denied = String(vars.ATOMS_CONFIG_ENV_DENY_KEYS ?? '').split(',').map(key => key.trim());
    if (protectedNames.has(settings) || controls.includes(settings) || denied.includes(settings)) {
      process.exitCode = 77;
    }
    return;
  }
  for (const name of protectedNames) {
    if (Object.hasOwn(vars, name)) throw new Error(`Remove secret ${name} from Wrangler vars`);
  }
  rawConfig.name = settings.worker_name;
  delete rawConfig.env;
  if (mode === 'deploy' && (rawConfig.route != null || rawConfig.routes != null)) {
    console.error(`Ignoring top-level routing in ${path.resolve(config)}. Set custom_domains on the target environment in atoms.json.`);
  }
  delete rawConfig.route;
  delete rawConfig.routes;
  if (settings.custom_domains?.length) {
    rawConfig.routes = settings.custom_domains.map(pattern => ({pattern, custom_domain: true}));
  }
  delete vars.ATOMS_CALLBACK_URL;
  delete vars.ATOMS_DEBUG_ENDPOINTS;
  if (settings.debug_endpoints) vars.ATOMS_DEBUG_ENDPOINTS = '1';
  if (settings.callback_url) {
    const {validateCallbackUrl} = await import(pathToFileURL(path.resolve('src/config.js')));
    const reason = validateCallbackUrl(settings.callback_url);
    if (reason) {
      process.exitCode = 70;
      return;
    }
    vars.ATOMS_CALLBACK_URL = settings.callback_url;
  }
  process.stdout.write(JSON.stringify(rawConfig));
}

main().catch(err => { console.error(err.message); process.exitCode = 1; });
