# Local PHP interpreter benchmarks

## Shipping atoms.10 compared with atoms.9

Both tagged installers ran the same Mancala application on one local aarch64 host. Across 20 rooms, PHP 8.4 median cold HTTP latency went from 147.7 to 142.9 ms and warm p95 went from 14.7 to 15.1 ms. Cold HTTP p95 rose from 169.5 to 198.0 ms on PHP 8.3 and from 169.1 to 208.1 ms on PHP 8.5. The report also covers browser returns after verified eviction. The historical #228 comparisons below ran on a different host. [Mancala results and raw samples](atoms.10/README.md)

In 30 paired samples per PHP minor, fetching 256 buffered PDO rows with eight columns took 3.06–3.54 ms at the median on atoms.9 and 0.65–0.70 ms on atoms.10. All 64 warnings appeared once on stderr. The fatal diagnostic retained the exception message and stack within the 2,000-character limit. [PDO and diagnostic results and raw samples](atoms.10/runtime/README.md)

## Comparison with #228 on atoms.9

This run compares stack #228 at `321a2906` with the atoms.9 packages from the installer recorded in the raw samples, `be23c76`. The annotated tag `benchmark/mancala-atoms.9` preserves that commit. Both ran the Mancala application at `baadd7dc3ef0c6f7e32321cc5d00b5627bb63cee` on the same Intel(R) N150 host. The browser used the default PHP 8.3.32 selection. [Tagged atoms.9 installer](https://github.com/AtomsPHP/atoms/tree/benchmark/mancala-atoms.9) · [#228 control](https://github.com/AtomsPHP/atoms/commit/321a2906fd7d250edd20fea26a1d14fd7ea77d74) · [Mancala source](https://github.com/AtomsPHP/laravel-mancala-demo/commit/baadd7dc3ef0c6f7e32321cc5d00b5627bb63cee)

On this host, the median PHP 8.3 browser return after eviction went from 932.0 to 929.0 ms (-0.3%). The p95 went from 952.0 to 949.0 ms. The three candidate interpreter tarballs totaled 554,987,052 bytes, an increase of 15,505,221 bytes (+2.9%).

In the PHP 8.4 direct test, atoms.9 increased median cold HTTP latency by 1.2% and warm p95 by 9.3%. The earlier atoms.8 run measured increases of 15.1% and 135.2%, respectively. Each percentile describes 20 requests on one local host. Neither run measured Cloudflare latency. [Original atoms.8 comparison](atoms.8/README.md)

The samples use the atoms.9 tarballs qualified after the PDO teardown fix. The installer pins their SHA-256 and npm integrity values for each PHP minor. [CI for the identical installer tree](https://github.com/AtomsPHP/atoms/actions/runs/46364060859) · [Qualified tarballs](https://github.com/AtomsPHP/atoms/actions/runs/46204033684)

### PHP 8.3 browser and invocation timings

| 20 samples per runtime (ms) | #228 median | Candidate median | Change | #228 p95 | Candidate p95 | Change |
|---|---:|---:|---:|---:|---:|---:|
| Return after verified eviction | 932.0 | 929.0 | -0.3% | 952.0 | 949.0 | -0.3% |
| Immediate return to a newly joined room | 236.0 | 220.0 | -6.8% | 266.0 | 253.0 | -4.9% |
| Warm HTTP snapshot immediately after the evicted return | 12.9 | 13.6 | +5.1% | 15.0 | 48.7 | +224.2% |
| PHP boot through the first parked turn in the evicted return | 276.0 | 244.5 | -11.4% | 302.0 | 267.0 | -11.6% |
| Create click through both players ready | 2,231.0 | 1,890.5 | -15.3% | 2,926.0 | 2,777.0 | -5.1% |

The same 20 rooms and player sessions crossed runtimes. The median paired difference in evicted browser latency was +1.0 ms. The control-first half measured -8.5 ms and the candidate-first half measured +4.5 ms. Each measured return increased the Durable Object construction count. The harness waited 30 seconds after reading all construction counts, then visited the rooms sequentially. Every room was idle for at least 30 seconds. Each fresh sample used a new game on the measured runtime. Immediate returns kept the second player connected and retained the same construction count.

The first control block finished 37 minutes before candidate sampling began while the revision 9 packages were being qualified. The raw data records the order, timestamps and host load for each block.

### Direct requests to the same rooms

For each minor and runtime, the harness warmed all 20 rooms, idled them for 30 seconds, then timed an authenticated HTTP `snapshot` and an immediate second `snapshot`. The Worker’s `php_boot_ms` spans activation through the first parked turn. The memory column is the largest observed Wasm linear memory after either turn. Browser and HTTP measurements use the client clock.

| PHP, #228 → candidate | PHP boot median (ms) | PHP boot p95 | Cold HTTP median (ms) | Cold HTTP p95 | Warm HTTP median (ms) | Warm HTTP p95 | Peak memory (MiB) |
|---|---:|---:|---:|---:|---:|---:|---:|
| 8.3 | 277.5 → 229.0 (-17.5%) | 306.0 → 232.0 (-24.2%) | 370.7 → 345.0 (-6.9%) | 432.1 → 364.5 (-15.6%) | 12.5 → 12.7 (+2.0%) | 35.8 → 14.5 (-59.4%) | 64 → 43.125 |
| 8.4 | 275.0 → 236.0 (-14.2%) | 311.0 → 257.0 (-17.4%) | 356.1 → 360.4 (+1.2%) | 393.7 → 385.2 (-2.2%) | 12.4 → 13.4 (+7.5%) | 15.9 → 17.4 (+9.3%) | 64 → 45.625 |
| 8.5 | 281.0 → 260.0 (-7.5%) | 314.0 → 298.0 (-5.1%) | 372.6 → 368.2 (-1.2%) | 394.9 → 415.0 (+5.1%) | 12.4 → 13.9 (+11.7%) | 26.6 → 17.5 (-34.2%) | 64 → 49.25 |

### Package, installation and deployment sizes

| PHP, #228 → candidate | Wasm (B) | JavaScript (B) | npm packed (B) | npm unpacked (B) | Wrangler total (KiB) | Wrangler gzip (KiB) |
|---|---:|---:|---:|---:|---:|---:|
| 8.3 | 19,255,054 → 28,184,522 | 206,822 → 234,013 | 177,046,397 → 182,124,062 | 189,218,105 → 201,509,722 | 27,739.15 → 36,146.17 | 8,672.77 → 10,315.92 |
| 8.4 | 20,937,750 → 30,457,999 | 209,034 → 235,056 | 180,574,046 → 185,769,683 | 193,797,594 → 206,676,463 | 29,385.13 → 38,367.62 | 9,306.06 → 11,066.26 |
| 8.5 | 22,017,641 → 31,741,760 | 209,363 → 234,426 | 181,861,388 → 187,093,307 | 195,962,920 → 209,044,233 | 30,440.05 → 39,620.56 | 9,509.04 → 11,308.18 |

| Local bytes | #228 | Candidate | Difference | Change |
|---|---:|---:|---:|---:|
| Download of all three tarballs | 539,481,831 | 554,987,052 | +15,505,221 | +2.9% |
| All three npm packages unpacked | 578,978,619 | 617,230,418 | +38,251,799 | +6.6% |
| Installed Worker node_modules | 1,014,057,832 | 1,050,088,137 | +36,030,305 | +3.6% |
| Staged interpreter pairs and imports | 62,836,144 | 91,088,859 | +28,252,715 | +45.0% |

Wrangler reported these gzip sizes during a dry-run of the same customer bundle. Installed byte counts sum regular file lengths on Linux x86-64. The staged rows count the additional copies used by Wrangler. Package installation includes all three minors. A deployment includes one.

The largest candidate upload was 38.69 MiB uncompressed. Wrangler reported a peak gzip size of 11.04 MiB.

To repeat the upload measurements, set the demo’s `atoms.json` PHP series and run `atoms build --out BUILD`. Pass its archive and manifest to `atoms deploy --env staging --bundle ARCHIVE --manifest BUILD/manifest.json --dry-run --outdir OUTPUT`. Record Wrangler’s `Total Upload` and gzip figures and compare the emitted Wasm digest with the selected release pin.

### Reproduction

If the atoms.9 CI archives have expired, check out the benchmark tag and follow its two-builder recipe for each PHP minor. Compare the resulting package with the tagged release pin before seeding the installer. [Tagged build and pack instructions](https://github.com/AtomsPHP/atoms/blob/benchmark/mancala-atoms.9/cloudflare/php-wasm-build/README.md#build-and-pack)

The Mancala application and its PHP and frontend dependency locks came from the commit above. The two runs used PHP 8.5.4, Node 26.7.0, npm 11.19.0, Wrangler 4.165.0, workerd 1.20261118.1, Playwright 1.65.1 and Google Chrome for Testing 151.0.7922.34. The browser viewport was 1280 × 720 with reduced motion. This measurement covers a local Linux host. Deployed regional timings remain unmeasured.

In each Atoms checkout, download that revision’s three interpreter artifacts and run `node cloudflare/php-wasm-build/artifacts.mjs seed ARTIFACT_DIRECTORY`, then `npm run package:runtime --prefix cloudflare/worker`. Keep the control and candidate scaffold tarballs in separate directories. Both use the coordinated 0.11.0 version on this stack. [Candidate build artifacts](https://github.com/AtomsPHP/atoms/actions/runs/46204033684)

Use a disposable copy of the demo. Install its locked Composer and frontend dependencies, build the frontend assets, generate a local app key and shared secret, and migrate its SQLite database. Use the public scaffold installer to upgrade `atoms-worker` to each of the two exact tarballs, followed by `npm ci`. Preserve the customer configuration, browser sessions and local Wrangler SQLite directory across switches.

Set `APP_URL=http://127.0.0.1:18000`, `ATOMS_ENDPOINT=http://127.0.0.1:18787` and `MANCALA_TICKET_MINTS_PER_MINUTE=1000`. Start Laravel at port 18000 and use the matching 0.11 CLI to run `atoms dev --env staging --port 18787 --callback-url http://127.0.0.1:18000/atoms/callback`. Set `ATOMS_BENCH_CLI` to that CLI and `CHROMIUM` to the Chromium executable. Set `NODE_PATH` to a directory containing Playwright 1.65.1, or install that version alongside the harness. Run the following harness commands from the demo root, preserving the same private state directory.

| Runtime and PHP selection | Harness arguments after `node mancala.cjs` |
|---|---|
| Control 8.3 | `prepare STATE prepared.json 0 20`, `cold STATE a1.json 0 10`, `fresh STATE af1.json 0 10` |
| Candidate 8.3 | `cold STATE b2.json 10 10`, `cold STATE b1.json 0 10`, `fresh STATE bf.json 0 20`, `direct STATE bd83.json 0 20` |
| Candidate 8.4, then 8.5 | `direct STATE RESULTS.json 0 20` once per selection |
| Control 8.3 | `cold STATE a2.json 10 10`, `fresh STATE af2.json 10 10`, `direct STATE ad83.json 0 20` |
| Control 8.5, then 8.4 | `direct STATE RESULTS.json 0 20` once per selection |

Browser returns are timed from navigation start until Player 1 can move, followed by two animation frames. Fresh-room creation starts at the create-button click and includes the second player joining. Medians average the middle two values. A positive timing change means the candidate took longer. P95 uses nearest rank. The raw file contains every sample, construction count, local Durable Object ID, package size and run order. [Raw measurements](samples.json) · [Browser and HTTP harness](mancala.cjs)
