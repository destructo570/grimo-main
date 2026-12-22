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
| phase 2 unit 1 | App shell with real connect: setup/poll + waker event drain, exec.rs worker thread with redaction, scenes for all 4 connection states, boilerplate demo replaced by the app | cargo test 16/16 green incl live connect + dead-port failure test, a11y clean over all scenes, pins agree | VERIFIED |
| phase 2 notes | Headless Runtime requires manual rt.poll; --scene on aliased to the connected scene to keep the documented command green | subagent report + review | open |
| phase 2 unit 2 | New/Edit connection dialog: validated draft form, secure password field, SSL select, save/edit/delete handlers, real key-event tests incl live connect-from-dialog | cargo test 21/21 green, dialog-new scene renders and passes a11y, pins agree | VERIFIED |
| phase 2 kit friction | TextField lacks .invalid/.secure so Port+Password use Field+TextInput; Dialog default close button fails SmallTarget a11y so .close_button(false) with footer Cancel | subagent report, verified in tree | open |
| phase 2 unit 3 | Connections persist as JSON to ~/.config/grimo/connections.json (0600, GRIMO_CONNECTIONS_FILE override); app boots from disk via init_state; tests use per-instance throwaway stores | cargo test 29/29 green incl round-trip, permissions, corrupt fallback, dialog-save and delete persistence; pins agree | VERIFIED |
| phase 2 notes | Passwords stored plaintext by design for v1; encryption-at-rest is a later decision | unit report | open |
| phase 3 unit 1 | Persistent DbWorker owns the Client and serves DbCommand over a channel; teardown on explicit shutdown and on channel close | cargo test 30/30 green (29 unmodified + disconnect/reconnect live test), pins agree | VERIFIED |
| phase 3 unit 2 | Catalog loaded through the worker (2 fixed pg_catalog queries, redacted, worker survives failure), AppEvent routing, CatalogState machine, kit Tree schema browser | cargo test 33/33 green incl live seeded-tables catalog test; connected-catalog scene renders, a11y clean; pins agree | VERIFIED |
| phase 3 unit 3 | Data browser: BrowseState machine rejecting late pages, worker browse/count with quote_ident doubling, kit Table grid, pagination bar | cargo test 37/37 green incl live 25-row pagination walk and injection test; browsing scene renders, a11y clean; pins agree | VERIFIED |
| phase 4 unit 1 | Query execution loop: CodeEditor pane with Cmd+Enter run, worker prepare-then-execute (statement columns fix the zero-row metadata gap), results grid, rows-affected, error chain context | cargo test 42/42 green incl 4 live editor tests; query-results scene renders, a11y clean; pins agree; phase 1 zero-row gap closed | VERIFIED |
| phase 4 unit 2 | Query tabs: per-tab TextEdit/QueryState/TableState, worker replies routed by tab id with late replies dropped, TabStrip UI, CodeEditor language("sql") highlighting | cargo test 45/45 green incl two-tab state preservation and late-reply drop; tabs scene renders, a11y clean; pins agree | VERIFIED |
| phase 4 kit friction | TabStrip built-in close button is 20x20 and fails SmallTarget a11y, so tabs are .closable(false) with an explicit Close tab button | unit report | open |
| phase 4 unit 3 | Schema-aware autocomplete: per-tab CompletionState, static keywords + catalog-derived candidates with dot context, hand-mounted a11y-clean suggestion popup, keyboard + mouse acceptance | cargo test 49/49 green incl live suggestion-accept and column-of-table tests; autocomplete scene renders, audit clean; pins agree | VERIFIED |
| model switch | deepseek-v4.1-flash-free hit its usage cap; implementation re-pinned to paid opencode-go/deepseek-v4.1-flash (user choice) | commit 8da8167 | accepted |
