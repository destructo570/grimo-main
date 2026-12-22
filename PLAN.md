# Plan - Postgres DB client

A Postgres-only desktop DB client on the rune stack (rune, rune-kit, rune-theme-opencode).
Feature parity with Beekeeper Studio community + paid for Postgres. UI similar to Beekeeper
for now. The performance claim is earned by rigorous scripted verification of our own app,
reusing Beekeeper's community test suite where it applies, not by a head-to-head benchmark.

## Phases

Each unit is one commit, lands green under the AGENTS.md verification block, and appends a
row to docs/decision-log.md.

- **0. Connectivity prototype + harness.** Docker Postgres container. A cargo test inside
  this build connects, writes, reads back. Settles sync-crate-on-worker-thread vs
  tokio runtime with a measurement.
- **1. Core types + state machines.** `ConnectionConfig`, `Catalog`, `QueryResult`;
  `ConnectionState`, `QueryState`, `EditState` as explicit enums. No UI.
- **2. Connection manager.** Saved-connection library, forms, secrets storage.
  Beekeeper-style connection bar.
- **3. Schema tree + table data browser.** Pagination, column list, indexes.
- **4. Query editor.** Tabs, highlighting, autocomplete. Prototype first if rune-kit
  lacks a code editor component.
- **5. Results grid + suite.** Cell editing with commit/rollback, add/delete row,
  export CSV/JSON/SQL/Excel, import wizard, query history, saved queries,
  SQL formatter, connection groups.
- **6. SSH tunnel + SSL.**
- **7. ERD viewer.**
- **8. Verification + performance.** Scripted tests against the container database for
  every feature on the parity checklist. Beekeeper community repo test suite reused where
  applicable. Startup, query-to-render, large-result scrolling measured and reported.

## Decisions

- Scope: all Beekeeper Postgres features, community + paid (user, 2026-12-22).
- UI: Beekeeper-like layout; theming from the OpenCode theme tokens.
- Orchestration: plan and review on glm-5.3; implementation on
  `opencode/deepseek-v4.1-flash-free` subagents, briefs sized for its 200K window.
- Verification database: docker container `grimo-pg` at localhost:5433,
  `postgresql://grimo:grimo-test@localhost:5433/grimo_test`.
