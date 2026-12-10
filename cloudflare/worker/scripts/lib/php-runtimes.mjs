// This release-owned file is also shipped in the public Worker scaffold.
import { readFileSync } from 'node:fs';
import pins from '../../release/interpreters.json' with { type: 'json' };

export const PHP_RUNTIMES = pins;

export function phpRuntime(series) {
	if (typeof series !== 'string' || !Object.hasOwn(pins, series)) {
		throw new Error(`Unsupported Worker PHP version ${JSON.stringify(series)}. Choose ${Object.keys(pins).join(', ')}.`);
	}
	const pin = pins[series];
	return { ...pin, php: pin.version.split('-')[0] };
}

/** Interpreters the scaffold locked for this install, from the full release inventory. */
export function configuredInterpreters() {
	const { dependencies } = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8'));
	const configured = Object.values(pins).filter(pin => Object.hasOwn(dependencies, pin.package));
	if (configured.length === 0) throw new Error('The Worker package.json must include a pinned PHP interpreter.');
	return configured;
}
