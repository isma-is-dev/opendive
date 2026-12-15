# Latency microbenchmark result — 2026-12-15 (500 iterations)

Environment: windows x86_64, OpenDive 0.1.0 development build (working tree on top of `e9f6d0c`), command `opendive bench latency --iterations 500`, in-process primitives only (no models/GPU involved).

| Metric | P50 (µs) | P95 (µs) | P99 (µs) |
|---|---:|---:|---:|
| intent_parse | 6.10 | 14.70 | 19.50 |
| permission_authorize | 7.50 | 7.60 | 9.40 |
| task_transitions | 1.00 | 1.20 | 1.50 |
| injection_scan | 56.80 | 70.20 | 72.80 |
| emergency_match | 1.10 | 1.20 | 1.20 |

Runtime open (mock backend, median of 3): 20.65 ms.

Notes: single-run development measurement on this machine; not a comparison with other products. Reproduce with `opendive bench latency --iterations 500 --json`.
