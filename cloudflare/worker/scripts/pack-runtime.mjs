#!/usr/bin/env node

/**
 * Build the public @atomsphp/runtime-cloudflare package from an explicit list
 * of production Worker inputs. The staging directory begins empty, so a new
 * fixture, test, generated customer bundle, cache, or wasm artifact cannot
 * enter the tarball merely by appearing under cloudflare/worker.
 *
 * The JavaScript half of that list is *derived*, not hand-maintained: every
 * module reachable from an entrypoint below is packaged, so adding a module
 * cannot silently ship a package whose imports do not resolve. Everything a
 * module graph cannot see — PHP sources, the scaffold config, dotfiles — is
 * still enumerated by hand, and what is deliberately withheld is named in
 * UNPACKAGED_MODULES / UNPACKAGED_PREFIXES rather than merely left off a list.
 */

import { spawnSync } from 'node:child_process';
import {
	cpSync,
	existsSync,
	mkdtempSync,
	mkdirSync,
	readdirSync,
	readFileSync,
	rmSync,
	writeFileSync,
} from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { coreSourceEntries } from './lib/bundle-module.mjs';
import { PHP_RUNTIMES, PLAYGROUND_VERSION, phpRuntime } from './lib/php-runtimes.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const workerRoot = resolve(here, '..');
const cloudflareRoot = resolve(workerRoot, '..');
const repoRoot = resolve(cloudflareRoot, '..');

/** Roots of the shipped module graph; everything they reach is packaged. */
const PACKAGE_ENTRYPOINTS = [
	'src/index.js',
	'src/php-host.js', // Imported by generated PHP and mixed bundles.
	'scripts/bundle-from-cli.mjs',
	'scripts/prepare-runtime.mjs',
];

/** Imported by shipped code, deliberately not shipped. */
const UNPACKAGED_MODULES = new Set([
	// Written per project by scripts/bundle-from-cli.mjs out of the customer's
	// `atoms build` output. In the monorepo it is build-generated from the
	// conformance fixture and gitignored; it must never enter the tarball.
	'src/bundle.generated.js',
]);

/** Directory prefixes imported by shipped code, deliberately not shipped. */
const UNPACKAGED_PREFIXES = [
	// The GPL php-wasm binary and its glue: fetched from npm and staged by
	// scripts/prepare-runtime.mjs at install time, never redistributed here.
	'.php-wasm/',
];

/** Non-module inputs under `cloudflare/worker`, which no import graph can discover. */
const STATIC_FILES = [
	// Ships as the template's .gitignore. The repository's own .gitignore is
	// the monorepo's (it also ignores conformance-harness artifacts like
	// test/.dev-secret.json and wrangler logs) and stays here.
	'gitignore.scaffold',
	'php/runtime',
	'release/supported-core',
	'release/rust-abi',
	// Ships as the template's wrangler.jsonc. The repository's own
	// wrangler.jsonc is the conformance-harness config (debug endpoints on,
	// name atoms-conformance) and deliberately never enters the tarball.
	'wrangler.scaffold.jsonc',
];

/**
 * The ownership split of a scaffolded Worker directory, recorded in its
 * `atoms-runtime.json` stamp. Everything the template ships is runtime-owned
 * — rewritten by `atoms-runtime-cloudflare upgrade` — except the files named
 * here, which `init` writes once and `upgrade` leaves as they are. Keep this list
 * in step with the "What you own" table in runtime-package/README.md.
 */
export const USER_OWNED_FILES = ['wrangler.jsonc'];

/** The stamp's file name; the Atoms CLI reads `version` out of it (ATOMS-E108). */
export const RUNTIME_STAMP = 'atoms-runtime.json';

/**
 * npm strips `.gitignore` from a published package, so the template carries
 * it as `gitignore` and `init`/`upgrade` restore the dot. The stamp records
 * the scaffolded name.
 */
export const TEMPLATE_RENAMES = { gitignore: '.gitignore' };

// `from '…'`, `import '…'`, `import('…')` — and the `import('./x.js')` inside a
// JSDoc type, which is a real dependency of anyone type-checking the package.
const SPECIFIER = /(?:\bfrom\s*|\bimport\s*\(?\s*)['"]([^'"]+)['"]/g;

function toPosix(path) {
	return path.split(sep).join('/');
}

/**
 * Walk the static import graph from `entrypoints`, returning every reachable
 * module as a worker-root-relative POSIX path. Throws on an import that does
 * not resolve to a file, which is the failure this replaced.
 */
export function packagedModules(entrypoints = PACKAGE_ENTRYPOINTS) {
	const found = new Set();
	const queue = [...entrypoints];
	while (queue.length > 0) {
		const current = queue.shift();
		if (found.has(current)) continue;
		const absolute = join(workerRoot, current);
		if (!existsSync(absolute)) {
			throw new Error(`packaged module does not exist: ${current}`);
		}
		found.add(current);

		const source = readFileSync(absolute, 'utf8');
		for (const [, specifier] of source.matchAll(SPECIFIER)) {
			if (!specifier.startsWith('.')) continue; // a bare specifier is a dependency
			const target = toPosix(relative(workerRoot, resolve(dirname(absolute), specifier)));
			if (target.startsWith('..')) {
				throw new Error(`${current} imports outside cloudflare/worker: ${specifier}`);
			}
			if (UNPACKAGED_MODULES.has(target)) continue;
			if (UNPACKAGED_PREFIXES.some((prefix) => target.startsWith(prefix))) continue;
			queue.push(target);
		}
	}
	return [...found].sort();
}

const PRODUCTION_FILES = [...STATIC_FILES, ...packagedModules()].sort();

const ROOT_PACKAGE_FILES = [
	['LICENSE-MIT', 'LICENSE'],
	['THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_NOTICES.md'],
	['corresponding-source', 'corresponding-source'],
];

function readJson(path) {
	return JSON.parse(readFileSync(path, 'utf8'));
}

function copy(source, destination) {
	mkdirSync(dirname(destination), { recursive: true });
	cpSync(source, destination, { recursive: true, errorOnExist: true, force: false });
}

function runtimeManifest(release, developmentManifest) {
	return {
		name: 'atoms-cloudflare-worker',
		private: true,
		type: 'module',
		version: release.runtime.version,
		description: 'Deployable Atoms PHP runtime for Cloudflare Workers.',
		license: 'MIT',
		engines: { node: `>=${release.runtime.node}` },
		dependencies: developmentManifest.dependencies,
		devDependencies: developmentManifest.devDependencies,
		scripts: {
			prepare: 'node scripts/prepare-runtime.mjs --if-installed',
			'prepare-runtime': 'node scripts/prepare-runtime.mjs',
			'bundle:cli': 'node scripts/bundle-from-cli.mjs',
			dev: 'wrangler dev',
			deploy: 'wrangler deploy',
		},
	};
}

// Keep the Wrangler dependency graph at the versions in the same lockfile.
// Resolve nested npm dependencies from their importing package.
function rustLockfile(lock, manifest) {
	const packages = { '': { ...lock.packages[''], dependencies: {}, devDependencies: manifest.devDependencies } };
	const pending = Object.keys(manifest.devDependencies).map(name => `node_modules/${name}`);
	while (pending.length > 0) {
		const key = pending.pop();
		if (Object.hasOwn(packages, key)) continue;
		const pkg = lock.packages[key];
		if (!pkg) throw new Error(`Missing locked package ${key}`);
		packages[key] = pkg;
		for (const name of Object.keys({ ...pkg.dependencies, ...pkg.optionalDependencies, ...pkg.peerDependencies })) {
			let parent = key;
			while (true) {
				const dependency = [parent, 'node_modules', name].filter(Boolean).join('/');
				if (Object.hasOwn(lock.packages, dependency)) {
					pending.push(dependency);
					break;
				}
				if (!parent) {
					if (pkg.peerDependenciesMeta?.[name]?.optional || Object.hasOwn(pkg.optionalDependencies ?? {}, name)) break;
					throw new Error(`Missing locked dependency ${name} of ${key}`);
				}
				parent = parent.slice(0, Math.max(0, parent.lastIndexOf('node_modules/'))).replace(/\/$/, '');
			}
		}
	}
	return { ...lock, packages };
}

export function stageRuntimePackage(stageRoot) {
	const release = readJson(join(repoRoot, 'release', 'manifest.json'));
	const developmentManifest = readJson(join(workerRoot, 'package.json'));
	const lock = readJson(join(workerRoot, 'package-lock.json'));

	if (release.runtime.package !== '@atomsphp/runtime-cloudflare') {
		throw new Error(`unexpected runtime package in release manifest: ${release.runtime.package}`);
	}
	const seriesWithPins = Object.keys(PHP_RUNTIMES);
	if (JSON.stringify(release.runtime.guest_php_tested) !== JSON.stringify(seriesWithPins)) {
		throw new Error('release/manifest.json guest_php_tested must match the pinned Playground PHP runtimes');
	}
	for (const series of seriesWithPins) {
		const { packageName } = phpRuntime(series);
		if (developmentManifest.dependencies[packageName] !== PLAYGROUND_VERSION) {
			throw new Error(`the ${packageName} pin moved; re-audit its interpreter before packaging`);
		}
	}
	if (developmentManifest.devDependencies.wrangler !== release.runtime.wrangler) {
		throw new Error('Wrangler differs between cloudflare/worker and release/manifest.json');
	}

	rmSync(stageRoot, { recursive: true, force: true });
	mkdirSync(join(stageRoot, 'bin'), { recursive: true });
	mkdirSync(join(stageRoot, 'template'), { recursive: true });

	copy(
		join(workerRoot, 'runtime-package', 'atoms-runtime-cloudflare.mjs'),
		join(stageRoot, 'bin', 'atoms-runtime-cloudflare.mjs'),
	);

	const RENAMES = {
		'gitignore.scaffold': 'gitignore',
		'wrangler.scaffold.jsonc': 'wrangler.jsonc',
	};
	for (const file of PRODUCTION_FILES) {
		const destination = RENAMES[file] ?? file;
		copy(join(workerRoot, file), join(stageRoot, 'template', destination));
	}
	// Customer scaffolds have no sibling `packages/core/` directory, so stage
	// the guest `atoms/core` subset directly from `packages/core` at pack time
	// using the same filter `runtimeFiles()` applies inside the monorepo.
	const corePackageRoot = join(repoRoot, 'packages', 'core');
	for (const { rel, sourcePath } of coreSourceEntries(corePackageRoot)) {
		copy(sourcePath, join(stageRoot, 'template', 'php', 'atoms-core', ...rel.split('/')));
	}
	for (const [source, destination] of ROOT_PACKAGE_FILES) {
		copy(join(cloudflareRoot, source), join(stageRoot, destination));
	}
	// The template is the whole scaffold: the licence and notices ship inside
	// the directory a customer commits, not only at the package root.
	for (const file of ['LICENSE', 'THIRD_PARTY_NOTICES.md']) {
		copy(join(stageRoot, file), join(stageRoot, 'template', file));
	}
	const provenanceReadme = join(stageRoot, 'corresponding-source', 'README.md');
	writeFileSync(
		provenanceReadme,
		readFileSync(provenanceReadme, 'utf8').replaceAll('../worker/', '../template/'),
	);

	const templateManifest = runtimeManifest(release, developmentManifest);
	writeFileSync(join(stageRoot, 'template', 'package.json'), `${JSON.stringify(templateManifest, null, 2)}\n`);

	lock.name = templateManifest.name;
	lock.version = templateManifest.version;
	lock.packages[''] = {
		...lock.packages[''],
		name: templateManifest.name,
		version: templateManifest.version,
		license: templateManifest.license,
		engines: templateManifest.engines,
		dependencies: templateManifest.dependencies,
		devDependencies: templateManifest.devDependencies,
	};
	writeFileSync(join(stageRoot, 'template', 'package-lock.json'), `${JSON.stringify(lock, null, 2)}\n`);

	const packageManifest = {
		name: release.runtime.package,
		version: release.runtime.version,
		description: 'Scaffold the Atoms PHP runtime for Cloudflare Workers.',
		license: 'MIT',
		type: 'module',
		engines: { node: `>=${release.runtime.node}` },
		bin: { 'atoms-runtime-cloudflare': 'bin/atoms-runtime-cloudflare.mjs' },
		files: [
			'bin/',
			'template/',
			'rust-template/',
			'README.md',
			'LICENSE',
			'THIRD_PARTY_NOTICES.md',
			'corresponding-source/',
		],
		repository: {
			type: 'git',
			url: 'git+https://github.com/AtomsPHP/atoms.git',
			directory: 'cloudflare/worker',
		},
		bugs: { url: 'https://github.com/AtomsPHP/atoms/issues' },
		homepage: 'https://docs.atomsphp.dev/',
		publishConfig: { access: 'public', provenance: true },
	};
	writeFileSync(join(stageRoot, 'package.json'), `${JSON.stringify(packageManifest, null, 2)}\n`);

	const readme = readFileSync(join(workerRoot, 'runtime-package', 'README.md'), 'utf8')
		.replaceAll('@VERSION@', release.runtime.version);
	writeFileSync(join(stageRoot, 'README.md'), readme);
	writeFileSync(join(stageRoot, 'template', 'README.md'), readme);

	// Last, because it lists everything above: the stamp `init` copies into
	// the scaffold and `upgrade` reads back. Paths are recorded as they land
	// in a scaffolded directory (`.gitignore`, not `gitignore`), sorted, so
	// the stamp is a deterministic function of the template.
	const stamp = runtimeStamp(join(stageRoot, 'template'), release.runtime);
	writeFileSync(join(stageRoot, 'template', RUNTIME_STAMP), `${JSON.stringify(stamp, null, 2)}\n`);

	// Rust deployments use the same Worker host and Wrangler pin, with just
	// the modules reachable from the host entry and the Rust ABI marker.
	const rustRoot = join(stageRoot, 'rust-template');
	for (const file of [...packagedModules(['src/index.js']), 'gitignore', 'wrangler.jsonc', 'release/rust-abi', 'LICENSE', 'THIRD_PARTY_NOTICES.md']) {
		copy(join(stageRoot, 'template', file), join(rustRoot, file));
	}
	const rustManifest = { ...templateManifest, description: 'Cloudflare Worker for Rust Atoms.', dependencies: {},
		scripts: { dev: 'wrangler dev', deploy: 'wrangler deploy' } };
	writeFileSync(join(rustRoot, 'package.json'), JSON.stringify(rustManifest, null, 2) + '\n');
	writeFileSync(join(rustRoot, 'package-lock.json'), JSON.stringify(rustLockfile(lock, rustManifest), null, 2) + '\n');
	writeFileSync(join(rustRoot, 'README.md'), 'Run `npm ci` here to install Wrangler. Use `atoms dev` and `atoms deploy` from your Rust project.\n');
	const rustStamp = { ...runtimeStamp(rustRoot, release.runtime), profile: 'rust' };
	writeFileSync(join(rustRoot, RUNTIME_STAMP), JSON.stringify(rustStamp, null, 2) + '\n');

	return { packageManifest, templateManifest, stamp };
}

/**
 * @param {string} templateRoot
 * @param {{package: string, version: string}} runtime
 */
export function runtimeStamp(templateRoot, runtime) {
	const runtimeOwned = filesUnder(templateRoot)
		.map((file) => TEMPLATE_RENAMES[file] ?? file)
		.filter((file) => !USER_OWNED_FILES.includes(file))
		.sort();
	return {
		$comment:
			'Written by `atoms-runtime-cloudflare init` and `upgrade`; do not edit. The Atoms CLI reads '
			+ '`version` to refuse deploying a Worker directory that does not match its own release '
			+ '(ATOMS-E108). `upgrade` rewrites every file its release ships except the `user_owned` ones, '
			+ 'and reads `runtime_owned` to remove files the previous release shipped and this one does not.',
		package: runtime.package,
		version: runtime.version,
		runtime_owned: runtimeOwned,
		user_owned: [...USER_OWNED_FILES].sort(),
	};
}

/** Every file under `root`, as sorted root-relative POSIX paths. */
function filesUnder(root, prefix = '') {
	const result = [];
	for (const entry of readdirSync(join(root, prefix), { withFileTypes: true })) {
		const relative = prefix === '' ? entry.name : `${prefix}/${entry.name}`;
		if (entry.isDirectory()) result.push(...filesUnder(root, relative));
		else if (entry.isFile()) result.push(relative);
		else throw new Error(`runtime template contains unsupported entry ${relative}`);
	}
	return result.sort();
}

function option(name, fallback) {
	const index = process.argv.indexOf(name);
	return index === -1 ? fallback : process.argv[index + 1];
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	const packDestination = resolve(option('--pack-destination', join(workerRoot, 'dist')));
	const temporaryRoot = mkdtempSync(join(tmpdir(), 'atoms-runtime-package-'));
	const stageRoot = join(temporaryRoot, 'package');
	try {
		stageRuntimePackage(stageRoot);
		mkdirSync(packDestination, { recursive: true });
		const packed = spawnSync('npm', ['pack', stageRoot, '--pack-destination', packDestination], {
			encoding: 'utf8',
			stdio: ['ignore', 'pipe', 'inherit'],
		});
		if (packed.status !== 0) process.exit(packed.status ?? 1);
		const filename = packed.stdout.trim().split(/\r?\n/).at(-1);
		console.log(join(packDestination, filename));
		console.log(`publish with: npm publish ${join(packDestination, filename)} --access public --provenance`);
	} finally {
		rmSync(temporaryRoot, { recursive: true, force: true });
	}
}
