// Compare the complete set of coordinated module entries, including versions
// left over from preview builds. Preserve all third-party dependency checksums.
import {readFileSync, writeFileSync} from 'node:fs';

const [operation, file, ...downloads] = process.argv.slice(2);
const pinned = new Map();
for (const download of downloads) {
  const {Path, Version, Sum, GoModSum} = JSON.parse(readFileSync(download, 'utf8'));
  if (!Path || !Version || !Sum || !GoModSum) throw new Error('Incomplete Go module checksums in ' + download);
  pinned.set(Path, [`${Path} ${Version} ${Sum}`, `${Path} ${Version}/go.mod ${GoModSum}`]);
}
const lines = readFileSync(file, 'utf8').split('\n').filter(Boolean);
const managed = line => pinned.has(line.split(' ', 1)[0]);
const expected = [...pinned.values()].flat().sort();
if (operation === 'check') {
  const actual = lines.filter(managed).sort();
  if (JSON.stringify(actual) !== JSON.stringify(expected)) throw new Error(file + ' has stale coordinated Go module checksums');
} else {
  const retained = lines.filter(line => !managed(line));
  writeFileSync(file, [...retained, ...expected].sort().join('\n') + '\n');
}
