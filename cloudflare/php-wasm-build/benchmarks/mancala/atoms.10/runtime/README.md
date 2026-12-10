# Native PDO fetch and PHP diagnostics

The shipping atoms.10 packages consumed 256 buffered rows with eight integer columns in 0.65–0.70 ms at the median. The atoms.9 packages took 3.06–3.54 ms for the same loop on the same host. Every sample read all 2,048 values and returned a checksum of 270,336. The SQL statement executed through the native `PDO('atoms:')` driver, the PHP `SqlBridge` and Durable Object SQLite before the fetch timer started. This isolates the path where atoms.10 removed the per-row and per-column PHP calls. [Raw samples and package hashes](samples.json)

| PHP | Operation | atoms.9 median (ms) | atoms.10 median (ms) | atoms.9 p95 (ms) | atoms.10 p95 (ms) |
|---|---|---:|---:|---:|---:|
| 8.3.32 | Fetch 256 × 8 cells | 3.538 | 0.677 | 4.466 | 1.059 |
| 8.4.28 | Fetch 256 × 8 cells | 3.071 | 0.699 | 4.202 | 0.963 |
| 8.5.13 | Fetch 256 × 8 cells | 3.057 | 0.647 | 4.069 | 0.994 |
| 8.3.32 | Emit 64 warnings | 1.015 | 0.740 | 1.401 | 0.930 |
| 8.4.28 | Emit 64 warnings | 1.121 | 0.728 | 1.476 | 1.015 |
| 8.5.13 | Emit 64 warnings | 1.106 | 0.721 | 1.435 | 1.019 |
| 8.3.32 | Report one fatal exception | 0.625 | 0.498 | 0.978 | 0.782 |
| 8.4.28 | Report one fatal exception | 0.651 | 0.499 | 1.089 | 0.777 |
| 8.5.13 | Report one fatal exception | 0.617 | 0.526 | 0.897 | 0.916 |

The guest raised 64 distinct `E_USER_WARNING` messages per batch. All three atoms.9 guests emitted 64 warning messages to stdout and the same 64 to stderr. Each atoms.10 guest emitted 64 to stderr and zero to stdout.

An uncaught exception under 80 recursive calls ended the request with exit code 255 on both revisions. The atoms.9 host returned the trailing 38-character line, which omitted the exception message and stack. The atoms.10 host returned 2,000 characters containing the message and start of the stack, at its default diagnostic cap. These checks ran on every fatal sample. On PHP 8.5, the median fell by 0.091 ms while the observed p95 rose by 0.019 ms.

## Measurement

The runner used a local eight-vCPU aarch64 Linux host and workerd 2026-11-18 on 2026-12-10. Each PHP minor had two local workerd processes, one per revision. Each process loaded the Wasm, glue, Worker adapter and PHP database bridge matching that revision. The runner checked each archive against its committed SHA-256 and npm integrity, then checked its two runtime files against their sizes and SHA-256 digests.

After one discarded sample per revision, the runner measured 30 pairs per minor, alternating which revision ran first. Each sample booted a fresh PHP instance in the resident Durable Object, prepared its cursor, then measured fetch, warnings and fatal reporting in order. A monotonic clock in the client timed each operation from sending its loopback request through reading the complete JSON response. The timers include loopback and Worker dispatch. PHP startup, the SQLite query and JSON decoding on the client took place outside those timers. The adapter forwarded each stdout and stderr callback to the local workerd console, with process output redirected to a file. These times describe that local sink. Production log collection and transport on Cloudflare were outside the measurement.

The median is the mean of the two middle observations. The p95 is the 29th smallest of 30 observations. The samples record microseconds and retain stream counts, returned diagnostic lengths, and the order within each pair.

## Reproduction

Use Python 3, Git, and the workerd binary from the Worker lockfile. From the repository root, download the three interpreter artifacts per revision and run the harness. The tags retain the host implementation and release pins for each measurement. [atoms.9 source](https://github.com/AtomsPHP/atoms/tree/benchmark/mancala-atoms.9) · [atoms.10 source](https://github.com/AtomsPHP/atoms/tree/benchmark/mancala-atoms.10)

```sh
git fetch origin tag benchmark/mancala-atoms.9 tag benchmark/mancala-atoms.10
gh run download 46204033684 --repo AtomsPHP/atoms --pattern 'interpreter-*' --dir /tmp/atoms9
gh run download 48479077117 --repo AtomsPHP/atoms --pattern 'interpreter-*' --dir /tmp/atoms10
python3 cloudflare/php-wasm-build/benchmarks/mancala/atoms.10/runtime/run.py \
  --workerd cloudflare/worker/node_modules/.bin/workerd \
  --control /tmp/atoms9 --candidate /tmp/atoms10 --output /tmp/atoms-runtime-samples.json
```

If the hosted artifacts have expired, build and pack each minor from its tagged source. [atoms.9 build instructions](https://github.com/AtomsPHP/atoms/blob/benchmark/mancala-atoms.9/cloudflare/php-wasm-build/README.md#build-and-pack) · [atoms.10 build instructions](https://github.com/AtomsPHP/atoms/blob/benchmark/mancala-atoms.10/cloudflare/php-wasm-build/README.md#build-and-pack)

For rebuilt or locally archived packages, use directories of the form `interpreter-8.3/<npm tarball>` for each minor. The runner verifies them against the same release pins.
