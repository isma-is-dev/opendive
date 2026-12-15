# Benchmarks

- `opendive bench latency --iterations 500 [--json]` - reproducible local
  latency microbenchmarks (see `docs/development/BENCHMARKS.md`).
- `opendive bench daily [--json]` - runs the deterministic, safety, security
  and privacy scenarios of `daily-tasks.md` on the mock backend and reports
  model-dependent scenarios as partial/blocked when no planner model quota is
  available. Exits non-zero if any automated scenario fails.
- `daily-tasks.md` - OpenDive's own suite of everyday tasks with verification
  criteria.
- `results/` - recorded results with environment details.
