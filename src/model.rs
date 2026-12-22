#![allow(dead_code)] // Phase 1 lands the domain model before the UI consumes it.

use postgres::types::FromSql;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// Connection configuration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ConnId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Auth {
    Password(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SslMode {
    Disable,
    Prefer,
    Require,
    VerifyFull,
}

impl SslMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            SslMode::Disable => "disable",
            SslMode::Prefer => "prefer",
            SslMode::Require => "require",
            SslMode::VerifyFull => "verify-full",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tunnel {
    Ssh {
        host: String,
        port: u16,
        user: String,
        key_path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: ConnId,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
    pub database: String,
    pub ssl: SslMode,
    pub tunnel: Option<Tunnel>,
    #[serde(default)]
    pub group: Option<String>,
}

impl ConnectionConfig {
    pub fn url(&self) -> String {
        let mut url = String::from("postgres://");
        url.push_str(&encode_component(&self.user));
        let Auth::Password(password) = &self.auth;
        url.push(':');
        url.push_str(&encode_component(password));
        url.push('@');
        url.push_str(&self.host);
        url.push(':');
        url.push_str(&self.port.to_string());
        url.push('/');
        url.push_str(&encode_component(&self.database));
        url.push_str("?sslmode=");
        url.push_str(self.ssl.as_str());
        url
    }
}

fn encode_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub config: ConnectionConfig,
    pub server_version: String,
}

// ---------------------------------------------------------------------------
// Effects
// ---------------------------------------------------------------------------

/// Side effects emitted by a state-machine `step`. The caller executes `actions` in order and
/// feeds the outcome back as the next event. `log` records ignored events and diagnostics.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Effects {
    pub actions: Vec<Action>,
    pub log: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Connect(ConnectionConfig),
    Disconnect,
    Execute(String),
    Cancel,
}

impl Effects {
    fn send(action: Action) -> Self {
        Self {
            actions: vec![action],
            log: Vec::new(),
        }
    }

    fn quiet() -> Self {
        Self::default()
    }

    fn ignored(state: &str, event: &str) -> Self {
        Self {
            actions: Vec::new(),
            log: vec![format!("ignored {event} in state {state}")],
        }
    }
}

// ---------------------------------------------------------------------------
// Connection state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected(ConnectionInfo),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnEvent {
    RequestConnect(ConnectionConfig),
    Connected(ConnectionInfo),
    Failed(String),
    RequestDisconnect,
    Disconnected,
}

impl ConnectionState {
    fn name(&self) -> &'static str {
        match self {
            ConnectionState::Disconnected => "Disconnected",
            ConnectionState::Connecting => "Connecting",
            ConnectionState::Connected(_) => "Connected",
            ConnectionState::Failed(_) => "Failed",
        }
    }

    pub fn step(&mut self, event: ConnEvent) -> Effects {
        use ConnEvent as E;
        let state = self.name();
        let event_name = event.name();
        match self {
            ConnectionState::Disconnected => match event {
                E::RequestConnect(config) => {
                    *self = ConnectionState::Connecting;
                    Effects::send(Action::Connect(config))
                }
                E::RequestDisconnect | E::Connected(_) | E::Failed(_) | E::Disconnected => {
                    Effects::ignored(state, event_name)
                }
            },
            ConnectionState::Connecting => match event {
                E::Connected(info) => {
                    *self = ConnectionState::Connected(info);
                    Effects::quiet()
                }
                E::Failed(message) => {
                    *self = ConnectionState::Failed(message);
                    Effects::quiet()
                }
                E::RequestDisconnect => {
                    *self = ConnectionState::Disconnected;
                    Effects::send(Action::Disconnect)
                }
                E::Disconnected => {
                    *self = ConnectionState::Disconnected;
                    Effects::quiet()
                }
                E::RequestConnect(_) => Effects::ignored(state, event_name),
            },
            ConnectionState::Connected(_) => match event {
                E::RequestDisconnect => {
                    *self = ConnectionState::Disconnected;
                    Effects::send(Action::Disconnect)
                }
                E::Disconnected => {
                    *self = ConnectionState::Disconnected;
                    Effects::quiet()
                }
                E::Failed(message) => {
                    *self = ConnectionState::Failed(message);
                    Effects::quiet()
                }
                E::RequestConnect(_) | E::Connected(_) => Effects::ignored(state, event_name),
            },
            ConnectionState::Failed(_) => match event {
                E::RequestConnect(config) => {
                    *self = ConnectionState::Connecting;
                    Effects::send(Action::Connect(config))
                }
                E::RequestDisconnect | E::Disconnected => {
                    *self = ConnectionState::Disconnected;
                    Effects::quiet()
                }
                E::Connected(_) | E::Failed(_) => Effects::ignored(state, event_name),
            },
        }
    }
}

impl ConnEvent {
    fn name(&self) -> &'static str {
        match self {
            ConnEvent::RequestConnect(_) => "RequestConnect",
            ConnEvent::Connected(_) => "Connected",
            ConnEvent::Failed(_) => "Failed",
            ConnEvent::RequestDisconnect => "RequestDisconnect",
            ConnEvent::Disconnected => "Disconnected",
        }
    }
}

// ---------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------

pub type Catalog = Vec<SchemaEntry>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaEntry {
    pub name: String,
    pub tables: Vec<TableEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableEntry {
    pub name: String,
    pub kind: TableKind,
    pub columns: Vec<ColumnEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnEntry {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
}

/// Single-column foreign key between two catalog tables.
///
/// Multi-column foreign keys are intentionally omitted from the catalog snapshot: a naive
/// attribute join over `conkey`/`confkey` would produce a cross-product, and the ERD viewer
/// currently draws only single-column relations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub from_schema: String,
    pub from_table: String,
    pub from_column: String,
    pub to_schema: String,
    pub to_table: String,
    pub to_column: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSnapshot {
    pub catalog: Catalog,
    pub foreign_keys: Vec<ForeignKey>,
}

// ---------------------------------------------------------------------------
// Catalog state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogState {
    NotLoaded,
    Loading,
    Loaded(CatalogSnapshot),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogEvent {
    Load,
    Loaded(CatalogSnapshot),
    Failed(String),
    Clear,
}

impl CatalogState {
    fn name(&self) -> &'static str {
        match self {
            CatalogState::NotLoaded => "NotLoaded",
            CatalogState::Loading => "Loading",
            CatalogState::Loaded(_) => "Loaded",
            CatalogState::Failed(_) => "Failed",
        }
    }

    pub fn step(&mut self, event: CatalogEvent) -> Effects {
        use CatalogEvent as E;
        let state = self.name();
        let event_name = event.name();
        match self {
            CatalogState::NotLoaded => match event {
                E::Load => {
                    *self = CatalogState::Loading;
                    Effects::quiet()
                }
                E::Clear => {
                    *self = CatalogState::NotLoaded;
                    Effects::quiet()
                }
                E::Loaded(_) | E::Failed(_) => Effects::ignored(state, event_name),
            },
            CatalogState::Loading => match event {
                E::Loaded(catalog) => {
                    *self = CatalogState::Loaded(catalog);
                    Effects::quiet()
                }
                E::Failed(message) => {
                    *self = CatalogState::Failed(message);
                    Effects::quiet()
                }
                E::Clear => {
                    *self = CatalogState::NotLoaded;
                    Effects::quiet()
                }
                E::Load => Effects::ignored(state, event_name),
            },
            CatalogState::Loaded(_) => match event {
                E::Load => {
                    *self = CatalogState::Loading;
                    Effects::quiet()
                }
                E::Clear => {
                    *self = CatalogState::NotLoaded;
                    Effects::quiet()
                }
                E::Loaded(_) | E::Failed(_) => Effects::ignored(state, event_name),
            },
            CatalogState::Failed(_) => match event {
                E::Load => {
                    *self = CatalogState::Loading;
                    Effects::quiet()
                }
                E::Clear => {
                    *self = CatalogState::NotLoaded;
                    Effects::quiet()
                }
                E::Loaded(_) | E::Failed(_) => Effects::ignored(state, event_name),
            },
        }
    }
}

impl CatalogEvent {
    fn name(&self) -> &'static str {
        match self {
            CatalogEvent::Load => "Load",
            CatalogEvent::Loaded(_) => "Loaded",
            CatalogEvent::Failed(_) => "Failed",
            CatalogEvent::Clear => "Clear",
        }
    }
}

// ---------------------------------------------------------------------------
// Table browser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseTarget {
    pub schema: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BrowsePage {
    pub result: QueryResult,
    pub total_rows: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BrowseState {
    Hidden,
    Loading(BrowseTarget, u64),
    Loaded(BrowseTarget, u64, BrowsePage),
    Failed(BrowseTarget, String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BrowseEvent {
    Open(BrowseTarget, u64),
    Loaded(BrowseTarget, u64, BrowsePage),
    Failed(BrowseTarget, u64, String),
    Close,
}

impl BrowseState {
    fn name(&self) -> &'static str {
        match self {
            BrowseState::Hidden => "Hidden",
            BrowseState::Loading(_, _) => "Loading",
            BrowseState::Loaded(_, _, _) => "Loaded",
            BrowseState::Failed(_, _) => "Failed",
        }
    }

    pub fn step(&mut self, event: BrowseEvent) -> Effects {
        use BrowseEvent as E;
        let state = self.name();
        let event_name = event.name();
        match self {
            BrowseState::Hidden => match event {
                E::Open(target, offset) => {
                    *self = BrowseState::Loading(target, offset);
                    Effects::quiet()
                }
                E::Close => {
                    *self = BrowseState::Hidden;
                    Effects::quiet()
                }
                E::Loaded(_, _, _) | E::Failed(_, _, _) => Effects::ignored(state, event_name),
            },
            BrowseState::Loading(target, offset) => match event {
                E::Loaded(reply_target, reply_offset, page)
                    if reply_target == *target && reply_offset == *offset =>
                {
                    *self = BrowseState::Loaded(reply_target, reply_offset, page);
                    Effects::quiet()
                }
                E::Failed(reply_target, reply_offset, message)
                    if reply_target == *target && reply_offset == *offset =>
                {
                    *self = BrowseState::Failed(reply_target, message);
                    Effects::quiet()
                }
                E::Open(_, _) | E::Loaded(_, _, _) | E::Failed(_, _, _) => {
                    Effects::ignored(state, event_name)
                }
                E::Close => {
                    *self = BrowseState::Hidden;
                    Effects::quiet()
                }
            },
            BrowseState::Loaded(_, _, _) | BrowseState::Failed(_, _) => match event {
                E::Open(target, offset) => {
                    *self = BrowseState::Loading(target, offset);
                    Effects::quiet()
                }
                E::Close => {
                    *self = BrowseState::Hidden;
                    Effects::quiet()
                }
                E::Loaded(_, _, _) | E::Failed(_, _, _) => Effects::ignored(state, event_name),
            },
        }
    }
}

impl BrowseEvent {
    fn name(&self) -> &'static str {
        match self {
            BrowseEvent::Open(_, _) => "Open",
            BrowseEvent::Loaded(_, _, _) => "Loaded",
            BrowseEvent::Failed(_, _, _) => "Failed",
            BrowseEvent::Close => "Close",
        }
    }
}

// ---------------------------------------------------------------------------
// Cell values and query results
// ---------------------------------------------------------------------------

const OID_BOOL: u32 = 16;
const OID_BYTEA: u32 = 17;
const OID_NAME: u32 = 19;
const OID_INT8: u32 = 20;
const OID_INT2: u32 = 21;
const OID_INT4: u32 = 23;
const OID_TEXT: u32 = 25;
const OID_FLOAT4: u32 = 700;
const OID_FLOAT8: u32 = 701;
const OID_UNKNOWN: u32 = 705;
const OID_BPCHAR: u32 = 1042;
const OID_VARCHAR: u32 = 1043;
const OID_TIMESTAMP: u32 = 1114;
const OID_TIMESTAMPTZ: u32 = 1184;

#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Other(String),
}

fn map_value<T>(
    row: &postgres::Row,
    idx: usize,
    into: impl FnOnce(T) -> SqlValue,
) -> Option<SqlValue>
where
    T: for<'a> FromSql<'a>,
{
    match row.try_get::<_, Option<T>>(idx) {
        Ok(Some(value)) => Some(into(value)),
        Ok(None) => Some(SqlValue::Null),
        Err(_) => None,
    }
}

impl SqlValue {
    pub fn from_row(row: &postgres::Row, idx: usize, oid: u32) -> SqlValue {
        let mapped = match oid {
            OID_BOOL => map_value(row, idx, SqlValue::Bool),
            OID_INT2 => map_value(row, idx, |value: i16| SqlValue::Int(i64::from(value))),
            OID_INT4 => map_value(row, idx, |value: i32| SqlValue::Int(i64::from(value))),
            OID_INT8 => map_value(row, idx, SqlValue::Int),
            OID_FLOAT4 => map_value(row, idx, |value: f32| SqlValue::Float(f64::from(value))),
            OID_FLOAT8 => map_value(row, idx, SqlValue::Float),
            OID_TEXT | OID_VARCHAR | OID_BPCHAR | OID_NAME | OID_UNKNOWN => {
                map_value(row, idx, SqlValue::Text)
            }
            OID_BYTEA => map_value(row, idx, SqlValue::Bytes),
            OID_TIMESTAMP | OID_TIMESTAMPTZ => map_value(row, idx, |value: SystemTime| {
                SqlValue::Text(format_timestamp(value))
            }),
            _ => None,
        };
        if let Some(value) = mapped {
            return value;
        }
        match row.try_get::<_, String>(idx) {
            Ok(text) => SqlValue::Other(text),
            Err(_) => SqlValue::Other(format!("<unsupported oid {oid}>")),
        }
    }
}

fn format_timestamp(time: SystemTime) -> String {
    let (secs, nanos) = match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => (elapsed.as_secs() as i64, elapsed.subsec_nanos()),
        Err(before) => {
            let elapsed = before.duration();
            let whole = elapsed.as_secs() as i64;
            let sub = elapsed.subsec_nanos();
            if sub == 0 {
                (-whole, 0)
            } else {
                (-whole - 1, 1_000_000_000 - sub)
            }
        }
    };
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = day_secs / 3_600;
    let minute = (day_secs % 3_600) / 60;
    let second = day_secs % 60;
    let mut formatted = format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}");
    let micros = nanos / 1_000;
    if micros != 0 {
        let fraction = format!("{micros:06}");
        formatted.push('.');
        formatted.push_str(fraction.trim_end_matches('0'));
    }
    formatted
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (year + i64::from(month <= 2), month, day)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultColumn {
    pub name: String,
    pub type_name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueryResult {
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<SqlValue>>,
    pub rows_affected: u64,
    pub execution_ms: f64,
}

impl QueryResult {
    pub fn from_parts(
        columns: Vec<ResultColumn>,
        rows: Vec<Vec<SqlValue>>,
        rows_affected: u64,
        execution_ms: f64,
    ) -> Self {
        Self {
            columns,
            rows,
            rows_affected,
            execution_ms,
        }
    }

    pub fn from_pg_rows(rows: &[postgres::Row], rows_affected: u64, execution_ms: f64) -> Self {
        let columns = match rows.first() {
            Some(row) => columns_from_pg_columns(row.columns()),
            None => Vec::new(),
        };
        Self::from_parts(columns, rows_from_pg(rows), rows_affected, execution_ms)
    }
}

pub fn columns_from_statement(statement: &postgres::Statement) -> Vec<ResultColumn> {
    columns_from_pg_columns(statement.columns())
}

fn columns_from_pg_columns(columns: &[postgres::Column]) -> Vec<ResultColumn> {
    columns
        .iter()
        .map(|column| ResultColumn {
            name: column.name().to_string(),
            type_name: column.type_().name().to_string(),
        })
        .collect()
}

pub fn rows_from_pg(rows: &[postgres::Row]) -> Vec<Vec<SqlValue>> {
    rows.iter()
        .map(|row| {
            row.columns()
                .iter()
                .enumerate()
                .map(|(idx, column)| SqlValue::from_row(row, idx, column.type_().oid()))
                .collect()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Query state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum QueryState {
    Idle,
    Running(String),
    Results(QueryResult),
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueryEvent {
    Run(String),
    Finished(QueryResult),
    Failed(String),
    Cancel,
    Clear,
}

impl QueryState {
    fn name(&self) -> &'static str {
        match self {
            QueryState::Idle => "Idle",
            QueryState::Running(_) => "Running",
            QueryState::Results(_) => "Results",
            QueryState::Error(_) => "Error",
        }
    }

    pub fn step(&mut self, event: QueryEvent) -> Effects {
        use QueryEvent as E;
        let state = self.name();
        let event_name = event.name();
        match self {
            QueryState::Idle => match event {
                E::Run(sql) => {
                    *self = QueryState::Running(sql.clone());
                    Effects::send(Action::Execute(sql))
                }
                E::Finished(_) | E::Failed(_) | E::Cancel | E::Clear => {
                    Effects::ignored(state, event_name)
                }
            },
            QueryState::Running(_) => match event {
                E::Finished(result) => {
                    *self = QueryState::Results(result);
                    Effects::quiet()
                }
                E::Failed(message) => {
                    *self = QueryState::Error(message);
                    Effects::quiet()
                }
                E::Cancel => {
                    *self = QueryState::Idle;
                    Effects::send(Action::Cancel)
                }
                E::Run(_) | E::Clear => Effects::ignored(state, event_name),
            },
            QueryState::Results(_) => match event {
                E::Run(sql) => {
                    *self = QueryState::Running(sql.clone());
                    Effects::send(Action::Execute(sql))
                }
                E::Clear => {
                    *self = QueryState::Idle;
                    Effects::quiet()
                }
                E::Finished(_) | E::Failed(_) | E::Cancel => {
                    Effects::ignored(state, event_name)
                }
            },
            QueryState::Error(_) => match event {
                E::Run(sql) => {
                    *self = QueryState::Running(sql.clone());
                    Effects::send(Action::Execute(sql))
                }
                E::Clear => {
                    *self = QueryState::Idle;
                    Effects::quiet()
                }
                E::Finished(_) | E::Failed(_) | E::Cancel => {
                    Effects::ignored(state, event_name)
                }
            },
        }
    }
}

impl QueryEvent {
    fn name(&self) -> &'static str {
        match self {
            QueryEvent::Run(_) => "Run",
            QueryEvent::Finished(_) => "Finished",
            QueryEvent::Failed(_) => "Failed",
            QueryEvent::Cancel => "Cancel",
            QueryEvent::Clear => "Clear",
        }
    }
}

// ---------------------------------------------------------------------------
// Pending edits
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum EditAction {
    SetCell {
        row_pk: SqlValue,
        column: String,
        new_value: SqlValue,
    },
    AddRow {
        values: Vec<(String, SqlValue)>,
    },
    DeleteRow {
        row_pk: SqlValue,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditOutcome {
    Applied {
        committed: usize,
        failed: Option<String>,
    },
    Clean,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct EditSet {
    actions: Vec<EditAction>,
}

impl EditSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, action: EditAction) {
        if let EditAction::SetCell { row_pk, column, .. } = &action {
            let existing = self.actions.iter_mut().find(|entry| {
                matches!(
                    entry,
                    EditAction::SetCell { row_pk: pk, column: col, .. }
                        if pk == row_pk && col == column
                )
            });
            if let Some(entry) = existing {
                *entry = action;
                return;
            }
        }
        self.actions.push(action);
    }

    pub fn actions(&self) -> &[EditAction] {
        &self.actions
    }

    pub fn pending_actions(&self) -> &[EditAction] {
        &self.actions
    }

    pub fn row_count(&self) -> usize {
        self.actions.len()
    }

    pub fn is_clean(&self) -> bool {
        self.actions.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        !self.is_clean()
    }

    pub fn set_cells(&self) -> Vec<(SqlValue, String, SqlValue)> {
        self.actions
            .iter()
            .filter_map(|action| match action {
                EditAction::SetCell {
                    row_pk,
                    column,
                    new_value,
                } => Some((row_pk.clone(), column.clone(), new_value.clone())),
                _ => None,
            })
            .collect()
    }

    pub fn rollback(&mut self) {
        self.actions.clear();
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use postgres::types::Type;
    use postgres::{Client, NoTls};
    use std::time::{Duration, Instant};

    const DEFAULT_TEST_DB: &str = "postgresql://grimo:grimo-test@localhost:5433/grimo_test";

    fn test_db_url() -> String {
        std::env::var("GRIMO_TEST_DB").unwrap_or_else(|_| DEFAULT_TEST_DB.to_string())
    }

    fn sample_config() -> ConnectionConfig {
        ConnectionConfig {
            id: ConnId(7),
            name: "Local".into(),
            host: "localhost".into(),
            port: 5433,
            user: "grimo".into(),
            auth: Auth::Password("grimo-test".into()),
            database: "grimo_test".into(),
            ssl: SslMode::Prefer,
            tunnel: None,
            group: None,
        }
    }

    fn sample_info() -> ConnectionInfo {
        ConnectionInfo {
            config: sample_config(),
            server_version: "PostgreSQL 16.0".into(),
        }
    }

    fn sample_result() -> QueryResult {
        QueryResult {
            columns: vec![ResultColumn {
                name: "one".into(),
                type_name: "int4".into(),
            }],
            rows: vec![vec![SqlValue::Int(1)]],
            rows_affected: 1,
            execution_ms: 0.25,
        }
    }

    fn assert_conn_ignored(state: &mut ConnectionState, event: ConnEvent, path: &str) {
        let before = state.clone();
        let effects = state.step(event);
        assert!(
            effects.actions.is_empty() && effects.log.len() == 1 && *state == before,
            "illegal transition should be ignored: {path}"
        );
    }

    fn assert_query_ignored(state: &mut QueryState, event: QueryEvent, path: &str) {
        let before = state.clone();
        let effects = state.step(event);
        assert!(
            effects.actions.is_empty() && effects.log.len() == 1 && *state == before,
            "illegal transition should be ignored: {path}"
        );
    }

    fn sample_catalog() -> Catalog {
        vec![SchemaEntry {
            name: "public".into(),
            tables: vec![TableEntry {
                name: "users".into(),
                kind: TableKind::Table,
                columns: vec![ColumnEntry {
                    name: "id".into(),
                    data_type: "int4".into(),
                    nullable: false,
                    primary_key: true,
                }],
            }],
        }]
    }

    fn sample_snapshot() -> CatalogSnapshot {
        CatalogSnapshot {
            catalog: sample_catalog(),
            foreign_keys: Vec::new(),
        }
    }

    fn assert_catalog_ignored(state: &mut CatalogState, event: CatalogEvent, path: &str) {
        let before = state.clone();
        let effects = state.step(event);
        assert!(
            effects.actions.is_empty() && effects.log.len() == 1 && *state == before,
            "illegal transition should be ignored: {path}"
        );
    }

    #[test]
    fn query_result_from_parts_keeps_columns_without_rows() {
        let columns = vec![ResultColumn {
            name: "one".into(),
            type_name: "int4".into(),
        }];
        let result = QueryResult::from_parts(columns.clone(), Vec::new(), 0, 1.5);
        assert_eq!(result.columns, columns);
        assert!(result.rows.is_empty());
        assert_eq!(result.rows_affected, 0);
        assert_eq!(result.execution_ms, 1.5);
    }

    #[test]
    fn connection_url_formats_representative_config() {
        let config = sample_config();
        assert_eq!(
            config.url(),
            "postgres://grimo:grimo-test@localhost:5433/grimo_test?sslmode=prefer"
        );
    }

    #[test]
    fn connection_url_percent_encodes_credentials_and_database() {
        let mut config = sample_config();
        config.user = "user name".into();
        config.auth = Auth::Password("p@ss/word:1".into());
        config.database = "my db".into();
        config.ssl = SslMode::VerifyFull;
        assert_eq!(
            config.url(),
            "postgres://user%20name:p%40ss%2Fword%3A1@localhost:5433/my%20db?sslmode=verify-full"
        );
    }

    #[test]
    fn connection_legal_transitions() {
        let config = sample_config();
        let info = sample_info();

        let mut state = ConnectionState::Disconnected;
        let effects = state.step(ConnEvent::RequestConnect(config.clone()));
        assert_eq!(state, ConnectionState::Connecting);
        assert_eq!(effects.actions, vec![Action::Connect(config.clone())]);

        let effects = state.step(ConnEvent::Connected(info.clone()));
        assert!(state == ConnectionState::Connected(info.clone()) && effects == Effects::quiet());

        let mut state = ConnectionState::Connecting;
        let effects = state.step(ConnEvent::Failed("boom".into()));
        assert!(state == ConnectionState::Failed("boom".into()) && effects == Effects::quiet());

        let mut state = ConnectionState::Connecting;
        let effects = state.step(ConnEvent::RequestDisconnect);
        assert_eq!(state, ConnectionState::Disconnected);
        assert_eq!(effects.actions, vec![Action::Disconnect]);

        let mut state = ConnectionState::Connecting;
        let effects = state.step(ConnEvent::Disconnected);
        assert!(state == ConnectionState::Disconnected && effects == Effects::quiet());

        let mut state = ConnectionState::Connected(info.clone());
        let effects = state.step(ConnEvent::RequestDisconnect);
        assert_eq!(state, ConnectionState::Disconnected);
        assert_eq!(effects.actions, vec![Action::Disconnect]);

        let mut state = ConnectionState::Connected(info.clone());
        let effects = state.step(ConnEvent::Disconnected);
        assert!(state == ConnectionState::Disconnected && effects == Effects::quiet());

        let mut state = ConnectionState::Connected(info.clone());
        let effects = state.step(ConnEvent::Failed("lost".into()));
        assert!(state == ConnectionState::Failed("lost".into()) && effects == Effects::quiet());

        let mut state = ConnectionState::Failed("no route".into());
        let effects = state.step(ConnEvent::RequestConnect(config.clone()));
        assert_eq!(state, ConnectionState::Connecting);
        assert_eq!(effects.actions, vec![Action::Connect(config)]);

        let mut state = ConnectionState::Failed("no route".into());
        let effects = state.step(ConnEvent::RequestDisconnect);
        assert!(state == ConnectionState::Disconnected && effects == Effects::quiet());

        let mut state = ConnectionState::Failed("no route".into());
        let effects = state.step(ConnEvent::Disconnected);
        assert!(state == ConnectionState::Disconnected && effects == Effects::quiet());
    }

    #[test]
    fn connection_illegal_transitions_are_ignored() {
        let config = sample_config();
        let info = sample_info();

        assert_conn_ignored(
            &mut ConnectionState::Disconnected,
            ConnEvent::RequestDisconnect,
            "Disconnected + RequestDisconnect",
        );
        assert_conn_ignored(
            &mut ConnectionState::Disconnected,
            ConnEvent::Connected(info.clone()),
            "Disconnected + Connected",
        );
        assert_conn_ignored(
            &mut ConnectionState::Disconnected,
            ConnEvent::Failed("late".into()),
            "Disconnected + Failed",
        );
        assert_conn_ignored(
            &mut ConnectionState::Disconnected,
            ConnEvent::Disconnected,
            "Disconnected + Disconnected",
        );
        assert_conn_ignored(
            &mut ConnectionState::Connecting,
            ConnEvent::RequestConnect(config.clone()),
            "Connecting + RequestConnect",
        );
        assert_conn_ignored(
            &mut ConnectionState::Connected(info.clone()),
            ConnEvent::RequestConnect(config),
            "Connected + RequestConnect",
        );
        assert_conn_ignored(
            &mut ConnectionState::Connected(info.clone()),
            ConnEvent::Connected(info.clone()),
            "Connected + Connected",
        );
        assert_conn_ignored(
            &mut ConnectionState::Failed("down".into()),
            ConnEvent::Connected(info),
            "Failed + Connected",
        );
        assert_conn_ignored(
            &mut ConnectionState::Failed("down".into()),
            ConnEvent::Failed("still down".into()),
            "Failed + Failed",
        );
    }

    #[test]
    fn query_legal_transitions() {
        let sql = "SELECT 1".to_string();
        let result = sample_result();

        let mut state = QueryState::Idle;
        let effects = state.step(QueryEvent::Run(sql.clone()));
        assert_eq!(state, QueryState::Running(sql.clone()));
        assert_eq!(effects.actions, vec![Action::Execute(sql.clone())]);

        let mut state = QueryState::Running(sql.clone());
        let effects = state.step(QueryEvent::Finished(result.clone()));
        assert_eq!(state, QueryState::Results(result.clone()));
        assert_eq!(effects, Effects::quiet());

        let mut state = QueryState::Running(sql.clone());
        let effects = state.step(QueryEvent::Failed("syntax error".into()));
        assert_eq!(state, QueryState::Error("syntax error".into()));
        assert_eq!(effects, Effects::quiet());

        let mut state = QueryState::Results(result.clone());
        let effects = state.step(QueryEvent::Run(sql.clone()));
        assert_eq!(state, QueryState::Running(sql.clone()));
        assert_eq!(effects.actions, vec![Action::Execute(sql.clone())]);

        let mut state = QueryState::Results(result.clone());
        let effects = state.step(QueryEvent::Clear);
        assert_eq!(state, QueryState::Idle);
        assert_eq!(effects, Effects::quiet());

        let mut state = QueryState::Error("boom".into());
        let effects = state.step(QueryEvent::Run(sql.clone()));
        assert_eq!(state, QueryState::Running(sql.clone()));
        assert_eq!(effects.actions, vec![Action::Execute(sql)]);

        let mut state = QueryState::Error("boom".into());
        let effects = state.step(QueryEvent::Clear);
        assert_eq!(state, QueryState::Idle);
        assert_eq!(effects, Effects::quiet());
    }

    #[test]
    fn query_illegal_transitions_are_ignored() {
        let sql = "SELECT 1".to_string();
        let result = sample_result();

        assert_query_ignored(
            &mut QueryState::Idle,
            QueryEvent::Finished(result.clone()),
            "Idle + Finished",
        );
        assert_query_ignored(
            &mut QueryState::Idle,
            QueryEvent::Failed("nope".into()),
            "Idle + Failed",
        );
        assert_query_ignored(&mut QueryState::Idle, QueryEvent::Clear, "Idle + Clear");
        assert_query_ignored(
            &mut QueryState::Running(sql.clone()),
            QueryEvent::Run(sql.clone()),
            "Running + Run",
        );
        assert_query_ignored(
            &mut QueryState::Running(sql.clone()),
            QueryEvent::Clear,
            "Running + Clear",
        );
        assert_query_ignored(
            &mut QueryState::Results(result.clone()),
            QueryEvent::Finished(result.clone()),
            "Results + Finished",
        );
        assert_query_ignored(
            &mut QueryState::Results(result.clone()),
            QueryEvent::Failed("late".into()),
            "Results + Failed",
        );
        assert_query_ignored(
            &mut QueryState::Error("boom".into()),
            QueryEvent::Finished(result),
            "Error + Finished",
        );
        assert_query_ignored(
            &mut QueryState::Error("boom".into()),
            QueryEvent::Failed("again".into()),
            "Error + Failed",
        );
    }

    #[test]
    fn query_cancel_transitions() {
        let sql = "SELECT pg_sleep(5)".to_string();
        let result = sample_result();

        let mut state = QueryState::Running(sql.clone());
        let effects = state.step(QueryEvent::Cancel);
        assert_eq!(state, QueryState::Idle);
        assert_eq!(effects.actions, vec![Action::Cancel]);

        assert_query_ignored(
            &mut QueryState::Idle,
            QueryEvent::Cancel,
            "Idle + Cancel",
        );
        assert_query_ignored(
            &mut QueryState::Results(result.clone()),
            QueryEvent::Cancel,
            "Results + Cancel",
        );
        assert_query_ignored(
            &mut QueryState::Error("boom".into()),
            QueryEvent::Cancel,
            "Error + Cancel",
        );
    }

    #[test]
    fn catalog_legal_transitions() {
        let snapshot = sample_snapshot();

        let mut state = CatalogState::NotLoaded;
        let effects = state.step(CatalogEvent::Load);
        assert_eq!(state, CatalogState::Loading);
        assert_eq!(effects, Effects::quiet());

        let mut state = CatalogState::Loading;
        let effects = state.step(CatalogEvent::Loaded(snapshot.clone()));
        assert_eq!(state, CatalogState::Loaded(snapshot.clone()));
        assert_eq!(effects, Effects::quiet());

        let mut state = CatalogState::Loading;
        let effects = state.step(CatalogEvent::Failed("boom".into()));
        assert_eq!(state, CatalogState::Failed("boom".into()));
        assert_eq!(effects, Effects::quiet());

        let mut state = CatalogState::Loaded(snapshot.clone());
        let effects = state.step(CatalogEvent::Load);
        assert_eq!(state, CatalogState::Loading);
        assert_eq!(effects, Effects::quiet());

        let mut state = CatalogState::Failed("boom".into());
        let effects = state.step(CatalogEvent::Load);
        assert_eq!(state, CatalogState::Loading);
        assert_eq!(effects, Effects::quiet());

        for mut state in [
            CatalogState::NotLoaded,
            CatalogState::Loading,
            CatalogState::Loaded(snapshot.clone()),
            CatalogState::Failed("boom".into()),
        ] {
            let effects = state.step(CatalogEvent::Clear);
            assert_eq!(state, CatalogState::NotLoaded);
            assert_eq!(effects, Effects::quiet());
        }
    }

    #[test]
    fn catalog_illegal_transitions_are_ignored() {
        let snapshot = sample_snapshot();

        assert_catalog_ignored(
            &mut CatalogState::NotLoaded,
            CatalogEvent::Loaded(snapshot.clone()),
            "NotLoaded + Loaded",
        );
        assert_catalog_ignored(
            &mut CatalogState::NotLoaded,
            CatalogEvent::Failed("nope".into()),
            "NotLoaded + Failed",
        );
        assert_catalog_ignored(
            &mut CatalogState::Loading,
            CatalogEvent::Load,
            "Loading + Load",
        );
        assert_catalog_ignored(
            &mut CatalogState::Loaded(snapshot.clone()),
            CatalogEvent::Loaded(snapshot.clone()),
            "Loaded + Loaded",
        );
        assert_catalog_ignored(
            &mut CatalogState::Loaded(snapshot.clone()),
            CatalogEvent::Failed("late".into()),
            "Loaded + Failed",
        );
        assert_catalog_ignored(
            &mut CatalogState::Failed("boom".into()),
            CatalogEvent::Loaded(snapshot),
            "Failed + Loaded",
        );
        assert_catalog_ignored(
            &mut CatalogState::Failed("boom".into()),
            CatalogEvent::Failed("again".into()),
            "Failed + Failed",
        );
    }

    #[test]
    fn edit_set_dedups_set_cell_by_row_and_column() {
        let mut edits = EditSet::new();
        assert!(edits.is_clean());

        edits.record(EditAction::SetCell {
            row_pk: SqlValue::Int(1),
            column: "name".into(),
            new_value: SqlValue::Text("first".into()),
        });
        edits.record(EditAction::SetCell {
            row_pk: SqlValue::Int(1),
            column: "name".into(),
            new_value: SqlValue::Text("second".into()),
        });
        assert_eq!(
            edits.actions(),
            &[EditAction::SetCell {
                row_pk: SqlValue::Int(1),
                column: "name".into(),
                new_value: SqlValue::Text("second".into()),
            }]
        );

        edits.record(EditAction::SetCell {
            row_pk: SqlValue::Int(1),
            column: "age".into(),
            new_value: SqlValue::Int(42),
        });
        edits.record(EditAction::SetCell {
            row_pk: SqlValue::Text("pk-2".into()),
            column: "name".into(),
            new_value: SqlValue::Text("other".into()),
        });
        edits.record(EditAction::AddRow {
            values: vec![("name".into(), SqlValue::Text("new".into()))],
        });
        edits.record(EditAction::DeleteRow {
            row_pk: SqlValue::Int(1),
        });
        assert_eq!(edits.actions().len(), 5);
        assert_eq!(edits.pending_actions().len(), 5);
        assert_eq!(edits.row_count(), 5);
        assert_eq!(
            edits.pending_actions()[3],
            EditAction::AddRow {
                values: vec![("name".into(), SqlValue::Text("new".into()))]
            }
        );
        assert!(!edits.is_clean());

        edits.rollback();
        assert!(edits.is_clean());
        assert!(edits.actions().is_empty());
    }

    #[test]
    fn oid_constants_match_postgres_types() {
        assert_eq!(
            [
                OID_BOOL,
                OID_BYTEA,
                OID_NAME,
                OID_INT8,
                OID_INT2,
                OID_INT4,
                OID_TEXT,
                OID_FLOAT4,
                OID_FLOAT8,
                OID_UNKNOWN,
                OID_BPCHAR,
                OID_VARCHAR,
                OID_TIMESTAMP,
                OID_TIMESTAMPTZ,
            ],
            [
                Type::BOOL.oid(),
                Type::BYTEA.oid(),
                Type::NAME.oid(),
                Type::INT8.oid(),
                Type::INT2.oid(),
                Type::INT4.oid(),
                Type::TEXT.oid(),
                Type::FLOAT4.oid(),
                Type::FLOAT8.oid(),
                Type::UNKNOWN.oid(),
                Type::BPCHAR.oid(),
                Type::VARCHAR.oid(),
                Type::TIMESTAMP.oid(),
                Type::TIMESTAMPTZ.oid(),
            ]
        );
    }

    #[test]
    fn timestamp_formatting_handles_epochs_and_fractions() {
        assert_eq!(format_timestamp(UNIX_EPOCH), "1970-01-01 00:00:00");
        assert_eq!(
            format_timestamp(UNIX_EPOCH + Duration::from_micros(1_700_000_000_123_456)),
            "2023-11-14 22:13:20.123456"
        );
        assert_eq!(
            format_timestamp(UNIX_EPOCH - Duration::from_secs(1)),
            "1969-12-31 23:59:59"
        );
    }

    fn sample_browse_page() -> BrowsePage {
        BrowsePage {
            result: sample_result(),
            total_rows: 1,
        }
    }

    fn sample_browse_target() -> BrowseTarget {
        BrowseTarget {
            schema: "public".into(),
            name: "users".into(),
        }
    }

    fn assert_browse_ignored(state: &mut BrowseState, event: BrowseEvent, path: &str) {
        let before = state.clone();
        let effects = state.step(event);
        assert!(
            effects.actions.is_empty() && effects.log.len() == 1 && *state == before,
            "illegal transition should be ignored: {path}"
        );
    }

    #[test]
    fn browse_legal_transitions() {
        let target = sample_browse_target();
        let page = sample_browse_page();

        let mut state = BrowseState::Hidden;
        let effects = state.step(BrowseEvent::Open(target.clone(), 20));
        assert_eq!(state, BrowseState::Loading(target.clone(), 20));
        assert_eq!(effects, Effects::quiet());

        let mut state = BrowseState::Loading(target.clone(), 20);
        let effects = state.step(BrowseEvent::Loaded(target.clone(), 20, page.clone()));
        assert_eq!(state, BrowseState::Loaded(target.clone(), 20, page.clone()));
        assert_eq!(effects, Effects::quiet());

        let mut state = BrowseState::Loading(target.clone(), 20);
        let effects = state.step(BrowseEvent::Failed(target.clone(), 20, "boom".into()));
        assert_eq!(state, BrowseState::Failed(target.clone(), "boom".into()));
        assert_eq!(effects, Effects::quiet());

        let mut state = BrowseState::Loaded(target.clone(), 20, page.clone());
        let effects = state.step(BrowseEvent::Open(target.clone(), 0));
        assert_eq!(state, BrowseState::Loading(target.clone(), 0));
        assert_eq!(effects, Effects::quiet());

        let mut state = BrowseState::Failed(target.clone(), "boom".into());
        let effects = state.step(BrowseEvent::Open(target.clone(), 0));
        assert_eq!(state, BrowseState::Loading(target, 0));
        assert_eq!(effects, Effects::quiet());

        for mut state in [
            BrowseState::Hidden,
            BrowseState::Loading(sample_browse_target(), 0),
            BrowseState::Loaded(sample_browse_target(), 0, sample_browse_page()),
            BrowseState::Failed(sample_browse_target(), "boom".into()),
        ] {
            let effects = state.step(BrowseEvent::Close);
            assert_eq!(state, BrowseState::Hidden);
            assert_eq!(effects, Effects::quiet());
        }
    }

    #[test]
    fn browse_illegal_transitions_are_ignored() {
        let target = sample_browse_target();
        let page = sample_browse_page();
        let other = BrowseTarget {
            schema: "public".into(),
            name: "orders".into(),
        };

        assert_browse_ignored(
            &mut BrowseState::Hidden,
            BrowseEvent::Loaded(target.clone(), 0, page.clone()),
            "Hidden + Loaded",
        );
        assert_browse_ignored(
            &mut BrowseState::Hidden,
            BrowseEvent::Failed(target.clone(), 0, "nope".into()),
            "Hidden + Failed",
        );
        assert_browse_ignored(
            &mut BrowseState::Loading(target.clone(), 20),
            BrowseEvent::Open(target.clone(), 0),
            "Loading + Open",
        );
        assert_browse_ignored(
            &mut BrowseState::Loading(target.clone(), 20),
            BrowseEvent::Loaded(target.clone(), 0, page.clone()),
            "Loading(20) + Loaded(0)",
        );
        assert_browse_ignored(
            &mut BrowseState::Loading(target.clone(), 20),
            BrowseEvent::Loaded(other.clone(), 20, page.clone()),
            "Loading(users) + Loaded(orders)",
        );
        assert_browse_ignored(
            &mut BrowseState::Loading(target.clone(), 20),
            BrowseEvent::Failed(target.clone(), 0, "late".into()),
            "Loading(20) + Failed(0)",
        );
        assert_browse_ignored(
            &mut BrowseState::Loading(target.clone(), 20),
            BrowseEvent::Failed(other.clone(), 20, "late".into()),
            "Loading(users) + Failed(orders)",
        );
        assert_browse_ignored(
            &mut BrowseState::Loaded(target.clone(), 20, page.clone()),
            BrowseEvent::Loaded(target.clone(), 20, page.clone()),
            "Loaded + Loaded",
        );
        assert_browse_ignored(
            &mut BrowseState::Loaded(target.clone(), 20, page.clone()),
            BrowseEvent::Failed(target.clone(), 20, "late".into()),
            "Loaded + Failed",
        );
        assert_browse_ignored(
            &mut BrowseState::Failed(target.clone(), "boom".into()),
            BrowseEvent::Loaded(target.clone(), 0, page.clone()),
            "Failed + Loaded",
        );
        assert_browse_ignored(
            &mut BrowseState::Failed(target.clone(), "boom".into()),
            BrowseEvent::Failed(target.clone(), 0, "again".into()),
            "Failed + Failed",
        );
    }

    #[test]
    fn sql_value_from_live_row_maps_int_text_null_and_common_types() {
        let url = test_db_url();
        let mut client = match Client::connect(&url, NoTls) {
            Ok(client) => client,
            Err(err) => {
                let target = url.rsplit('@').next().unwrap_or(&url);
                panic!(
                    "test database unreachable at {target} (start the grimo-pg container or set GRIMO_TEST_DB): {err}"
                )
            }
        };

        let started = Instant::now();
        let row = client
            .query_one("SELECT 1 AS one, 'alpha' AS t, NULL::text AS n", &[])
            .expect("select literal row");
        let execution_ms = started.elapsed().as_secs_f64() * 1e3;
        let result = QueryResult::from_pg_rows(std::slice::from_ref(&row), 1, execution_ms);

        assert_eq!(
            result.columns,
            vec![
                ResultColumn {
                    name: "one".into(),
                    type_name: "int4".into()
                },
                ResultColumn {
                    name: "t".into(),
                    type_name: "text".into()
                },
                ResultColumn {
                    name: "n".into(),
                    type_name: "text".into()
                },
            ]
        );
        assert_eq!(
            result.rows,
            vec![vec![
                SqlValue::Int(1),
                SqlValue::Text("alpha".into()),
                SqlValue::Null
            ]]
        );
        assert_eq!(result.rows_affected, 1);

        let row = client
            .query_one(
                "SELECT true AS b, 7::int2 AS i2, 8::int8 AS i8, 1.5::float4 AS f4, 2.25::float8 AS f8, '\\x0102'::bytea AS by, TIMESTAMP '2026-12-22 10:30:00' AS ts",
                &[],
            )
            .expect("select extended literal row");
        let extended = QueryResult::from_pg_rows(std::slice::from_ref(&row), 1, 0.0);
        assert_eq!(
            extended.rows,
            vec![vec![
                SqlValue::Bool(true),
                SqlValue::Int(7),
                SqlValue::Int(8),
                SqlValue::Float(1.5),
                SqlValue::Float(2.25),
                SqlValue::Bytes(vec![1, 2]),
                SqlValue::Text("2026-12-22 10:30:00".into()),
            ]]
        );
    }
}
