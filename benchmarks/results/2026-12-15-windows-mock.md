# Benchmark result — 2026-12-15

Environment: Windows 11 (x64), developer workstation, OpenDive 0.1.0 debug
build, `opendive bench latency --iterations 200`, **mock backend/in-process
primitives only** (no GPU/models involved).

| Metric | P50 (µs) | P95 (µs) | P99 (µs) |
|---|---:|---:|---:|
| intent_parse | 7.80 | 23.60 | 196.00 |
| permission_authorize | 9.70 | 11.30 | 15.90 |
| task_transitions | 1.50 | 1.90 | 3.40 |
| injection_scan | 69.30 | 77.30 | 87.40 |
| emergency_match | 1.60 | 1.60 | 2.90 |

Runtime open (mock backend, median of 3): 17.69 ms.

Notes: single-run development measurement; not a comparison with other
products. Reproduce with `opendive bench latency --iterations 200`. Task
suite results and real-model/voice/perception latency measurements are pending.