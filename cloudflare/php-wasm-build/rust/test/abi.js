import init from './php.mjs';
import wasm from './php.wasm';
import script from './guest.php';
import bridgeSource from './message.php';
import loaderProbe from './loader-probe.php';
import {bootPHP} from './loader.js';

export class Probe {
  constructor(ctx) {
    this.storage = ctx.storage;
  }

  async fetch(request) {
    if (new URL(request.url).pathname === '/loader') {
      const php = await bootPHP(init, wasm, bridgeSource, {
        onSync: message => message === 'partial' ? 'x'.repeat(64000) : 'sync',
        onPark: (_message, wake) => queueMicrotask(() => wake('park')),
      });
      return Response.json(await php.run({code: loaderProbe}));
    }
    this.storage.sql.exec('SELECT 1').one();
    const output = [];
    const errors = [];
    let hostCalls = 0;
    const php = await init({
      instantiateWasm(imports, ready) {
        const instance = new WebAssembly.Instance(wasm, imports);
        ready(instance, wasm);
        return instance.exports;
      },
      atomsRoundtripI64(value) {
        if (value !== 9223372036854775807n) throw Error('Expected INT64_MAX at the Wasm import');
        hostCalls++;
        return value;
      },
      print: line => output.push(line),
      printErr: line => errors.push(line),
    });
    php.FS.writeFile('/guest.php', script);
    php.atomsBridge = php._atoms_prepare();
    if (php._php_embed_init(0, 0) !== 0) throw Error('php_embed_init failed');
    const path = new TextEncoder().encode('/guest.php\0');
    const ptr = php._malloc(path.length);
    if (!ptr) throw Error('Could not allocate script path');
    php.HEAPU8.set(path, ptr);
    const file = php._atoms_script_handle();
    php._zend_stream_init_filename(file, ptr);
    php._free(ptr);
    const ok = php._php_execute_script(file);
    php._zend_destroy_file_handle(file);
    php._php_embed_shutdown();
    console.log([...output, ...errors].join('\n'));
    return Response.json({ok, output, errors, hostCalls});
  }
}

export default {
  async test(_controller, env) {
    const stub = env.PROBE.get(env.PROBE.idFromName('abi'));
    const {exitCode} = await (await stub.fetch('http://probe/loader')).json();
    if (exitCode !== 0) throw Error('PHP could not resume after a partial reply');
    const res = await stub.fetch('http://probe/abi');
    const {ok, output, errors, hostCalls} = await res.json();
    if (!ok || errors.length || hostCalls !== 1 || output.at(-1) !== '8.3.32 wasm 9223372036854775807') {
      throw Error('PHP ABI probe failed');
    }
  },
};
