import factory from './php.mjs';
import wasm from './php.wasm';
import code from './guest.php';
import guestFiles from './guest-files.json';
import { bootPHP } from './php-host.js';
import { Bridge } from './bridge.js';
import { loadConfig } from './config.js';

export class Probe {
    constructor(ctx) {
        this.config = loadConfig({});
        this.bridge = new Bridge({ctx, env: {}, config: this.config, inTransactionRef: () => false});
    }

    diagnostic(stream, line) {
        this.counts[stream + 'Lines']++;
        if (line.includes('benchmark warning')) this.counts[stream + 'Warnings']++;
        if (stream === 'stdout') console.log(line);
        else console.error(line);
    }

    async boot() {
        const php = await bootPHP({factory, wasm}, {
            onSync: message => this.bridge.handleSync(message),
            onPark: (message, resume) => { this.park = {result: JSON.parse(message), resume}; },
            print: line => this.diagnostic('stdout', line),
            printErr: line => this.diagnostic('stderr', line),
            stderrMaxChars: this.config.phpStderrMaxChars,
        });
        php.mkdir('/fixture');
        for (const [name, contents] of Object.entries(guestFiles)) php.writeFile('/fixture/' + name, contents);
        this.run = php.run({code});
        if (!this.park) throw Error('Guest failed to park: ' + JSON.stringify(await this.run));
    }

    async fetch(request) {
        const mode = new URL(request.url).pathname.slice(1);
        this.counts = {stdoutLines: 0, stderrLines: 0, stdoutWarnings: 0, stderrWarnings: 0};
        if (mode === 'boot') {
            if (this.park) throw Error('Guest already active');
            await this.boot();
        } else {
            const {resume} = this.park;
            this.park = null;
            resume(mode);
            if (!this.park) {
                const {exitCode, errors} = await this.run;
                this.run = null;
                if (mode !== 'fatal' || exitCode !== 255) throw Error('Unexpected exit: ' + errors);
                const fatal = {
                    exitCode, diagnosticChars: errors.length,
                    includesMessage: errors.includes('Uncaught RuntimeException: benchmark uncaught exception'),
                    includesStack: errors.includes('Stack trace:'),
                };
                return Response.json({fatal, ...this.counts});
            }
        }
        return Response.json({result: this.park.result, ...this.counts});
    }
}

export default {
    fetch(request, env) {
        return env.PROBE.get(env.PROBE.idFromName('runtime-benchmark')).fetch(request);
    },
};
