# Beekeeper Postgres parity audit (phase 8, unit 1)

Source of parity: Beekeeper Studio community repo at
`https://github.com/beekeeper-studio/beekeeper-studio` (cloned read-only during the audit; 334
test files: 12 Playwright e2e specs, 247 vitest files / 2198 tests) plus the paid/Ultimate
feature list committed to in `PLAN.md` (`PLAN.md` phases 0-7: Postgres connectivity, connection
manager, schema tree/table browser, query editor, results grid/data editing/import/export,
history/saved queries/formatter/groups, SSH tunnel/TLS, ERD). Their tests are JavaScript driving
Electron, so they cannot run against this Rust app; the scenarios below are the coverage that
transfers.

Status legend: **COVERED** (existing test), **CLOSED THIS UNIT** (gap test added in this unit),
**OPEN** (real feature gap kept as a logged open item, with reason), **N/A** (not applicable to
this app/scope, with reason).

| # | Feature | Beekeeper scenario evidence | Our coverage / disposition | Status |
|---|---|---|---|---|
| 1 | Connect to Postgres (host/port/user/password/database, URL encoding) | e2e newConnection, queryExecution; postgres.spec "Should be able to connect" | `postgres_connects_writes_reads_and_drops`, `connect_reaches_real_postgres`, `connection_url_formats_representative_config`, `connection_url_percent_encodes_credentials_and_database` | COVERED |
| 2 | Connection failure surfaced without blocking or leaking credentials | e2e connectionErrorHandling | `connect_reports_failure_without_blocking`, `redacts_password_from_connection_errors` | COVERED |
| 3 | SSL modes Disable/Prefer/Require/VerifyFull + CA bundle | paid/TLS scope in PLAN phase 6; Postgres SSL e2e config | `disable_connects_over_plaintext_to_ssl_server`, `prefer_uses_tls_when_server_supports_it`, `require_uses_tls_without_certificate_verification`, `verify_full_with_ca_bundle_uses_tls`, `verify_full_without_ca_bundle_fails_cleanly` | COVERED |
| 4 | SSH tunnel (key auth, process lifetime, dead tunnel, SNI over tunnel) | TLS/SSH paid scope in PLAN phase 6; tunnel.spec/sshConfigReader | `live_ssh_tunnel_connects_and_child_exits_on_worker_exit`, `dead_ssh_tunnel_fails_cleanly_without_hanging`, `verify_full_over_tunnel_rejects_plaintext_server`, `verify_full_over_tunnel_verifies_sni_against_original_host`, `dialog_tunnel_validation_and_persistence` | COVERED |
| 5 | Connection form new/edit/delete/validation | e2e newConnection; ConnectionInterface.spec | `new_connection_via_dialog`, `edit_connection_updates_in_place`, `delete_connection_removes_row`, `validation_blocks_empty_save`, `connect_from_dialog_saves_and_connects` | COVERED |
| 6 | Saved connection persistence, 0600 file, corrupt fallback, old-store compat | appdb saved_connection / savedConnectionDefaults specs | `dialog_save_persists_connection`, `delete_connection_persists_removal`, `startup_loads_connections_and_next_id`, `missing_store_seeds_and_writes_file`, `store_round_trips_connections`, `saved_file_is_owner_only`, `corrupt_file_returns_none_without_panicking`, `old_store_file_without_group_loads` | COVERED |
| 7 | Connection form "Test connection" button | e2e newConnection "Test a Postgres connection" | No dialog-side async probe state; add via a dedicated test-probe action (outside this unit's cancel-only model/exec change) | OPEN: needs async dialog probe state + exec probe entry point; logged open item |
| 8 | Edit a saved connection and reconnect with the new values | e2e newConnection; ConnectionInterface edit flow | `live_edit_connection_and_reconnect_uses_new_values` | CLOSED THIS UNIT |
| 9 | Disconnect and reconnect the same connection | e2e connectionErrorHandling; core connect flow | `disconnect_closes_worker_and_reconnects` | COVERED |
| 10 | Switch between two saved connections (catalog/tree swap) | appdb/connectAction/ConnectionInterface connection switching | `live_switch_between_saved_connections_swaps_catalog_and_tree` | CLOSED THIS UNIT |
| 11 | Connection groups (flat sidebar sections) | folderTree / connection_folder specs | `groups_persist_and_render`, `old_store_file_without_group_loads` | COVERED |
| 12 | Nested connection folders and drag-order | connection_folder.spec (parent folders, move, cycle, reorder) | Flat groups only; no nested folder tree or ordering in `ConnectionConfig` | OPEN: requires nested folder model + reorder UI; logged open item |
| 13 | Saved connection read-only mode | savedConnectionReadOnly.spec, all.js Read Only Can't Write | No `readOnlyMode` flag / enforcement | OPEN: requires model flag + mutation rejection across exec paths; logged open item |
| 14 | Secrets encrypted at rest | saved_connection / security specs | Stored plaintext in 0600 JSON by existing decision (phase 2 open note) | OPEN: encryption-at-rest deferred (existing open item) |
| 15 | List user tables and views; filter system schemas | all.js list tables; postgres.spec schema tests | `catalog_loads_through_worker` | COVERED |
| 16 | Column types, nullability, primary keys, OID mapping | all.js column tests; postgres.spec "correct types" | `catalog_loads_through_worker`, `oid_constants_match_postgres_types`, `sql_value_from_live_row_maps_int_text_null_and_common_types`, `timestamp_formatting_handles_epochs_and_fractions` | COVERED |
| 17 | Empty database catalog renders an empty tree without breaking | postgres.spec selectTop empty shape; empty-db edge | `live_catalog_empty_database_shows_empty_tree_without_breaking` | CLOSED THIS UNIT |
| 18 | Same table name in different schemas is not collapsed | postgres.spec "Should not have duplicate tables for tables with the same name in different schemas" | `live_catalog_keeps_same_table_name_in_multiple_schemas_and_numeric_columns` | CLOSED THIS UNIT |
| 19 | Numeric/quoted result-column names survive queries | postgres.spec "Numeric names should still be pulled back in queries" | `live_catalog_keeps_same_table_name_in_multiple_schemas_and_numeric_columns` | CLOSED THIS UNIT |
| 20 | Table browser pagination, exact count, PK order, quoted identifiers | all.js table view/count/filter tests; postgres.spec quoted identifiers | `browse_table_paginates_through_worker`, `quote_ident_blocks_sql_injection` | COVERED |
| 21 | Empty table browse returns predictable empty page | all.js "selectTop on an empty table returns predictable shape" | `live_catalog_keeps_same_table_name_in_multiple_schemas_and_numeric_columns` | CLOSED THIS UNIT |
| 22 | Foreign-key discovery and ERD graph | postgres.spec FK tests; ERD paid scope in PLAN phase 7 | `erd_loads_foreign_keys_and_skips_multi_column_fks`, `erd_scene_builds_deterministic_cards_and_edges`, `erd_closes_back_to_browse` | COVERED |
| 23 | Composite foreign keys / FK actions in table relations | postgres.spec complex foreign key scenarios; all.js incoming keys with composite PK | Catalog deliberately skips multi-column FKs (phase 7 decision); actions not modeled | OPEN: requires composite FK model + relation UI; documented skip retained |
| 24 | Table indexes list | postgres.spec list indexes with info; all.js list indexes | Catalog loads relations/columns/FKs only; no index metadata/UI | OPEN: requires catalog query + model field + browse/table-info UI; logged open item |
| 25 | Table info inspector (triggers, partitions, relations, comments, create script, properties, generated columns) | postgres.spec partitions/comments/create script; tableinfo/*.spec; all.js triggers/properties | Not implemented | OPEN: requires new catalog/exec surfaces + inspector panel; logged open item |
| 26 | Table data filters/sorting/search (incl. ILIKE, filter types) | all.js column/table filter tests; BuilderFilter.spec | Browse supports count/PK ordering/pagination only | OPEN: needs filter/sort model + query builder; logged open item |
| 27 | DDL auto-refresh of schema tree after CREATE/DROP TABLE | e2e tableCreation "create a table and verify ... side bar" | Query runner does not reload catalog after DDL | OPEN: needs DDL-aware catalog reload event; logged open item |
| 28 | Run SELECT/DML/DDL with rows affected and error chain; worker survives errors | e2e queryExecution; all.js query tests | `live_query_runs_from_editor_into_results_grid`, `live_query_failure_reports_error_and_worker_keeps_serving`, `live_query_dml_reports_rows_affected_and_ddl_drops` | COVERED |
| 29 | Zero-row SELECT keeps column metadata | e2e queryExecution "valid query with no results" | `live_query_zero_row_select_keeps_column_metadata` | COVERED |
| 30 | Query tabs preserve editor/results; close picks neighbor; late replies dropped | CoreTabsClose / UnsavedConnectionTabs specs | `live_two_tabs_preserve_editor_and_results`, `close_tab_keeps_neighbor_active`, `late_reply_for_closed_tab_is_dropped` | COVERED |
| 31 | Cancel a running query and keep serving afterwards | all.js "query.cancel() should terminate a long-running query (A1.9)" | `live_cancel_query_terminates_long_running_query_and_worker_recovers`, `query_cancel_transitions`; `query-running` scene | CLOSED THIS UNIT |
| 32 | SQL syntax highlighting in editor | e2e queryExecution; codemirror specs | `CodeEditor.language("sql")` wiring; `query-results` / `autocomplete` scenes via a11y audit | COVERED |
| 33 | Autocomplete keywords, tables, columns, dot context, accept/dismiss | codemirror/completions.spec | `autocomplete_suggests_live_tables_and_accepts`, `autocomplete_suggests_live_columns_and_bare_columns`, `autocomplete_offers_keywords`, `autocomplete_dismiss_keeps_typing` | COVERED |
| 34 | Many-column result grid (>=30 columns) renders | all.js wide table/large result shapes | `live_query_many_columns_renders_result_grid` | CLOSED THIS UNIT |
| 35 | Result column click/reorder/selection | e2e queryResultPane | Grid renders columns/rows; no header click reorder | OPEN: needs TableState column reorder model/wiring; logged open item |
| 36 | Copy results to clipboard as TSV/Markdown/JSON | e2e copyResults; ResultTableClipboard.spec | File export exists; no clipboard/menu path | OPEN: rune stack has no clipboard surface wired; file export covers persistence |
| 37 | Multi-statement scripts / query splitter (comments, dollar quotes) | sql_tool.spec Query Splitter/Formatter; Postgres dollar-quoted bodies | Formatter handles multi-statement text; execution prepares one statement | OPEN: requires statement splitter + per-statement run/result aggregation; logged open item |
| 38 | SQL formatter (idempotent, strings/comments/dollar quotes/earthdistance operators) | sql_tool.spec Formatter; e2e editor shortcuts | `format_button_pretty_prints_active_editor`, `format_shortcut_pretty_prints_active_editor`, `messy_multi_statement_blob_formats_exactly`, `keywords_inside_strings_and_identifiers_stay_untouched`, `dollar_quoted_bodies_stay_untouched`, `parenthesized_subquery_indents_four_spaces`, `formatter_is_idempotent` | COVERED |
| 39 | Query history (dedup, cap, RFC3339 UTC, persist, click-to-load) | query_editor_timer/query_editor_poll specs; e2e savedQueryRestore context | `rfc3339_utc_formats_known_timestamps`, `history_dialog_click_loads_sql_into_editor`, `live_history_records_dedups_and_persists`, `history_round_trips_and_caps_at_limit`, `history_and_saved_files_are_owner_only` | COVERED |
| 40 | Saved queries (persist, load, delete) | saved_connection / queryImporter specs; e2e savedQueryRestore | `saved_queries_round_trip_and_delete`, `saved_queries_round_trip`, `query_folder`-equivalent not present | COVERED |
| 41 | Restore tabs/unsaved edits per saved connection after relaunch | e2e savedQueryRestore, tabConnectionScope; TransportOpenTab.spec | Tabs are in-memory only; not keyed per saved connection | OPEN: requires per-connection session persistence; logged open item |
| 42 | Explain plan detection/presentation | common/explain.spec | Results render as ordinary grid; no EXPLAIN detection/plan view | OPEN: presentation feature; logged open item |
| 43 | Dark and light theme accessibility | theme subsystem fits both; our app previously audited dark only | Dark: `accessibility_audit_passes_in_every_scene`; light: `accessibility_audit_passes_in_light_theme` | CLOSED THIS UNIT (light); dark COVERED |
| 44 | Cell editing with single PK, commit/rollback atomic, failure keeps dirty, views read-only | all.js data modification; ResultTable.spec | `live_cell_edit_commit_applies_pending_cells_atomically`, `live_cell_edit_rollback_discards_pending_cells`, `live_cell_edit_commit_failure_keeps_edits_dirty`, `live_view_browse_is_read_only`, `edit_set_dedups_set_cell_by_row_and_column` | COVERED |
| 45 | Add/delete row, toggle, mixed atomic rollback | all.js insert/delete data modification | `live_add_row_commit_inserts_row_and_refreshes_grid`, `live_delete_row_commit_removes_row`, `live_row_edits_commit_rolls_back_add_when_cell_edit_fails`, `live_delete_row_toggle_off_keeps_row` | COVERED |
| 46 | Composite primary-key editing and row identity | ResultTable.spec composite PK; all.js composite PK data modification | Only single-column PK tables editable; composite PK browse is read-only | OPEN: needs composite row identity in EditSet/exec; logged open item |
| 47 | Advanced Postgres types in results and edits (jsonb, arrays, enums, interval, binary) | postgres.spec arrays/enum/interval; jsonb.spec; TableTable jsonb tests | Scalar mapping covers bool/int/float/text/bytea/timestamp; jsonb/arrays/enums/interval fall back to text/unsupported for edits | OPEN: requires typed value mapping/serialization; logged open item |
| 48 | Manual transaction mode / per-tab transactions | all.js Manual Commit Mode suite | Queries auto-commit; no reserve-connection/transaction session model | OPEN: architectural model/exec change; logged open item |
| 49 | Export loaded grid to CSV/JSON/SQL/Excel | e2e exportResults; export formats csv/json/sql specs | `live_browse_export_csv_and_sql_replay`, `live_query_export_json_round_trip`, `csv_quotes_commas_quotes_and_newlines_with_crlf`, `json_round_trips_typed_values`, `sql_escapes_quotes_backslashes_bytes_and_identifiers`, `xlsx_starts_with_zip_signature` | COVERED |
| 50 | Streaming whole-table / multi-table export wizard with progress | ImportExportDatabase.spec; export.spec percentComplete/dedupedColumns | Exports the loaded page/result only, fully in memory; no wizard/progress | OPEN: architectural streaming export (existing phase 5 open note) |
| 51 | Duplicate result-column names in exports | export.spec dedupedColumns; uniqueColumnNames.spec | Result grid keys columns by index; export headers reuse names without dedupe | OPEN: needs duplicate-column naming policy in serializers; logged open item |
| 52 | CSV import wizard (delimiter, preview, mapping, target, one-transaction insert, row-numbered rollback) | e2e tableSideBar; import.spec; ImportExportDatabase.spec | `live_import_csv_inserts_rows_in_one_transaction`, `live_import_csv_failure_rolls_back_and_names_row`, `parses_quoted_fields_with_commas_quotes_and_newlines`, `parses_semicolon_delimited_file`, `parses_tab_delimited_file`, `empty_field_is_null_and_missing_column_is_dropped`, `counts_twelve_row_file_and_keeps_first_five` | COVERED |
| 53 | Streaming COPY import | ImportExportDatabase / large import coverage | CSV is read entirely into memory; no COPY path | OPEN: architectural streaming import (existing phase 5 open note) |
| 54 | ERD viewer (cards, directed edges, layout, close/back) | ERD paid scope in PLAN phase 7; postgres FK tests | `erd_scene_builds_deterministic_cards_and_edges`, `erd_closes_back_to_browse`, `erd_loads_foreign_keys_and_skips_multi_column_fks`; `erd` scene a11y dark+light | COVERED |
| 55 | Schema/table DDL designer (create/alter/drop/truncate/duplicate table, indexes, columns, FKs, comments) | all.js Alter/Drop/Truncate/Duplicate Table; SqlGenerator.spec; tableinfo specs | Not implemented; DDL possible through SQL editor only | OPEN: architectural DDL editor/generator; logged open item |
| 56 | Database management UI (create/drop databases, protect current) | all.js Create Database / DropDatabasesModal.spec; BasicDatabaseClient.dropDatabases | Not implemented | OPEN: architectural (connection-scoped server admin UI); logged open item |
| 57 | Backup and restore via pg_dump/pg_restore (formats, progress, file handling) | postgres_backup_client.spec; integration backup-clients | Not implemented (paid/Ultimate item in Beekeeper scope) | OPEN: architectural (external tool discovery + subprocess + progress UI); logged open item |
| 58 | Saved connection/query file import-export (JSON/SQL object import) | connectionImporter.spec, queryImporter.spec, ImportQueriesModal.spec | Not implemented | OPEN: JSON/SQL file portability not in PLAN phases; logged open item |
| 59 | Vim mode / editor keymap preferences | vimExCommands.spec, vimrc.spec | CodeEditor basic shortcuts only; no Vim mode | N/A: optional editor mode outside PLAN scope |
| 60 | Plugins and theme marketplace | PluginManager / theme tests, e2e privileged schemes | No plugin/theme marketplace; OpenCode theme tokens fixed by PLAN | N/A: fixed design-system theme, no Electron plugin runtime |
| 61 | Electron shell: window close prompts, native menus, privileged schemes, auto-update, MSI/ARM64 installer | e2e appLaunch/confirmWindowClose; WindowCloseGuard, updateManager, menu specs | Rune window/framework owns shell; no Electron | N/A: Electron-specific behaviour |
| 62 | Non-Postgres engines and dialect-specific tests (SQLite/MySQL/SQL Server/Oracle/Mongo/Redis/etc.) | integration clients for other engines | Postgres-only by PLAN decision | N/A: Postgres-only scope |
| 63 | Licenses, trials, SSO, team workspaces, cloud sync, AI assistant, telemetry/usage ranking | license specs, paidFeatures.spec, LicenseModule/AppLicenseExpiry specs | Single-user local client; no billing/cloud/SSO layer | N/A: PLAN scope is Postgres features, not commercial account infrastructure |
| 64 | Desktop security hardening of file manager/plugin loader/protocols/CLI auth | security/* exploit specs | No plugin loader, file manager, or remote protocol surface in this app | N/A: Electron/plugin attack surface absent |

## Gap accounting

- Audited candidate gaps from the kickoff: **6 real gaps** (edit-and-reconnect live
  verification, switching two saved connections, cancel running query, empty-database catalog,
  many-column result grid, dark/light theme a11y split). **All 6 were real; all 6 were closed in
  this unit** with live tests (plus one extra scenario test for same-name tables across schemas /
  empty-table browse / numeric column names, and one model transition test for cancel).
- **No architectural gap was silently dropped.** Open rows above map to the open items appended
  to `docs/decision-log.md` (streaming export/import already open, plus the new architectural
  opens: test-connection probe, nested folders, read-only mode, composite FKs, indexes/table
  info, filters/sorting, DDL refresh, column reorder, clipboard copy, multi-statement splitter,
  tab restore, explain presentation, composite-PK editing, advanced types, manual transactions,
  duplicate-column export naming, DDL designer, database management, backup/restore, object file
  import-export).
