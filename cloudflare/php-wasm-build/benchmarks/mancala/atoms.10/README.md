# Mancala on the atoms.10 release build

This comparison ran the atoms.9 and atoms.10 release-pinned interpreter tarballs on the same local Linux arm64 host. Atoms.9 used the 0.11.0 scaffold and atoms.10 used the 0.12.1 scaffold, including the rebased Worker and its PHP host. Both served the same Mancala application and guest dependencies. The six customer archives built for the comparison were byte-identical. [Atoms.9 source](https://github.com/AtomsPHP/atoms/tree/benchmark/mancala-atoms.9) · [Atoms.10 source](https://github.com/AtomsPHP/atoms/tree/benchmark/mancala-atoms.10) · [Mancala source](https://github.com/AtomsPHP/laravel-mancala-demo/commit/baadd7dc3ef0c6f7e32321cc5d00b5627bb63cee)

On PHP 8.3 the median browser return after verified eviction went from 250.0 to 247.5 ms (-1.0%). On PHP 8.4 the median cold HTTP snapshot went from 147.7 to 142.9 ms (-3.3%) and the warm HTTP p95 went from 14.7 to 15.1 ms (+2.4%). Each figure summarizes 20 observations per build on one host.

## Browser on PHP 8.3.32

Each cell shows atoms.9 → atoms.10 and the change relative to atoms.9. Timings are milliseconds. The two builds used the same 20 rooms and Player 1 session for returns after eviction. Fresh-room samples created 20 new games per build. A return ends when Player 1 can move and two animation frames have elapsed.

| Operation | Median | p95 |
|---|---:|---:|
| Return to a room after eviction | 250.0 → 247.5 (-1.0%) | 257.0 → 258.0 (+0.4%) |
| Immediate return to a newly joined room | 98.0 → 94.0 (-4.1%) | 185.0 → 140.0 (-24.3%) |
| Warm HTTP snapshot after the evicted return | 12.2 → 11.5 (-5.4%) | 16.2 → 17.0 (+4.8%) |
| PHP boot during the evicted return | 85.0 → 80.5 (-5.3%) | 93.0 → 91.0 (-2.2%) |
| Create click until both players can play | 494.0 → 441.0 (-10.7%) | 794.0 → 485.0 (-38.9%) |

The median paired change for a return to the same room was -1.0 ms. It was -4.0 ms for the ten rooms measured on atoms.9 first and +1.5 ms for the ten measured on atoms.10 first.

## Direct HTTP snapshots on all three PHP versions

The harness sent an authenticated `snapshot` request after at least 30 seconds idle, then immediately sent another to the same Durable Object. Each cold request increased the construction count. Each warm request advanced the turn count in the same residency. PHP boot time comes from the Worker and spans activation through the first parked turn. Peak memory is the maximum Wasm linear memory observed after either request.

| PHP | Boot median (ms) | Boot p95 | Cold HTTP median (ms) | Cold HTTP p95 | Warm HTTP median (ms) | Warm HTTP p95 | Peak memory (MiB) |
|---|---:|---:|---:|---:|---:|---:|---:|
| 8.3 | 81.5 → 81.0 (-0.6%) | 98.0 → 116.0 (+18.4%) | 144.6 → 141.0 (-2.5%) | 169.5 → 198.0 (+16.8%) | 11.0 → 11.0 (+0.5%) | 12.2 → 12.5 (+2.3%) | 43.125 → 43.125 |
| 8.4 | 83.5 → 82.0 (-1.8%) | 113.0 → 97.0 (-14.2%) | 147.7 → 142.9 (-3.3%) | 208.1 → 170.0 (-18.3%) | 10.7 → 11.5 (+7.2%) | 14.7 → 15.1 (+2.4%) | 45.625 → 45.625 |
| 8.5 | 82.5 → 83.0 (+0.6%) | 106.0 → 130.0 (+22.6%) | 151.4 → 150.6 (-0.5%) | 169.1 → 208.1 (+23.1%) | 11.1 → 10.7 (-3.0%) | 14.8 → 11.4 (-23.0%) | 49.25 → 49.25 |

Cold HTTP p95 rose 16.8% on PHP 8.3 and 23.1% on PHP 8.5. Across all three atoms.10 minors, the two slowest cold requests were the first room after the idle interval in each ten-room block. Those observations are included in the percentiles.

## Package and deployment sizes

Wrangler bundled the same customer application in six local dry-runs. Each output contained exactly one Wasm module with the SHA-256 of the selected interpreter. The npm archive integrity, archive SHA-256, staged Wasm and glue digests matched the release pins for both builds. [Per-version hashes and raw samples](mancala-samples.json)

| PHP | Wasm (bytes) | Glue (bytes) | npm tarball (bytes) | Wrangler upload (KiB) | Wrangler gzip (KiB) |
|---|---:|---:|---:|---:|---:|
| 8.3 | 28,184,522 → 28,183,961 | 234,013 → 234,013 | 182,124,062 → 182,123,875 | 36,146.90 → 36,159.72 | 10,316.17 → 10,321.40 |
| 8.4 | 30,457,999 → 30,457,436 | 235,056 → 235,056 | 185,769,683 → 185,769,564 | 38,368.35 → 38,381.17 | 11,066.45 → 11,067.96 |
| 8.5 | 31,741,760 → 31,741,197 | 234,426 → 234,426 | 187,093,307 → 187,093,417 | 39,621.29 → 39,634.11 | 11,308.41 → 11,310.90 |

## Reproduction

Use the two source tags and the demo commit above. Follow the scaffold and demo setup for each revision with its qualified interpreter tarballs. Install the locked demo dependencies and use the CLI from the matching Atoms source to build one bundle per minor. Keep the Laravel app, its private player sessions and the Wrangler SQLite directory across all switches. The run used Node 24.23.0, npm 11.21.3, host PHP 8.5.4, Wrangler 4.165.0, workerd 1.20261118.1, Playwright 1.65.2 and Chrome for Testing 159.0.8154.6. The host had eight vCPUs and 11.6 GiB of RAM. The viewport was 1280 × 720 with reduced motion. [Scaffold and demo setup](../README.md#reproduction)

1. Serve the demo at `http://127.0.0.1:18000` with four PHP server workers. Start the selected scaffold on `127.0.0.1:18787` with debug endpoints enabled and the demo callback at `/atoms/callback`. Use the same Worker name and `--persist-to` directory across all blocks. Export the shared local secret for the harness's CLI. The earlier setup gives the other environment values.
2. From the demo root, use `node /path/to/mancala.cjs prepare STATE prepared.json 0 20` once on atoms.9 PHP 8.3. Use the same private `STATE` directory for every invocation. Set `ATOMS_BENCH_CLI` to the matching revision's CLI.
3. Run the four phases in the table. Switch the generated Worker bundle and restart Wrangler for each minor. At each stop, run `node /path/to/mancala.cjs MODE STATE RESULT.json FIRST 10`, using a separate result file for each block. Run `direct` on every minor. On 8.3 follow it with `cold` and `fresh` in that order. The harness waits for the lobby request to settle before starting the create-click timer. The first fresh control attempt timed out before recording a sample, and that block restarted with this wait in place for both builds. [Benchmark harness](../mancala.cjs)

| Phase | Scaffold | PHP order | First room index |
|---:|---|---|---:|
| 1 | atoms.9 | 8.3, 8.4, 8.5 | 0 |
| 2 | atoms.10 | 8.5, 8.4, 8.3 | 0 |
| 3 | atoms.10 | 8.3, 8.4, 8.5 | 10 |
| 4 | atoms.9 | 8.5, 8.4, 8.3 | 10 |

Every reported median averages the middle two of 20 samples. Each p95 is the 19th sorted observation. Ten rooms saw each revision first. The raw data includes individual observations, block timestamps and host load. These timings cover the complete Worker on local workerd. The companion benchmark measures PDO and error logging separately. Cloudflare regional latency remains unmeasured. [Raw samples](mancala-samples.json) · [PDO and error logging](runtime/README.md)
