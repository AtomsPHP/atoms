#!/usr/bin/env python3
"""Compare archived packages and their matching hosts in two local workerd processes."""
import argparse
import base64
from contextlib import contextmanager, ExitStack
from datetime import datetime, timezone
import hashlib
import http.client
import json
import os
from pathlib import Path
import platform
import select
import shutil
import statistics
import subprocess
import tarfile
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[5]
REVISIONS = {
    'atoms.9': 'be23c76277aa5fddc4a11fcbaa3dba0b30e127c4',
    'atoms.10': 'e393174fe99a6910bfdb004bc1b5061ecf2472c3',
}
HOST_MODULES = ('php-host', 'embed-loader', 'guest-files', 'bridge', 'errors', 'int64', 'config')
PHP_FILES = ('host', 'int64', 'BridgeSqlException', 'NamedParams', 'FetchMode', 'NativePdo', 'SqlBridge')


def source(revision, path):
    return subprocess.check_output(['git', 'show', f'{revision}:{path}'], cwd=ROOT)


def stage(directory, artifacts, revision, minor):
    directory.mkdir()
    pin = json.loads(source(revision, f'cloudflare/php-wasm-build/targets/{minor}/candidate.json'))
    archive = artifacts / f'interpreter-{minor}' / (pin['package'][1:].replace('/', '-') + '-' + pin['version'] + '.tgz')
    sha256, sha512 = hashlib.sha256(), hashlib.sha512()
    with archive.open('rb') as f:
        while data := f.read(1024 * 1024):
            sha256.update(data)
            sha512.update(data)
    assert archive.stat().st_size == pin['packedBytes'] and sha256.hexdigest() == pin['sha256']
    assert 'sha512-' + base64.b64encode(sha512.digest()).decode() == pin['integrity']
    members = {f'package/{pin[k]["path"]}': (name, pin[k]) for k, name in [('glue', 'php.mjs'), ('wasm', 'php.wasm')]}
    with tarfile.open(archive, mode='r|gz') as tar:
        for member in tar:
            if member.name in members:
                name, expected = members.pop(member.name)
                contents = tar.extractfile(member).read()
                assert len(contents) == expected['bytes'] and hashlib.sha256(contents).hexdigest() == expected['sha256']
                (directory / name).write_bytes(contents)
    assert not members
    for name in HOST_MODULES:
        (directory / f'{name}.js').write_bytes(source(revision, f'cloudflare/worker/src/{name}.js'))
    guest = {name + '.php': source(revision, f'cloudflare/worker/php/runtime/{name}.php').decode() for name in PHP_FILES}
    (directory / 'guest-files.json').write_text(json.dumps(guest))
    for name in ['worker.js', 'guest.php']:
        shutil.copyfile(HERE / name, directory / name)
    modules = [('worker.js', 'esModule'), ('php.mjs', 'esModule'), ('php.wasm', 'wasm'),
               ('guest.php', 'text'), ('guest-files.json', 'json')]
    modules.extend((f'{name}.js', 'esModule') for name in HOST_MODULES)
    entries = ',\n'.join(f'(name = "{name}", {kind} = embed "{name}")' for name, kind in modules)
    (directory / 'worker.capnp').write_text('''using Workerd = import "/workerd/workerd.capnp";
const config :Workerd.Config = (
 services = [(name = "probe", worker = (
   compatibilityDate = "2026-07-01", modules = [MODULES],
   durableObjectNamespaces = [(className = "Probe", uniqueKey = "atoms-benchmark", enableSql = true)],
   durableObjectStorage = (localDisk = "disk"), bindings = [(name = "PROBE", durableObjectNamespace = (className = "Probe"))],
 )), (name = "disk", disk = (writable = true))],
 sockets = [(name = "bench", address = "127.0.0.1:0", http = (), service = "probe")],
);'''.replace('MODULES', entries))
    (directory / 'db').mkdir()
    return {k: pin[k] for k in ('version', 'sha256', 'wasm', 'glue')}


@contextmanager
def serve(workerd, directory):
    read_fd, write_fd = os.pipe()
    with os.fdopen(read_fd) as control, (directory / 'console.log').open('w') as log:
        args = [workerd, 'serve', '--control-fd', str(write_fd), '-d', 'disk=db', 'worker.capnp']
        child = subprocess.Popen(args, cwd=directory, pass_fds=(write_fd,), stdout=log, stderr=log)
        os.close(write_fd)
        try:
            if not select.select([control], [], [], 30)[0]:
                raise RuntimeError('No workerd listening signal')
            ready = control.readline()
            if not ready:
                raise RuntimeError((directory / 'console.log').read_text()[-4000:])
            port = json.loads(ready)['port']
            connection = http.client.HTTPConnection('127.0.0.1', port, timeout=60)
            try:
                yield connection
            finally:
                connection.close()
        finally:
            child.terminate()
            child.wait(timeout=30)


def request(connection, mode):
    start = time.perf_counter_ns()
    connection.request('GET', '/' + mode)
    response = connection.getresponse()
    data = response.read()
    micros = (time.perf_counter_ns() - start) / 1000
    if response.status != 200:
        raise ValueError(f'{mode}: HTTP {response.status} {data[:1500]!r}')
    return round(micros, 1), json.loads(data)


def sample(connection, label, version):
    assert request(connection, 'boot')[1]['result'] == version.split('-')[0]
    assert request(connection, 'prepare')[1]['result'] == 'prepared'
    fetch_us, fetch = request(connection, 'fetch')
    assert fetch['result'] == [256, 270336], fetch
    warning_us, warnings = request(connection, 'warnings')
    expected_stdout = 64 if label == 'atoms.9' else 0
    assert warnings['result'] == 'warned' and warnings['stdoutWarnings'] == expected_stdout and warnings['stderrWarnings'] == 64, warnings
    fatal_us, fatal = request(connection, 'fatal')
    details = fatal['fatal']
    assert details['exitCode'] == 255
    assert details['includesMessage'] == details['includesStack'] == (label == 'atoms.10'), details
    if label == 'atoms.10':
        assert details['diagnosticChars'] == 2000, details
    return {
        'fetchUs': fetch_us, 'warningsUs': warning_us, 'fatalUs': fatal_us,
        'warningStdout': warnings['stdoutWarnings'], 'warningStderr': warnings['stderrWarnings'],
        'fatalStdoutLines': fatal['stdoutLines'], 'fatalStderrLines': fatal['stderrLines'], **details,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--workerd', required=True, type=Path)
    parser.add_argument('--control', required=True, type=Path)
    parser.add_argument('--candidate', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--samples', type=int, default=30)
    parser.add_argument('--minors', nargs='+', default=['8.3', '8.4', '8.5'], choices=['8.3', '8.4', '8.5'])
    args = parser.parse_args()
    if args.samples < 1:
        parser.error('Choose at least one sample')
    workerd = args.workerd.resolve(strict=True)
    result = {
        'measuredAt': datetime.now(timezone.utc).isoformat(),
        'system': platform.platform(), 'architecture': platform.machine(), 'cpuCount': os.cpu_count(),
        'workerd': subprocess.check_output([workerd, '--version'], text=True).strip(),
        'commits': REVISIONS, 'units': 'microseconds', 'packages': {}, 'pairs': {},
    }
    for minor in args.minors:
        with tempfile.TemporaryDirectory() as temp, ExitStack() as workers:
            root = Path(temp)
            conns, pins = {}, {}
            for label, revision in REVISIONS.items():
                artifacts = args.control if label == 'atoms.9' else args.candidate
                pins[label] = stage(root / label, artifacts, revision, minor)
            for label in REVISIONS:
                conns[label] = workers.enter_context(serve(workerd, root / label))
                sample(conns[label], label, pins[label]['version'])  # Discard one full warm-up per version.
            result['packages'][minor] = pins
            pairs = result['pairs'][minor] = []
            for i in range(args.samples):
                order = list(REVISIONS) if i % 2 == 0 else list(reversed(REVISIONS))
                pairs.append({label: sample(conns[label], label, pins[label]['version']) for label in order})
            args.output.write_text(json.dumps(result, indent=2) + '\n')
            for metric in ['fetchUs', 'warningsUs', 'fatalUs']:
                print(minor, metric, {r: round(statistics.median(p[r][metric] for p in pairs), 1) for r in REVISIONS}, flush=True)


if __name__ == '__main__':
    main()
