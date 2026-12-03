// Run in the installed Worker directory. Use its Wrangler to parse its JSONC.
const fs = require('node:fs');
const { pathToFileURL } = require('node:url');
const path = require('node:path');

async function main() {
  const read = (name) => JSON.parse(fs.readFileSync(name, 'utf8'));
  const settings = read(0);
  const lock = read('package-lock.json');
  const pin = lock.packages['node_modules/wrangler'].version;
  if (pin !== read('node_modules/wrangler/package.json').version ||
      pin !== read('package.json').devDependencies.wrangler) {
    throw new Error('Install the pinned Wrangler with npm ci in the Worker directory');
  }
  const config = ['wrangler.jsonc', 'wrangler.json'].find(name => fs.existsSync(name));
  if (!config) throw new Error('Missing wrangler.jsonc or wrangler.json');
  const { experimental_readRawConfig } = require('wrangler');
  const { rawConfig } = experimental_readRawConfig({config});
  rawConfig.name = settings.worker_name;
  delete rawConfig.env;
  delete rawConfig.route;
  delete rawConfig.routes;
  if (settings.custom_domains?.length) {
    rawConfig.routes = settings.custom_domains.map(pattern => ({pattern, custom_domain: true}));
  }
  const vars = rawConfig.vars ??= {};
  if (settings.debug_endpoints) vars.ATOMS_DEBUG_ENDPOINTS = '1';
  if (settings.callback_url) {
    const {validateCallbackUrl} = await import(pathToFileURL(path.resolve('src/config.js')));
    const reason = validateCallbackUrl(settings.callback_url);
    if (reason) throw new Error(reason);
    vars.ATOMS_CALLBACK_URL = settings.callback_url;
  }
  for (const name of ['CLOUDFLARE_API_TOKEN', 'CLOUDFLARE_API_KEY', 'ATOMS_SHARED_SECRET', 'ATOMS_SHARED_SECRET_PREVIOUS']) {
    if (name in vars) throw new Error(`Remove secret ${name} from Wrangler vars`);
  }
  process.stdout.write(JSON.stringify(rawConfig));
}

main().catch(err => { console.error(err.message); process.exitCode = 1; });
