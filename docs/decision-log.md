# Decision log

One row per landed unit. Format: unit, decision, evidence, verdict (VERIFIED / NOT VERIFIED / INCONCLUSIVE).

| Unit | Decision | Evidence | Verdict |
|---|---|---|---|
| plan | Scope = all Beekeeper Postgres features, community + paid; phase 8 verifies via own suite + Beekeeper's tests, not head-to-head benchmark | user, 2026-12-22 | accepted |
| plan | Verification db = docker container grimo-pg on localhost:5433 | docker + psql round-trip, cargo test green | VERIFIED |
| phase 0 unit 1 | Sync postgres 0.19.15, plain TCP; TLS deferred to phase 6 | cargo test 4/4 green, pins agree, connect 40ms, select 1000 rows 2ms (debug build) | VERIFIED |
