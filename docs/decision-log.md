# Decision log

One row per landed unit. Format: unit, decision, evidence, verdict (VERIFIED / NOT VERIFIED / INCONCLUSIVE).

| Unit | Decision | Evidence | Verdict |
|---|---|---|---|
| plan | Scope = all Beekeeper Postgres features, community + paid; phase 8 verifies via own suite + Beekeeper's tests, not head-to-head benchmark | user, 2026-12-22 | accepted |
| plan | Verification db = docker container grimo-pg on localhost:5433 | docker + psql round-trip, cargo test green | VERIFIED |
| phase 0 unit 1 | Sync postgres 0.19.15, plain TCP; TLS deferred to phase 6 | cargo test 4/4 green, pins agree, connect 40ms, select 1000 rows 2ms (debug build) | VERIFIED |
| phase 1 unit 1 | Domain model in src/model.rs: ConnectionConfig+url, ConnectionState/QueryState step machines with Effects, Catalog tree, owned SqlValue/QueryResult, EditSet | cargo test 14/14 green, all illegal transitions covered, OIDs asserted against postgres::types::Type, pins agree | VERIFIED |
| phase 1 notes | Known gaps carried forward: no Cancel while Running; zero-row results lose column metadata; timestamptz renders as UTC | review, 2026-12-22 | open |
| plan | Kit digest (rev ff611433): Table/Tree/TabStrip/Dialog/Sidebar/SplitView/CodeEditor all ship in default features; custom-editor risk retired | explorer digest of rune-kit-core facade, 2026-12-22 | VERIFIED |
