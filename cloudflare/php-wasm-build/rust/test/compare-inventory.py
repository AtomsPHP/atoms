"""Check owned PHP capabilities against the qualified #228 baseline of the same minor."""
import argparse
import difflib
import hashlib
import json
from pathlib import Path
import sys


def expected_from_control(control):
    series = control['behavior']['php'].rsplit('.', 1)[0]

    # These private extensions belonged to the old embed. Zend OPcache remains
    # under its public name on every minor. PHP 8.5 already used only that name.
    for name in ['dns_polyfill', 'post_message_to_js', 'wasm_memory_storage']:
        del control['extensions'][name]
    if series in ('8.3', '8.4'):
        del control['extensions']['opcache']
    control['extensions']['atoms_bridge'] = '0.1.0'

    for name in ['checkdnsrr', 'dns_check_record', 'dns_get_mx', 'dns_get_record', 'getmxrr', 'post_message_to_js']:
        control['functions'].remove(name)
    control['functions'].extend(['atoms_exchange_length', 'atoms_roundtrip_i64'])
    for name in ['A', 'A6', 'AAAA', 'ALL', 'ANY', 'CAA', 'CNAME', 'HINFO', 'MX', 'NAPTR',
                 'NS', 'PTR', 'SOA', 'SRV', 'TXT']:
        del control['constants']['DNS_' + name]

    # The owned embed logs PHP warnings and fatals once, to stderr.
    control['ini']['display_errors'] = ''

    # The upstream stack guard exposes its two default INI values on these minors.
    if series in ('8.4', '8.5'):
        control['ini'].update({'zend.max_allowed_stack_size': '0', 'zend.reserved_stack_size': '0'})

    return control


def normalize(report):
    report['functions'].sort()
    report['behavior']['pdo_drivers'].sort()
    return report


def compare(expected, actual, label):
    if expected == actual:
        return
    def lines(value):
        return json.dumps(value, indent=2, sort_keys=True).splitlines(keepends=True)
    sys.stderr.writelines(difflib.unified_diff(lines(expected), lines(actual),
                                               fromfile=label, tofile='owned guest'))
    sys.exit(1)


def fingerprints(report):
    return {key: hashlib.sha256(json.dumps(value, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
            for key, value in report.items()}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('--control', type=Path, help='also compare the full live #228 inventory')
    args = parser.parse_args()
    guest = normalize(json.loads(args.candidate.read_text()))
    if args.control:
        expected = expected_from_control(json.loads(args.control.read_text()))
        compare(normalize(expected), guest, 'expected from live #228')
    version = guest['behavior']['php']
    pins = json.loads(Path(__file__).with_name('inventory-321a2906.json').read_text())
    compare(pins[version], fingerprints(guest), f'qualified PHP {version} capabilities from #228')
