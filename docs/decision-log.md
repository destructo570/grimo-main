# Decision log

One row per landed unit. Format: unit, decision, evidence, verdict (VERIFIED / NOT VERIFIED / INCONCLUSIVE).

| Unit | Decision | Evidence | Verdict |
|---|---|---|---|
| plan | Scope = all Beekeeper Postgres features, community + paid; phase 8 verifies via own suite + Beekeeper's tests, not head-to-head benchmark | user, 2026-12-22 | accepted |
| plan | Verification db = docker container grimo-pg on localhost:5433 | docker + psql round-trip | pending phase 0 |
