//! Persistent worker-thread database executor.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use postgres::config::SslMode as PgSslMode;
use postgres::{CancelToken, Client, NoTls};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::AppEvent;
use crate::model::{
    Auth, BrowseEvent, BrowsePage, BrowseTarget, Catalog, CatalogEvent, CatalogSnapshot,
    ColumnEntry, ConnEvent, ConnectionConfig, ConnectionInfo, EditAction, EditOutcome,
    ForeignKey, QueryEvent, QueryResult, SchemaEntry, SslMode, SqlValue, TableEntry, TableKind,
    Tunnel, columns_from_statement, rows_from_pg,
};

const CATALOG_RELATIONS_SQL: &str = "SELECT n.nspname AS schema, c.relname AS name, c.relkind::text AS relkind FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r','v') AND n.nspname NOT IN ('pg_catalog','information_schema') AND n.nspname NOT LIKE 'pg_toast%' ORDER BY 1, 2";
const CATALOG_COLUMNS_SQL: &str = "SELECT n.nspname AS schema, c.relname AS table, a.attname AS column, format_type(a.atttypid, a.atttypmod) AS data_type, NOT a.attnotnull AS nullable, EXISTS (SELECT 1 FROM pg_constraint p WHERE p.conrelid = c.oid AND p.contype = 'p' AND a.attnum = ANY (p.conkey)) AS primary_key FROM pg_attribute a JOIN pg_class c ON a.attrelid = c.oid JOIN pg_namespace n ON c.relnamespace = n.oid WHERE c.relkind IN ('r','v') AND a.attnum > 0 AND NOT a.attisdropped AND n.nspname NOT IN ('pg_catalog','information_schema') AND n.nspname NOT LIKE 'pg_toast%' ORDER BY 1, 2, a.attnum";
const CATALOG_FOREIGN_KEYS_SQL: &str = "SELECT ns.nspname AS from_schema, cl.relname AS from_table, att.attname AS from_column, ns2.nspname AS to_schema, cl2.relname AS to_table, att2.attname AS to_column FROM pg_constraint con JOIN pg_class cl ON cl.oid = con.conrelid JOIN pg_namespace ns ON ns.oid = cl.relnamespace JOIN pg_class cl2 ON cl2.oid = con.confrelid JOIN pg_namespace ns2 ON ns2.oid = cl2.relnamespace JOIN pg_attribute att ON att.attrelid = cl.oid AND att.attnum = ANY (con.conkey) JOIN pg_attribute att2 ON att2.attrelid = cl2.oid AND att2.attnum = ANY (con.confkey) WHERE con.contype = 'f' AND array_length(con.conkey, 1) = 1 AND array_length(con.confkey, 1) = 1 ORDER BY 1, 2, 3, 4, 5, 6";

pub enum DbCommand {
    Shutdown,
    LoadCatalog,
    Browse {
        target: BrowseTarget,
        columns: Vec<String>,
        order_by: Option<String>,
        offset: u64,
        limit: u64,
    },
    Execute {
        tab: u64,
        generation: u64,
        sql: String,
    },
    ApplyEdits {
        target: BrowseTarget,
        pk_column: String,
        edits: Vec<EditAction>,
    },
    ImportCsv {
        target: BrowseTarget,
        columns: Vec<String>,
        rows: Vec<Vec<SqlValue>>,
    },
}

pub struct DbHandle {
    commands: Sender<DbCommand>,
    cancel_token: Arc<Mutex<Option<CancelToken>>>,
    config: ConnectionConfig,
}

impl DbHandle {
    pub fn shutdown(&self) {
        let _ = self.commands.send(DbCommand::Shutdown);
    }

    pub fn load_catalog(&self) {
        let _ = self.commands.send(DbCommand::LoadCatalog);
    }

    pub fn browse(
        &self,
        target: BrowseTarget,
        columns: Vec<String>,
        order_by: Option<String>,
        offset: u64,
        limit: u64,
    ) {
        let _ = self.commands.send(DbCommand::Browse {
            target,
            columns,
            order_by,
            offset,
            limit,
        });
    }

    pub fn execute(&self, tab: u64, generation: u64, sql: String) {
        let _ = self
            .commands
            .send(DbCommand::Execute { tab, generation, sql });
    }

    /// Asks the server to cancel the in-flight query without blocking the UI.
    pub fn cancel(&self) {
        let slot = Arc::clone(&self.cancel_token);
        let config = self.config.clone();
        thread::spawn(move || {
            let token = match slot.lock() {
                Ok(guard) => guard.clone(),
                Err(_) => return,
            };
            let Some(token) = token else { return };
            let _ = cancel_with_token(&token, &config);
        });
    }

    pub fn apply_edits(
        &self,
        target: BrowseTarget,
        pk_column: String,
        edits: Vec<EditAction>,
    ) {
        let _ = self.commands.send(DbCommand::ApplyEdits {
            target,
            pk_column,
            edits,
        });
    }

    pub fn import_csv(
        &self,
        target: BrowseTarget,
        columns: Vec<String>,
        rows: Vec<Vec<SqlValue>>,
    ) {
        let _ = self.commands.send(DbCommand::ImportCsv {
            target,
            columns,
            rows,
        });
    }
}

/// Connects on a dedicated thread, owns the client, and serves commands until shut down.
pub fn spawn_worker(
    config: ConnectionConfig,
    events: Sender<AppEvent>,
    waker: Option<rune::Waker>,
) -> DbHandle {
    let (commands_tx, commands_rx) = mpsc::channel();
    let cancel_token: Arc<Mutex<Option<CancelToken>>> = Arc::new(Mutex::new(None));
    let thread_cancel = Arc::clone(&cancel_token);
    let thread_events = events.clone();
    let thread_config = config.clone();
    let thread_waker = waker.clone();
    let spawned = thread::Builder::new()
        .name("grimo-db-worker".into())
        .spawn(move || match connect_worker_client(&thread_config) {
            Ok((mut client, info, tunnel)) => {
                let _tunnel = tunnel;
                if let Ok(mut slot) = thread_cancel.lock() {
                    *slot = Some(client.cancel_token());
                }
                send_event(
                    &thread_events,
                    AppEvent::Conn(ConnEvent::Connected(info)),
                    &thread_waker,
                );
                loop {
                    match commands_rx.recv() {
                        Ok(DbCommand::Shutdown) | Err(_) => break,
                        Ok(DbCommand::LoadCatalog) => {
                            let event = match load_catalog(&mut client, &thread_config) {
                                Ok(snapshot) => {
                                    AppEvent::Catalog(CatalogEvent::Loaded(snapshot))
                                }
                                Err(message) => AppEvent::Catalog(CatalogEvent::Failed(message)),
                            };
                            send_event(&thread_events, event, &thread_waker);
                        }
                        Ok(DbCommand::Browse {
                            target,
                            columns,
                            order_by,
                            offset,
                            limit,
                        }) => {
                            let event = match load_page(
                                &mut client,
                                &thread_config,
                                &target,
                                &columns,
                                order_by.as_deref(),
                                offset,
                                limit,
                            ) {
                                Ok(page) => {
                                    AppEvent::Browse(BrowseEvent::Loaded(target, offset, page))
                                }
                                Err(message) => {
                                    AppEvent::Browse(BrowseEvent::Failed(target, offset, message))
                                }
                            };
                            send_event(&thread_events, event, &thread_waker);
                        }
                        Ok(DbCommand::Execute {
                            tab,
                            generation,
                            sql,
                        }) => {
                            let event = match execute_sql(&mut client, &thread_config, &sql) {
                                Ok(result) => {
                                    AppEvent::Query(tab, generation, QueryEvent::Finished(result))
                                }
                                Err(message) => {
                                    AppEvent::Query(tab, generation, QueryEvent::Failed(message))
                                }
                            };
                            send_event(&thread_events, event, &thread_waker);
                        }
                        Ok(DbCommand::ApplyEdits {
                            target,
                            pk_column,
                            edits,
                        }) => {
                            let outcome = apply_edits(
                                &mut client,
                                &thread_config,
                                &target,
                                &pk_column,
                                &edits,
                            );
                            send_event(
                                &thread_events,
                                AppEvent::Edit(outcome),
                                &thread_waker,
                            );
                        }
                        Ok(DbCommand::ImportCsv {
                            target,
                            columns,
                            rows,
                        }) => {
                            let outcome =
                                import_csv(&mut client, &thread_config, &target, &columns, &rows);
                            send_event(
                                &thread_events,
                                AppEvent::Import(outcome),
                                &thread_waker,
                            );
                        }
                    }
                }
                drop(client);
            }
            Err(event) => send_event(&thread_events, AppEvent::Conn(event), &thread_waker),
        });
    if let Err(err) = spawned {
        send_event(
            &events,
            AppEvent::Conn(ConnEvent::Failed(format!(
                "could not start connection worker: {err}"
            ))),
            &waker,
        );
    }
    DbHandle {
        commands: commands_tx,
        cancel_token,
        config,
    }
}

fn send_event(events: &Sender<AppEvent>, event: AppEvent, waker: &Option<rune::Waker>) {
    let _ = events.send(event);
    if let Some(wake) = waker.clone() {
        let _ = catch_unwind(AssertUnwindSafe(|| wake()));
    }
}

fn load_catalog(
    client: &mut Client,
    config: &ConnectionConfig,
) -> Result<CatalogSnapshot, String> {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<CatalogSnapshot, String> {
        let relations = client
            .query(CATALOG_RELATIONS_SQL, &[])
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        let columns = client
            .query(CATALOG_COLUMNS_SQL, &[])
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        let foreign_keys = client
            .query(CATALOG_FOREIGN_KEYS_SQL, &[])
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        Ok(CatalogSnapshot {
            catalog: build_catalog(&relations, &columns),
            foreign_keys: build_foreign_keys(&foreign_keys),
        })
    }));
    match outcome {
        Ok(result) => result,
        Err(_) => Err("catalog worker panicked".into()),
    }
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn browse_queries(
    schema: &str,
    name: &str,
    columns: &[String],
    order_by: Option<&str>,
) -> (String, String) {
    let relation = format!("{}.{}", quote_ident(schema), quote_ident(name));
    let count_sql = format!("SELECT count(*) FROM {relation}");
    let selected = if columns.is_empty() {
        "*".to_string()
    } else {
        columns
            .iter()
            .map(|column| quote_ident(column))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut select_sql = format!("SELECT {selected} FROM {relation}");
    if let Some(column) = order_by {
        select_sql.push_str(" ORDER BY ");
        select_sql.push_str(&quote_ident(column));
    }
    select_sql.push_str(" LIMIT $1 OFFSET $2");
    (count_sql, select_sql)
}

fn execute_sql(
    client: &mut Client,
    config: &ConnectionConfig,
    sql: &str,
) -> Result<QueryResult, String> {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<QueryResult, String> {
        let statement = client
            .prepare(sql)
            .map_err(|err| redact_error(&err, config))?;
        let columns = columns_from_statement(&statement);
        let started = Instant::now();
        if columns.is_empty() {
            let affected = client
                .execute(&statement, &[])
                .map_err(|err| redact_error(&err, config))?;
            let execution_ms = started.elapsed().as_secs_f64() * 1e3;
            Ok(QueryResult::from_parts(
                Vec::new(),
                Vec::new(),
                affected,
                execution_ms,
            ))
        } else {
            let rows = client
                .query(&statement, &[])
                .map_err(|err| redact_error(&err, config))?;
            let execution_ms = started.elapsed().as_secs_f64() * 1e3;
            Ok(QueryResult::from_parts(
                columns,
                rows_from_pg(&rows),
                rows.len() as u64,
                execution_ms,
            ))
        }
    }));
    match outcome {
        Ok(result) => result,
        Err(_) => Err("query worker panicked".into()),
    }
}

fn load_page(
    client: &mut Client,
    config: &ConnectionConfig,
    target: &BrowseTarget,
    columns: &[String],
    order_by: Option<&str>,
    offset: u64,
    limit: u64,
) -> Result<BrowsePage, String> {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<BrowsePage, String> {
        let (count_sql, select_sql) =
            browse_queries(&target.schema, &target.name, columns, order_by);
        let total: i64 = client
            .query_one(&count_sql, &[])
            .map_err(|err| redact_credentials(&err.to_string(), config))?
            .get(0);
        let started = Instant::now();
        let rows = client
            .query(&select_sql, &[&(limit as i64), &(offset as i64)])
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        let execution_ms = started.elapsed().as_secs_f64() * 1e3;
        let result = QueryResult::from_pg_rows(&rows, rows.len() as u64, execution_ms);
        Ok(BrowsePage {
            result,
            total_rows: total.max(0) as u64,
        })
    }));
    match outcome {
        Ok(result) => result,
        Err(_) => Err("browse worker panicked".into()),
    }
}

enum SqlParam<'a> {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(&'a String),
    Bytes(&'a Vec<u8>),
    NullText,
}

static NULL_TEXT: Option<String> = None;

impl<'a> SqlParam<'a> {
    fn new(value: &'a SqlValue) -> Self {
        match value {
            SqlValue::Int(value) => SqlParam::Int(*value),
            SqlValue::Float(value) => SqlParam::Float(*value),
            SqlValue::Bool(value) => SqlParam::Bool(*value),
            SqlValue::Text(value) | SqlValue::Other(value) => SqlParam::Text(value),
            SqlValue::Bytes(value) => SqlParam::Bytes(value),
            SqlValue::Null => SqlParam::NullText,
        }
    }

    fn as_sql(&self) -> &(dyn postgres::types::ToSql + Sync) {
        match self {
            SqlParam::Int(value) => value,
            SqlParam::Float(value) => value,
            SqlParam::Bool(value) => value,
            SqlParam::Text(value) => value,
            SqlParam::Bytes(value) => value,
            SqlParam::NullText => &NULL_TEXT,
        }
    }
}

fn execute_edit(
    tx: &mut postgres::Transaction<'_>,
    relation: &str,
    pk_ident: &str,
    edit: &EditAction,
) -> Result<(), postgres::Error> {
    match edit {
        EditAction::SetCell {
            row_pk,
            column,
            new_value,
        } => {
            let sql = format!(
                "UPDATE {relation} SET {} = $1 WHERE {pk_ident} = $2",
                quote_ident(column)
            );
            let new_param = SqlParam::new(new_value);
            let pk_param = SqlParam::new(row_pk);
            tx.execute(sql.as_str(), &[new_param.as_sql(), pk_param.as_sql()])?;
        }
        EditAction::DeleteRow { row_pk } => {
            let sql = format!("DELETE FROM {relation} WHERE {pk_ident} = $1");
            let pk_param = SqlParam::new(row_pk);
            tx.execute(sql.as_str(), &[pk_param.as_sql()])?;
        }
        EditAction::AddRow { values } => {
            if values.is_empty() {
                tx.execute(
                    format!("INSERT INTO {relation} DEFAULT VALUES").as_str(),
                    &[],
                )?;
            } else {
                let columns = values
                    .iter()
                    .map(|(column, _)| quote_ident(column))
                    .collect::<Vec<_>>()
                    .join(", ");
                let placeholders = (1..=values.len())
                    .map(|index| format!("${index}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!("INSERT INTO {relation} ({columns}) VALUES ({placeholders})");
                let params: Vec<SqlParam> = values
                    .iter()
                    .map(|(_, value)| SqlParam::new(value))
                    .collect();
                let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                    params.iter().map(|param| param.as_sql()).collect();
                tx.execute(sql.as_str(), &refs)?;
            }
        }
    }
    Ok(())
}

fn apply_edits(
    client: &mut Client,
    config: &ConnectionConfig,
    target: &BrowseTarget,
    pk_column: &str,
    edits: &[EditAction],
) -> EditOutcome {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> EditOutcome {
        if edits.is_empty() {
            return EditOutcome::Clean;
        }
        let relation = format!(
            "{}.{}",
            quote_ident(&target.schema),
            quote_ident(&target.name)
        );
        let pk_ident = quote_ident(pk_column);
        let mut tx = match client.transaction() {
            Ok(tx) => tx,
            Err(err) => {
                return EditOutcome::Applied {
                    committed: 0,
                    failed: Some(redact_error(&err, config)),
                };
            }
        };
        let run = |tx: &mut postgres::Transaction<'_>| -> Result<usize, postgres::Error> {
            let mut committed = 0usize;
            for edit in edits {
                if matches!(edit, EditAction::SetCell { .. }) {
                    execute_edit(tx, &relation, &pk_ident, edit)?;
                    committed += 1;
                }
            }
            for edit in edits {
                if matches!(edit, EditAction::DeleteRow { .. }) {
                    execute_edit(tx, &relation, &pk_ident, edit)?;
                    committed += 1;
                }
            }
            for edit in edits {
                if matches!(edit, EditAction::AddRow { .. }) {
                    execute_edit(tx, &relation, &pk_ident, edit)?;
                    committed += 1;
                }
            }
            Ok(committed)
        };
        let committed = match run(&mut tx) {
            Ok(committed) => committed,
            Err(err) => {
                let message = redact_error(&err, config);
                let _ = tx.rollback();
                return EditOutcome::Applied {
                    committed: 0,
                    failed: Some(message),
                };
            }
        };
        match tx.commit() {
            Ok(()) => EditOutcome::Applied {
                committed,
                failed: None,
            },
            Err(err) => EditOutcome::Applied {
                committed: 0,
                failed: Some(redact_error(&err, config)),
            },
        }
    }));
    match outcome {
        Ok(outcome) => outcome,
        Err(_) => EditOutcome::Applied {
            committed: 0,
            failed: Some("edit worker panicked".into()),
        },
    }
}

fn import_csv(
    client: &mut Client,
    config: &ConnectionConfig,
    target: &BrowseTarget,
    columns: &[String],
    rows: &[Vec<SqlValue>],
) -> EditOutcome {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> EditOutcome {
        if columns.is_empty() {
            return EditOutcome::Applied {
                committed: 0,
                failed: Some("no columns to import".into()),
            };
        }
        let relation = format!(
            "{}.{}",
            quote_ident(&target.schema),
            quote_ident(&target.name)
        );
        let column_list = columns
            .iter()
            .map(|column| quote_ident(column))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = (1..=columns.len())
            .map(|index| format!("${index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("INSERT INTO {relation} ({column_list}) VALUES ({placeholders})");
        let mut tx = match client.transaction() {
            Ok(tx) => tx,
            Err(err) => {
                return EditOutcome::Applied {
                    committed: 0,
                    failed: Some(redact_error(&err, config)),
                };
            }
        };
        let mut committed = 0usize;
        for (index, row) in rows.iter().enumerate() {
            if row.len() != columns.len() {
                let _ = tx.rollback();
                return EditOutcome::Applied {
                    committed: 0,
                    failed: Some(format!(
                        "row {}: expected {} values, got {}",
                        index + 1,
                        columns.len(),
                        row.len()
                    )),
                };
            }
            let params: Vec<SqlParam> = row.iter().map(SqlParam::new).collect();
            let refs: Vec<&(dyn postgres::types::ToSql + Sync)> =
                params.iter().map(|param| param.as_sql()).collect();
            match tx.execute(sql.as_str(), &refs) {
                Ok(_) => committed += 1,
                Err(err) => {
                    let message = format!("row {}: {}", index + 1, redact_error(&err, config));
                    let _ = tx.rollback();
                    return EditOutcome::Applied {
                        committed: 0,
                        failed: Some(message),
                    };
                }
            }
        }
        match tx.commit() {
            Ok(()) => EditOutcome::Applied {
                committed,
                failed: None,
            },
            Err(err) => EditOutcome::Applied {
                committed: 0,
                failed: Some(redact_error(&err, config)),
            },
        }
    }));
    match outcome {
        Ok(outcome) => outcome,
        Err(_) => EditOutcome::Applied {
            committed: 0,
            failed: Some("import worker panicked".into()),
        },
    }
}

fn build_catalog(relations: &[postgres::Row], columns: &[postgres::Row]) -> Catalog {
    let mut catalog: Catalog = Vec::new();
    let mut schema_indexes: HashMap<String, usize> = HashMap::new();
    let mut table_indexes: HashMap<(String, String), (usize, usize)> = HashMap::new();
    for row in relations {
        let schema_name: String = row.get("schema");
        let name: String = row.get("name");
        let relkind: String = row.get("relkind");
        let kind = match relkind.as_str() {
            "r" => TableKind::Table,
            "v" => TableKind::View,
            _ => continue,
        };
        let schema_idx = *schema_indexes
            .entry(schema_name.clone())
            .or_insert_with(|| {
                catalog.push(SchemaEntry {
                    name: schema_name.clone(),
                    tables: Vec::new(),
                });
                catalog.len() - 1
            });
        let table_idx = catalog[schema_idx].tables.len();
        catalog[schema_idx].tables.push(TableEntry {
            name: name.clone(),
            kind,
            columns: Vec::new(),
        });
        table_indexes.insert((schema_name, name), (schema_idx, table_idx));
    }
    for row in columns {
        let schema_name: String = row.get("schema");
        let table_name: String = row.get("table");
        let Some(&(schema_idx, table_idx)) = table_indexes.get(&(schema_name, table_name)) else {
            continue;
        };
        let column = ColumnEntry {
            name: row.get("column"),
            data_type: row.get("data_type"),
            nullable: row.get("nullable"),
            primary_key: row.get("primary_key"),
        };
        catalog[schema_idx].tables[table_idx].columns.push(column);
    }
    catalog
}

fn build_foreign_keys(rows: &[postgres::Row]) -> Vec<ForeignKey> {
    let mut foreign_keys: Vec<ForeignKey> = rows
        .iter()
        .map(|row| ForeignKey {
            from_schema: row.get("from_schema"),
            from_table: row.get("from_table"),
            from_column: row.get("from_column"),
            to_schema: row.get("to_schema"),
            to_table: row.get("to_table"),
            to_column: row.get("to_column"),
        })
        .collect();
    foreign_keys.sort_by(|a, b| {
        (
            &a.from_schema,
            &a.from_table,
            &a.from_column,
            &a.to_schema,
            &a.to_table,
            &a.to_column,
        )
            .cmp(&(
                &b.from_schema,
                &b.from_table,
                &b.from_column,
                &b.to_schema,
                &b.to_table,
                &b.to_column,
            ))
    });
    foreign_keys
}

enum TlsPlan {
    Disable,
    Prefer(MakeRustlsConnect),
    Require(MakeRustlsConnect),
    VerifyFull(MakeRustlsConnect),
}

/// libpq "require" semantics: encrypt the session without checking the server certificate.
#[derive(Debug)]
struct AcceptAnyServerCert {
    schemes: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.schemes)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.schemes)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes.supported_schemes()
    }
}

#[allow(deprecated)]
fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn unverified_client_config() -> Result<ClientConfig, String> {
    let provider = crypto_provider();
    let verifier = Arc::new(AcceptAnyServerCert {
        schemes: provider.signature_verification_algorithms,
    });
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|err| redact_tls_error(&err))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(config)
}

fn verified_client_config(ca_bundle: Option<&str>) -> Result<ClientConfig, String> {
    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    if !native.certs.is_empty() {
        roots.add_parsable_certificates(native.certs);
    }
    if roots.is_empty() {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    if let Some(bundle) = ca_bundle.filter(|path| !path.is_empty()) {
        add_ca_bundle(&mut roots, bundle)?;
    }
    let config = ClientConfig::builder_with_provider(Arc::new(crypto_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|err| redact_tls_error(&err))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(config)
}

fn add_ca_bundle(roots: &mut RootCertStore, path: &str) -> Result<(), String> {
    let file = File::open(path).map_err(|err| format!("could not read CA bundle {path}: {err}"))?;
    let mut reader = BufReader::new(file);
    let mut added = 0usize;
    for cert in rustls_pemfile::certs(&mut reader) {
        let cert = cert.map_err(|err| format!("invalid CA bundle {path}: {err}"))?;
        roots
            .add(cert)
            .map_err(|err| format!("invalid CA certificate in {path}: {err}"))?;
        added += 1;
    }
    if added == 0 {
        return Err(format!("no certificates found in CA bundle {path}"));
    }
    Ok(())
}

fn redact_tls_error(err: &rustls::Error) -> String {
    format!("invalid TLS configuration: {err}")
}

fn ca_bundle_from_env() -> Option<String> {
    std::env::var("GRIMO_CA_BUNDLE")
        .ok()
        .filter(|path| !path.is_empty())
}

fn make_tls(config: &ConnectionConfig) -> Result<TlsPlan, String> {
    make_tls_with_bundle(config, ca_bundle_from_env().as_deref())
}

fn make_tls_with_bundle(
    config: &ConnectionConfig,
    ca_bundle: Option<&str>,
) -> Result<TlsPlan, String> {
    match config.ssl {
        SslMode::Disable => Ok(TlsPlan::Disable),
        SslMode::Prefer => Ok(TlsPlan::Prefer(MakeRustlsConnect::new(
            unverified_client_config()?,
        ))),
        SslMode::Require => Ok(TlsPlan::Require(MakeRustlsConnect::new(
            unverified_client_config()?,
        ))),
        SslMode::VerifyFull => Ok(TlsPlan::VerifyFull(MakeRustlsConnect::new(
            verified_client_config(ca_bundle)?,
        ))),
    }
}

fn pg_config(
    config: &ConnectionConfig,
    ssl_mode: PgSslMode,
    sni_host: Option<&str>,
) -> Result<postgres::Config, String> {
    let mut named = config.clone();
    if let Some(host) = sni_host {
        named.host = host.to_string();
    }
    let url = named.url();
    let base = url
        .split_once("?sslmode=")
        .map(|(base, _)| base)
        .unwrap_or(url.as_str());
    let mut pg = base
        .parse::<postgres::Config>()
        .map_err(|err| redact_credentials(&err.to_string(), &named))?;
    pg.ssl_mode(ssl_mode);
    if sni_host.is_some() {
        pg.hostaddr(Ipv4Addr::LOCALHOST.into());
    }
    Ok(pg)
}

fn connect_with_plan(
    config: &ConnectionConfig,
    plan: TlsPlan,
    sni_host: Option<&str>,
) -> Result<Client, String> {
    match plan {
        TlsPlan::Disable => {
            let pg = pg_config(config, PgSslMode::Disable, sni_host)?;
            pg.connect(NoTls).map_err(|err| redact_error(&err, config))
        }
        TlsPlan::Require(connector) | TlsPlan::VerifyFull(connector) => {
            let pg = pg_config(config, PgSslMode::Require, sni_host)?;
            pg.connect(connector).map_err(|err| redact_error(&err, config))
        }
        TlsPlan::Prefer(connector) => {
            let pg = pg_config(config, PgSslMode::Require, sni_host)?;
            match pg.connect(connector) {
                Ok(client) => Ok(client),
                Err(tls_err) if tls_err.as_db_error().is_some() => {
                    Err(redact_error(&tls_err, config))
                }
                Err(_) => {
                    let plain = pg_config(config, PgSslMode::Disable, sni_host)?;
                    plain
                        .connect(NoTls)
                        .map_err(|err| redact_error(&err, config))
                }
            }
        }
    }
}

fn cancel_with_token(token: &CancelToken, config: &ConnectionConfig) -> Result<(), String> {
    let outcome = catch_unwind(AssertUnwindSafe(|| match config.ssl {
        SslMode::Disable => token
            .cancel_query(NoTls)
            .map_err(|err| redact_error(&err, config)),
        SslMode::Prefer | SslMode::Require => {
            let connector = MakeRustlsConnect::new(unverified_client_config()?);
            token
                .cancel_query(connector)
                .map_err(|err| redact_error(&err, config))
        }
        SslMode::VerifyFull => {
            let connector = MakeRustlsConnect::new(verified_client_config(
                ca_bundle_from_env().as_deref(),
            )?);
            token
                .cancel_query(connector)
                .map_err(|err| redact_error(&err, config))
        }
    }));
    match outcome {
        Ok(result) => result,
        Err(_) => Err("cancel worker panicked".into()),
    }
}

pub(crate) fn connect_worker_client(
    config: &ConnectionConfig,
) -> Result<(Client, ConnectionInfo, Option<TunnelHandle>), ConnEvent> {
    connect_worker_client_planned(config, make_tls(config))
}

#[cfg(test)]
pub(crate) fn connect_worker_client_with_bundle(
    config: &ConnectionConfig,
    ca_bundle: Option<&str>,
) -> Result<(Client, ConnectionInfo, Option<TunnelHandle>), ConnEvent> {
    connect_worker_client_planned(config, make_tls_with_bundle(config, ca_bundle))
}

fn connect_worker_client_planned(
    config: &ConnectionConfig,
    plan: Result<TlsPlan, String>,
) -> Result<(Client, ConnectionInfo, Option<TunnelHandle>), ConnEvent> {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let plan = plan.map_err(|err| redact_credentials(&err, config))?;
        let (effective, sni_host, tunnel) = match &config.tunnel {
            Some(tunnel) => {
                let handle = spawn_tunnel(tunnel, config)
                    .map_err(|err| redact_credentials(&err, config))?;
                let local_port = handle.local_port;
                let mut effective = config.clone();
                effective.host = "127.0.0.1".into();
                effective.port = local_port;
                (effective, Some(config.host.clone()), Some(handle))
            }
            None => (config.clone(), None, None),
        };
        let mut client = connect_with_plan(&effective, plan, sni_host.as_deref())?;
        let row = client
            .query_one("SELECT version()", &[])
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        let server_version: String = row.get(0);
        Ok::<(Client, String, Option<TunnelHandle>), String>((client, server_version, tunnel))
    }));
    match outcome {
        Ok(Ok((client, server_version, tunnel))) => Ok((
            client,
            ConnectionInfo {
                config: config.clone(),
                server_version,
            },
            tunnel,
        )),
        Ok(Err(message)) => Err(ConnEvent::Failed(message)),
        Err(_) => Err(ConnEvent::Failed("connection worker panicked".into())),
    }
}

pub struct TunnelHandle {
    child: Child,
    local_port: u16,
    #[allow(dead_code)]
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_reader: Option<thread::JoinHandle<()>>,
}

impl Drop for TunnelHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
    }
}

/// Picks a port by binding 127.0.0.1:0 and dropping the listener. There is a small
/// race before ssh binds the same port; ssh's ExitOnForwardFailure turns a stolen
/// port into an exit that spawn_tunnel reports.
fn pick_local_port() -> Result<u16, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|err| format!("could not pick local tunnel port: {err}"))?;
    let port = listener
        .local_addr()
        .map_err(|err| format!("could not read local tunnel port: {err}"))?
        .port();
    drop(listener);
    Ok(port)
}

fn expand_home(path: &str) -> PathBuf {
    if path == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(path));
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

fn ssh_stderr(stderr: &Arc<Mutex<Vec<u8>>>) -> String {
    let guard = match stderr.lock() {
        Ok(guard) => guard,
        Err(_) => return String::new(),
    };
    let text = String::from_utf8_lossy(&guard);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!(": {trimmed}")
    }
}

fn spawn_tunnel(tunnel: &Tunnel, config: &ConnectionConfig) -> Result<TunnelHandle, String> {
    let Tunnel::Ssh {
        host,
        port,
        user,
        key_path,
    } = tunnel;
    let local_port = pick_local_port()?;
    let identity = expand_home(key_path);
    let mut child = Command::new("ssh")
        .arg("-N")
        .arg("-L")
        .arg(format!(
            "127.0.0.1:{local_port}:{}:{}",
            config.host, config.port
        ))
        .arg("-p")
        .arg(port.to_string())
        .arg("-i")
        .arg(&identity)
        .arg("-o")
        .arg("ExitOnForwardFailure=yes")
        .arg("-o")
        .arg("StrictHostKeyChecking=accept-new")
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("IdentitiesOnly=yes")
        .arg(format!("{user}@{host}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("could not start ssh tunnel to {host}: {err}"))?;
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let mut pipe = child
        .stderr
        .take()
        .ok_or_else(|| "ssh stderr pipe unavailable".to_string())?;
    let reader_buf = Arc::clone(&stderr);
    let reader = thread::spawn(move || {
        let mut chunk = [0u8; 1024];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut guard) = reader_buf.lock() {
                        guard.extend_from_slice(&chunk[..n]);
                    }
                }
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, local_port));
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let _ = reader.join();
            let detail = ssh_stderr(&stderr);
            return Err(format!(
                "ssh tunnel to {host} exited before the local port opened ({status}){detail}"
            ));
        }
        if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            let detail = ssh_stderr(&stderr);
            return Err(format!(
                "ssh tunnel to {host} did not open local port {local_port} within 10s{detail}"
            ));
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(TunnelHandle {
        child,
        local_port,
        stderr,
        stderr_reader: Some(reader),
    })
}

fn redact_error(err: &postgres::Error, config: &ConnectionConfig) -> String {
    let mut message = err.to_string();
    let mut source = std::error::Error::source(err);
    while let Some(next) = source {
        let text = next.to_string();
        if !text.is_empty() && !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        source = next.source();
    }
    redact_credentials(&message, config)
}

fn redact_credentials(message: &str, config: &ConnectionConfig) -> String {
    let mut redacted = message.replace(&config.url(), "postgres://***");
    let Auth::Password(password) = &config.auth;
    if !password.is_empty() {
        redacted = redacted.replace(password.as_str(), "***");
    }
    redacted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ConnId, SslMode};

    fn sample_config() -> ConnectionConfig {
        ConnectionConfig {
            id: ConnId(1),
            name: "Local test".into(),
            host: "localhost".into(),
            port: 5433,
            user: "grimo".into(),
            auth: Auth::Password("s3cret".into()),
            database: "grimo_test".into(),
            ssl: SslMode::Prefer,
            tunnel: None,
            group: None,
        }
    }

    #[test]
    fn quote_ident_blocks_sql_injection() {
        assert_eq!(quote_ident("plain"), "\"plain\"");
        let hostile = "x\"; DROP TABLE t; --";
        let quoted = quote_ident(hostile);
        assert_eq!(quoted, "\"x\"\"; DROP TABLE t; --\"");
        assert!(quoted.starts_with('"') && quoted.ends_with('"'));
        assert!(quoted.contains("\"\""));
        assert!(!quoted.contains("\"x\"; DROP"));

        let (count_sql, select_sql) =
            browse_queries(hostile, hostile, &vec![hostile.to_string()], Some(hostile));
        for sql in [&count_sql, &select_sql] {
            assert!(!sql.contains("\"x\"; DROP"), "unquoted identifier in {sql}");
        }
        assert_eq!(
            count_sql,
            "SELECT count(*) FROM \"x\"\"; DROP TABLE t; --\".\"x\"\"; DROP TABLE t; --\""
        );
        assert!(select_sql.starts_with(
            "SELECT \"x\"\"; DROP TABLE t; --\" FROM \"x\"\"; DROP TABLE t; --\".\"x\"\"; DROP TABLE t; --\" ORDER BY \"x\"\"; DROP TABLE t; --\" LIMIT $1 OFFSET $2"
        ));
    }

    #[test]
    fn redacts_password_from_connection_errors() {
        let config = sample_config();
        let message = format!("failed to reach {} with password s3cret", config.url());
        let redacted = redact_credentials(&message, &config);
        assert!(!redacted.contains("s3cret"), "password leaked: {redacted}");
        assert!(!redacted.contains(&config.url()), "url leaked: {redacted}");
    }
}
