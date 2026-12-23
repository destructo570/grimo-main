#![forbid(unsafe_code)]

mod exec;
mod export;
mod format;
mod import;
mod model;
mod store;
mod view;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rune::{AppSpec, Key, KeyEvent, Mods, TextEdit, Tx};
use rune_kit::{
    EdgeMarkers, GraphEdge, GraphNode, NodeGraphState, PortEndpoint, PortSide, PortSpec,
};

use export::ExportFormat;
use store::{HistoryEntry, SavedQuery};
use model::{
    Action, Auth, BrowseEvent, BrowsePage, BrowseState, BrowseTarget, Catalog, CatalogEvent,
    CatalogSnapshot, CatalogState, ColumnEntry, ConnEvent, ConnId, ConnectionConfig,
    ConnectionInfo, ConnectionState, EditAction, EditOutcome, EditSet, Effects, ForeignKey,
    QueryEvent, QueryResult, QueryState, ResultColumn, SchemaEntry, SqlValue, SslMode, TableEntry,
    TableKind, Tunnel,
};

pub enum AppEvent {
    Conn(ConnEvent),
    Catalog(CatalogEvent),
    Browse(BrowseEvent),
    Query(u64, u64, QueryEvent),
    Edit(EditOutcome),
    Import(EditOutcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaNode {
    pub label: String,
    pub kind: SchemaNodeKind,
    pub schema: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaNodeKind {
    Schema,
    Table,
    View,
}

pub const SCENES: &[(&str, fn(&mut State))] = &[
    ("disconnected", scene_disconnected),
    ("connecting", scene_connecting),
    ("connected", scene_connected),
    ("connected-catalog", scene_connected_catalog),
    ("browsing", scene_browsing),
    ("editing", scene_editing),
    ("row-actions", scene_row_actions),
    ("query-results", scene_query_results),
    ("query-running", scene_query_running),
    ("tabs", scene_tabs),
    ("autocomplete", scene_autocomplete),
    ("failed", scene_failed),
    // Keeps the documented `--scene on` verification snapshot on the connected shell.
    ("on", scene_connected),
    ("dialog-new", scene_dialog_new),
    ("dialog-tunnel", scene_dialog_tunnel),
    ("export-dialog", scene_export_dialog),
    ("history", scene_history),
    ("saved", scene_saved),
    ("import", scene_import),
    ("grouped", scene_grouped),
    ("erd", scene_erd),
];

pub struct TunnelDraft {
    pub host: TextEdit,
    pub port: TextEdit,
    pub user: TextEdit,
    pub key_path: TextEdit,
}

impl TunnelDraft {
    pub fn new() -> Self {
        Self {
            host: TextEdit::default(),
            port: TextEdit::new("22"),
            user: TextEdit::default(),
            key_path: TextEdit::default(),
        }
    }

    pub fn from_ssh(host: &str, port: u16, user: &str, key_path: &str) -> Self {
        Self {
            host: TextEdit::new(host.to_string()),
            port: TextEdit::new(port.to_string()),
            user: TextEdit::new(user.to_string()),
            key_path: TextEdit::new(key_path.to_string()),
        }
    }

    pub fn port_value(&self) -> Option<u16> {
        self.port.text.trim().parse().ok()
    }

    pub fn is_valid(&self) -> bool {
        !self.host.text.trim().is_empty()
            && !self.user.text.trim().is_empty()
            && !self.key_path.text.trim().is_empty()
            && self.port_value().is_some()
    }
}

pub struct ConnectionDraft {
    pub editing: Option<ConnId>,
    pub name: TextEdit,
    pub host: TextEdit,
    pub port: TextEdit,
    pub user: TextEdit,
    pub password: TextEdit,
    pub database: TextEdit,
    pub group: TextEdit,
    pub ssl: SslMode,
    pub ssl_open: bool,
    pub tunnel: Option<TunnelDraft>,
}

impl ConnectionDraft {
    pub fn new() -> Self {
        Self {
            editing: None,
            name: TextEdit::default(),
            host: TextEdit::default(),
            port: TextEdit::default(),
            user: TextEdit::default(),
            password: TextEdit::default(),
            database: TextEdit::default(),
            group: TextEdit::default(),
            ssl: SslMode::Prefer,
            ssl_open: false,
            tunnel: None,
        }
    }

    pub fn from_config(config: &ConnectionConfig) -> Self {
        let Auth::Password(password) = &config.auth;
        let tunnel = match &config.tunnel {
            Some(Tunnel::Ssh {
                host,
                port,
                user,
                key_path,
            }) => Some(TunnelDraft::from_ssh(host, *port, user, key_path)),
            None => None,
        };
        Self {
            editing: Some(config.id),
            name: TextEdit::new(config.name.clone()),
            host: TextEdit::new(config.host.clone()),
            port: TextEdit::new(config.port.to_string()),
            user: TextEdit::new(config.user.clone()),
            password: TextEdit::new(password.clone()),
            database: TextEdit::new(config.database.clone()),
            group: TextEdit::new(config.group.clone().unwrap_or_default()),
            ssl: config.ssl,
            ssl_open: false,
            tunnel,
        }
    }

    pub fn port_value(&self) -> Option<u16> {
        self.port.text.trim().parse().ok()
    }

    pub fn is_valid(&self) -> bool {
        !self.name.text.trim().is_empty()
            && !self.host.text.trim().is_empty()
            && !self.database.text.trim().is_empty()
            && self.port_value().is_some()
            && self
                .tunnel
                .as_ref()
                .is_none_or(TunnelDraft::is_valid)
    }

    fn to_config(&self, id: ConnId, port: u16) -> ConnectionConfig {
        let group = self.group.text.trim();
        let tunnel = match &self.tunnel {
            Some(draft) => draft.port_value().map(|tunnel_port| {
                Tunnel::Ssh {
                    host: draft.host.text.trim().to_string(),
                    port: tunnel_port,
                    user: draft.user.text.trim().to_string(),
                    key_path: draft.key_path.text.trim().to_string(),
                }
            }),
            None => None,
        };
        ConnectionConfig {
            id,
            name: self.name.text.clone(),
            host: self.host.text.clone(),
            port,
            user: self.user.text.clone(),
            auth: Auth::Password(self.password.text.clone()),
            database: self.database.text.clone(),
            ssl: self.ssl,
            tunnel,
            group: if group.is_empty() {
                None
            } else {
                Some(group.to_string())
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportSource {
    Browse,
    Query,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportStatus {
    Success(String),
    Error(String),
}

pub struct ExportDialogState {
    pub format: ExportFormat,
    pub path: TextEdit,
    pub table_name: TextEdit,
    pub source: ExportSource,
    pub format_open: bool,
    pub status: Option<ExportStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    Success(String),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMenu {
    Delimiter,
    Target,
}

pub struct ImportDialogState {
    pub path: TextEdit,
    pub delimiter: Option<u8>,
    pub target: Option<BrowseTarget>,
    pub preview: Option<import::CsvPreview>,
    pub status: Option<ImportStatus>,
    pub open_menu: Option<ImportMenu>,
    pub table: rune_kit::TableState,
    pub preview_input: Option<(String, Option<u8>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionState {
    Hidden,
    Open {
        items: Vec<String>,
        selected: usize,
        token_start: usize,
        token_end: usize,
    },
}

pub struct SaveQueryDraft {
    pub name: TextEdit,
}

pub struct QueryTab {
    pub id: u64,
    pub title: String,
    pub edit: TextEdit,
    pub query: QueryState,
    pub completion: CompletionState,
    pub results_table: rune_kit::TableState,
}

impl QueryTab {
    pub fn new_tab(id: u64) -> Self {
        Self {
            id,
            title: format!("Query {id}"),
            edit: TextEdit::default(),
            query: QueryState::Idle,
            completion: CompletionState::Hidden,
            results_table: new_results_table(id),
        }
    }
}

pub struct State {
    pub conns: Vec<ConnectionConfig>,
    pub selected: Option<ConnId>,
    pub conn: ConnectionState,
    pub catalog: CatalogState,
    pub schema_tree: rune_kit::TreeModel<SchemaNode>,
    pub sidebar_filter: TextEdit,
    pub sidebar_filter_applied: String,
    pub erd: rune_kit::NodeGraphState,
    pub erd_open: bool,
    pub browse: BrowseState,
    pub browse_table: rune_kit::TableState,
    pub edits: EditSet,
    pub editing_cell: Option<(usize, usize)>,
    pub cell_edit: TextEdit,
    pub pk_column: String,
    pub edit_error: Option<String>,
    pub tabs: Vec<QueryTab>,
    pub active_tab: Option<u64>,
    pub next_tab_id: u64,
    pub db: Option<exec::DbHandle>,
    pub dialog: Option<ConnectionDraft>,
    pub export_dialog: Option<ExportDialogState>,
    pub import_dialog: Option<ImportDialogState>,
    pub history: Vec<HistoryEntry>,
    pub saved: Vec<SavedQuery>,
    pub history_table: rune_kit::TableState,
    pub history_open: bool,
    pub save_query_dialog: Option<SaveQueryDraft>,
    pub next_conn_id: u64,
    pub next_saved_id: u64,
    pub store_path: PathBuf,
    pub history_path: PathBuf,
    pub saved_path: PathBuf,
    pub events_rx: Receiver<AppEvent>,
    pub events_tx: Sender<AppEvent>,
    pub waker: Option<rune::Waker>,
    pub query_seq: u64,
    pub query_gens: HashMap<u64, u64>,
}

impl State {
    pub fn current_tab(&self) -> Option<&QueryTab> {
        let id = self.active_tab?;
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn current_tab_mut(&mut self) -> Option<&mut QueryTab> {
        let id = self.active_tab?;
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }
}

static NEXT_THROWAWAY_STORE: AtomicU64 = AtomicU64::new(0);

impl Default for State {
    fn default() -> Self {
        let sequence = NEXT_THROWAWAY_STORE.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let store_path = std::env::temp_dir().join(format!("grimo-store-{pid}-{sequence}.json"));
        let history_path =
            std::env::temp_dir().join(format!("grimo-history-{pid}-{sequence}.json"));
        let saved_path = std::env::temp_dir().join(format!("grimo-saved-{pid}-{sequence}.json"));
        state_from(
            vec![seed_config()],
            store_path,
            history_path,
            saved_path,
            Vec::new(),
            Vec::new(),
        )
    }
}

fn state_from(
    conns: Vec<ConnectionConfig>,
    store_path: PathBuf,
    history_path: PathBuf,
    saved_path: PathBuf,
    history: Vec<HistoryEntry>,
    saved: Vec<SavedQuery>,
) -> State {
    let (events_tx, events_rx) = mpsc::channel();
    let selected = conns.first().map(|config| config.id);
    let next_conn_id = conns
        .iter()
        .map(|config| config.id.0)
        .max()
        .map_or(2, |max| max + 1);
    let next_saved_id = saved
        .iter()
        .map(|query| query.id)
        .max()
        .map_or(1, |max| max + 1);
    State {
        conns,
        selected,
        conn: ConnectionState::Disconnected,
        catalog: CatalogState::NotLoaded,
        schema_tree: rune_kit::TreeModel::new().key("schema-tree"),
        sidebar_filter: TextEdit::default(),
        sidebar_filter_applied: String::new(),
        erd: rune_kit::NodeGraphState::new(),
        erd_open: false,
        browse: BrowseState::Hidden,
        browse_table: rune_kit::TableState::new().key("browse-table"),
        edits: EditSet::new(),
        editing_cell: None,
        cell_edit: TextEdit::default(),
        pk_column: String::new(),
        edit_error: None,
        tabs: vec![QueryTab::new_tab(1)],
        active_tab: Some(1),
        next_tab_id: 2,
        db: None,
        dialog: None,
        export_dialog: None,
        import_dialog: None,
        history,
        saved,
        history_table: rune_kit::TableState::new().key("history-table"),
        history_open: false,
        save_query_dialog: None,
        next_conn_id,
        next_saved_id,
        store_path,
        history_path,
        saved_path,
        events_rx,
        events_tx,
        waker: None,
        query_seq: 0,
        query_gens: HashMap::new(),
    }
}

fn load_state_from(path: &Path) -> State {
    let loaded = store::load_from(path);
    let missing = loaded.is_none();
    let conns = loaded.unwrap_or_else(|| vec![seed_config()]);
    let state = state_from(
        conns,
        path.to_path_buf(),
        path.with_extension("history.json"),
        path.with_extension("saved.json"),
        Vec::new(),
        Vec::new(),
    );
    if missing {
        let _ = store::save_to(path, &state.conns);
    }
    state
}

fn init_state() -> State {
    let mut state = load_state_from(&store::default_path());
    state.history_path = store::history_path();
    state.saved_path = store::saved_queries_path();
    state.history = store::load_history();
    state.saved = store::load_saved_queries();
    state.next_saved_id = state
        .saved
        .iter()
        .map(|query| query.id)
        .max()
        .map_or(1, |max| max + 1);
    state
}

fn persist_history(s: &State) {
    let _ = if s.history_path == store::history_path() {
        store::save_history(&s.history)
    } else {
        store::save_history_to(&s.history_path, &s.history)
    };
}

fn persist_saved(s: &State) {
    let _ = if s.saved_path == store::saved_queries_path() {
        store::save_saved_queries(&s.saved)
    } else {
        store::save_saved_queries_to(&s.saved_path, &s.saved)
    };
}

fn seed_config() -> ConnectionConfig {
    ConnectionConfig {
        id: ConnId(1),
        name: "Local test".into(),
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

fn setup(s: &mut State, waker: rune::Waker) {
    s.waker = Some(waker);
}

fn apply_sidebar_tree_filter(s: &mut State) {
    let query = s.sidebar_filter.text.trim().to_lowercase();
    if query.is_empty() {
        s.schema_tree.clear_filter();
    } else {
        s.schema_tree.filter(|node| {
            node.name.to_lowercase().contains(&query)
                || node.label.to_lowercase().contains(&query)
        });
    }
    s.sidebar_filter_applied = query;
}

pub fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    sync_import_preview(s);
    let mut changed = false;
    let query = s.sidebar_filter.text.trim().to_lowercase();
    if query != s.sidebar_filter_applied {
        apply_sidebar_tree_filter(s);
        changed = true;
    }
    while let Ok(event) = s.events_rx.try_recv() {
        changed |= match event {
            AppEvent::Conn(event) => step_conn(s, event),
            AppEvent::Catalog(event) => step_catalog(s, event),
            AppEvent::Browse(event) => step_browse(s, event),
            AppEvent::Query(tab, generation, event) => {
                if s.query_gens.get(&tab).copied() == Some(generation) {
                    step_query(s, tab, event)
                } else {
                    false
                }
            }
            AppEvent::Edit(outcome) => step_edit(s, outcome),
            AppEvent::Import(outcome) => step_import(s, outcome),
        };
    }
    if matches!(s.conn, ConnectionState::Connecting) {
        tx.wake_after(Duration::from_millis(50));
    }
    changed
}

fn step_conn(s: &mut State, event: ConnEvent) -> bool {
    let before = s.conn.clone();
    let effects = s.conn.step(event);
    apply_effects(s, effects, None);
    if !matches!(
        s.conn,
        ConnectionState::Connecting | ConnectionState::Connected(_)
    ) {
        s.db = None;
    }
    let entered_connected = !matches!(before, ConnectionState::Connected(_))
        && matches!(s.conn, ConnectionState::Connected(_));
    let left_active = matches!(
        before,
        ConnectionState::Connecting | ConnectionState::Connected(_)
    ) && !matches!(
        s.conn,
        ConnectionState::Connecting | ConnectionState::Connected(_)
    );
    let mut catalog_changed = false;
    let mut browse_changed = false;
    let mut query_changed = false;
    if entered_connected {
        if let Some(handle) = s.db.as_ref() {
            handle.load_catalog();
        }
        catalog_changed = step_catalog(s, CatalogEvent::Load);
    } else if left_active {
        catalog_changed = step_catalog(s, CatalogEvent::Clear);
        browse_changed = step_browse(s, BrowseEvent::Close);
        s.edits.rollback();
        s.edit_error = None;
        s.editing_cell = None;
        s.cell_edit = TextEdit::default();
        s.pk_column.clear();
        s.export_dialog = None;
        s.import_dialog = None;
        s.query_gens.clear();
        query_changed = clear_query_tabs(s);
    }
    s.conn != before || catalog_changed || browse_changed || query_changed
}

fn new_results_table(tab: u64) -> rune_kit::TableState {
    rune_kit::TableState::new().key(format!("results-table-{tab}"))
}

fn step_query(s: &mut State, tab: u64, event: QueryEvent) -> bool {
    let Some(index) = s.tabs.iter().position(|query_tab| query_tab.id == tab) else {
        return false;
    };
    let before = s.tabs[index].query.clone();
    let duration_ms = match &event {
        QueryEvent::Finished(result) => Some(result.execution_ms),
        QueryEvent::Failed(_) => Some(0.0),
        _ => None,
    };
    let running_sql = match &before {
        QueryState::Running(sql) => Some(sql.clone()),
        _ => None,
    };
    let effects = s.tabs[index].query.step(event);
    let changed = s.tabs[index].query != before;
    if changed {
        if matches!(
            s.tabs[index].query,
            QueryState::Results(_) | QueryState::Idle | QueryState::Error(_)
        ) {
            s.query_gens.remove(&tab);
        }
        if matches!(
            s.tabs[index].query,
            QueryState::Results(_) | QueryState::Idle
        ) {
            s.tabs[index].results_table = new_results_table(tab);
        }
        apply_effects(s, effects, Some(tab));
        if let (Some(duration_ms), Some(sql)) = (duration_ms, running_sql) {
            record_history(s, sql, duration_ms);
        }
    }
    changed
}

fn now_rfc3339_utc() -> String {
    format_rfc3339_utc(SystemTime::now())
}

fn format_rfc3339_utc(time: SystemTime) -> String {
    let secs = match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs() as i64,
        Err(before) => {
            let elapsed = before.duration();
            let whole = elapsed.as_secs() as i64;
            if elapsed.subsec_nanos() == 0 {
                -whole
            } else {
                -whole - 1
            }
        }
    };
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = day_secs / 3_600;
    let minute = (day_secs % 3_600) / 60;
    let second = day_secs % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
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

fn record_history(s: &mut State, sql: String, duration_ms: f64) {
    let duration_us = (duration_ms.max(0.0) * 1000.0).round() as u64;
    let connection = match &s.conn {
        ConnectionState::Connected(info) => info.config.name.clone(),
        _ => s
            .selected
            .and_then(|id| s.conns.iter().find(|config| config.id == id))
            .map(|config| config.name.clone())
            .unwrap_or_default(),
    };
    s.history
        .retain(|entry| !(entry.sql == sql && entry.connection == connection));
    s.history.insert(
        0,
        HistoryEntry {
            sql,
            connection,
            executed_at: now_rfc3339_utc(),
            duration_us,
        },
    );
    s.history.truncate(store::HISTORY_LIMIT);
    persist_history(s);
}

fn clear_query_tabs(s: &mut State) -> bool {
    let ids: Vec<u64> = s.tabs.iter().map(|tab| tab.id).collect();
    let mut changed = false;
    for id in ids {
        changed |= step_query(s, id, QueryEvent::Clear);
        if let Some(tab) = s.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.results_table = new_results_table(id);
            tab.completion = CompletionState::Hidden;
        }
    }
    changed
}

pub fn run_query(s: &mut State) {
    if !matches!(s.conn, ConnectionState::Connected(_)) {
        return;
    }
    let Some(tab) = s.current_tab() else {
        return;
    };
    let id = tab.id;
    let sql = tab.edit.text.clone();
    step_query(s, id, QueryEvent::Run(sql));
}

pub fn cancel_query(s: &mut State) {
    let Some(tab) = s.current_tab() else {
        return;
    };
    let id = tab.id;
    step_query(s, id, QueryEvent::Cancel);
}

pub fn format_query(s: &mut State) {
    let Some(tab) = s.current_tab_mut() else {
        return;
    };
    if matches!(tab.query, QueryState::Running(_)) {
        return;
    }
    tab.edit = TextEdit::new(format::format_sql(&tab.edit.text));
    tab.completion = CompletionState::Hidden;
}

pub fn format_key(s: &mut State, ev: &KeyEvent) -> bool {
    if matches!(&ev.key, Key::Command('f') | Key::Command('F'))
        && ev.mods == (Mods::CMD | Mods::SHIFT)
    {
        format_query(s);
        return true;
    }
    false
}

pub fn select_tab(s: &mut State, id: u64) {
    if s.tabs.iter().any(|tab| tab.id == id) {
        if s.active_tab != Some(id) {
            dismiss_completion(s);
        }
        s.active_tab = Some(id);
    }
}

const SQL_KEYWORDS: &[&str] = &[
    "ALTER", "AND", "AS", "BY", "CREATE", "DEFAULT", "DELETE", "DISTINCT", "DROP", "FROM",
    "GROUP", "HAVING", "INNER", "INSERT", "INTO", "JOIN", "KEY", "LEFT", "LIMIT", "NOT",
    "NULL", "OFFSET", "ON", "OR", "ORDER", "PRIMARY", "RETURNING", "SELECT", "SET", "TABLE",
    "UNION", "UPDATE", "VALUES", "VIEW", "WHERE", "WITH",
];

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn ident_start(text: &str, end: usize) -> usize {
    let bytes = text.as_bytes();
    let mut start = end.min(bytes.len());
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    start
}

fn schema_tables(catalog: &Catalog, qualifier: &str) -> Option<Vec<String>> {
    catalog
        .iter()
        .find(|schema| schema.name.eq_ignore_ascii_case(qualifier))
        .map(|schema| {
            schema
                .tables
                .iter()
                .map(|table| table.name.clone())
                .collect()
        })
}

fn table_columns(catalog: &Catalog, qualifier: &str) -> Vec<String> {
    let mut columns = Vec::new();
    for schema in catalog {
        for table in &schema.tables {
            if table.name.eq_ignore_ascii_case(qualifier) {
                columns.extend(table.columns.iter().map(|column| column.name.clone()));
            }
        }
    }
    columns
}

fn last_mentioned_table<'a>(
    catalog: &'a Catalog,
    before: &str,
) -> Option<(String, &'a TableEntry)> {
    let bytes = before.as_bytes();
    let mut last = None;
    let mut i = 0;
    while i < bytes.len() {
        if is_ident_byte(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let word = &before[start..i];
            for schema in catalog {
                for table in &schema.tables {
                    if table.name.eq_ignore_ascii_case(word) {
                        last = Some((table.name.clone(), table));
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    last
}

fn rank_candidates(candidates: impl IntoIterator<Item = String>, token: &str) -> Vec<String> {
    let needle = token.to_ascii_lowercase();
    let mut seen: Vec<String> = Vec::new();
    let mut scored: Vec<(u8, String, String)> = Vec::new();
    for candidate in candidates {
        if seen.iter().any(|existing| existing == &candidate) {
            continue;
        }
        seen.push(candidate.clone());
        let lower = candidate.to_ascii_lowercase();
        if !needle.is_empty() && lower == needle {
            continue;
        }
        let rank = if lower.starts_with(&needle) {
            0
        } else if lower.contains(&needle) {
            1
        } else {
            continue;
        };
        scored.push((rank, lower, candidate));
    }
    scored.sort_by(|a, b| (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2)));
    scored
        .into_iter()
        .take(12)
        .map(|(_, _, candidate)| candidate)
        .collect()
}

fn suggestions_for(
    catalog: Option<&Catalog>,
    text: &str,
    caret: usize,
) -> Option<(Vec<String>, usize, usize)> {
    let caret = caret.min(text.len());
    let word_start = ident_start(text, caret);
    let token = &text[word_start..caret];
    let dotted = word_start > 0 && text.as_bytes()[word_start - 1] == b'.';
    if dotted {
        let dot = word_start - 1;
        let qualifier = &text[ident_start(text, dot)..dot];
        let mut candidates = Vec::new();
        if let Some(catalog) = catalog {
            if let Some(tables) = schema_tables(catalog, qualifier) {
                candidates.extend(tables);
            } else {
                candidates.extend(table_columns(catalog, qualifier));
            }
        }
        let items = rank_candidates(candidates, token);
        if items.is_empty() {
            return None;
        }
        Some((items, word_start, caret))
    } else {
        if token.chars().count() < 2 {
            return None;
        }
        let mut candidates: Vec<String> = SQL_KEYWORDS
            .iter()
            .map(|keyword| keyword.to_string())
            .collect();
        if let Some(catalog) = catalog {
            for schema in catalog {
                candidates.push(schema.name.clone());
                for table in &schema.tables {
                    candidates.push(table.name.clone());
                    candidates.push(format!("{}.{}", schema.name, table.name));
                }
            }
            if let Some((table_name, table)) =
                last_mentioned_table(catalog, &text[..word_start])
            {
                for column in &table.columns {
                    candidates.push(column.name.clone());
                    candidates.push(format!("{table_name}.{}", column.name));
                }
            }
        }
        let items = rank_candidates(candidates, token);
        if items.is_empty() {
            return None;
        }
        Some((items, word_start, caret))
    }
}

pub fn refresh_completion(s: &mut State) {
    let next = {
        let Some(tab) = s.current_tab() else {
            return;
        };
        let catalog = match &s.catalog {
            CatalogState::Loaded(snapshot) => Some(&snapshot.catalog),
            _ => None,
        };
        match suggestions_for(catalog, &tab.edit.text, tab.edit.focus) {
            Some((items, token_start, token_end)) => CompletionState::Open {
                items,
                selected: 0,
                token_start,
                token_end,
            },
            None => CompletionState::Hidden,
        }
    };
    if let Some(tab) = s.current_tab_mut() {
        tab.completion = next;
    }
}

pub fn dismiss_completion(s: &mut State) {
    if let Some(tab) = s.current_tab_mut() {
        tab.completion = CompletionState::Hidden;
    }
}

pub fn set_completion_index(s: &mut State, index: usize) {
    if let Some(tab) = s.current_tab_mut()
        && let CompletionState::Open { items, selected, .. } = &mut tab.completion
        && index < items.len()
    {
        *selected = index;
    }
}

pub fn accept_completion(s: &mut State, choice: &str) {
    let Some(tab) = s.current_tab_mut() else {
        return;
    };
    let (token_start, token_end) = match &tab.completion {
        CompletionState::Open {
            token_start,
            token_end,
            ..
        } => (*token_start, *token_end),
        CompletionState::Hidden => return,
    };
    tab.edit.set_selection(token_start, token_end);
    tab.edit.insert(choice);
    tab.edit.set_caret(token_start + choice.len());
    tab.completion = CompletionState::Hidden;
}

pub fn completion_key(s: &mut State, ev: &KeyEvent) -> bool {
    let selected = match s.current_tab().map(|tab| &tab.completion) {
        Some(CompletionState::Open { items, selected, .. }) => (*selected, items.len()),
        _ => return false,
    };
    let (selected, len) = selected;
    match &ev.key {
        Key::Up => {
            set_completion_index(s, if selected == 0 { len - 1 } else { selected - 1 });
            true
        }
        Key::Down => {
            set_completion_index(s, (selected + 1) % len);
            true
        }
        Key::Enter | Key::Tab => {
            let choice = match s.current_tab().map(|tab| &tab.completion) {
                Some(CompletionState::Open { items, selected, .. }) => {
                    items.get(*selected).cloned()
                }
                _ => None,
            };
            if let Some(choice) = choice {
                accept_completion(s, &choice);
            }
            true
        }
        Key::Escape => {
            dismiss_completion(s);
            true
        }
        _ => false,
    }
}

pub fn new_query_tab(s: &mut State) {
    let id = s.next_tab_id;
    s.next_tab_id += 1;
    s.tabs.push(QueryTab::new_tab(id));
    s.active_tab = Some(id);
}

pub fn close_query_tab(s: &mut State, id: u64) {
    if s.tabs.len() <= 1 {
        return;
    }
    let Some(index) = s.tabs.iter().position(|tab| tab.id == id) else {
        return;
    };
    s.tabs.remove(index);
    s.query_gens.remove(&id);
    if s.active_tab == Some(id) {
        let next = index.min(s.tabs.len() - 1);
        s.active_tab = Some(s.tabs[next].id);
    }
}

pub const PAGE_SIZE: u64 = 20;

fn step_browse(s: &mut State, event: BrowseEvent) -> bool {
    let before = s.browse.clone();
    let _ = s.browse.step(event);
    if s.browse != before && matches!(s.browse, BrowseState::Hidden) {
        s.browse_table = rune_kit::TableState::new().key("browse-table");
        s.edits.rollback();
        s.edit_error = None;
        s.editing_cell = None;
        s.cell_edit = TextEdit::default();
        s.pk_column.clear();
    }
    s.browse != before
}

pub fn open_browse(s: &mut State, target: BrowseTarget, offset: u64) {
    let (columns, order_by, pk_column) = {
        let CatalogState::Loaded(snapshot) = &s.catalog else {
            return;
        };
        let catalog = &snapshot.catalog;
        let Some(table) = catalog
            .iter()
            .find(|schema| schema.name == target.schema)
            .and_then(|schema| schema.tables.iter().find(|table| table.name == target.name))
        else {
            return;
        };
        let columns: Vec<String> = table
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        let primary_keys: Vec<&str> = table
            .columns
            .iter()
            .filter(|column| column.primary_key)
            .map(|column| column.name.as_str())
            .collect();
        let order_by = primary_keys.first().map(|name| (*name).to_string());
        let pk_column = if table.kind == TableKind::Table && primary_keys.len() == 1 {
            primary_keys[0].to_string()
        } else {
            String::new()
        };
        (columns, order_by, pk_column)
    };
    if let Some(id) = s.active_tab {
        let _ = step_query(s, id, QueryEvent::Clear);
    }
    if !step_browse(s, BrowseEvent::Open(target.clone(), offset)) {
        return;
    }
    s.edits.rollback();
    s.edit_error = None;
    s.editing_cell = None;
    s.cell_edit = TextEdit::default();
    s.pk_column = pk_column;
    if let Some(handle) = s.db.as_ref() {
        handle.browse(target, columns, order_by, offset, PAGE_SIZE);
    }
}

const ERD_GRID_COLUMNS: usize = 4;
const ERD_GRID_SPACING_X: f32 = 260.0;
const ERD_GRID_SPACING_Y: f32 = 180.0;
pub(crate) const ERD_NODE_WIDTH: f32 = 220.0;
pub(crate) const ERD_VISIBLE_COLUMNS: usize = 12;

/// Deterministic initial ERD layout: a 4-column grid ordered by schema then table name, with each
/// row centered around the world origin (the graph camera defaults to centering the world origin).
/// A real auto-layout (force-directed or layered) is a later refinement.
fn erd_layout(index: usize, total: usize) -> [f32; 2] {
    let column = index % ERD_GRID_COLUMNS;
    let row = index / ERD_GRID_COLUMNS;
    let row_count = total.div_ceil(ERD_GRID_COLUMNS).max(1);
    let count_in_row = if row + 1 == row_count {
        total - row * ERD_GRID_COLUMNS
    } else {
        ERD_GRID_COLUMNS
    };
    let row_width = (count_in_row.saturating_sub(1)) as f32 * ERD_GRID_SPACING_X + ERD_NODE_WIDTH;
    let left = -row_width / 2.0;
    let centered_row = row as f32 - (row_count as f32 - 1.0) / 2.0;
    [
        left + column as f32 * ERD_GRID_SPACING_X,
        centered_row * ERD_GRID_SPACING_Y,
    ]
}

pub(crate) fn erd_node_height(column_count: usize) -> f32 {
    let visible = column_count.min(ERD_VISIBLE_COLUMNS);
    let more = if column_count > ERD_VISIBLE_COLUMNS {
        16.0
    } else {
        0.0
    };
    40.0 + visible as f32 * 20.0 + more
}

pub fn open_erd(s: &mut State) {
    let CatalogState::Loaded(snapshot) = &s.catalog else {
        return;
    };
    let mut tables: Vec<(&SchemaEntry, &TableEntry)> = snapshot
        .catalog
        .iter()
        .flat_map(|schema| schema.tables.iter().map(move |table| (schema, table)))
        .collect();
    tables.sort_by(|a, b| (&a.0.name, &a.1.name).cmp(&(&b.0.name, &b.1.name)));
    let foreign_keys = &snapshot.foreign_keys;
    let mut graph = NodeGraphState::new().with_default_edge_markers(EdgeMarkers::directed());
    for (index, (schema, table)) in tables.iter().enumerate() {
        let node_id = format!("{}.{}", schema.name, table.name);
        let mut outgoing: BTreeSet<&str> = BTreeSet::new();
        let mut incoming: BTreeSet<&str> = BTreeSet::new();
        for fk in foreign_keys {
            if fk.from_schema == schema.name && fk.from_table == table.name {
                outgoing.insert(fk.from_column.as_str());
            }
            if fk.to_schema == schema.name && fk.to_table == table.name {
                incoming.insert(fk.to_column.as_str());
            }
        }
        let mut node = GraphNode::new(node_id, table.name.clone(), erd_layout(index, tables.len()))
            .size(ERD_NODE_WIDTH, erd_node_height(table.columns.len()));
        let mut added: BTreeSet<&str> = BTreeSet::new();
        for column in &table.columns {
            let name = column.name.as_str();
            if outgoing.contains(name) {
                node = node.port(
                    PortSpec::output(name.to_string(), name.to_string()).side(PortSide::Left),
                );
                added.insert(name);
            } else if incoming.contains(name) {
                node = node.port(
                    PortSpec::input(name.to_string(), name.to_string()).side(PortSide::Right),
                );
                added.insert(name);
            }
        }
        for name in outgoing.iter().chain(incoming.iter()) {
            if !table.columns.iter().any(|column| column.name == *name) && added.insert(*name)
            {
                if outgoing.contains(name) {
                    node = node.port(
                        PortSpec::output((*name).to_string(), (*name).to_string())
                            .side(PortSide::Left),
                    );
                } else {
                    node = node.port(
                        PortSpec::input((*name).to_string(), (*name).to_string())
                            .side(PortSide::Right),
                    );
                }
            }
        }
        graph.add_node(node);
    }
    for (index, fk) in foreign_keys.iter().enumerate() {
        let from_node = format!("{}.{}", fk.from_schema, fk.from_table);
        let to_node = format!("{}.{}", fk.to_schema, fk.to_table);
        graph.add_edge(GraphEdge::new(
            format!("fk-{index}"),
            PortEndpoint::new(from_node, fk.from_column.clone()),
            PortEndpoint::new(to_node, fk.to_column.clone()),
        ));
    }
    s.erd = graph;
    s.erd_open = true;
}

pub fn close_erd(s: &mut State) {
    s.erd_open = false;
}

fn step_edit(s: &mut State, outcome: EditOutcome) -> bool {
    match outcome {
        EditOutcome::Clean => false,
        EditOutcome::Applied {
            failed: Some(message),
            ..
        } => {
            s.edit_error = Some(message);
            true
        }
        EditOutcome::Applied {
            failed: None, ..
        } => {
            s.edits.rollback();
            s.edit_error = None;
            s.editing_cell = None;
            s.cell_edit = TextEdit::default();
            if let BrowseState::Loaded(target, offset, _) = &s.browse {
                let target = target.clone();
                let offset = *offset;
                open_browse(s, target, offset);
            }
            true
        }
    }
}

fn step_import(s: &mut State, outcome: EditOutcome) -> bool {
    match outcome {
        EditOutcome::Clean => false,
        EditOutcome::Applied {
            committed: _,
            failed: Some(message),
        } => {
            if let Some(dialog) = s.import_dialog.as_mut() {
                dialog.status = Some(ImportStatus::Error(message));
            }
            true
        }
        EditOutcome::Applied {
            committed,
            failed: None,
        } => {
            let target = s.import_dialog.as_ref().and_then(|dialog| dialog.target.clone());
            if let Some(dialog) = s.import_dialog.as_mut() {
                let message = match &target {
                    Some(target) => format!(
                        "Imported {committed} rows into {}.{}",
                        target.schema, target.name
                    ),
                    None => format!("Imported {committed} rows"),
                };
                dialog.status = Some(ImportStatus::Success(message));
            }
            if let Some(target) = target {
                open_browse(s, target, 0);
            }
            true
        }
    }
}

fn value_to_edit_text(value: &SqlValue) -> String {
    match value {
        SqlValue::Null => "NULL".into(),
        SqlValue::Bool(value) => value.to_string(),
        SqlValue::Int(value) => value.to_string(),
        SqlValue::Float(value) => value.to_string(),
        SqlValue::Text(value) | SqlValue::Other(value) => value.clone(),
        SqlValue::Bytes(bytes) => {
            let mut out = String::from("\\x");
            for byte in bytes {
                out.push_str(&format!("{byte:02x}"));
            }
            out
        }
    }
}

fn parse_cell_edit(text: &str, current: Option<&SqlValue>, type_name: &str) -> SqlValue {
    if text == "NULL" {
        return SqlValue::Null;
    }
    let int_column = matches!(current, Some(SqlValue::Int(_)))
        || matches!(type_name, "int2" | "int4" | "int8" | "smallint" | "integer" | "bigint");
    if int_column {
        if let Ok(value) = text.trim().parse::<i64>() {
            return SqlValue::Int(value);
        }
    }
    let float_column = matches!(current, Some(SqlValue::Float(_)))
        || matches!(type_name, "float4" | "float8" | "real" | "double precision");
    if float_column {
        if let Ok(value) = text.trim().parse::<f64>() {
            return SqlValue::Float(value);
        }
    }
    let bool_column = matches!(current, Some(SqlValue::Bool(_)))
        || matches!(type_name, "bool" | "boolean");
    if bool_column {
        match text.trim().to_ascii_lowercase().as_str() {
            "true" | "t" | "1" => return SqlValue::Bool(true),
            "false" | "f" | "0" => return SqlValue::Bool(false),
            _ => {}
        }
    }
    SqlValue::Text(text.to_string())
}

pub fn pending_add_rows(actions: &[EditAction]) -> Vec<&[(String, SqlValue)]> {
    actions
        .iter()
        .filter_map(|action| match action {
            EditAction::AddRow { values } => Some(values.as_slice()),
            _ => None,
        })
        .collect()
}

fn rebuild_edits(s: &mut State, actions: Vec<EditAction>) {
    s.edits.rollback();
    for action in actions {
        s.edits.record(action);
    }
}

fn update_pending_add_cell(s: &mut State, add_index: usize, column: &str, value: SqlValue) {
    let mut actions = s.edits.pending_actions().to_vec();
    let mut add_seen = 0usize;
    for action in actions.iter_mut() {
        if let EditAction::AddRow { values } = action {
            if add_seen == add_index {
                if let Some((_, slot)) = values.iter_mut().find(|(name, _)| name == column) {
                    *slot = value;
                }
                break;
            }
            add_seen += 1;
        }
    }
    rebuild_edits(s, actions);
}

fn remove_pending_add_row(s: &mut State, add_index: usize) {
    let mut add_seen = 0usize;
    let mut actions = Vec::new();
    for action in s.edits.pending_actions().iter().cloned() {
        if matches!(action, EditAction::AddRow { .. }) {
            let skip = add_seen == add_index;
            add_seen += 1;
            if skip {
                continue;
            }
        }
        actions.push(action);
    }
    rebuild_edits(s, actions);
}

pub fn begin_cell_edit(s: &mut State, row: usize, col: usize) {
    if s.pk_column.is_empty() {
        return;
    }
    let seed = {
        let BrowseState::Loaded(_, _, page) = &s.browse else {
            return;
        };
        let Some(column) = page.result.columns.get(col) else {
            return;
        };
        let real_rows = page.result.rows.len();
        if row < real_rows {
            let Some(pk_idx) = page
                .result
                .columns
                .iter()
                .position(|column| column.name == s.pk_column)
            else {
                return;
            };
            let Some(row_values) = page.result.rows.get(row) else {
                return;
            };
            let Some(row_pk) = row_values.get(pk_idx) else {
                return;
            };
            let pending = s.edits.actions().iter().rev().find_map(|action| match action {
                EditAction::SetCell {
                    row_pk: pk,
                    column: col_name,
                    new_value,
                } if pk == row_pk && col_name == &column.name => Some(new_value),
                _ => None,
            });
            let Some(value) = pending.or_else(|| row_values.get(col)) else {
                return;
            };
            value_to_edit_text(value)
        } else {
            let add_index = row - real_rows;
            let adds = pending_add_rows(s.edits.pending_actions());
            let Some(values) = adds.get(add_index) else {
                return;
            };
            let Some((_, value)) = values.iter().find(|(name, _)| name == &column.name) else {
                return;
            };
            value_to_edit_text(value)
        }
    };
    s.cell_edit = TextEdit::new(seed);
    s.editing_cell = Some((row, col));
}

enum CellEditTarget {
    Cell {
        row_pk: SqlValue,
        column: String,
        new_value: SqlValue,
    },
    AddRow {
        add_index: usize,
        column: String,
        new_value: SqlValue,
    },
}

pub fn confirm_cell_edit(s: &mut State) {
    let Some((row, col)) = s.editing_cell else {
        return;
    };
    let target = {
        let BrowseState::Loaded(_, _, page) = &s.browse else {
            cancel_cell_edit(s);
            return;
        };
        let Some(column) = page.result.columns.get(col) else {
            cancel_cell_edit(s);
            return;
        };
        let real_rows = page.result.rows.len();
        if row < real_rows {
            let Some(pk_idx) = page
                .result
                .columns
                .iter()
                .position(|column| column.name == s.pk_column)
            else {
                cancel_cell_edit(s);
                return;
            };
            let Some(row_pk) = page
                .result
                .rows
                .get(row)
                .and_then(|values| values.get(pk_idx))
                .cloned()
            else {
                cancel_cell_edit(s);
                return;
            };
            let current = page.result.rows.get(row).and_then(|values| values.get(col));
            let new_value = parse_cell_edit(&s.cell_edit.text, current, &column.type_name);
            CellEditTarget::Cell {
                row_pk,
                column: column.name.clone(),
                new_value,
            }
        } else {
            let add_index = row - real_rows;
            let adds = pending_add_rows(s.edits.pending_actions());
            let Some(values) = adds.get(add_index) else {
                cancel_cell_edit(s);
                return;
            };
            let Some((_, current)) = values.iter().find(|(name, _)| name == &column.name) else {
                cancel_cell_edit(s);
                return;
            };
            let new_value = parse_cell_edit(&s.cell_edit.text, Some(current), &column.type_name);
            CellEditTarget::AddRow {
                add_index,
                column: column.name.clone(),
                new_value,
            }
        }
    };
    match target {
        CellEditTarget::Cell {
            row_pk,
            column,
            new_value,
        } => s.edits.record(EditAction::SetCell {
            row_pk,
            column,
            new_value,
        }),
        CellEditTarget::AddRow {
            add_index,
            column,
            new_value,
        } => update_pending_add_cell(s, add_index, &column, new_value),
    }
    s.editing_cell = None;
    s.cell_edit = TextEdit::default();
}

pub fn cancel_cell_edit(s: &mut State) {
    s.editing_cell = None;
    s.cell_edit = TextEdit::default();
}

pub fn cell_edit_key(s: &mut State, ev: &KeyEvent) -> bool {
    match ev.key {
        Key::Escape => {
            cancel_cell_edit(s);
            true
        }
        Key::Enter => {
            confirm_cell_edit(s);
            true
        }
        Key::Tab => {
            confirm_cell_edit(s);
            false
        }
        _ => false,
    }
}

fn is_int_type(type_name: &str) -> bool {
    matches!(
        type_name,
        "int2" | "int4" | "int8" | "smallint" | "integer" | "bigint"
    )
}

fn default_edit_value(column: &ColumnEntry) -> SqlValue {
    if column.primary_key {
        return if is_int_type(&column.data_type) {
            SqlValue::Int(0)
        } else {
            SqlValue::Text(String::new())
        };
    }
    if column.nullable {
        return SqlValue::Null;
    }
    match column.data_type.as_str() {
        "bool" | "boolean" => SqlValue::Bool(false),
        type_name if is_int_type(type_name) => SqlValue::Int(0),
        _ => SqlValue::Text(String::new()),
    }
}

pub fn add_pending_row(s: &mut State) {
    if s.pk_column.is_empty() {
        return;
    }
    let BrowseState::Loaded(target, _, _) = &s.browse else {
        return;
    };
    let CatalogState::Loaded(snapshot) = &s.catalog else {
        return;
    };
    let catalog = &snapshot.catalog;
    let Some(table) = catalog
        .iter()
        .find(|schema| schema.name == target.schema)
        .and_then(|schema| schema.tables.iter().find(|table| table.name == target.name))
    else {
        return;
    };
    let values = table
        .columns
        .iter()
        .map(|column| (column.name.clone(), default_edit_value(column)))
        .collect();
    s.edits.record(EditAction::AddRow { values });
}

pub fn mark_row_delete(s: &mut State, row_index: usize) {
    if s.pk_column.is_empty() {
        return;
    }
    let real_pk = {
        let BrowseState::Loaded(_, _, page) = &s.browse else {
            return;
        };
        let real_rows = page.result.rows.len();
        if row_index >= real_rows {
            let add_index = row_index - real_rows;
            if add_index >= pending_add_rows(s.edits.pending_actions()).len() {
                return;
            }
            remove_pending_add_row(s, add_index);
            if s.editing_cell.is_some_and(|(row, _)| row == row_index) {
                cancel_cell_edit(s);
            }
            return;
        }
        let Some(pk_idx) = page
            .result
            .columns
            .iter()
            .position(|column| column.name == s.pk_column)
        else {
            return;
        };
        let Some(pk) = page
            .result
            .rows
            .get(row_index)
            .and_then(|values| values.get(pk_idx))
            .cloned()
        else {
            return;
        };
        pk
    };
    let already_marked = s.edits.pending_actions().iter().any(|action| {
        matches!(action, EditAction::DeleteRow { row_pk } if *row_pk == real_pk)
    });
    if already_marked {
        let actions = s
            .edits
            .pending_actions()
            .iter()
            .filter(|action| {
                !matches!(action, EditAction::DeleteRow { row_pk } if *row_pk == real_pk)
            })
            .cloned()
            .collect();
        rebuild_edits(s, actions);
    } else {
        s.edits.record(EditAction::DeleteRow { row_pk: real_pk });
    }
}

pub fn commit_edits(s: &mut State) {
    if !s.edits.is_dirty() || s.pk_column.is_empty() {
        return;
    }
    let Some(handle) = s.db.as_ref() else {
        return;
    };
    let BrowseState::Loaded(target, _, _) = &s.browse else {
        return;
    };
    let target = target.clone();
    let pk_column = s.pk_column.clone();
    let edits = s.edits.pending_actions().to_vec();
    if edits.is_empty() {
        return;
    }
    s.editing_cell = None;
    s.cell_edit = TextEdit::default();
    s.edit_error = None;
    handle.apply_edits(target, pk_column, edits);
}

pub fn rollback_edits(s: &mut State) {
    s.edits.rollback();
    s.edit_error = None;
    s.editing_cell = None;
    s.cell_edit = TextEdit::default();
}

pub fn browse_prev(s: &mut State) {
    let BrowseState::Loaded(target, offset, _) = &s.browse else {
        return;
    };
    let target = target.clone();
    let next = offset.saturating_sub(PAGE_SIZE);
    open_browse(s, target, next);
}

pub fn browse_next(s: &mut State) {
    let BrowseState::Loaded(target, offset, page) = &s.browse else {
        return;
    };
    if offset + PAGE_SIZE >= page.total_rows {
        return;
    }
    let target = target.clone();
    let next = offset + PAGE_SIZE;
    open_browse(s, target, next);
}

fn step_catalog(s: &mut State, event: CatalogEvent) -> bool {
    let before = s.catalog.clone();
    let _ = s.catalog.step(event);
    if s.catalog != before {
        match &s.catalog {
            CatalogState::Loaded(snapshot) => {
                s.schema_tree = build_schema_tree(&snapshot.catalog);
                apply_sidebar_tree_filter(s);
            }
            _ => s.schema_tree.clear(),
        }
        s.erd = rune_kit::NodeGraphState::new();
        s.erd_open = false;
    }
    s.catalog != before
}

fn build_schema_tree(catalog: &Catalog) -> rune_kit::TreeModel<SchemaNode> {
    let mut tree = rune_kit::TreeModel::new().key("schema-tree");
    for schema in catalog {
        let schema_id = format!("schema:{}", schema.name);
        tree.insert_branch(
            None,
            schema_id.clone(),
            SchemaNode {
                label: schema.name.clone(),
                kind: SchemaNodeKind::Schema,
                schema: schema.name.clone(),
                name: schema.name.clone(),
            },
        );
        for table in &schema.tables {
            let (kind, kind_name) = match table.kind {
                TableKind::Table => (SchemaNodeKind::Table, "table"),
                TableKind::View => (SchemaNodeKind::View, "view"),
            };
            let id = format!("object:{}:{}", schema.name, table.name);
            tree.insert(
                Some(&schema_id),
                id,
                SchemaNode {
                    label: format!("{} ({})", table.name, kind_name),
                    kind,
                    schema: schema.name.clone(),
                    name: table.name.clone(),
                },
            );
        }
    }
    tree.expand_all();
    tree
}

fn apply_effects(s: &mut State, effects: Effects, tab: Option<u64>) {
    let Effects { actions, log: _ } = effects;
    for action in actions {
        match action {
            Action::Connect(config) => {
                s.db = Some(exec::spawn_worker(
                    config,
                    s.events_tx.clone(),
                    s.waker.clone(),
                ));
            }
            Action::Disconnect => {
                if let Some(handle) = s.db.take() {
                    handle.shutdown();
                }
            }
            Action::Execute(sql) => {
                if let Some(tab) = tab {
                    if s.db.is_some() {
                        s.query_seq += 1;
                        let generation = s.query_seq;
                        s.query_gens.insert(tab, generation);
                        if let Some(handle) = s.db.as_ref() {
                            handle.execute(tab, generation, sql);
                        }
                    }
                }
            }
            Action::Cancel => {
                if let Some(tab) = tab {
                    s.query_gens.remove(&tab);
                    if let Some(handle) = s.db.as_ref() {
                        handle.cancel();
                    }
                }
            }
        }
    }
}

pub fn can_connect(s: &State) -> bool {
    s.selected.is_some()
        && matches!(
            s.conn,
            ConnectionState::Disconnected | ConnectionState::Failed(_)
        )
}

fn request_connect_selected(s: &mut State) {
    if !can_connect(s) {
        return;
    }
    let Some(id) = s.selected else { return };
    let Some(config) = s.conns.iter().find(|config| config.id == id).cloned() else {
        return;
    };
    step_conn(s, ConnEvent::RequestConnect(config));
}

fn request_disconnect(s: &mut State) {
    step_conn(s, ConnEvent::RequestDisconnect);
}

pub fn open_new_dialog(s: &mut State) {
    s.dialog = Some(ConnectionDraft::new());
}

pub fn open_edit_dialog(s: &mut State) {
    let Some(id) = s.selected else { return };
    let Some(config) = s.conns.iter().find(|config| config.id == id) else {
        return;
    };
    s.dialog = Some(ConnectionDraft::from_config(config));
}

pub fn close_dialog(s: &mut State) {
    s.dialog = None;
}

pub fn close_export_dialog(s: &mut State) {
    s.export_dialog = None;
}

pub fn open_import_dialog(s: &mut State) {
    let target = match &s.browse {
        BrowseState::Loaded(target, _, _) if !s.pk_column.is_empty() => Some(target.clone()),
        _ => None,
    };
    s.import_dialog = Some(ImportDialogState {
        path: TextEdit::default(),
        delimiter: None,
        target,
        preview: None,
        status: None,
        open_menu: None,
        table: rune_kit::TableState::new().key("import-preview-table"),
        preview_input: None,
    });
}

pub fn close_import_dialog(s: &mut State) {
    s.import_dialog = None;
}

pub fn toggle_import_delimiter_menu(s: &mut State) {
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.open_menu = if dialog.open_menu == Some(ImportMenu::Delimiter) {
            None
        } else {
            Some(ImportMenu::Delimiter)
        };
    }
}

pub fn toggle_import_target_menu(s: &mut State) {
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.open_menu = if dialog.open_menu == Some(ImportMenu::Target) {
            None
        } else {
            Some(ImportMenu::Target)
        };
    }
}

pub fn close_import_menus(s: &mut State) {
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.open_menu = None;
    }
}

fn set_import_status(s: &mut State, status: ImportStatus) {
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.status = Some(status);
    }
}

pub fn set_import_path(s: &mut State, path: String) {
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.path = TextEdit::new(path);
    }
    refresh_import_preview(s);
}

pub fn set_import_delimiter(s: &mut State, value: &str) {
    let delimiter = match value {
        "semicolon" => Some(b';'),
        "tab" => Some(b'\t'),
        _ => None,
    };
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.delimiter = delimiter;
        dialog.open_menu = None;
    }
    refresh_import_preview(s);
}

pub fn set_import_target(s: &mut State, value: &str) {
    let target = {
        let CatalogState::Loaded(snapshot) = &s.catalog else {
            return;
        };
        let catalog = &snapshot.catalog;
        catalog
            .iter()
            .flat_map(|schema| {
                schema
                    .tables
                    .iter()
                    .map(move |table| (schema, table))
            })
            .find(|(schema, table)| {
                table.kind == TableKind::Table
                    && format!("{}.{}", schema.name, table.name) == value
            })
            .map(|(schema, table)| BrowseTarget {
                schema: schema.name.clone(),
                name: table.name.clone(),
            })
    };
    let Some(target) = target else {
        return;
    };
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.target = Some(target);
        dialog.open_menu = None;
    }
    refresh_import_preview(s);
}

fn sync_import_preview(s: &mut State) {
    let Some(dialog) = s.import_dialog.as_ref() else {
        return;
    };
    let input = (dialog.path.text.trim().to_string(), dialog.delimiter);
    if dialog.preview_input.as_ref() == Some(&input) {
        return;
    }
    refresh_import_preview(s);
}

pub fn refresh_import_preview(s: &mut State) {
    let Some(dialog) = s.import_dialog.as_mut() else {
        return;
    };
    let raw_path = dialog.path.text.trim().to_string();
    let input = (raw_path.clone(), dialog.delimiter);
    if raw_path.is_empty() {
        dialog.preview = None;
        dialog.status = None;
        dialog.preview_input = Some(input);
        return;
    }
    match import::read_csv(Path::new(&raw_path), dialog.delimiter) {
        Ok(preview) => {
            dialog.preview = Some(preview);
            dialog.status = None;
            dialog.preview_input = Some(input);
        }
        Err(message) => {
            dialog.preview = None;
            dialog.status = Some(ImportStatus::Error(message));
            dialog.preview_input = Some(input);
        }
    }
}

pub fn run_import(s: &mut State) {
    let Some((raw_path, delimiter, target, preview_columns)) = s.import_dialog.as_ref().map(|dialog| {
        (
            dialog.path.text.trim().to_string(),
            dialog.delimiter,
            dialog.target.clone(),
            dialog.preview.as_ref().map(|preview| preview.columns.clone()),
        )
    }) else {
        return;
    };
    if raw_path.is_empty() {
        set_import_status(s, ImportStatus::Error("CSV file path is required".into()));
        return;
    }
    let path = PathBuf::from(&raw_path);
    if !path.is_file() {
        set_import_status(s, ImportStatus::Error("CSV file not found".into()));
        return;
    }
    let Some(target) = target else {
        set_import_status(s, ImportStatus::Error("Choose a target table".into()));
        return;
    };
    let table_columns: Vec<(String, String)> = {
        let CatalogState::Loaded(snapshot) = &s.catalog else {
            set_import_status(s, ImportStatus::Error("Catalog is not loaded".into()));
            return;
        };
        let catalog = &snapshot.catalog;
        let Some(table) = catalog
            .iter()
            .find(|schema| schema.name == target.schema)
            .and_then(|schema| {
                schema
                    .tables
                    .iter()
                    .find(|table| table.name == target.name && table.kind == TableKind::Table)
            })
        else {
            set_import_status(
                s,
                ImportStatus::Error("Target table is not in the catalog".into()),
            );
            return;
        };
        table
            .columns
            .iter()
            .map(|column| (column.name.clone(), column.data_type.clone()))
            .collect()
    };
    let csv_columns = match preview_columns {
        Some(columns) if !columns.is_empty() => columns,
        _ => match import::read_csv(&path, delimiter) {
            Ok(preview) => preview.columns,
            Err(message) => {
                set_import_status(s, ImportStatus::Error(message));
                return;
            }
        },
    };
    let table_names: Vec<String> = table_columns
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let mapping = import::map_columns(&csv_columns, &table_names);
    let mut columns = Vec::new();
    let mut mapped: Vec<(usize, String)> = Vec::new();
    for (index, entry) in mapping.iter().enumerate() {
        if let Some(target_column) = &entry.target_column {
            let data_type = table_columns
                .iter()
                .find(|(name, _)| name == target_column)
                .map(|(_, data_type)| data_type.clone())
                .unwrap_or_default();
            columns.push(target_column.clone());
            mapped.push((index, data_type));
        }
    }
    if columns.is_empty() {
        set_import_status(
            s,
            ImportStatus::Error("No CSV columns match the target table".into()),
        );
        return;
    }
    let raw_rows = match import::csv_rows(&path, delimiter) {
        Ok(rows) => rows,
        Err(message) => {
            set_import_status(s, ImportStatus::Error(message));
            return;
        }
    };
    if raw_rows.is_empty() {
        set_import_status(s, ImportStatus::Error("CSV file has no data rows".into()));
        return;
    }
    let mut rows = Vec::with_capacity(raw_rows.len());
    for raw_row in &raw_rows {
        let projected: Vec<Option<String>> = mapped
            .iter()
            .map(|(index, _)| raw_row.get(*index).cloned().unwrap_or(None))
            .collect();
        let values = import::to_sql_values(&projected);
        let typed = values
            .into_iter()
            .zip(mapped.iter())
            .map(|(value, (_, data_type))| import::coerce_value(value, data_type))
            .collect();
        rows.push(typed);
    }
    if let Some(dialog) = s.import_dialog.as_mut() {
        dialog.status = None;
    }
    let Some(handle) = s.db.as_ref() else {
        set_import_status(s, ImportStatus::Error("Not connected".into()));
        return;
    };
    handle.import_csv(target, columns, rows);
}

fn set_active_editor(s: &mut State, sql: String) {
    if let Some(tab) = s.current_tab_mut() {
        tab.edit = TextEdit::new(sql);
        tab.completion = CompletionState::Hidden;
    }
}

pub fn save_current_query(s: &mut State) {
    if s.current_tab().is_none() {
        return;
    }
    s.save_query_dialog = Some(SaveQueryDraft {
        name: TextEdit::default(),
    });
}

pub fn cancel_save_query(s: &mut State) {
    s.save_query_dialog = None;
}

pub fn confirm_save_query(s: &mut State) {
    let Some(draft) = s.save_query_dialog.as_ref() else {
        return;
    };
    let name = draft.name.text.trim().to_string();
    if name.is_empty() {
        return;
    }
    let Some(tab) = s.current_tab() else { return };
    let sql = tab.edit.text.clone();
    let connection = match &s.conn {
        ConnectionState::Connected(info) => Some(info.config.name.clone()),
        _ => None,
    };
    let id = s.next_saved_id;
    s.next_saved_id += 1;
    s.save_query_dialog = None;
    s.saved.push(SavedQuery {
        id,
        name,
        sql,
        connection,
    });
    persist_saved(s);
}

pub fn load_saved_query(s: &mut State, id: u64) {
    let Some(query) = s.saved.iter().find(|query| query.id == id).cloned() else {
        return;
    };
    set_active_editor(s, query.sql);
}

pub fn delete_saved_query(s: &mut State, id: u64) {
    s.saved.retain(|query| query.id != id);
    persist_saved(s);
}

pub fn open_history_dialog(s: &mut State) {
    s.history_open = true;
}

pub fn close_history_dialog(s: &mut State) {
    s.history_open = false;
}

pub fn load_history_entry(s: &mut State, index: usize) {
    let Some(entry) = s.history.get(index).cloned() else {
        return;
    };
    set_active_editor(s, entry.sql);
    s.history_open = false;
}

fn default_export_path(extension: &str) -> String {
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Downloads")
        .join(format!("grimo-export.{extension}"))
        .to_string_lossy()
        .into_owned()
}

fn with_export_extension(path: &str, extension: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = PathBuf::from(trimmed);
    if out.extension().and_then(|value| value.to_str()) == Some(extension) {
        return out.to_string_lossy().into_owned();
    }
    out.set_extension(extension);
    out.to_string_lossy().into_owned()
}

fn set_export_status(s: &mut State, status: ExportStatus) {
    if let Some(dialog) = s.export_dialog.as_mut() {
        dialog.status = Some(status);
    }
}

pub fn open_export_dialog(s: &mut State, source: ExportSource) {
    let table_name = match source {
        ExportSource::Browse => {
            let BrowseState::Loaded(target, _, _) = &s.browse else {
                return;
            };
            target.name.clone()
        }
        ExportSource::Query => {
            let Some(tab) = s.current_tab() else {
                return;
            };
            if !matches!(tab.query, QueryState::Results(_)) {
                return;
            }
            String::from("exported_data")
        }
    };
    let format = ExportFormat::Csv;
    s.export_dialog = Some(ExportDialogState {
        format,
        path: TextEdit::new(default_export_path(format.extension())),
        table_name: TextEdit::new(table_name),
        source,
        format_open: false,
        status: None,
    });
}

pub fn toggle_export_format_menu(s: &mut State) {
    if let Some(dialog) = s.export_dialog.as_mut() {
        dialog.format_open = !dialog.format_open;
    }
}

pub fn close_export_format_menu(s: &mut State) {
    if let Some(dialog) = s.export_dialog.as_mut() {
        dialog.format_open = false;
    }
}

pub fn set_export_format(s: &mut State, format: ExportFormat) {
    if let Some(dialog) = s.export_dialog.as_mut() {
        dialog.format = format;
        dialog.format_open = false;
        dialog.status = None;
        dialog.path = TextEdit::new(with_export_extension(&dialog.path.text, format.extension()));
    }
}

pub fn choose_export_format(s: &mut State, value: &str) {
    if let Some(format) = ExportFormat::from_extension(value) {
        set_export_format(s, format);
    }
}

pub fn export_now(s: &mut State) {
    let Some(dialog) = s.export_dialog.as_ref() else {
        return;
    };
    let source = dialog.source;
    let format = dialog.format;
    let raw_path = dialog.path.text.trim().to_string();
    let raw_table = dialog.table_name.text.trim().to_string();
    if raw_path.is_empty() {
        set_export_status(s, ExportStatus::Error("Export path is required".into()));
        return;
    }
    if format == ExportFormat::Sql && raw_table.is_empty() {
        set_export_status(
            s,
            ExportStatus::Error("Table name is required for SQL export".into()),
        );
        return;
    }
    let corrected_path = with_export_extension(&raw_path, format.extension());
    let path = PathBuf::from(&corrected_path);
    if path.file_name().is_none() || path.is_dir() {
        set_export_status(s, ExportStatus::Error("Export path must name a file".into()));
        return;
    }
    let result = match source {
        ExportSource::Browse => match &s.browse {
            BrowseState::Loaded(_, _, page) => page.result.clone(),
            _ => {
                set_export_status(s, ExportStatus::Error("No browsed page is loaded".into()));
                return;
            }
        },
        ExportSource::Query => match s.current_tab().map(|tab| &tab.query) {
            Some(QueryState::Results(result)) => result.clone(),
            _ => {
                set_export_status(s, ExportStatus::Error("No query results are loaded".into()));
                return;
            }
        },
    };
    if let Some(dialog) = s.export_dialog.as_mut() {
        dialog.path = TextEdit::new(corrected_path);
    }
    let table = (format == ExportFormat::Sql).then_some(raw_table.as_str());
    let status = match export::write_file(&path, &result, format, table) {
        Ok(()) => ExportStatus::Success(format!(
            "Exported {} rows to {}",
            result.rows.len(),
            path.display()
        )),
        Err(error) => ExportStatus::Error(format!("Export failed: {error}")),
    };
    set_export_status(s, status);
}

pub fn delete_selected(s: &mut State) {
    let Some(id) = s.selected else { return };
    s.conns.retain(|config| config.id != id);
    if s.selected == Some(id) {
        s.selected = None;
    }
    if s.dialog
        .as_ref()
        .is_some_and(|draft| draft.editing == Some(id))
    {
        s.dialog = None;
    }
    let _ = store::save_to(&s.store_path, &s.conns);
}

pub fn toggle_dialog_tunnel(s: &mut State) {
    if let Some(draft) = s.dialog.as_mut() {
        draft.tunnel = if draft.tunnel.is_some() {
            None
        } else {
            Some(TunnelDraft::new())
        };
    }
}

pub fn toggle_dialog_ssl(s: &mut State) {
    if let Some(draft) = s.dialog.as_mut() {
        draft.ssl_open = !draft.ssl_open;
    }
}

pub fn close_ssl_menu(s: &mut State) {
    if let Some(draft) = s.dialog.as_mut() {
        draft.ssl_open = false;
    }
}

pub fn choose_dialog_ssl(s: &mut State, value: &str) {
    if let Some(draft) = s.dialog.as_mut() {
        draft.ssl = match value {
            "disable" => SslMode::Disable,
            "prefer" => SslMode::Prefer,
            "require" => SslMode::Require,
            "verify-full" => SslMode::VerifyFull,
            _ => SslMode::Prefer,
        };
        draft.ssl_open = false;
    }
}

fn persist_draft(s: &mut State, draft: &ConnectionDraft) -> Option<ConnId> {
    if !draft.is_valid() {
        return None;
    }
    let port = draft.port_value()?;
    let editing = draft.editing;
    let id = editing.unwrap_or_else(|| {
        let id = ConnId(s.next_conn_id);
        s.next_conn_id += 1;
        id
    });
    let config = draft.to_config(id, port);
    match editing.and_then(|id| s.conns.iter().position(|config| config.id == id)) {
        Some(index) => s.conns[index] = config,
        None => s.conns.push(config),
    }
    Some(id)
}

pub fn save_dialog(s: &mut State) {
    let Some(draft) = s.dialog.take() else { return };
    if persist_draft(s, &draft).is_none() {
        s.dialog = Some(draft);
    } else {
        let _ = store::save_to(&s.store_path, &s.conns);
    }
}

pub fn connect_from_dialog(s: &mut State) {
    let Some(draft) = s.dialog.take() else { return };
    match persist_draft(s, &draft) {
        Some(id) => {
            let _ = store::save_to(&s.store_path, &s.conns);
            s.selected = Some(id);
            request_connect_selected(s);
        }
        None => s.dialog = Some(draft),
    }
}

fn scene_disconnected(s: &mut State) {
    s.selected = Some(ConnId(1));
    s.conn = ConnectionState::Disconnected;
}

fn scene_connecting(s: &mut State) {
    s.selected = Some(ConnId(1));
    s.conn = ConnectionState::Connecting;
}

fn scene_connected(s: &mut State) {
    s.selected = Some(ConnId(1));
    if let Some(config) = s.conns.first().cloned() {
        s.conn = ConnectionState::Connected(ConnectionInfo {
            config,
            server_version: "PostgreSQL 17 test double".into(),
        });
    }
}

fn scene_connected_catalog(s: &mut State) {
    scene_connected(s);
    let snapshot = CatalogSnapshot {
        catalog: sample_catalog(),
        foreign_keys: Vec::new(),
    };
    s.schema_tree = build_schema_tree(&snapshot.catalog);
    s.catalog = CatalogState::Loaded(snapshot);
}

fn sample_catalog() -> Catalog {
    vec![SchemaEntry {
        name: "public".into(),
        tables: vec![
            TableEntry {
                name: "users".into(),
                kind: TableKind::Table,
                columns: vec![
                    ColumnEntry {
                        name: "id".into(),
                        data_type: "int4".into(),
                        nullable: false,
                        primary_key: true,
                    },
                    ColumnEntry {
                        name: "name".into(),
                        data_type: "text".into(),
                        nullable: true,
                        primary_key: false,
                    },
                ],
            },
            TableEntry {
                name: "active_users".into(),
                kind: TableKind::View,
                columns: vec![ColumnEntry {
                    name: "id".into(),
                    data_type: "int4".into(),
                    nullable: true,
                    primary_key: false,
                }],
            },
        ],
    }]
}

fn scene_browsing(s: &mut State) {
    scene_connected_catalog(s);
    s.pk_column = "id".into();
    let result = QueryResult {
        columns: vec![
            ResultColumn {
                name: "id".into(),
                type_name: "int4".into(),
            },
            ResultColumn {
                name: "name".into(),
                type_name: "text".into(),
            },
        ],
        rows: vec![
            vec![SqlValue::Int(1), SqlValue::Text("ada".into())],
            vec![SqlValue::Int(2), SqlValue::Text("grace".into())],
            vec![SqlValue::Int(3), SqlValue::Text("linus".into())],
        ],
        rows_affected: 3,
        execution_ms: 0.5,
    };
    s.browse = BrowseState::Loaded(
        BrowseTarget {
            schema: "public".into(),
            name: "users".into(),
        },
        0,
        BrowsePage {
            result,
            total_rows: 3,
        },
    );
}

fn scene_editing(s: &mut State) {
    scene_browsing(s);
    s.edits.record(EditAction::SetCell {
        row_pk: SqlValue::Int(1),
        column: "name".into(),
        new_value: SqlValue::Text("ada-edited".into()),
    });
    s.edits.record(EditAction::SetCell {
        row_pk: SqlValue::Int(3),
        column: "name".into(),
        new_value: SqlValue::Text("linus-edited".into()),
    });
}

fn scene_row_actions(s: &mut State) {
    scene_browsing(s);
    s.edits.record(EditAction::SetCell {
        row_pk: SqlValue::Int(1),
        column: "name".into(),
        new_value: SqlValue::Text("ada-edited".into()),
    });
    s.edits.record(EditAction::AddRow {
        values: vec![
            ("id".into(), SqlValue::Int(0)),
            ("name".into(), SqlValue::Text("new".into())),
        ],
    });
    s.edits.record(EditAction::DeleteRow {
        row_pk: SqlValue::Int(2),
    });
}

fn scene_query_results(s: &mut State) {
    scene_connected(s);
    let tab = s.current_tab_mut().expect("state starts with one tab");
    tab.edit = TextEdit::new("SELECT id, name FROM users ORDER BY id");
    tab.query = QueryState::Results(QueryResult::from_parts(
        vec![
            ResultColumn {
                name: "id".into(),
                type_name: "int4".into(),
            },
            ResultColumn {
                name: "name".into(),
                type_name: "text".into(),
            },
        ],
        vec![
            vec![SqlValue::Int(1), SqlValue::Text("ada".into())],
            vec![SqlValue::Int(2), SqlValue::Text("grace".into())],
            vec![SqlValue::Int(3), SqlValue::Text("linus".into())],
        ],
        3,
        12.3,
    ));
}

fn scene_query_running(s: &mut State) {
    scene_connected(s);
    let tab = s.current_tab_mut().expect("state starts with one tab");
    tab.edit = TextEdit::new("SELECT pg_sleep(10)");
    tab.query = QueryState::Running("SELECT pg_sleep(10)".into());
}

fn scene_tabs(s: &mut State) {
    scene_connected(s);
    let first = s.current_tab_mut().expect("state starts with one tab");
    first.edit = TextEdit::new("SELECT id, name FROM users ORDER BY id");
    first.query = QueryState::Results(QueryResult::from_parts(
        vec![
            ResultColumn {
                name: "id".into(),
                type_name: "int4".into(),
            },
            ResultColumn {
                name: "name".into(),
                type_name: "text".into(),
            },
        ],
        vec![
            vec![SqlValue::Int(1), SqlValue::Text("ada".into())],
            vec![SqlValue::Int(2), SqlValue::Text("grace".into())],
        ],
        2,
        3.5,
    ));
    new_query_tab(s);
    let second = s.current_tab_mut().expect("new tab is active");
    second.edit = TextEdit::new("SELECT count(*) AS users FROM users");
    second.query = QueryState::Results(QueryResult::from_parts(
        vec![ResultColumn {
            name: "users".into(),
            type_name: "int8".into(),
        }],
        vec![vec![SqlValue::Int(2)]],
        1,
        1.2,
    ));
}

fn scene_autocomplete(s: &mut State) {
    scene_connected_catalog(s);
    let tab = s.current_tab_mut().expect("state starts with one tab");
    tab.edit = TextEdit::new("SELECT * FROM public.us");
    refresh_completion(s);
}

fn scene_failed(s: &mut State) {
    s.selected = Some(ConnId(1));
    s.conn = ConnectionState::Failed("connection refused: localhost:5434".into());
}

fn scene_dialog_new(s: &mut State) {
    s.selected = Some(ConnId(1));
    s.conn = ConnectionState::Disconnected;
    s.dialog = Some(ConnectionDraft::new());
}

fn scene_dialog_tunnel(s: &mut State) {
    s.selected = Some(ConnId(1));
    s.conn = ConnectionState::Disconnected;
    let mut draft = ConnectionDraft::new();
    draft.name = TextEdit::new("Tunnelled staging");
    draft.host = TextEdit::new("db.staging");
    draft.port = TextEdit::new("5432");
    draft.user = TextEdit::new("staging");
    draft.password = TextEdit::new("secret");
    draft.database = TextEdit::new("staging_db");
    draft.tunnel = Some(TunnelDraft::from_ssh(
        "bastion.example.com",
        22,
        "jump",
        "~/.ssh/id_ed25519",
    ));
    s.dialog = Some(draft);
}

fn scene_export_dialog(s: &mut State) {
    scene_browsing(s);
    crate::open_export_dialog(s, ExportSource::Browse);
}

fn scene_history(s: &mut State) {
    scene_connected(s);
    s.history = vec![
        HistoryEntry {
            sql: "SELECT id, name FROM users ORDER BY id".into(),
            connection: "Local test".into(),
            executed_at: "2026-12-23T09:15:42Z".into(),
            duration_us: 2_400,
        },
        HistoryEntry {
            sql: "SELECT count(*) AS users FROM users".into(),
            connection: "Local test".into(),
            executed_at: "2026-12-23T09:14:08Z".into(),
            duration_us: 1_100,
        },
        HistoryEntry {
            sql: "SELECT * FROM public.us".into(),
            connection: "Local test".into(),
            executed_at: "2026-12-23T09:12:55Z".into(),
            duration_us: 0,
        },
    ];
    crate::open_history_dialog(s);
}

fn scene_saved(s: &mut State) {
    scene_connected_catalog(s);
    let tab = s.current_tab_mut().expect("state starts with one tab");
    tab.edit = TextEdit::new("SELECT id, name FROM users ORDER BY id");
    s.saved = vec![
        SavedQuery {
            id: 1,
            name: "Active users".into(),
            sql: "SELECT id, name FROM users WHERE active ORDER BY id".into(),
            connection: Some("Local test".into()),
        },
        SavedQuery {
            id: 2,
            name: "User count".into(),
            sql: "SELECT count(*) AS users FROM users".into(),
            connection: Some("Local test".into()),
        },
    ];
    s.next_saved_id = 3;
}

fn scene_grouped(s: &mut State) {
    scene_connected_catalog(s);
    s.conns.push(ConnectionConfig {
        id: ConnId(2),
        name: "Staging replica".into(),
        host: "db.staging".into(),
        port: 5432,
        user: "staging".into(),
        auth: Auth::Password("staging-secret".into()),
        database: "staging_db".into(),
        ssl: SslMode::Prefer,
        tunnel: None,
        group: Some("Staging".into()),
    });
    s.next_conn_id = 3;
}

fn scene_erd(s: &mut State) {
    scene_connected(s);
    let snapshot = erd_sample_snapshot();
    s.schema_tree = build_schema_tree(&snapshot.catalog);
    s.catalog = CatalogState::Loaded(snapshot);
    open_erd(s);
}

fn erd_sample_snapshot() -> CatalogSnapshot {
    CatalogSnapshot {
        catalog: vec![
            SchemaEntry {
                name: "public".into(),
                tables: vec![
                    TableEntry {
                        name: "authors".into(),
                        kind: TableKind::Table,
                        columns: vec![
                            ColumnEntry {
                                name: "id".into(),
                                data_type: "int8".into(),
                                nullable: false,
                                primary_key: true,
                            },
                            ColumnEntry {
                                name: "name".into(),
                                data_type: "text".into(),
                                nullable: true,
                                primary_key: false,
                            },
                        ],
                    },
                    TableEntry {
                        name: "books".into(),
                        kind: TableKind::Table,
                        columns: vec![
                            ColumnEntry {
                                name: "id".into(),
                                data_type: "int8".into(),
                                nullable: false,
                                primary_key: true,
                            },
                            ColumnEntry {
                                name: "title".into(),
                                data_type: "text".into(),
                                nullable: false,
                                primary_key: false,
                            },
                            ColumnEntry {
                                name: "author_id".into(),
                                data_type: "int8".into(),
                                nullable: true,
                                primary_key: false,
                            },
                        ],
                    },
                ],
            },
            SchemaEntry {
                name: "sales".into(),
                tables: vec![TableEntry {
                    name: "reviews".into(),
                    kind: TableKind::Table,
                    columns: vec![
                        ColumnEntry {
                            name: "id".into(),
                            data_type: "int8".into(),
                            nullable: false,
                            primary_key: true,
                        },
                        ColumnEntry {
                            name: "book_id".into(),
                            data_type: "int8".into(),
                            nullable: false,
                            primary_key: false,
                        },
                        ColumnEntry {
                            name: "rating".into(),
                            data_type: "int4".into(),
                            nullable: true,
                            primary_key: false,
                        },
                    ],
                }],
            },
        ],
        foreign_keys: vec![
            ForeignKey {
                from_schema: "public".into(),
                from_table: "books".into(),
                from_column: "author_id".into(),
                to_schema: "public".into(),
                to_table: "authors".into(),
                to_column: "id".into(),
            },
            ForeignKey {
                from_schema: "sales".into(),
                from_table: "reviews".into(),
                from_column: "book_id".into(),
                to_schema: "public".into(),
                to_table: "books".into(),
                to_column: "id".into(),
            },
        ],
    }
}

fn scene_import(s: &mut State) {
    scene_connected_catalog(s);
    let payload: Vec<Vec<Option<String>>> = vec![
        vec![Some("1".into()), Some("ada".into()), Some("ada@example.com".into())],
        vec![Some("2".into()), Some("grace".into()), Some("grace@example.com".into())],
        vec![Some("3".into()), Some("linus".into()), None],
        vec![Some("4".into()), Some("margaret".into()), Some("margaret@example.com".into())],
        vec![Some("5".into()), Some("alan".into()), Some("alan@example.com".into())],
    ];
    s.import_dialog = Some(ImportDialogState {
        path: TextEdit::new("/home/ada/users.csv"),
        delimiter: None,
        target: Some(BrowseTarget {
            schema: "public".into(),
            name: "users".into(),
        }),
        preview: Some(import::CsvPreview {
            columns: vec!["id".into(), "name".into(), "email".into()],
            rows: payload,
            total_data_rows: 12,
        }),
        status: None,
        open_menu: None,
        table: rune_kit::TableState::new().key("import-preview-table"),
        preview_input: Some(("/home/ada/users.csv".into(), None)),
    });
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: SCENES,
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Rune Boilerplate", (1400.0, 900.0), init_state, view::view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use postgres::{Client, NoTls};
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use std::time::{Duration, Instant};

    const DEFAULT_TEST_DB: &str = "postgresql://grimo:grimo-test@localhost:5433/grimo_test";

    static IMPORT_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static TUNNEL_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn test_db_url() -> String {
        std::env::var("GRIMO_TEST_DB").unwrap_or_else(|_| DEFAULT_TEST_DB.to_string())
    }

    fn connect_test_db() -> Client {
        let url = test_db_url();
        match Client::connect(&url, NoTls) {
            Ok(client) => client,
            Err(err) => {
                let target = url.rsplit('@').next().unwrap_or(&url);
                panic!(
                    "test database unreachable at {target} (start the grimo-pg container or set GRIMO_TEST_DB): {err}"
                )
            }
        }
    }

    #[test]
    fn postgres_connects_writes_reads_and_drops() {
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_phase0_scratch;
                 CREATE TABLE grimo_phase0_scratch (
                     id BIGINT PRIMARY KEY,
                     name TEXT NOT NULL
                 );",
            )
            .expect("create scratch table");

        client
            .execute(
                "INSERT INTO grimo_phase0_scratch (id, name) VALUES ($1, $2)",
                &[&1_i64, &"alpha"],
            )
            .expect("insert row 1");
        client
            .execute(
                "INSERT INTO grimo_phase0_scratch (id, name) VALUES ($1, $2)",
                &[&2_i64, &"beta"],
            )
            .expect("insert row 2");

        let rows = client
            .query("SELECT id, name FROM grimo_phase0_scratch ORDER BY id", &[])
            .expect("select rows back");
        let got: Vec<(i64, String)> = rows
            .iter()
            .map(|row| (row.get::<_, i64>(0), row.get::<_, String>(1)))
            .collect();
        assert_eq!(
            got,
            vec![(1, "alpha".to_string()), (2, "beta".to_string())],
            "read-back values must match inserted values"
        );

        let has_primary_key: bool = client
            .query_one(
                "SELECT EXISTS (
                     SELECT 1
                     FROM pg_constraint
                     WHERE conrelid = 'grimo_phase0_scratch'::regclass AND contype = 'p'
                 )",
                &[],
            )
            .expect("check primary key")
            .get(0);
        assert!(has_primary_key, "scratch table must have a primary key");

        client
            .batch_execute("DROP TABLE grimo_phase0_scratch;")
            .expect("drop scratch table");
        let table_exists: bool = client
            .query_one(
                "SELECT to_regclass('grimo_phase0_scratch') IS NOT NULL",
                &[],
            )
            .expect("check table dropped")
            .get(0);
        assert!(!table_exists, "scratch table should be dropped");
    }

    #[test]
    fn postgres_latency_probe() {
        let url = test_db_url();
        let started = Instant::now();
        let mut client = match Client::connect(&url, NoTls) {
            Ok(client) => client,
            Err(err) => {
                let target = url.rsplit('@').next().unwrap_or(&url);
                panic!(
                    "test database unreachable at {target} (start the grimo-pg container or set GRIMO_TEST_DB): {err}"
                )
            }
        };
        let connect = started.elapsed();

        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_phase0_latency;
                 CREATE TABLE grimo_phase0_latency (
                     id BIGINT PRIMARY KEY,
                     payload TEXT NOT NULL
                 );",
            )
            .expect("create latency table");

        let insert = client
            .prepare("INSERT INTO grimo_phase0_latency (id, payload) VALUES ($1, $2)")
            .expect("prepare insert");

        const ROWS: i64 = 1000;
        let payloads: Vec<String> = (0..ROWS).map(|id| format!("row-{id}")).collect();
        let started = Instant::now();
        for id in 0..ROWS {
            client
                .execute(&insert, &[&id, &payloads[id as usize]])
                .expect("insert prepared row");
        }
        let insert_1000 = started.elapsed();

        let started = Instant::now();
        let rows = client
            .query(
                "SELECT id, payload FROM grimo_phase0_latency ORDER BY id",
                &[],
            )
            .expect("select all rows");
        let select_1000 = started.elapsed();
        assert_eq!(rows.len(), ROWS as usize, "expected all 1000 rows back");
        assert_eq!(rows[0].get::<_, i64>(0), 0);
        assert_eq!(
            rows[ROWS as usize - 1].get::<_, i64>(0),
            ROWS - 1,
            "last row id should be 999"
        );

        let started = Instant::now();
        let one: i32 = client
            .query_one("SELECT 1", &[])
            .expect("simple select one")
            .get(0);
        let select_1 = started.elapsed();
        assert_eq!(one, 1);

        let started = Instant::now();
        client
            .batch_execute("DROP TABLE grimo_phase0_latency;")
            .expect("drop latency table");
        let drop = started.elapsed();

        println!(
            "postgres latency: connect={:.3}ms insert_1000_prepared={:.3}ms ({:.3}ms/row) select_1000={:.3}ms select_1={:.3}ms drop={:.3}ms",
            connect.as_secs_f64() * 1e3,
            insert_1000.as_secs_f64() * 1e3,
            insert_1000.as_secs_f64() * 1e3 / ROWS as f64,
            select_1000.as_secs_f64() * 1e3,
            select_1.as_secs_f64() * 1e3,
            drop.as_secs_f64() * 1e3,
        );
    }

    fn click_key(rt: &mut Runtime<State>, key: &str) {
        let mut last = rt
            .find(key)
            .unwrap_or_else(|| panic!("missing keyed element {key}"));
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
            let next = rt
                .find(key)
                .unwrap_or_else(|| panic!("missing keyed element {key}"));
            let stable = (next.0 - last.0).abs() < 0.01 && (next.1 - last.1).abs() < 0.01;
            last = next;
            if stable {
                break;
            }
        }
        let (x, y) = last;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn double_click_key(rt: &mut Runtime<State>, key: &str) {
        let mut last = rt
            .find(key)
            .unwrap_or_else(|| panic!("missing keyed element {key}"));
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
            let next = rt
                .find(key)
                .unwrap_or_else(|| panic!("missing keyed element {key}"));
            let stable = (next.0 - last.0).abs() < 0.01 && (next.1 - last.1).abs() < 0.01;
            last = next;
            if stable {
                break;
            }
        }
        let (x, y) = last;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn edit_items_seed_sql() -> &'static str {
        "DROP VIEW IF EXISTS grimo_edit_view;
         DROP TABLE IF EXISTS grimo_edit_items;
         CREATE TABLE grimo_edit_items (
             id BIGINT PRIMARY KEY,
             label TEXT NOT NULL,
             flag BOOLEAN
         );
         INSERT INTO grimo_edit_items (id, label, flag) VALUES
             (0, 'item-0', true),
             (1, 'item-1', false),
             (2, 'item-2', true);"
    }

    fn wait_browse_page(rt: &mut Runtime<State>, offset: u64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match &rt.state.browse {
                BrowseState::Loaded(_, got, _) if *got == offset => break,
                BrowseState::Failed(_, message) => panic!("browse failed: {message}"),
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for browse page {offset}, state {:?}",
                rt.state.browse
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
    }

    fn open_live_browse(rt: &mut Runtime<State>, node_key: &str) {
        click_key(rt, "conn-1");
        click_key(rt, "connect");
        wait_catalog_loaded(rt);
        click_key(rt, node_key);
        wait_browse_page(rt, 0);
    }

    fn test_runtime(state: State) -> Runtime<State> {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, view::view, (1400.0, 900.0), env);
        rt.poll = Some(poll);
        rt.frame(0.0);
        rt
    }

    fn type_into(rt: &mut Runtime<State>, key: &str, text: &str) {
        rt.update(|_, tx| tx.focus(key, false));
        rt.frame(0.0);
        for ch in text.chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
            rt.frame(0.0);
        }
    }

    fn replace_into(rt: &mut Runtime<State>, key: &str, text: &str) {
        rt.update(|_, tx| tx.focus(key, false));
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods::CMD,
        });
        rt.frame(0.0);
        for ch in text.chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
            rt.frame(0.0);
        }
    }

    fn connect_live(rt: &mut Runtime<State>) {
        click_key(rt, "conn-1");
        click_key(rt, "connect");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.conn, ConnectionState::Connected(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("live connection failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Connected, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
    }

    fn wait_catalog_loaded(rt: &mut Runtime<State>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.catalog, CatalogState::Loaded(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("live connection failed: {message}");
            }
            if let CatalogState::Failed(message) = &rt.state.catalog {
                panic!("catalog load failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Loaded catalog, conn {:?}, catalog {:?}",
                rt.state.conn,
                rt.state.catalog
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
    }

    fn active_query(rt: &Runtime<State>) -> &QueryState {
        &rt.state.current_tab().expect("active tab").query
    }

    fn wait_query_settled(rt: &mut Runtime<State>) -> QueryState {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match active_query(rt) {
                QueryState::Results(_) | QueryState::Error(_) => {
                    return active_query(rt).clone();
                }
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for query, state {:?}",
                active_query(rt)
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
    }

    fn wait_import_status(rt: &mut Runtime<State>) -> ImportStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = rt
                .state
                .import_dialog
                .as_ref()
                .and_then(|dialog| dialog.status.clone())
            {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for import status, dialog {:?}",
                rt.state.import_dialog.as_ref().map(|dialog| &dialog.status)
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn connect_reaches_real_postgres() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::default(), view::view, (1400.0, 900.0), env);
        rt.poll = Some(poll);
        rt.frame(0.0);
        click_key(&mut rt, "conn-1");
        click_key(&mut rt, "connect");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.conn, ConnectionState::Connected(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("live connection failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Connected, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        match &rt.state.conn {
            ConnectionState::Connected(info) => {
                assert!(
                    info.server_version.contains("PostgreSQL"),
                    "unexpected server version: {}",
                    info.server_version
                );
                assert_eq!(info.config.id, ConnId(1));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn connect_reports_failure_without_blocking() {
        let mut state = State::default();
        let mut unreachable = state.conns[0].clone();
        unreachable.id = ConnId(2);
        unreachable.name = "Unreachable test".into();
        unreachable.port = 5434;
        state.conns.push(unreachable);

        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(state, view::view, (1400.0, 900.0), env);
        rt.poll = Some(poll);
        rt.frame(0.0);
        click_key(&mut rt, "conn-2");
        click_key(&mut rt, "connect");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(rt.state.conn, ConnectionState::Failed(_)) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Failed, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        let ConnectionState::Failed(message) = &rt.state.conn else {
            unreachable!()
        };
        assert!(!message.is_empty(), "failure should carry a message");
        assert!(
            !message.contains("grimo-test"),
            "credentials leaked: {message}"
        );
    }

    #[test]
    fn disconnect_closes_worker_and_reconnects() {
        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "conn-1");
        click_key(&mut rt, "connect");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.conn, ConnectionState::Connected(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("live connection failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Connected, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.state.db.is_some(),
            "worker handle should exist while Connected"
        );

        click_key(&mut rt, "disconnect");
        assert_eq!(rt.state.conn, ConnectionState::Disconnected);
        assert!(
            rt.state.db.is_none(),
            "disconnect should clear the worker handle"
        );

        click_key(&mut rt, "connect");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.conn, ConnectionState::Connected(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("reconnect failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for second Connected, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.state.db.is_some(),
            "reconnect should install a fresh worker handle"
        );
    }

    fn fill_new_connection(
        rt: &mut Runtime<State>,
        name: &str,
        host: &str,
        port: &str,
        user: &str,
        password: &str,
        database: &str,
    ) {
        type_into(rt, "draft-name", name);
        type_into(rt, "draft-host", host);
        type_into(rt, "draft-port", port);
        type_into(rt, "draft-user", user);
        type_into(rt, "draft-password", password);
        type_into(rt, "draft-database", database);
    }

    #[test]
    fn new_connection_via_dialog() {
        let mut rt = test_runtime(State::default());
        let before = rt.state.conns.len();
        click_key(&mut rt, "new-connection");
        assert!(rt.state.dialog.is_some());

        fill_new_connection(
            &mut rt,
            "Staging",
            "db.staging",
            "5432",
            "staging",
            "s3cret",
            "staging_db",
        );
        click_key(&mut rt, "dialog-save");

        assert!(rt.state.dialog.is_none(), "save should close the dialog");
        assert_eq!(rt.state.conns.len(), before + 1);
        let saved = rt.state.conns.last().expect("saved connection");
        assert_eq!(saved.id, ConnId(2));
        assert_eq!(saved.name, "Staging");
        assert_eq!(saved.host, "db.staging");
        assert_eq!(saved.port, 5432);
        assert_eq!(saved.user, "staging");
        assert_eq!(saved.auth, Auth::Password("s3cret".into()));
        assert_eq!(saved.database, "staging_db");
        assert_eq!(saved.ssl, SslMode::Prefer);
        assert!(
            rt.find("conn-2").is_some(),
            "sidebar should gain row conn-2"
        );
    }

    #[test]
    fn edit_connection_updates_in_place() {
        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "edit-connection");
        assert_eq!(
            rt.state.dialog.as_ref().and_then(|draft| draft.editing),
            Some(ConnId(1))
        );

        replace_into(&mut rt, "draft-name", "Renamed");
        click_key(&mut rt, "dialog-save");

        assert!(rt.state.dialog.is_none());
        assert_eq!(rt.state.conns.len(), 1);
        assert_eq!(rt.state.conns[0].id, ConnId(1));
        assert_eq!(rt.state.conns[0].name, "Renamed");
    }

    #[test]
    fn delete_connection_removes_row() {
        let mut rt = test_runtime(State::default());
        assert_eq!(rt.state.selected, Some(ConnId(1)));
        click_key(&mut rt, "delete-connection");
        assert!(rt.state.conns.is_empty());
        assert_eq!(rt.state.selected, None);
        assert!(rt.find("conn-1").is_none());
    }

    #[test]
    fn validation_blocks_empty_save() {
        let mut rt = test_runtime(State::default());
        let before = rt.state.conns.len();
        click_key(&mut rt, "new-connection");
        click_key(&mut rt, "dialog-save");
        assert!(
            rt.state.dialog.is_some(),
            "invalid save must keep dialog open"
        );
        assert_eq!(rt.state.conns.len(), before);
    }

    #[test]
    fn connect_from_dialog_saves_and_connects() {
        let mut rt = test_runtime(State::default());
        let before = rt.state.conns.len();
        click_key(&mut rt, "new-connection");
        fill_new_connection(
            &mut rt,
            "Dialog live",
            "localhost",
            "5433",
            "grimo",
            "grimo-test",
            "grimo_test",
        );
        click_key(&mut rt, "dialog-connect");
        assert_eq!(rt.state.conns.len(), before + 1);
        assert!(rt.state.dialog.is_none());
        let added = rt.state.conns.last().expect("added connection");
        assert_eq!(added.name, "Dialog live");
        assert_eq!(added.id, ConnId(2));

        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.conn, ConnectionState::Connected(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("live dialog connection failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Connected, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        match &rt.state.conn {
            ConnectionState::Connected(info) => {
                assert_eq!(info.config.id, ConnId(2));
                assert_eq!(info.config.name, "Dialog live");
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn dialog_save_persists_connection() {
        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "new-connection");
        fill_new_connection(
            &mut rt,
            "Persisted",
            "db.persist",
            "5432",
            "puser",
            "p@ss word",
            "persist_db",
        );
        click_key(&mut rt, "dialog-save");

        let loaded = store::load_from(&rt.state.store_path).expect("store file written");
        let saved = loaded
            .iter()
            .find(|config| config.name == "Persisted")
            .expect("saved connection in store");
        assert_eq!(saved.id, ConnId(2));
        assert_eq!(saved.host, "db.persist");
        assert_eq!(saved.auth, Auth::Password("p@ss word".into()));
        assert_eq!(saved.database, "persist_db");
    }

    #[test]
    fn delete_connection_persists_removal() {
        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "new-connection");
        fill_new_connection(
            &mut rt,
            "Gone soon",
            "db.gone",
            "5432",
            "guser",
            "gpass",
            "gone_db",
        );
        click_key(&mut rt, "dialog-save");
        click_key(&mut rt, "conn-2");
        click_key(&mut rt, "delete-connection");

        let loaded = store::load_from(&rt.state.store_path).expect("store file written");
        assert!(loaded.iter().all(|config| config.name != "Gone soon"));
        assert!(loaded.iter().any(|config| config.id == ConnId(1)));
    }

    #[test]
    fn startup_loads_connections_and_next_id() {
        let path = std::env::temp_dir().join(format!(
            "grimo-main-test-{}-startup.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let conns = vec![
            ConnectionConfig {
                id: ConnId(3),
                name: "First".into(),
                host: "one.example".into(),
                port: 5432,
                user: "u1".into(),
                auth: Auth::Password("pw one".into()),
                database: "db1".into(),
                ssl: SslMode::Disable,
                tunnel: None,
                group: None,
            },
            ConnectionConfig {
                id: ConnId(7),
                name: "Second".into(),
                host: "two.example".into(),
                port: 6432,
                user: "u2".into(),
                auth: Auth::Password("pw two".into()),
                database: "db2".into(),
                ssl: SslMode::Require,
                tunnel: None,
                group: None,
            },
        ];
        store::save_to(&path, &conns).expect("write store file");

        let state = load_state_from(&path);
        assert_eq!(state.conns, conns);
        assert_eq!(state.selected, Some(ConnId(3)));
        assert_eq!(state.next_conn_id, 8);
        assert_eq!(state.store_path, path);
        assert_eq!(store::load_from(&path), Some(conns));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_store_seeds_and_writes_file() {
        let path = std::env::temp_dir().join(format!(
            "grimo-main-test-{}-missing.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        let state = load_state_from(&path);
        assert_eq!(state.conns, vec![seed_config()]);
        assert_eq!(state.selected, Some(ConnId(1)));
        assert_eq!(state.next_conn_id, 2);
        assert_eq!(store::load_from(&path), Some(vec![seed_config()]));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn catalog_loads_through_worker() {
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP VIEW IF EXISTS grimo_catalog_active;
                 DROP TABLE IF EXISTS grimo_catalog_orders;
                 DROP TABLE IF EXISTS grimo_catalog_users;
                 CREATE TABLE grimo_catalog_users (
                     id BIGINT PRIMARY KEY,
                     email TEXT NOT NULL
                 );
                 CREATE TABLE grimo_catalog_orders (
                     id BIGINT PRIMARY KEY,
                     user_id BIGINT
                 );
                 CREATE VIEW grimo_catalog_active AS SELECT 1 AS one;",
            )
            .expect("seed catalog objects");

        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "conn-1");
        click_key(&mut rt, "connect");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.catalog, CatalogState::Loaded(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("live connection failed: {message}");
            }
            if let CatalogState::Failed(message) = &rt.state.catalog {
                panic!("catalog load failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Loaded catalog, conn {:?}, catalog {:?}",
                rt.state.conn,
                rt.state.catalog
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }

        let CatalogState::Loaded(snapshot) = &rt.state.catalog else {
            unreachable!()
        };
        let catalog = &snapshot.catalog;
        let public = catalog
            .iter()
            .find(|schema| schema.name == "public")
            .expect("public schema present");
        let users = public
            .tables
            .iter()
            .find(|table| table.name == "grimo_catalog_users")
            .expect("users table present");
        assert_eq!(users.kind, TableKind::Table);
        let id = users
            .columns
            .iter()
            .find(|column| column.name == "id")
            .expect("users.id column present");
        assert!(id.primary_key, "id must be a primary key");
        assert!(!id.nullable, "id must be NOT NULL");
        assert!(
            matches!(id.data_type.as_str(), "bigint" | "int8"),
            "unexpected id data_type: {}",
            id.data_type
        );
        let email = users
            .columns
            .iter()
            .find(|column| column.name == "email")
            .expect("users.email column present");
        assert!(!email.primary_key, "email must not be a primary key");
        assert!(!email.nullable, "email must be NOT NULL");
        assert_eq!(email.data_type, "text");
        let view = public
            .tables
            .iter()
            .find(|table| table.name == "grimo_catalog_active")
            .expect("active view present");
        assert_eq!(view.kind, TableKind::View);
        assert!(
            catalog.iter().all(|schema| schema.name != "pg_catalog"
                && schema.name != "information_schema"
                && !schema.name.starts_with("pg_toast")),
            "system schemas must be filtered out"
        );
        assert!(rt.state.schema_tree.contains("schema:public"));
        assert!(
            rt.state
                .schema_tree
                .contains("object:public:grimo_catalog_users")
        );

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute(
                "DROP VIEW IF EXISTS grimo_catalog_active;
                 DROP TABLE IF EXISTS grimo_catalog_orders;
                 DROP TABLE IF EXISTS grimo_catalog_users;",
            )
            .expect("cleanup catalog seed");
    }

    #[test]
    fn browse_table_paginates_through_worker() {
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_browse_items;
                 CREATE TABLE grimo_browse_items (
                     id BIGINT PRIMARY KEY,
                     label TEXT NOT NULL
                 );",
            )
            .expect("create browse seed table");
        for id in 0..25_i64 {
            client
                .execute(
                    "INSERT INTO grimo_browse_items (id, label) VALUES ($1, $2)",
                    &[&id, &format!("item-{id}")],
                )
                .expect("insert browse seed row");
        }

        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "conn-1");
        click_key(&mut rt, "connect");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rt.state.catalog, CatalogState::Loaded(_)) {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("live connection failed: {message}");
            }
            if let CatalogState::Failed(message) = &rt.state.catalog {
                panic!("catalog load failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for catalog, conn {:?}, catalog {:?}",
                rt.state.conn,
                rt.state.catalog
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }

        let node_key = "object:public:grimo_browse_items";
        assert!(
            rt.find(node_key).is_some(),
            "schema tree should expose {node_key}"
        );
        click_key(&mut rt, node_key);

        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(&rt.state.browse, BrowseState::Loaded(_, 0, _)) {
            if let BrowseState::Failed(_, message) = &rt.state.browse {
                panic!("browse failed: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for first page, browse {:?}",
                rt.state.browse
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        let BrowseState::Loaded(target, offset, page) = &rt.state.browse else {
            unreachable!()
        };
        assert_eq!(target.schema, "public");
        assert_eq!(target.name, "grimo_browse_items");
        assert_eq!(*offset, 0);
        assert_eq!(page.total_rows, 25);
        assert_eq!(page.result.rows.len(), 20);
        assert_eq!(
            page.result.rows[0],
            vec![SqlValue::Int(0), SqlValue::Text("item-0".into())]
        );
        assert_eq!(
            page.result.rows[19],
            vec![SqlValue::Int(19), SqlValue::Text("item-19".into())]
        );

        click_key(&mut rt, "browse-next");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match &rt.state.browse {
                BrowseState::Loaded(_, 20, _) => break,
                BrowseState::Failed(_, message) => panic!("next page failed: {message}"),
                BrowseState::Loaded(_, offset, _) => {
                    panic!("expected offset 20 after Next, got offset {offset}")
                }
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for next page, browse {:?}",
                rt.state.browse
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        let BrowseState::Loaded(_, offset, page) = &rt.state.browse else {
            unreachable!()
        };
        assert_eq!(*offset, 20);
        assert_eq!(page.total_rows, 25);
        assert_eq!(page.result.rows.len(), 5);
        assert_eq!(
            page.result.rows[0],
            vec![SqlValue::Int(20), SqlValue::Text("item-20".into())]
        );

        click_key(&mut rt, "browse-prev");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match &rt.state.browse {
                BrowseState::Loaded(_, 0, _) => break,
                BrowseState::Failed(_, message) => panic!("previous page failed: {message}"),
                BrowseState::Loaded(_, offset, _) => {
                    panic!("expected offset 0 after Previous, got offset {offset}")
                }
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for previous page, browse {:?}",
                rt.state.browse
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        let BrowseState::Loaded(_, offset, page) = &rt.state.browse else {
            unreachable!()
        };
        assert_eq!(*offset, 0);
        assert_eq!(page.result.rows.len(), 20);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP TABLE IF EXISTS grimo_browse_items;")
            .expect("drop browse seed table");
    }

    #[test]
    fn live_query_runs_from_editor_into_results_grid() {
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        type_into(&mut rt, "query-editor", "SELECT 1 AS one, 'alpha' AS t");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected query results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.columns.len(), 2);
        assert_eq!(result.columns[0].name, "one");
        assert_eq!(result.columns[1].name, "t");
        assert_eq!(
            result.rows,
            vec![vec![SqlValue::Int(1), SqlValue::Text("alpha".into())]]
        );
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("results-table-1").is_some(),
            "results grid should mount"
        );
        assert!(
            rt.find("query-time").is_some(),
            "execution time should show"
        );
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn live_query_zero_row_select_keeps_column_metadata() {
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        type_into(&mut rt, "query-editor", "SELECT 1 AS one WHERE false");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected query results, got {:?}", active_query(&rt));
        };
        assert_eq!(
            result.columns,
            vec![ResultColumn {
                name: "one".into(),
                type_name: "int4".into(),
            }]
        );
        assert!(result.rows.is_empty(), "query should return no rows");
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn live_query_failure_reports_error_and_worker_keeps_serving() {
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        type_into(&mut rt, "query-editor", "SELECT nosuchcolumn");
        click_key(&mut rt, "run-query");
        let QueryState::Error(message) = wait_query_settled(&mut rt) else {
            panic!("expected query error, got {:?}", active_query(&rt));
        };
        assert!(
            message.contains("nosuchcolumn"),
            "error should keep server context: {message}"
        );
        assert!(
            !message.contains("grimo-test"),
            "credentials leaked: {message}"
        );
        assert!(matches!(rt.state.conn, ConnectionState::Connected(_)));
        assert!(
            rt.state.db.is_some(),
            "worker should stay alive after error"
        );
        rt.frame(1.0 / 60.0);
        assert!(rt.find("query-error").is_some(), "error should render");

        replace_into(&mut rt, "query-editor", "SELECT 7 AS answer");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!(
                "expected query results after error, got {:?}",
                active_query(&rt)
            );
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(7)]]);
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn live_query_dml_reports_rows_affected_and_ddl_drops() {
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_query_dml;
                 CREATE TABLE grimo_query_dml (
                     id BIGINT PRIMARY KEY,
                     label TEXT NOT NULL
                 );",
            )
            .expect("create dml table");

        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        type_into(
            &mut rt,
            "query-editor",
            "INSERT INTO grimo_query_dml (id, label) VALUES (1, 'alpha')",
        );
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected insert results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.rows_affected, 1);
        assert!(result.columns.is_empty());
        assert!(result.rows.is_empty());
        rt.frame(1.0 / 60.0);
        assert!(rt.find("query-rows-affected").is_some());
        let count: i64 = client
            .query_one("SELECT count(*) FROM grimo_query_dml", &[])
            .expect("count inserted rows")
            .get(0);
        assert_eq!(count, 1);

        replace_into(&mut rt, "query-editor", "DROP TABLE grimo_query_dml");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected drop results, got {:?}", active_query(&rt));
        };
        assert!(result.columns.is_empty());
        assert!(result.rows.is_empty());
        let exists: bool = client
            .query_one("SELECT to_regclass('grimo_query_dml') IS NOT NULL", &[])
            .expect("check table dropped")
            .get(0);
        assert!(!exists, "table should be dropped");

        client
            .batch_execute("DROP TABLE IF EXISTS grimo_query_dml;")
            .expect("cleanup dml table");
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn live_two_tabs_preserve_editor_and_results() {
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        click_key(&mut rt, "new-tab");
        assert_eq!(rt.state.tabs.len(), 2);
        assert_eq!(rt.state.active_tab, Some(2));
        type_into(&mut rt, "query-editor", "SELECT 21 AS answer");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected tab 2 results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(21)]]);

        click_key(&mut rt, "t-1");
        assert_eq!(rt.state.active_tab, Some(1));
        type_into(&mut rt, "query-editor", "SELECT 1 AS one");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected tab 1 results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(1)]]);

        click_key(&mut rt, "t-2");
        assert_eq!(rt.state.active_tab, Some(2));
        let tab = rt.state.current_tab().expect("tab 2 active");
        assert_eq!(tab.edit.text, "SELECT 21 AS answer");
        let QueryState::Results(result) = &tab.query else {
            panic!("expected preserved tab 2 results, got {:?}", tab.query);
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(21)]]);
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn close_tab_keeps_neighbor_active() {
        let mut state = State::default();
        scene_connected(&mut state);
        let mut rt = test_runtime(state);
        click_key(&mut rt, "new-tab");
        click_key(&mut rt, "new-tab");
        assert_eq!(rt.state.tabs.len(), 3);
        assert_eq!(rt.state.active_tab, Some(3));
        click_key(&mut rt, "t-2");
        assert_eq!(rt.state.active_tab, Some(2));
        let middle = rt
            .state
            .tabs
            .iter_mut()
            .find(|tab| tab.id == 2)
            .expect("middle tab exists");
        middle.query = QueryState::Results(QueryResult::from_parts(
            Vec::new(),
            Vec::new(),
            1,
            1.0,
        ));
        rt.frame(1.0 / 60.0);

        click_key(&mut rt, "close-tab");
        assert_eq!(rt.state.tabs.len(), 2);
        assert!(rt.state.tabs.iter().all(|tab| tab.id != 2));
        assert_eq!(
            rt.state.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert_eq!(rt.state.active_tab, Some(3));
        assert!(matches!(
            rt.state.current_tab().expect("neighbor active").query,
            QueryState::Idle
        ));
    }

    #[test]
    fn late_reply_for_closed_tab_is_dropped() {
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        click_key(&mut rt, "new-tab");
        assert_eq!(rt.state.active_tab, Some(2));
        type_into(&mut rt, "query-editor", "SELECT pg_sleep(0.3), 42 AS answer");
        click_key(&mut rt, "run-query");
        assert!(matches!(active_query(&rt), QueryState::Running(_)));

        click_key(&mut rt, "close-tab");
        assert_eq!(rt.state.tabs.len(), 1);
        assert_eq!(rt.state.active_tab, Some(1));
        std::thread::sleep(Duration::from_millis(600));
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.tabs.len(), 1);
        assert_eq!(rt.state.active_tab, Some(1));
        assert!(matches!(active_query(&rt), QueryState::Idle));

        type_into(&mut rt, "query-editor", "SELECT 5 AS five");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!(
                "expected query results after dropping late reply, got {:?}",
                active_query(&rt)
            );
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(5)]]);
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    static AUTOCOMPLETE_DB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn seed_autocomplete_tables(client: &mut Client) {
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_ac_orders;
                 DROP TABLE IF EXISTS grimo_ac_users;
                 CREATE TABLE grimo_ac_users (
                     id BIGINT PRIMARY KEY,
                     email TEXT NOT NULL
                 );
                 CREATE TABLE grimo_ac_orders (
                     id BIGINT PRIMARY KEY,
                     user_id BIGINT
                 );",
            )
            .expect("seed autocomplete tables");
    }

    fn cleanup_autocomplete_tables(client: &mut Client) {
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_ac_orders;
                 DROP TABLE IF EXISTS grimo_ac_users;",
            )
            .expect("cleanup autocomplete tables");
    }

    fn completion_items(rt: &Runtime<State>) -> Vec<String> {
        match &rt.state.current_tab().expect("active tab").completion {
            CompletionState::Open { items, .. } => items.clone(),
            CompletionState::Hidden => panic!("expected completion open"),
        }
    }

    fn press_key(rt: &mut Runtime<State>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }

    #[test]
    fn autocomplete_suggests_live_tables_and_accepts() {
        let _guard = AUTOCOMPLETE_DB_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        seed_autocomplete_tables(&mut client);

        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        wait_catalog_loaded(&mut rt);

        type_into(&mut rt, "query-editor", "SELECT * FROM grimo_ac_");
        rt.frame(1.0 / 60.0);
        let items = completion_items(&rt);
        assert!(
            items.iter().any(|item| item == "grimo_ac_orders"),
            "expected grimo_ac_orders in {items:?}"
        );
        assert!(
            items.iter().any(|item| item == "grimo_ac_users"),
            "expected grimo_ac_users in {items:?}"
        );

        click_key(&mut rt, "autocomplete-option-grimo_ac_orders");
        let tab = rt.state.current_tab().expect("active tab");
        assert_eq!(tab.edit.text, "SELECT * FROM grimo_ac_orders");
        assert_eq!(tab.completion, CompletionState::Hidden);

        replace_into(&mut rt, "query-editor", "SELECT * FROM grimo_ac_");
        rt.frame(1.0 / 60.0);
        let items = completion_items(&rt);
        assert_eq!(items.first().map(String::as_str), Some("grimo_ac_orders"));
        press_key(&mut rt, Key::Down);
        press_key(&mut rt, Key::Enter);
        let tab = rt.state.current_tab().expect("active tab");
        assert_eq!(tab.edit.text, "SELECT * FROM grimo_ac_users");
        assert_eq!(tab.completion, CompletionState::Hidden);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        cleanup_autocomplete_tables(&mut client);
    }

    #[test]
    fn autocomplete_suggests_live_columns_and_bare_columns() {
        let _guard = AUTOCOMPLETE_DB_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        seed_autocomplete_tables(&mut client);

        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        wait_catalog_loaded(&mut rt);

        type_into(&mut rt, "query-editor", "SELECT grimo_ac_users.");
        rt.frame(1.0 / 60.0);
        let items = completion_items(&rt);
        assert!(
            items.iter().any(|item| item == "id"),
            "expected id in {items:?}"
        );
        assert!(
            items.iter().any(|item| item == "email"),
            "expected email in {items:?}"
        );

        replace_into(
            &mut rt,
            "query-editor",
            "SELECT * FROM grimo_ac_users WHERE em",
        );
        rt.frame(1.0 / 60.0);
        let items = completion_items(&rt);
        assert_eq!(items.first().map(String::as_str), Some("email"));
        assert!(
            items.iter().any(|item| item == "email"),
            "expected email in {items:?}"
        );

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        cleanup_autocomplete_tables(&mut client);
    }

    #[test]
    fn autocomplete_offers_keywords() {
        let mut state = State::default();
        scene_connected(&mut state);
        let mut rt = test_runtime(state);
        type_into(&mut rt, "query-editor", "SEL");
        rt.frame(1.0 / 60.0);
        let items = completion_items(&rt);
        assert!(
            items.iter().any(|item| item == "SELECT"),
            "expected SELECT in {items:?}"
        );
    }

    #[test]
    fn autocomplete_dismiss_keeps_typing() {
        let mut state = State::default();
        scene_connected(&mut state);
        let mut rt = test_runtime(state);
        type_into(&mut rt, "query-editor", "SEL");
        rt.frame(1.0 / 60.0);
        assert!(completion_items(&rt).iter().any(|item| item == "SELECT"));

        press_key(&mut rt, Key::Escape);
        assert_eq!(
            rt.state.current_tab().expect("active tab").completion,
            CompletionState::Hidden
        );
        type_into(&mut rt, "query-editor", "ECT");
        let tab = rt.state.current_tab().expect("active tab");
        assert_eq!(tab.edit.text, "SELECT");
        assert_eq!(tab.completion, CompletionState::Hidden);
    }

    static EDIT_DB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn live_cell_edit_commit_applies_pending_cells_atomically() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(edit_items_seed_sql())
            .expect("seed edit items");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_edit_items");
        assert_eq!(rt.state.pk_column, "id");
        assert_eq!(rt.state.edits.actions().len(), 0);

        double_click_key(&mut rt, "cell-0-label");
        assert_eq!(rt.state.editing_cell, Some((0, 1)));
        assert_eq!(rt.state.cell_edit.text, "item-0");
        assert!(rt.find("cell-editor").is_some());
        replace_into(&mut rt, "cell-editor", "edited-zero");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.editing_cell, None);
        assert_eq!(rt.state.edits.actions().len(), 1);
        assert_eq!(
            rt.state.edits.actions()[0],
            EditAction::SetCell {
                row_pk: SqlValue::Int(0),
                column: "label".into(),
                new_value: SqlValue::Text("edited-zero".into()),
            }
        );

        double_click_key(&mut rt, "cell-2-label");
        assert_eq!(rt.state.editing_cell, Some((2, 1)));
        replace_into(&mut rt, "cell-editor", "edited-two");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.editing_cell, None);
        assert_eq!(rt.state.edits.actions().len(), 2);
        assert_eq!(
            rt.state.edits.actions()[1],
            EditAction::SetCell {
                row_pk: SqlValue::Int(2),
                column: "label".into(),
                new_value: SqlValue::Text("edited-two".into()),
            }
        );

        rt.frame(1.0 / 60.0);
        let pending_view = rt.accessibility_json().to_string();
        assert!(pending_view.contains("edited-zero"), "{pending_view}");
        assert!(pending_view.contains("edited-two"), "{pending_view}");
        assert!(!pending_view.contains("item-0"), "{pending_view}");
        assert!(!pending_view.contains("item-2"), "{pending_view}");
        assert!(pending_view.contains("2 cells"), "{pending_view}");
        assert!(rt.find("commit-edits").is_some());
        assert!(rt.find("rollback-edits").is_some());

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "commit-edits");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
            if let Some(message) = &rt.state.edit_error {
                panic!("commit failed: {message}");
            }
            let refreshed = match &rt.state.browse {
                BrowseState::Loaded(_, 0, page) if page.result.rows.len() == 3 => {
                    page.result.rows[0][1] == SqlValue::Text("edited-zero".into())
                        && page.result.rows[2][1] == SqlValue::Text("edited-two".into())
                }
                _ => false,
            };
            if refreshed && rt.state.edits.is_clean() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for commit refresh, browse {:?}, edits {:?}",
                rt.state.browse,
                rt.state.edits.actions()
            );
        }
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edits.is_clean());
        assert!(rt.state.edit_error.is_none());
        assert!(rt.find("commit-edits").is_none());
        let refreshed_view = rt.accessibility_json().to_string();
        assert!(refreshed_view.contains("edited-zero"), "{refreshed_view}");
        assert!(refreshed_view.contains("edited-two"), "{refreshed_view}");

        let rows = client
            .query("SELECT id, label FROM grimo_edit_items ORDER BY id", &[])
            .expect("query committed rows");
        let got: Vec<(i64, String)> = rows
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, "edited-zero".to_string()),
                (1, "item-1".to_string()),
                (2, "edited-two".to_string()),
            ]
        );

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP VIEW IF EXISTS grimo_edit_view; DROP TABLE IF EXISTS grimo_edit_items;")
            .expect("cleanup edit items");
    }

    #[test]
    fn live_cell_edit_rollback_discards_pending_cells() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(edit_items_seed_sql())
            .expect("seed edit items");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_edit_items");
        double_click_key(&mut rt, "cell-0-label");
        replace_into(&mut rt, "cell-editor", "edited-zero");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.edits.actions().len(), 1);
        assert!(rt.find("rollback-edits").is_some());

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "rollback-edits");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edits.is_clean());
        assert!(rt.state.edit_error.is_none());
        assert!(rt.find("commit-edits").is_none());
        assert!(rt.find("rollback-edits").is_none());
        let view_text = rt.accessibility_json().to_string();
        assert!(view_text.contains("item-0"), "{view_text}");
        assert!(!view_text.contains("edited-zero"), "{view_text}");

        let rows = client
            .query("SELECT id, label FROM grimo_edit_items ORDER BY id", &[])
            .expect("query rolled-back rows");
        let got: Vec<(i64, String)> = rows
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, "item-0".to_string()),
                (1, "item-1".to_string()),
                (2, "item-2".to_string()),
            ]
        );

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP VIEW IF EXISTS grimo_edit_view; DROP TABLE IF EXISTS grimo_edit_items;")
            .expect("cleanup edit items");
    }

    #[test]
    fn live_cell_edit_commit_failure_keeps_edits_dirty() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(edit_items_seed_sql())
            .expect("seed edit items");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_edit_items");
        double_click_key(&mut rt, "cell-0-label");
        replace_into(&mut rt, "cell-editor", "NULL");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.edits.actions()[0],
            EditAction::SetCell {
                row_pk: SqlValue::Int(0),
                column: "label".into(),
                new_value: SqlValue::Null,
            }
        );

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "commit-edits");
        let deadline = Instant::now() + Duration::from_secs(10);
        while rt.state.edit_error.is_none() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for failed commit, browse {:?}, edits {:?}",
                rt.state.browse,
                rt.state.edits.actions()
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        rt.frame(1.0 / 60.0);
        let message = rt.state.edit_error.clone().expect("edit error");
        assert!(
            message.to_lowercase().contains("null"),
            "unexpected failure message: {message}"
        );
        assert!(rt.state.edits.is_dirty());
        assert_eq!(rt.state.edits.actions().len(), 1);
        assert!(rt.find("edit-error").is_some());
        assert!(rt.find("commit-edits").is_some());
        let error_view = rt.accessibility_json().to_string();
        assert!(error_view.to_lowercase().contains("null"), "{error_view}");

        let rows = client
            .query("SELECT id, label FROM grimo_edit_items ORDER BY id", &[])
            .expect("query rows after failed commit");
        let got: Vec<(i64, String)> = rows
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, "item-0".to_string()),
                (1, "item-1".to_string()),
                (2, "item-2".to_string()),
            ]
        );

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "rollback-edits");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edits.is_clean());
        assert!(rt.state.edit_error.is_none());
        assert!(rt.find("edit-error").is_none());
        let cleared_view = rt.accessibility_json().to_string();
        assert!(cleared_view.contains("item-0"), "{cleared_view}");
        assert!(!cleared_view.contains("NULL"), "{cleared_view}");

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP VIEW IF EXISTS grimo_edit_view; DROP TABLE IF EXISTS grimo_edit_items;")
            .expect("cleanup edit items");
    }

    #[test]
    fn live_view_browse_is_read_only() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(&format!(
                "{} CREATE VIEW grimo_edit_view AS SELECT id, label FROM grimo_edit_items;",
                edit_items_seed_sql()
            ))
            .expect("seed edit view");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_edit_view");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.pk_column, "");
        assert!(rt.state.editing_cell.is_none());
        assert!(rt.find("browse-read-only").is_some());
        assert!(rt.find("cell-0-id").is_none());
        assert!(rt.find("cell-0-label").is_none());
        assert!(rt.find("commit-edits").is_none());
        let view_text = rt.accessibility_json().to_string();
        assert!(view_text.contains("read-only"), "{view_text}");

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP VIEW IF EXISTS grimo_edit_view; DROP TABLE IF EXISTS grimo_edit_items;")
            .expect("cleanup edit view");
    }

    fn ad_items_seed_sql() -> &'static str {
        "DROP TABLE IF EXISTS grimo_ad_items;
         CREATE TABLE grimo_ad_items (
             id BIGINT PRIMARY KEY,
             label TEXT NOT NULL
         );
         INSERT INTO grimo_ad_items (id, label) VALUES (1, 'orig');"
    }

    fn wait_edit_committed(rt: &mut Runtime<State>, rows: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(message) = &rt.state.edit_error {
                panic!("commit failed: {message}");
            }
            let refreshed = matches!(
                &rt.state.browse,
                BrowseState::Loaded(_, 0, page) if page.result.rows.len() == rows
            );
            if refreshed && rt.state.edits.is_clean() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for commit refresh, browse {:?}, edits {:?}",
                rt.state.browse,
                rt.state.edits.actions()
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn live_add_row_commit_inserts_row_and_refreshes_grid() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(ad_items_seed_sql())
            .expect("seed add-row items");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_ad_items");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.pk_column, "id");
        assert!(rt.find("add-row").is_some());

        click_key(&mut rt, "add-row");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.edits.pending_actions(),
            &[EditAction::AddRow {
                values: vec![
                    ("id".into(), SqlValue::Int(0)),
                    ("label".into(), SqlValue::Text(String::new())),
                ],
            }]
        );
        assert!(rt.find("cell-1-id").is_some(), "pending row renders at bottom");
        let pending_view = rt.accessibility_json().to_string();
        assert!(pending_view.contains("1 new row"), "{pending_view}");

        double_click_key(&mut rt, "cell-1-id");
        assert_eq!(rt.state.editing_cell, Some((1, 0)));
        assert_eq!(rt.state.cell_edit.text, "0");
        replace_into(&mut rt, "cell-editor", "10");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.editing_cell, None);

        double_click_key(&mut rt, "cell-1-label");
        assert_eq!(rt.state.editing_cell, Some((1, 1)));
        replace_into(&mut rt, "cell-editor", "new");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.editing_cell, None);
        assert_eq!(
            rt.state.edits.pending_actions(),
            &[EditAction::AddRow {
                values: vec![
                    ("id".into(), SqlValue::Int(10)),
                    ("label".into(), SqlValue::Text("new".into())),
                ],
            }]
        );
        let edited_view = rt.accessibility_json().to_string();
        assert!(edited_view.contains("1 new row"), "{edited_view}");
        assert!(edited_view.contains("new"), "{edited_view}");

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "commit-edits");
        wait_edit_committed(&mut rt, 2);
        assert!(rt.state.edits.is_clean());
        assert!(rt.state.edit_error.is_none());

        let rows = client
            .query("SELECT id, label FROM grimo_ad_items ORDER BY id", &[])
            .expect("query committed add row");
        let got: Vec<(i64, String)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
        assert_eq!(
            got,
            vec![(1, "orig".to_string()), (10, "new".to_string())]
        );
        let count: i64 = client
            .query_one("SELECT count(*) FROM grimo_ad_items", &[])
            .expect("count rows after add")
            .get(0);
        assert_eq!(count, 2);
        let refreshed = rt.accessibility_json().to_string();
        assert!(refreshed.contains("orig"), "{refreshed}");
        assert!(refreshed.contains("new"), "{refreshed}");

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP TABLE IF EXISTS grimo_ad_items;")
            .expect("cleanup add-row items");
    }

    #[test]
    fn live_delete_row_commit_removes_row() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(&format!(
                "{} INSERT INTO grimo_ad_items (id, label) VALUES (10, 'new');",
                ad_items_seed_sql()
            ))
            .expect("seed delete items");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_ad_items");
        rt.frame(1.0 / 60.0);

        click_key(&mut rt, "row-delete-0");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.edits.pending_actions(),
            &[EditAction::DeleteRow {
                row_pk: SqlValue::Int(1),
            }]
        );
        let pending_view = rt.accessibility_json().to_string();
        assert!(pending_view.contains("1 delete"), "{pending_view}");
        assert!(pending_view.contains("marked for deletion"), "{pending_view}");

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "commit-edits");
        wait_edit_committed(&mut rt, 1);
        assert!(rt.state.edits.is_clean());

        let rows = client
            .query("SELECT id, label FROM grimo_ad_items ORDER BY id", &[])
            .expect("query rows after delete");
        let got: Vec<(i64, String)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
        assert_eq!(got, vec![(10, "new".to_string())]);
        let refreshed = rt.accessibility_json().to_string();
        assert!(refreshed.contains("new"), "{refreshed}");
        assert!(!refreshed.contains("orig"), "{refreshed}");

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP TABLE IF EXISTS grimo_ad_items;")
            .expect("cleanup delete items");
    }

    #[test]
    fn live_row_edits_commit_rolls_back_add_when_cell_edit_fails() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(ad_items_seed_sql())
            .expect("seed atomic row edits");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_ad_items");
        rt.frame(1.0 / 60.0);

        click_key(&mut rt, "add-row");
        rt.frame(1.0 / 60.0);
        double_click_key(&mut rt, "cell-1-id");
        replace_into(&mut rt, "cell-editor", "10");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        double_click_key(&mut rt, "cell-1-label");
        replace_into(&mut rt, "cell-editor", "new");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        double_click_key(&mut rt, "cell-0-label");
        replace_into(&mut rt, "cell-editor", "NULL");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.edits.pending_actions().len(), 2);
        assert!(rt.state.edits.pending_actions().iter().any(|action| matches!(
            action,
            EditAction::AddRow { .. }
        )));
        assert!(rt.state.edits.pending_actions().iter().any(|action| matches!(
            action,
            EditAction::SetCell {
                row_pk: SqlValue::Int(1),
                column,
                new_value: SqlValue::Null,
            } if column == "label"
        )));

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "commit-edits");
        let deadline = Instant::now() + Duration::from_secs(10);
        while rt.state.edit_error.is_none() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for failed row-edit commit, browse {:?}, edits {:?}",
                rt.state.browse,
                rt.state.edits.actions()
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
        rt.frame(1.0 / 60.0);
        let message = rt.state.edit_error.clone().expect("edit error");
        assert!(
            message.to_lowercase().contains("null"),
            "unexpected failure message: {message}"
        );
        assert!(rt.state.edits.is_dirty());
        assert_eq!(rt.state.edits.pending_actions().len(), 2);
        assert!(rt.find("edit-error").is_some());
        let error_view = rt.accessibility_json().to_string();
        assert!(error_view.to_lowercase().contains("null"), "{error_view}");

        let rows = client
            .query("SELECT id, label FROM grimo_ad_items ORDER BY id", &[])
            .expect("query rows after failed atomic commit");
        let got: Vec<(i64, String)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
        assert_eq!(got, vec![(1, "orig".to_string())]);
        let count: i64 = client
            .query_one("SELECT count(*) FROM grimo_ad_items", &[])
            .expect("count rows after failed atomic commit")
            .get(0);
        assert_eq!(count, 1, "failed transaction must not insert the new row");

        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "rollback-edits");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edits.is_clean());
        assert!(rt.state.edit_error.is_none());
        assert!(rt.find("edit-error").is_none());
        let rows = client
            .query("SELECT id, label FROM grimo_ad_items ORDER BY id", &[])
            .expect("query rows after rollback");
        let got: Vec<(i64, String)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
        assert_eq!(got, vec![(1, "orig".to_string())]);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP TABLE IF EXISTS grimo_ad_items;")
            .expect("cleanup atomic row edits");
    }

    #[test]
    fn live_delete_row_toggle_off_keeps_row() {
        let _guard = EDIT_DB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut client = connect_test_db();
        client
            .batch_execute(&format!(
                "{} INSERT INTO grimo_ad_items (id, label) VALUES (10, 'new');",
                ad_items_seed_sql()
            ))
            .expect("seed delete toggle items");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_ad_items");
        rt.frame(1.0 / 60.0);

        click_key(&mut rt, "row-delete-0");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edits.pending_actions().iter().any(|action| matches!(
            action,
            EditAction::DeleteRow { row_pk: SqlValue::Int(1) }
        )));
        click_key(&mut rt, "row-delete-0");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edits.is_clean());
        assert!(!rt.state.edits.pending_actions().iter().any(|action| matches!(
            action,
            EditAction::DeleteRow { .. }
        )));
        assert!(rt.find("commit-edits").is_none());

        click_key(&mut rt, "add-row");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.edits.pending_actions().len(), 1);
        click_key(&mut rt, "row-delete-2");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edits.is_clean());

        double_click_key(&mut rt, "cell-1-label");
        replace_into(&mut rt, "cell-editor", "kept");
        press_key(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.edits.pending_actions(),
            &[EditAction::SetCell {
                row_pk: SqlValue::Int(10),
                column: "label".into(),
                new_value: SqlValue::Text("kept".into()),
            }]
        );
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        click_key(&mut rt, "commit-edits");
        wait_edit_committed(&mut rt, 2);
        assert!(rt.state.edits.is_clean());

        let rows = client
            .query("SELECT id, label FROM grimo_ad_items ORDER BY id", &[])
            .expect("query rows after toggled-off delete");
        let got: Vec<(i64, String)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
        assert_eq!(got, vec![(1, "orig".to_string()), (10, "kept".to_string())]);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute("DROP TABLE IF EXISTS grimo_ad_items;")
            .expect("cleanup delete toggle items");
    }

    fn csv_cell(field: &str) -> String {
        if !field.contains([',', '"', '\n', '\r']) {
            return field.to_string();
        }
        let mut out = String::from("\"");
        for ch in field.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
        out
    }

    #[test]
    fn live_browse_export_csv_and_sql_replay() {
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_export_replay;
                 DROP TABLE IF EXISTS grimo_export_items;
                 CREATE TABLE grimo_export_items (
                     id BIGINT PRIMARY KEY,
                     label TEXT NOT NULL
                 );",
            )
            .expect("create export seed table");
        let seed: [(i64, &str); 4] = [
            (1, "plain"),
            (2, "a,b"),
            (3, "say \"hi\""),
            (4, "line1\nline2"),
        ];
        for (id, label) in seed {
            client
                .execute(
                    "INSERT INTO grimo_export_items (id, label) VALUES ($1, $2)",
                    &[&id, &label],
                )
                .expect("insert export seed row");
        }

        let dir = std::env::temp_dir().join(format!("grimo-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create export test dir");
        let csv_path = dir.join("items.csv");
        let sql_path = dir.join("items.sql");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_export_items");
        rt.frame(1.0 / 60.0);
        click_key(&mut rt, "export");
        rt.frame(1.0 / 60.0);
        let dialog = rt.state.export_dialog.as_ref().expect("export dialog open");
        assert_eq!(dialog.source, ExportSource::Browse);
        assert_eq!(dialog.format, ExportFormat::Csv);
        assert_eq!(dialog.table_name.text, "grimo_export_items");
        assert!(dialog.path.text.ends_with("grimo-export.csv"));
        assert!(rt.find("export-dialog-dialog").is_some());
        assert!(rt.find("export-path").is_some());
        assert!(rt.find("export-table").is_some());

        rt.update(|s, _| crate::set_export_format(s, ExportFormat::Csv));
        rt.frame(0.0);
        replace_into(&mut rt, "export-path", csv_path.to_str().expect("utf8 path"));
        click_key(&mut rt, "export-run");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.export_dialog.is_some(), "success keeps dialog open");
        match rt
            .state
            .export_dialog
            .as_ref()
            .and_then(|dialog| dialog.status.as_ref())
        {
            Some(ExportStatus::Success(message)) => {
                assert!(message.contains("4 rows"), "unexpected status: {message}");
            }
            other => panic!("expected export success, got {other:?}"),
        }
        assert!(rt.find("export-status").is_some());

        let rows = client
            .query("SELECT id, label FROM grimo_export_items ORDER BY id", &[])
            .expect("query export seed rows directly");
        let mut expected = String::from("id,label\r\n");
        for row in &rows {
            let id: i64 = row.get(0);
            let label: String = row.get(1);
            expected.push_str(&format!("{id},{}", csv_cell(&label)));
            expected.push_str("\r\n");
        }
        assert!(expected.contains("\"a,b\""), "{expected}");
        assert!(expected.contains("\"say \"\"hi\"\"\""), "{expected}");
        assert!(expected.contains("\"line1\nline2\""), "{expected}");
        let written = std::fs::read_to_string(&csv_path).expect("read exported csv");
        assert_eq!(written, expected);

        rt.update(|s, _| crate::set_export_format(s, ExportFormat::Sql));
        rt.frame(0.0);
        let dialog = rt.state.export_dialog.as_ref().expect("dialog still open");
        assert_eq!(dialog.format, ExportFormat::Sql);
        assert!(
            dialog.path.text.ends_with(".sql"),
            "path {}",
            dialog.path.text
        );
        replace_into(&mut rt, "export-table", "grimo_export_replay");
        replace_into(&mut rt, "export-path", sql_path.to_str().expect("utf8 path"));
        click_key(&mut rt, "export-run");
        rt.frame(1.0 / 60.0);
        match rt
            .state
            .export_dialog
            .as_ref()
            .and_then(|dialog| dialog.status.as_ref())
        {
            Some(ExportStatus::Success(message)) => {
                assert!(message.contains("4 rows"), "unexpected status: {message}");
            }
            other => panic!("expected sql export success, got {other:?}"),
        }
        let sql = std::fs::read_to_string(&sql_path).expect("read exported sql");
        assert!(sql.contains("INSERT INTO \"grimo_export_replay\""), "{sql}");

        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_export_replay;
                 CREATE TABLE grimo_export_replay (
                     id BIGINT,
                     label TEXT
                 );",
            )
            .expect("create replay table");
        client.batch_execute(&sql).expect("replay exported sql");
        let replay = client
            .query("SELECT id, label FROM grimo_export_replay ORDER BY id", &[])
            .expect("query replay rows");
        let original: Vec<(i64, String)> = rows
            .iter()
            .map(|row| (row.get::<_, i64>(0), row.get::<_, String>(1)))
            .collect();
        let replayed: Vec<(i64, String)> = replay
            .iter()
            .map(|row| (row.get::<_, i64>(0), row.get::<_, String>(1)))
            .collect();
        assert_eq!(replayed, original);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        let _ = std::fs::remove_dir_all(&dir);
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_export_replay;
                 DROP TABLE IF EXISTS grimo_export_items;",
            )
            .expect("cleanup export tables");
    }

    #[test]
    fn live_query_export_json_round_trip() {
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        type_into(
            &mut rt,
            "query-editor",
            "SELECT 1 AS one, 1.5::float8 AS ratio, true AS flag, 'a\"b' AS label, NULL::text AS note, '\\x0102'::bytea AS payload",
        );
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected query results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.rows.len(), 1);
        rt.frame(1.0 / 60.0);
        click_key(&mut rt, "export");
        rt.frame(1.0 / 60.0);
        let dialog = rt.state.export_dialog.as_ref().expect("query export dialog");
        assert_eq!(dialog.source, ExportSource::Query);
        assert_eq!(dialog.table_name.text, "exported_data");
        assert!(dialog.path.text.ends_with("grimo-export.csv"));
        assert!(rt.find("export-table").is_none());

        let dir = std::env::temp_dir().join(format!(
            "grimo-query-export-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create query export dir");
        let json_path = dir.join("result.json");

        rt.update(|s, _| crate::set_export_format(s, ExportFormat::Json));
        rt.frame(0.0);
        let dialog = rt.state.export_dialog.as_ref().expect("dialog still open");
        assert_eq!(dialog.format, ExportFormat::Json);
        assert!(
            dialog.path.text.ends_with(".json"),
            "path {}",
            dialog.path.text
        );
        replace_into(&mut rt, "export-path", json_path.to_str().expect("utf8 path"));
        click_key(&mut rt, "export-run");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.export_dialog.is_some(), "success keeps dialog open");
        match rt
            .state
            .export_dialog
            .as_ref()
            .and_then(|dialog| dialog.status.as_ref())
        {
            Some(ExportStatus::Success(message)) => {
                assert!(message.contains("1 rows"), "unexpected status: {message}");
            }
            other => panic!("expected json export success, got {other:?}"),
        }
        let text = std::fs::read_to_string(&json_path).expect("read exported json");
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("json parses");
        assert_eq!(
            parsed,
            serde_json::json!([{
                "one": 1,
                "ratio": 1.5,
                "flag": true,
                "label": "a\"b",
                "note": null,
                "payload": "\\x0102",
            }])
        );
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_temp_file(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "grimo-main-test-{}-{name}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn rfc3339_utc_formats_known_timestamps() {
        assert_eq!(format_rfc3339_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_rfc3339_utc(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            "2023-11-14T22:13:20Z"
        );
        assert_eq!(
            format_rfc3339_utc(UNIX_EPOCH - Duration::from_secs(1)),
            "1969-12-31T23:59:59Z"
        );
    }

    #[test]
    fn history_dialog_click_loads_sql_into_editor() {
        let mut state = State::default();
        state.history = vec![HistoryEntry {
            sql: "SELECT 42 AS answer".into(),
            connection: "Local test".into(),
            executed_at: "2026-12-23T09:15:42Z".into(),
            duration_us: 1_500,
        }];
        open_history_dialog(&mut state);
        let mut rt = test_runtime(state);
        click_key(&mut rt, "history-load-0");
        let tab = rt.state.current_tab().expect("active tab");
        assert_eq!(tab.edit.text, "SELECT 42 AS answer");
        assert!(!rt.state.history_open);
    }

    #[test]
    fn live_history_records_dedups_and_persists() {
        let history_path = test_temp_file("history");
        let mut state = State::default();
        state.history_path = history_path.clone();
        state.history.clear();
        let mut rt = test_runtime(state);
        connect_live(&mut rt);

        let first = "SELECT 1 AS one";
        let second = "SELECT 2 AS two";
        for sql in [first, second, first] {
            replace_into(&mut rt, "query-editor", sql);
            click_key(&mut rt, "run-query");
            let settled = wait_query_settled(&mut rt);
            assert!(
                matches!(settled, QueryState::Results(_)),
                "query failed: {settled:?}"
            );
        }

        assert_eq!(rt.state.history.len(), 2);
        assert_eq!(rt.state.history[0].sql, first);
        assert_eq!(rt.state.history[1].sql, second);
        for entry in &rt.state.history {
            assert_eq!(entry.connection, "Local test");
            assert!(entry.duration_us > 0, "duration {}", entry.duration_us);
            assert!(entry.executed_at.ends_with('Z'));
            assert!(entry.executed_at.contains('T'));
        }
        let persisted = store::load_history_from(&history_path).expect("history persisted");
        assert_eq!(persisted, rt.state.history);
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        let _ = std::fs::remove_file(&history_path);
    }

    #[test]
    fn saved_queries_round_trip_and_delete() {
        let saved_path = test_temp_file("saved");
        let mut state = State::default();
        state.saved_path = saved_path.clone();
        state.saved.clear();
        state.next_saved_id = 1;
        scene_connected(&mut state);
        let mut rt = test_runtime(state);

        let sql = "SELECT 42 AS answer";
        replace_into(&mut rt, "query-editor", sql);
        click_key(&mut rt, "save-query");
        assert!(rt.state.save_query_dialog.is_some());
        type_into(&mut rt, "saved-query-name", "Answer");
        click_key(&mut rt, "save-query-confirm");
        assert_eq!(rt.state.saved.len(), 1);
        let saved = rt.state.saved[0].clone();
        assert_eq!(saved.name, "Answer");
        assert_eq!(saved.sql, sql);
        assert_eq!(saved.connection.as_deref(), Some("Local test"));
        assert!(rt.state.save_query_dialog.is_none());
        let persisted = store::load_saved_queries_from(&saved_path).expect("saved persisted");
        assert_eq!(persisted, rt.state.saved);

        replace_into(&mut rt, "query-editor", "SELECT 0");
        click_key(&mut rt, &format!("saved-{}", saved.id));
        let tab = rt.state.current_tab().expect("active tab");
        assert_eq!(tab.edit.text, sql);

        click_key(&mut rt, &format!("saved-delete-{}", saved.id));
        assert!(rt.state.saved.is_empty());
        let persisted = store::load_saved_queries_from(&saved_path).expect("saved file after delete");
        assert!(persisted.is_empty());
        let _ = std::fs::remove_file(&saved_path);
    }

    #[test]
    fn live_import_csv_inserts_rows_in_one_transaction() {
        let _guard = IMPORT_TEST_LOCK.lock().expect("import test lock");
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_imp_items;
                 CREATE TABLE grimo_imp_items (
                     id BIGINT PRIMARY KEY,
                     label TEXT NOT NULL,
                     note TEXT NULL
                 );
                 INSERT INTO grimo_imp_items (id, label, note) VALUES (1, 'seed', 'kept');",
            )
            .expect("seed import table");
        let path = std::env::temp_dir().join(format!(
            "grimo-import-live-{}-ok.csv",
            std::process::id()
        ));
        std::fs::write(
            &path,
            "id,label,extra\n2,\"alpha, beta\",x1\n3,\"say \"\"hi\"\"\",x2\n4,gamma,x3\n",
        )
        .expect("write import csv");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_imp_items");
        click_key(&mut rt, "open-import");
        rt.frame(1.0 / 60.0);
        assert!(rt.find("import-dialog-dialog").is_some());
        replace_into(&mut rt, "import-path", path.to_str().expect("utf8 path"));
        rt.update(|s, _| crate::set_import_target(s, "public.grimo_imp_items"));
        rt.frame(0.0);
        let dialog = rt.state.import_dialog.as_ref().expect("import dialog open");
        let preview = dialog.preview.as_ref().expect("preview loaded");
        assert_eq!(preview.columns, vec!["id", "label", "extra"]);
        assert_eq!(preview.total_data_rows, 3);
        assert_eq!(
            dialog.target.as_ref().map(|target| target.name.as_str()),
            Some("grimo_imp_items")
        );
        assert!(rt.find("import-preview-table").is_some());

        click_key(&mut rt, "import-run");
        match wait_import_status(&mut rt) {
            ImportStatus::Success(message) => {
                assert!(message.contains("3 rows"), "unexpected status: {message}");
            }
            other => panic!("expected import success, got {other:?}"),
        }

        let rows = client
            .query(
                "SELECT id, label, note FROM grimo_imp_items ORDER BY id",
                &[],
            )
            .expect("query imported rows");
        assert_eq!(rows.len(), 4, "seed row plus three imported rows");
        assert_eq!(rows[0].get::<_, i64>(0), 1);
        assert_eq!(rows[0].get::<_, String>(1), "seed");
        assert_eq!(
            rows[0].get::<_, Option<String>>(2),
            Some("kept".to_string())
        );
        let expected = [(2_i64, "alpha, beta"), (3, "say \"hi\""), (4, "gamma")];
        for (row, (id, label)) in rows[1..].iter().zip(expected) {
            assert_eq!(row.get::<_, i64>(0), id);
            assert_eq!(row.get::<_, String>(1), label);
            assert_eq!(
                row.get::<_, Option<String>>(2),
                None,
                "note must stay NULL for id {id}"
            );
        }
        let columns: Vec<String> = client
            .query(
                "SELECT column_name FROM information_schema.columns
                 WHERE table_schema = 'public' AND table_name = 'grimo_imp_items'
                 ORDER BY ordinal_position",
                &[],
            )
            .expect("query table columns")
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(columns, vec!["id", "label", "note"]);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        let _ = std::fs::remove_file(&path);
        client
            .batch_execute("DROP TABLE IF EXISTS grimo_imp_items;")
            .expect("cleanup import table");
    }

    #[test]
    fn live_import_csv_failure_rolls_back_and_names_row() {
        let _guard = IMPORT_TEST_LOCK.lock().expect("import test lock");
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_imp_items;
                 CREATE TABLE grimo_imp_items (
                     id BIGINT PRIMARY KEY,
                     label TEXT NOT NULL,
                     note TEXT NULL
                 );
                 INSERT INTO grimo_imp_items (id, label, note) VALUES (1, 'seed', NULL);",
            )
            .expect("seed import table");
        let path = std::env::temp_dir().join(format!(
            "grimo-import-live-{}-fail.csv",
            std::process::id()
        ));
        std::fs::write(
            &path,
            "id,label,extra\n5,first,e1\n1,duplicate,e2\n6,never,e3\n",
        )
        .expect("write failing import csv");

        let mut rt = test_runtime(State::default());
        open_live_browse(&mut rt, "object:public:grimo_imp_items");
        click_key(&mut rt, "open-import");
        rt.frame(1.0 / 60.0);
        replace_into(&mut rt, "import-path", path.to_str().expect("utf8 path"));
        rt.update(|s, _| crate::set_import_target(s, "public.grimo_imp_items"));
        rt.frame(0.0);

        click_key(&mut rt, "import-run");
        match wait_import_status(&mut rt) {
            ImportStatus::Error(message) => {
                assert!(
                    message.contains("row 2"),
                    "failure must name failing row: {message}"
                );
            }
            other => panic!("expected import failure, got {other:?}"),
        }
        assert!(
            rt.state.import_dialog.is_some(),
            "failure keeps import dialog open"
        );
        let ids: Vec<i64> = client
            .query("SELECT id FROM grimo_imp_items ORDER BY id", &[])
            .expect("query rows after failed import")
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(ids, vec![1], "whole import must roll back");

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        let _ = std::fs::remove_file(&path);
        client
            .batch_execute("DROP TABLE IF EXISTS grimo_imp_items;")
            .expect("cleanup import table");
    }

    #[test]
    fn format_button_pretty_prints_active_editor() {
        let mut state = State::default();
        scene_connected(&mut state);
        let mut rt = test_runtime(state);
        let messy = "  select   id,name   from users  where name = 'a;b' -- don't; break  and active = true ; ";
        let expected = format::format_sql(messy);
        type_into(&mut rt, "query-editor", messy);
        click_key(&mut rt, "format-query");
        assert_eq!(
            rt.state.current_tab().expect("active tab").edit.text,
            expected
        );
        assert!(rt.state.history.is_empty());
    }

    #[test]
    fn format_shortcut_pretty_prints_active_editor() {
        let mut state = State::default();
        scene_connected(&mut state);
        let mut rt = test_runtime(state);
        let messy = "select   id,name from users where id = 1;";
        let expected = format::format_sql(messy);
        type_into(&mut rt, "query-editor", messy);
        rt.update(|_, tx| tx.focus("query-editor", false));
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Command('f'),
            mods: Mods::CMD | Mods::SHIFT,
        });
        rt.frame(0.0);
        assert_eq!(
            rt.state.current_tab().expect("active tab").edit.text,
            expected
        );
    }

    #[test]
    fn groups_persist_and_render() {
        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "new-connection");
        fill_new_connection(
            &mut rt,
            "Staging replica",
            "db.staging",
            "5432",
            "staging",
            "secret",
            "staging_db",
        );
        type_into(&mut rt, "draft-group", "Staging");
        click_key(&mut rt, "dialog-save");

        click_key(&mut rt, "new-connection");
        fill_new_connection(
            &mut rt,
            "Scratch local",
            "localhost",
            "5433",
            "grimo",
            "secret",
            "scratch_db",
        );
        click_key(&mut rt, "dialog-save");

        let loaded = store::load_from(&rt.state.store_path).expect("store file written");
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].id, ConnId(1));
        assert_eq!(loaded[0].group, None);
        assert_eq!(loaded[1].id, ConnId(2));
        assert_eq!(loaded[1].name, "Staging replica");
        assert_eq!(loaded[1].group.as_deref(), Some("Staging"));
        assert_eq!(loaded[2].id, ConnId(3));
        assert_eq!(loaded[2].name, "Scratch local");
        assert_eq!(loaded[2].group, None);

        assert!(rt.find("saved-connections").is_some());
        assert!(
            rt.find("saved-connections-group-0").is_some(),
            "group section should render"
        );
        for id in [1, 2, 3] {
            assert!(
                rt.find(&format!("conn-{id}")).is_some(),
                "missing conn-{id}"
            );
        }
    }

    #[test]
    fn sidebar_filter_narrows_connections_and_schema_tree() {
        let mut state = State::default();
        scene_connected_catalog(&mut state);
        let mut rt = test_runtime(state);
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("sidebar-filter").is_some());
        assert!(rt.find("conn-1").is_some());
        assert!(rt.find("object:public:users").is_some());
        assert!(rt.find("object:public:active_users").is_some());

        replace_into(&mut rt, "sidebar-filter", "active");
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("conn-1").is_none(), "connection row filters by text");
        assert!(rt.find("object:public:active_users").is_some());
        assert!(rt.find("object:public:users").is_none());

        replace_into(&mut rt, "sidebar-filter", "local");
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("conn-1").is_some(), "connection row matches host");
        assert!(rt.find("object:public:active_users").is_none());

        rt.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods::CMD,
        });
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent {
            key: Key::Backspace,
            mods: Mods::default(),
        });
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("conn-1").is_some());
        assert!(rt.find("object:public:users").is_some());
        assert!(rt.find("object:public:active_users").is_some());
    }

    const DEFAULT_CA_BUNDLE: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/target/grimo-tls/ca.pem");

    fn ca_bundle_path() -> String {
        std::env::var("GRIMO_CA_BUNDLE")
            .ok()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| DEFAULT_CA_BUNDLE.to_string())
    }

    fn ssl_test_config(ssl: SslMode) -> ConnectionConfig {
        ConnectionConfig {
            id: ConnId(42),
            name: "SSL test".into(),
            host: "localhost".into(),
            port: 5435,
            user: "grimo".into(),
            auth: Auth::Password("grimo-test".into()),
            database: "grimo_ssl".into(),
            ssl,
            tunnel: None,
            group: None,
        }
    }

    fn connect_and_read_ssl(config: &ConnectionConfig) -> bool {
        connect_and_read_ssl_with_bundle(config, Some(&ca_bundle_path()))
            .expect("SSL test connection should succeed")
    }

    fn connect_and_read_ssl_with_bundle(
        config: &ConnectionConfig,
        ca_bundle: Option<&str>,
    ) -> Result<bool, String> {
        let (mut client, info, _tunnel) =
            match exec::connect_worker_client_with_bundle(config, ca_bundle) {
            Ok(connected) => connected,
            Err(ConnEvent::Failed(message)) => return Err(message),
            Err(other) => panic!("unexpected connect event: {other:?}"),
        };
        assert!(
            info.server_version.contains("PostgreSQL"),
            "unexpected server version: {}",
            info.server_version
        );
        let tls = client
            .query_one(
                "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
                &[],
            )
            .expect("query pg_stat_ssl")
            .get(0);
        Ok(tls)
    }

    #[test]
    fn verify_full_with_ca_bundle_uses_tls() {
        let config = ssl_test_config(SslMode::VerifyFull);
        assert!(
            connect_and_read_ssl(&config),
            "VerifyFull with the test CA bundle must negotiate TLS"
        );
    }

    #[test]
    fn verify_full_without_ca_bundle_fails_cleanly() {
        let config = ssl_test_config(SslMode::VerifyFull);
        let message = match connect_and_read_ssl_with_bundle(&config, None) {
            Err(message) => message,
            Ok(_) => panic!("VerifyFull without the test CA bundle must fail"),
        };
        assert!(!message.is_empty(), "failure should explain itself");
        assert!(
            !message.contains("grimo-test"),
            "credentials leaked: {message}"
        );
        assert!(
            !message.contains("postgres://"),
            "connection URL leaked: {message}"
        );
    }

    #[test]
    fn require_uses_tls_without_certificate_verification() {
        let config = ssl_test_config(SslMode::Require);
        assert!(
            connect_and_read_ssl(&config),
            "Require must negotiate TLS even without a trusted CA"
        );
    }

    #[test]
    fn prefer_uses_tls_when_server_supports_it() {
        let config = ssl_test_config(SslMode::Prefer);
        assert!(
            connect_and_read_ssl(&config),
            "Prefer should negotiate TLS against an SSL-enabled server"
        );
    }

    #[test]
    fn disable_connects_over_plaintext_to_ssl_server() {
        let config = ssl_test_config(SslMode::Disable);
        let tls = connect_and_read_ssl(&config);
        assert!(
            !tls,
            "Disable must remain plaintext even when the server has ssl=on"
        );
    }

    fn ssh_test_key_path() -> String {
        std::env::var("GRIMO_SSH_KEY").unwrap_or_else(|_| {
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/target/grimo-ssh/id_ed25519"
            )
            .to_string()
        })
    }

    fn tunnel_test_config(
        host: &str,
        port: u16,
        database: &str,
        ssl: SslMode,
    ) -> ConnectionConfig {
        ConnectionConfig {
            id: ConnId(43),
            name: "Tunnel test".into(),
            host: host.into(),
            port,
            user: "grimo".into(),
            auth: Auth::Password("grimo-test".into()),
            database: database.into(),
            ssl,
            tunnel: Some(Tunnel::Ssh {
                host: "127.0.0.1".into(),
                port: 2222,
                user: "grimo".into(),
                key_path: ssh_test_key_path(),
            }),
            group: None,
        }
    }

    fn ssh_tunnel_processes() -> usize {
        let key = ssh_test_key_path();
        let mut count = 0usize;
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return 0;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().filter(|s| s.chars().all(|c| c.is_ascii_digit())) else {
                continue;
            };
            if pid == "self" {
                continue;
            }
            let Ok(bytes) = std::fs::read(entry.path().join("cmdline")) else {
                continue;
            };
            let args: Vec<String> = bytes
                .split(|byte| *byte == 0)
                .filter(|part| !part.is_empty())
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect();
            let is_ssh = args
                .first()
                .is_some_and(|arg| arg == "ssh" || arg.ends_with("/ssh"));
            if is_ssh && args.iter().any(|arg| arg == &key) {
                count += 1;
            }
        }
        count
    }

    fn wait_ssh_processes_gone() {
        let deadline = Instant::now() + Duration::from_secs(8);
        while ssh_tunnel_processes() != 0 {
            assert!(
                Instant::now() < deadline,
                "ssh tunnel child still running after worker exit"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_worker_connected(rx: &mpsc::Receiver<AppEvent>) -> ConnectionInfo {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match rx.try_recv() {
                Ok(AppEvent::Conn(ConnEvent::Connected(info))) => return info,
                Ok(AppEvent::Conn(ConnEvent::Failed(message))) => {
                    panic!("tunnel connection failed: {message}")
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    panic!("worker channel closed before Connected")
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for tunnelled worker to connect"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_worker_failed(rx: &mpsc::Receiver<AppEvent>) -> String {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match rx.try_recv() {
                Ok(AppEvent::Conn(ConnEvent::Failed(message))) => return message,
                Ok(AppEvent::Conn(ConnEvent::Connected(_))) => {
                    panic!("tunnel unexpectedly connected")
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    panic!("worker channel closed before Failed")
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for tunnel failure"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn live_ssh_tunnel_connects_and_child_exits_on_worker_exit() {
        let _guard = TUNNEL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let config = tunnel_test_config("grimo-pg", 5432, "grimo_test", SslMode::Prefer);
        let (tx, rx) = mpsc::channel();
        let handle = exec::spawn_worker(config.clone(), tx, None);
        let info = wait_worker_connected(&rx);
        assert!(
            info.server_version.contains("PostgreSQL"),
            "unexpected server version: {}",
            info.server_version
        );
        assert_eq!(info.config.tunnel, config.tunnel);
        assert_eq!(
            ssh_tunnel_processes(),
            1,
            "ssh child should be running while the tunnelled worker is alive"
        );
        handle.shutdown();
        wait_ssh_processes_gone();

        let (tx, rx) = mpsc::channel();
        let handle = exec::spawn_worker(
            tunnel_test_config("grimo-pg", 5432, "grimo_test", SslMode::Prefer),
            tx,
            None,
        );
        let _ = wait_worker_connected(&rx);
        assert_eq!(ssh_tunnel_processes(), 1);
        drop(handle);
        wait_ssh_processes_gone();
    }

    #[test]
    fn dead_ssh_tunnel_fails_cleanly_without_hanging() {
        let _guard = TUNNEL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut config = tunnel_test_config("grimo-pg", 5432, "grimo_test", SslMode::Prefer);
        config.tunnel = Some(Tunnel::Ssh {
            host: "127.0.0.1".into(),
            port: 2299,
            user: "grimo".into(),
            key_path: ssh_test_key_path(),
        });
        let (tx, rx) = mpsc::channel();
        let _handle = exec::spawn_worker(config, tx, None);
        let message = wait_worker_failed(&rx);
        assert!(!message.is_empty(), "failure should explain itself");
        assert!(
            !message.contains("grimo-test"),
            "credentials leaked: {message}"
        );
        assert!(
            !message.contains("postgres://"),
            "connection URL leaked: {message}"
        );
        assert!(
            !message.contains("PRIVATE KEY"),
            "key material leaked: {message}"
        );
    }

    #[test]
    fn verify_full_over_tunnel_rejects_plaintext_server() {
        let _guard = TUNNEL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let config = tunnel_test_config("grimo-pg", 5432, "grimo_test", SslMode::VerifyFull);
        let message = match exec::connect_worker_client_with_bundle(&config, Some(&ca_bundle_path()))
        {
            Err(ConnEvent::Failed(message)) => message,
            Ok(_) => panic!("VerifyFull over tunnel against plaintext grimo-pg must fail"),
            Err(other) => panic!("unexpected connect event: {other:?}"),
        };
        assert!(!message.is_empty(), "failure should explain itself");
        assert!(
            !message.contains("grimo-test"),
            "credentials leaked: {message}"
        );
        wait_ssh_processes_gone();
    }

    #[test]
    fn verify_full_over_tunnel_verifies_sni_against_original_host() {
        let _guard = TUNNEL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let config =
            tunnel_test_config("grimo-pg-ssl", 5432, "grimo_ssl", SslMode::VerifyFull);
        assert!(
            connect_and_read_ssl(&config),
            "VerifyFull over tunnel must negotiate TLS and validate grimo-pg-ssl by name"
        );
        wait_ssh_processes_gone();
    }

    #[test]
    fn dialog_tunnel_validation_and_persistence() {
        let mut rt = test_runtime(State::default());
        click_key(&mut rt, "new-connection");
        click_key(&mut rt, "use-tunnel");
        assert!(
            rt.state
                .dialog
                .as_ref()
                .is_some_and(|draft| draft.tunnel.is_some()),
            "use-tunnel should show the SSH fields"
        );
        fill_new_connection(
            &mut rt,
            "Bastioned",
            "db.private",
            "5432",
            "app",
            "secret",
            "app_db",
        );
        click_key(&mut rt, "dialog-save");
        assert!(
            rt.state.dialog.is_some(),
            "missing tunnel fields must block save"
        );
        type_into(&mut rt, "draft-tunnel-host", "bastion.example.com");
        replace_into(&mut rt, "draft-tunnel-port", "2222");
        type_into(&mut rt, "draft-tunnel-user", "jump");
        type_into(&mut rt, "draft-tunnel-key", "~/.ssh/id_ed25519");
        click_key(&mut rt, "dialog-save");
        assert!(rt.state.dialog.is_none(), "valid tunnel save closes dialog");
        let saved = rt.state.conns.last().expect("saved connection");
        assert_eq!(
            saved.tunnel,
            Some(Tunnel::Ssh {
                host: "bastion.example.com".into(),
                port: 2222,
                user: "jump".into(),
                key_path: "~/.ssh/id_ed25519".into(),
            })
        );
        click_key(&mut rt, "conn-2");
        click_key(&mut rt, "edit-connection");
        let draft = rt.state.dialog.as_ref().expect("edit dialog opens");
        let tunnel = draft.tunnel.as_ref().expect("tunnel prefilled");
        assert_eq!(tunnel.host.text, "bastion.example.com");
        assert_eq!(tunnel.port.text, "2222");
        assert_eq!(tunnel.user.text, "jump");
        assert_eq!(tunnel.key_path.text, "~/.ssh/id_ed25519");
    }

    #[test]
    fn erd_scene_builds_deterministic_cards_and_edges() {
        let mut state = State::default();
        scene_erd(&mut state);
        assert!(state.erd_open);
        assert_eq!(state.erd.nodes().len(), 3);
        assert_eq!(state.erd.edges().len(), 2);
        let positions: Vec<(&str, [f32; 2])> = state
            .erd
            .nodes()
            .iter()
            .map(|node| (node.id.as_str(), node.position))
            .collect();
        assert_eq!(
            positions,
            vec![
                ("public.authors", [-370.0, 0.0]),
                ("public.books", [-110.0, 0.0]),
                ("sales.reviews", [150.0, 0.0]),
            ]
        );
        assert!(state.erd.edges().iter().any(|edge| {
            edge.from.node.as_str() == "public.books"
                && edge.from.port.as_str() == "author_id"
                && edge.to.node.as_str() == "public.authors"
                && edge.to.port.as_str() == "id"
        }));
        assert!(state.erd.edges().iter().any(|edge| {
            edge.from.node.as_str() == "sales.reviews"
                && edge.from.port.as_str() == "book_id"
                && edge.to.node.as_str() == "public.books"
                && edge.to.port.as_str() == "id"
        }));
    }

    #[test]
    fn erd_closes_back_to_browse() {
        let mut state = State::default();
        scene_browsing(&mut state);
        open_erd(&mut state);
        let mut rt = test_runtime(state);
        assert!(rt.state.erd_open);
        assert!(rt.find("erd-pane").is_some(), "ERD pane should render");
        assert!(rt.find("close-erd").is_some(), "ERD pane should show Back");
        click_key(&mut rt, "close-erd");
        assert!(!rt.state.erd_open, "Back closes the ERD pane");
        assert!(rt.find("query-pane").is_some());
        assert!(rt.find("browse-pane").is_some(), "browse pane returns");
        assert!(rt.find("browse-table").is_some(), "browse table returns");
    }

    #[test]
    fn erd_loads_foreign_keys_and_skips_multi_column_fks() {
        let mut client = connect_test_db();
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_erd_multi, grimo_erd_multi2, grimo_erd_reviews, grimo_erd_books, grimo_erd_authors CASCADE;
                 CREATE TABLE grimo_erd_authors (id BIGINT PRIMARY KEY);
                 CREATE TABLE grimo_erd_books (
                     id BIGINT PRIMARY KEY,
                     author_id BIGINT REFERENCES grimo_erd_authors(id)
                 );
                 CREATE TABLE grimo_erd_reviews (
                     id BIGINT PRIMARY KEY,
                     book_id BIGINT REFERENCES grimo_erd_books(id)
                 );
                 CREATE TABLE grimo_erd_multi2 (
                     a BIGINT,
                     b BIGINT,
                     PRIMARY KEY (a, b)
                 );
                 CREATE TABLE grimo_erd_multi (
                     a BIGINT,
                     b BIGINT,
                     c TEXT,
                     PRIMARY KEY (a, b),
                     FOREIGN KEY (a, b) REFERENCES grimo_erd_multi2(a, b)
                 );",
            )
            .expect("seed ERD tables");

        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        wait_catalog_loaded(&mut rt);
        click_key(&mut rt, "open-erd");
        assert!(rt.state.erd_open, "open-erd opens the ERD pane");

        let CatalogState::Loaded(snapshot) = &rt.state.catalog else {
            unreachable!()
        };
        let erd_fks: Vec<&ForeignKey> = snapshot
            .foreign_keys
            .iter()
            .filter(|fk| {
                fk.from_table.starts_with("grimo_erd_")
                    || fk.to_table.starts_with("grimo_erd_")
            })
            .collect();
        assert_eq!(
            erd_fks.len(),
            2,
            "only single-column FKs should be catalogued: {erd_fks:?}"
        );
        assert!(
            snapshot
                .foreign_keys
                .iter()
                .all(|fk| fk.from_table != "grimo_erd_multi"
                    && fk.to_table != "grimo_erd_multi2"),
            "multi-column FK must be skipped"
        );
        let has_fk = |from_table: &str,
                      from_column: &str,
                      to_table: &str,
                      to_column: &str| {
            erd_fks.iter().any(|fk| {
                fk.from_schema == "public"
                    && fk.from_table == from_table
                    && fk.from_column == from_column
                    && fk.to_schema == "public"
                    && fk.to_table == to_table
                    && fk.to_column == to_column
            })
        };
        assert!(has_fk(
            "grimo_erd_books",
            "author_id",
            "grimo_erd_authors",
            "id"
        ));
        assert!(has_fk(
            "grimo_erd_reviews",
            "book_id",
            "grimo_erd_books",
            "id"
        ));

        for id in [
            "public.grimo_erd_authors",
            "public.grimo_erd_books",
            "public.grimo_erd_reviews",
        ] {
            let node = rt
                .state
                .erd
                .node(&rune_kit::GraphNodeId::new(id))
                .unwrap_or_else(|| {
                    panic!(
                        "ERD missing node {id}, have {:?}",
                        rt.state
                            .erd
                            .nodes()
                            .iter()
                            .map(|node| node.id.as_str())
                            .collect::<Vec<_>>()
                    )
                });
            if id == "public.grimo_erd_books" {
                assert!(
                    node.ports.iter().any(|port| port.id.as_str() == "author_id"),
                    "books should expose author_id as an FK port"
                );
            }
            if id == "public.grimo_erd_authors" {
                assert!(
                    node.ports.iter().any(|port| port.id.as_str() == "id"),
                    "authors should expose id as a referenced port"
                );
            }
        }

        let erd_edges: Vec<&GraphEdge> = rt
            .state
            .erd
            .edges()
            .iter()
            .filter(|edge| {
                edge.from.node.as_str().starts_with("public.grimo_erd_")
                    || edge.to.node.as_str().starts_with("public.grimo_erd_")
            })
            .collect();
        assert_eq!(
            erd_edges.len(),
            2,
            "expected exactly two ERD edges: {erd_edges:?}"
        );
        let has_edge = |from_node: &str,
                        from_port: &str,
                        to_node: &str,
                        to_port: &str| {
            erd_edges.iter().any(|edge| {
                edge.from.node.as_str() == from_node
                    && edge.from.port.as_str() == from_port
                    && edge.to.node.as_str() == to_node
                    && edge.to.port.as_str() == to_port
            })
        };
        assert!(has_edge(
            "public.grimo_erd_books",
            "author_id",
            "public.grimo_erd_authors",
            "id"
        ));
        assert!(has_edge(
            "public.grimo_erd_reviews",
            "book_id",
            "public.grimo_erd_books",
            "id"
        ));
        for edge in &erd_edges {
            let markers = rt.state.erd.resolved_edge_markers(&edge.id);
            assert!(
                markers.end().is_some(),
                "edge {} should carry a directed end marker",
                edge.id
            );
        }

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        client
            .batch_execute(
                "DROP TABLE IF EXISTS grimo_erd_multi, grimo_erd_multi2, grimo_erd_reviews, grimo_erd_books, grimo_erd_authors CASCADE;",
            )
            .expect("cleanup ERD tables");
    }

    static TEMP_DB_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn unique_temp_db(prefix: &str) -> String {
        let seq = TEMP_DB_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("{prefix}_{}_{seq}", std::process::id())
    }

    fn db_url_for(name: &str) -> String {
        let base = test_db_url();
        let prefix = base.rsplit_once('/').map(|(prefix, _)| prefix).unwrap_or(&base);
        format!("{prefix}/{name}")
    }

    fn create_temp_database(name: &str) {
        let mut admin = connect_test_db();
        admin
            .batch_execute(&format!("CREATE DATABASE \"{name}\""))
            .unwrap_or_else(|err| panic!("create temp database {name}: {err}"));
    }

    fn drop_temp_database(name: &str) {
        let mut admin = connect_test_db();
        let _ = admin.batch_execute(&format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"));
    }

    fn wait_conn_failed(rt: &mut Runtime<State>) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match &rt.state.conn {
                ConnectionState::Failed(message) => return message.clone(),
                ConnectionState::Connected(_) => panic!("connection unexpectedly succeeded"),
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Failed, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
    }

    fn wait_conn_connected(rt: &mut Runtime<State>) -> ConnectionInfo {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match &rt.state.conn {
                ConnectionState::Connected(info) => return info.clone(),
                ConnectionState::Failed(message) => panic!("connection failed: {message}"),
                _ => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Connected, still {:?}",
                rt.state.conn
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn live_edit_connection_and_reconnect_uses_new_values() {
        let missing_db = unique_temp_db("grimo_missing");
        let mut rt = test_runtime(State::default());

        click_key(&mut rt, "edit-connection");
        assert!(rt.state.dialog.is_some());
        replace_into(&mut rt, "draft-name", "Edited live");
        replace_into(&mut rt, "draft-database", &missing_db);
        click_key(&mut rt, "dialog-save");
        assert!(rt.state.dialog.is_none());
        let saved = store::load_from(&rt.state.store_path).expect("store written");
        assert_eq!(saved[0].name, "Edited live");
        assert_eq!(saved[0].database, missing_db);

        click_key(&mut rt, "connect");
        let first_error = wait_conn_failed(&mut rt);
        assert!(!first_error.is_empty());
        assert!(rt.state.db.is_none());

        click_key(&mut rt, "edit-connection");
        let draft = rt.state.dialog.as_ref().expect("edit dialog reopens");
        assert_eq!(draft.name.text, "Edited live");
        assert_eq!(draft.database.text, missing_db);
        replace_into(&mut rt, "draft-database", "grimo_test");
        click_key(&mut rt, "dialog-save");

        click_key(&mut rt, "connect");
        let info = wait_conn_connected(&mut rt);
        assert_eq!(info.config.id, ConnId(1));
        assert_eq!(info.config.name, "Edited live");
        assert_eq!(info.config.database, "grimo_test");
        let saved = store::load_from(&rt.state.store_path).expect("store rewritten");
        assert_eq!(saved[0].database, "grimo_test");

        type_into(&mut rt, "query-editor", "SELECT 1 AS edited_ok");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected query results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(1)]]);
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn live_catalog_empty_database_shows_empty_tree_without_breaking() {
        let db_name = unique_temp_db("grimo_empty");
        create_temp_database(&db_name);

        let mut state = State::default();
        state.conns[0].database = db_name.clone();
        let mut rt = test_runtime(state);
        click_key(&mut rt, "conn-1");
        click_key(&mut rt, "connect");
        wait_catalog_loaded(&mut rt);

        let CatalogState::Loaded(snapshot) = &rt.state.catalog else {
            unreachable!()
        };
        assert!(snapshot.catalog.is_empty(), "empty db should have no user schemas: {:?}", snapshot.catalog);
        assert!(snapshot.foreign_keys.is_empty());
        assert!(!rt.state.schema_tree.contains("schema:public"));
        assert!(rt.find("schema-tree").is_some(), "tree component still mounts");
        assert!(rt.find("query-pane").is_some());
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json().to_string();
        assert!(!tree.contains("schema:public"), "{tree}");

        type_into(&mut rt, "query-editor", "SELECT 3 AS still_works");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected query results on empty db, got {:?}", active_query(&rt));
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(3)]]);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        drop_temp_database(&db_name);
    }

    #[test]
    fn live_switch_between_saved_connections_swaps_catalog_and_tree() {
        let db_a = unique_temp_db("grimo_switch_a");
        let db_b = unique_temp_db("grimo_switch_b");
        create_temp_database(&db_a);
        create_temp_database(&db_b);
        {
            let mut client_a = Client::connect(&db_url_for(&db_a), NoTls).expect("connect db a");
            client_a
                .batch_execute(
                    "CREATE TABLE grimo_switch_alpha (id BIGINT PRIMARY KEY, label TEXT NOT NULL);",
                )
                .expect("create alpha table");
            let mut client_b = Client::connect(&db_url_for(&db_b), NoTls).expect("connect db b");
            client_b
                .batch_execute(
                    "CREATE TABLE grimo_switch_beta (id BIGINT PRIMARY KEY, amount BIGINT NOT NULL);",
                )
                .expect("create beta table");
        }

        let mut state = State::default();
        state.conns[0].database = db_a.clone();
        let mut second = state.conns[0].clone();
        second.id = ConnId(2);
        second.name = "Second temp".into();
        second.database = db_b.clone();
        state.conns.push(second);
        state.next_conn_id = 3;
        let mut rt = test_runtime(state);

        click_key(&mut rt, "conn-1");
        click_key(&mut rt, "connect");
        wait_catalog_loaded(&mut rt);
        assert!(rt
            .state
            .schema_tree
            .contains("object:public:grimo_switch_alpha"));
        assert!(!rt
            .state
            .schema_tree
            .contains("object:public:grimo_switch_beta"));

        click_key(&mut rt, "disconnect");
        assert_eq!(rt.state.conn, ConnectionState::Disconnected);
        assert!(rt.state.db.is_none());
        assert!(!rt
            .state
            .schema_tree
            .contains("object:public:grimo_switch_alpha"));

        click_key(&mut rt, "conn-2");
        assert_eq!(rt.state.selected, Some(ConnId(2)));
        click_key(&mut rt, "connect");
        let info = wait_conn_connected(&mut rt);
        assert_eq!(info.config.id, ConnId(2));
        assert_eq!(info.config.database, db_b);
        wait_catalog_loaded(&mut rt);
        assert!(rt
            .state
            .schema_tree
            .contains("object:public:grimo_switch_beta"));
        assert!(!rt
            .state
            .schema_tree
            .contains("object:public:grimo_switch_alpha"));
        let CatalogState::Loaded(snapshot) = &rt.state.catalog else {
            unreachable!()
        };
        let public = snapshot
            .catalog
            .iter()
            .find(|schema| schema.name == "public")
            .expect("public schema in db b");
        assert_eq!(public.tables.len(), 1);
        assert_eq!(public.tables[0].name, "grimo_switch_beta");

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        drop_temp_database(&db_a);
        drop_temp_database(&db_b);
    }

    #[test]
    fn live_cancel_query_terminates_long_running_query_and_worker_recovers() {
        let mut admin = connect_test_db();
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        type_into(
            &mut rt,
            "query-editor",
            "SELECT pg_sleep(8) /* grimo_cancel_probe */",
        );
        click_key(&mut rt, "run-query");
        assert!(matches!(active_query(&rt), QueryState::Running(_)));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("cancel-query").is_some(), "Cancel should show while running");

        let probe_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let active: i64 = admin
                .query_one(
                    "SELECT count(*) FROM pg_stat_activity WHERE state = 'active' AND pid <> pg_backend_pid() AND query LIKE '%grimo_cancel_probe%'",
                    &[],
                )
                .expect("query pg_stat_activity")
                .get(0);
            if active > 0 {
                break;
            }
            assert!(
                Instant::now() < probe_deadline,
                "pg_sleep query never became active"
            );
            std::thread::sleep(Duration::from_millis(10));
            rt.frame(1.0 / 60.0);
        }

        let started = Instant::now();
        click_key(&mut rt, "cancel-query");
        rt.frame(1.0 / 60.0);
        assert_eq!(active_query(&rt), &QueryState::Idle);
        assert!(rt.find("cancel-query").is_none());

        replace_into(&mut rt, "query-editor", "SELECT 42 AS after_cancel");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!(
                "expected results after cancel, got {:?}",
                active_query(&rt)
            );
        };
        assert_eq!(result.rows, vec![vec![SqlValue::Int(42)]]);
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "cancel should stop the 8s query promptly, took {:?}",
            started.elapsed()
        );

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn live_catalog_keeps_same_table_name_in_multiple_schemas_and_numeric_columns() {
        let db_name = unique_temp_db("grimo_schemas");
        create_temp_database(&db_name);
        {
            let mut client = Client::connect(&db_url_for(&db_name), NoTls).expect("connect temp db");
            client
                .batch_execute(
                    "CREATE SCHEMA alpha;
                     CREATE SCHEMA beta;
                     CREATE TABLE alpha.items (id BIGINT PRIMARY KEY, label TEXT NOT NULL);
                     CREATE TABLE beta.items (id BIGINT PRIMARY KEY, label TEXT NOT NULL);
                     CREATE TABLE alpha.empty_items (id BIGINT PRIMARY KEY, label TEXT NOT NULL);",
                )
                .expect("create same-name tables in two schemas");
        }

        let mut state = State::default();
        state.conns[0].database = db_name.clone();
        let mut rt = test_runtime(state);
        click_key(&mut rt, "conn-1");
        click_key(&mut rt, "connect");
        wait_catalog_loaded(&mut rt);

        assert!(rt.state.schema_tree.contains("object:alpha:items"));
        assert!(rt.state.schema_tree.contains("object:beta:items"));
        let CatalogState::Loaded(snapshot) = &rt.state.catalog else {
            unreachable!()
        };
        let alpha = snapshot
            .catalog
            .iter()
            .find(|schema| schema.name == "alpha")
            .expect("alpha schema");
        let beta = snapshot
            .catalog
            .iter()
            .find(|schema| schema.name == "beta")
            .expect("beta schema");
        assert!(alpha.tables.iter().any(|table| table.name == "items"));
        assert!(beta.tables.iter().any(|table| table.name == "items"));

        click_key(&mut rt, "object:alpha:empty_items");
        wait_browse_page(&mut rt, 0);
        let BrowseState::Loaded(_, _, page) = &rt.state.browse else {
            unreachable!()
        };
        assert_eq!(page.total_rows, 0);
        assert!(page.result.rows.is_empty());

        type_into(&mut rt, "query-editor", "SELECT count(*) AS \"123\" FROM alpha.items");
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected numeric column results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.columns[0].name, "123");
        assert_eq!(result.rows, vec![vec![SqlValue::Int(0)]]);

        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
        drop_temp_database(&db_name);
    }

    #[test]
    fn live_query_many_columns_renders_result_grid() {
        let mut rt = test_runtime(State::default());
        connect_live(&mut rt);
        let columns: Vec<String> = (0..35)
            .map(|index| format!("{} AS c{index}", index + 1))
            .collect();
        let sql = format!("SELECT {}", columns.join(", "));
        replace_into(&mut rt, "query-editor", &sql);
        click_key(&mut rt, "run-query");
        let QueryState::Results(result) = wait_query_settled(&mut rt) else {
            panic!("expected many-column results, got {:?}", active_query(&rt));
        };
        assert_eq!(result.columns.len(), 35);
        assert_eq!(result.columns[0].name, "c0");
        assert_eq!(result.columns[34].name, "c34");
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0].len(), 35);
        assert_eq!(result.rows[0][0], SqlValue::Int(1));
        assert_eq!(result.rows[0][34], SqlValue::Int(35));
        rt.frame(1.0 / 60.0);
        assert!(rt.find("results-table-1").is_some(), "results grid should mount");
        assert!(rt.find("col-34").is_some(), "last column should render");
        let view_text = rt.accessibility_json().to_string();
        assert!(view_text.contains("c34"), "{view_text}");
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    fn accessibility_audit_passes_in_light_theme() {
        for (name, apply) in SCENES {
            let mut state = State::default();
            apply(&mut state);
            let env = Env {
                system_dark: false,
                scale: 2.0,
            };
            let mut rt = Runtime::new(state, view::view, (1400.0, 900.0), env);
            rt.frame(0.0);
            let issues = rt.a11y_audit();
            assert!(
                issues.is_empty(),
                "scene {name} (light theme): {issues:?} a11y issues"
            );
        }
    }

    #[test]
    fn accessibility_audit_passes_in_every_scene() {
        assert!(SCENES.iter().any(|(name, _)| *name == "erd"));
        assert!(SCENES.iter().any(|(name, _)| *name == "grouped"));
        assert!(SCENES.iter().any(|(name, _)| *name == "import"));
        assert!(SCENES.iter().any(|(name, _)| *name == "row-actions"));
        assert!(SCENES.iter().any(|(name, _)| *name == "export-dialog"));
        assert!(SCENES.iter().any(|(name, _)| *name == "query-results"));
        assert!(SCENES.iter().any(|(name, _)| *name == "tabs"));
        assert!(SCENES.iter().any(|(name, _)| *name == "autocomplete"));
        assert!(SCENES.iter().any(|(name, _)| *name == "history"));
        assert!(SCENES.iter().any(|(name, _)| *name == "saved"));
        for (name, apply) in SCENES {
            let mut state = State::default();
            apply(&mut state);
            let env = Env {
                system_dark: true,
                scale: 2.0,
            };
            let mut rt = Runtime::new(state, view::view, (1400.0, 900.0), env);
            rt.frame(0.0);
            let issues = rt.a11y_audit();
            assert!(issues.is_empty(), "scene {name}: {issues:?} a11y issues");
        }
    }

    fn perf_stat_ms(values: &[f64]) -> (f64, f64, f64) {
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).expect("finite perf sample"));
        let n = sorted.len();
        let median = if n % 2 == 1 {
            sorted[n / 2]
        } else {
            (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
        };
        (median, sorted[0], sorted[n - 1])
    }

    fn perf_rss_mb() -> f64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<f64>().ok())
                {
                    return kb / 1024.0;
                }
            }
        }
        f64::NAN
    }

    fn perf_wait_until(
        rt: &mut Runtime<State>,
        what: &str,
        mut done: impl FnMut(&Runtime<State>) -> bool,
    ) -> Instant {
        let deadline = Instant::now() + Duration::from_secs(60);
        if done(rt) {
            return Instant::now();
        }
        loop {
            if let ConnectionState::Failed(message) = &rt.state.conn {
                panic!("connection failed while waiting for {what}: {message}");
            }
            if let CatalogState::Failed(message) = &rt.state.catalog {
                panic!("catalog failed while waiting for {what}: {message}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}, conn {:?}, catalog {:?}",
                rt.state.conn,
                rt.state.catalog
            );
            rt.frame(1.0 / 60.0);
            if done(rt) {
                return Instant::now();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn perf_query_done(rt: &Runtime<State>) -> bool {
        matches!(
            active_query(rt),
            QueryState::Results(_) | QueryState::Error(_)
        )
    }

    struct PerfQueryRun {
        total_ms: f64,
        click_ms: f64,
        state_ms: f64,
        render_frame_ms: f64,
        execution_ms: f64,
        rows: usize,
    }

    fn perf_time_query(rt: &mut Runtime<State>) -> PerfQueryRun {
        let started = Instant::now();
        click_key(rt, "run-query");
        let click_ms = started.elapsed().as_secs_f64() * 1e3;
        if !perf_query_done(rt) {
            perf_wait_until(rt, "query results", |rt| perf_query_done(rt));
        }
        let state_ms = started.elapsed().as_secs_f64() * 1e3;
        let (execution_ms, rows) = match active_query(rt) {
            QueryState::Results(result) => (result.execution_ms, result.rows.len()),
            QueryState::Error(message) => panic!("perf query failed: {message}"),
            other => panic!("expected settled query, got {other:?}"),
        };
        let frame_started = Instant::now();
        rt.frame(1.0 / 60.0);
        let render_frame_ms = frame_started.elapsed().as_secs_f64() * 1e3;
        let total_ms = started.elapsed().as_secs_f64() * 1e3;
        assert!(
            rows == 0 || rt.find("results-table-1").is_some(),
            "results grid should mount after the settle frame"
        );
        PerfQueryRun {
            total_ms,
            click_ms,
            state_ms,
            render_frame_ms,
            execution_ms,
            rows,
        }
    }

    fn perf_print_series(label: &str, unit: &str, values: &[f64]) {
        let (median, min, max) = perf_stat_ms(values);
        println!(
            "perf {label}: n={} median={median:.3}{unit} min={min:.3}{unit} max={max:.3}{unit}",
            values.len()
        );
    }

    fn perf_wait_connected_and_catalog(rt: &mut Runtime<State>) -> (f64, f64) {
        click_key(rt, "conn-1");
        let started = Instant::now();
        click_key(rt, "connect");
        let connected_at = perf_wait_until(rt, "Connected", |rt| {
            matches!(rt.state.conn, ConnectionState::Connected(_))
        });
        let connect_ms = connected_at.duration_since(started).as_secs_f64() * 1e3;
        let loaded_at = perf_wait_until(rt, "Catalog Loaded", |rt| {
            matches!(rt.state.catalog, CatalogState::Loaded(_))
        });
        let catalog_ms = loaded_at.duration_since(connected_at).as_secs_f64() * 1e3;
        (connect_ms, catalog_ms)
    }

    #[test]
    #[ignore = "perf measurement; run explicitly with -- --ignored --nocapture"]
    fn perf_catalog_latency() {
        const RUNS: usize = 5;
        let mut connect_click = Vec::new();
        let mut connected_to_loaded = Vec::new();
        for run in 0..RUNS {
            let mut rt = test_runtime(State::default());
            click_key(&mut rt, "conn-1");
            let started = Instant::now();
            click_key(&mut rt, "connect");
            let connected_at = perf_wait_until(&mut rt, "Connected", |rt| {
                matches!(rt.state.conn, ConnectionState::Connected(_))
            });
            let connect_ms = connected_at.duration_since(started).as_secs_f64() * 1e3;
            let loaded_at = perf_wait_until(&mut rt, "Catalog Loaded", |rt| {
                matches!(rt.state.catalog, CatalogState::Loaded(_))
            });
            let catalog_ms = loaded_at.duration_since(connected_at).as_secs_f64() * 1e3;
            println!(
                "perf_catalog_latency run {run}: click_to_connected_ms={connect_ms:.3} connected_to_loaded_ms={catalog_ms:.3}"
            );
            connect_click.push(connect_ms);
            connected_to_loaded.push(catalog_ms);
            if let Some(handle) = rt.state.db.take() {
                handle.shutdown();
            }
        }
        perf_print_series("catalog_latency click_to_connected", "ms", &connect_click);
        perf_print_series(
            "catalog_latency connected_to_loaded",
            "ms",
            &connected_to_loaded,
        );
    }

    #[test]
    #[ignore = "perf measurement; run explicitly with -- --ignored --nocapture"]
    fn perf_query_to_render() {
        const RUNS: usize = 5;
        let mut cold_connect = Vec::new();
        let mut cold_connected_to_render = Vec::new();
        let mut cold_click_to_render = Vec::new();
        let mut cold_execution = Vec::new();
        for run in 0..RUNS {
            let mut state = State::default();
            state
                .current_tab_mut()
                .expect("default state has a query tab")
                .edit = TextEdit::new("SELECT 1 AS one");
            let mut rt = test_runtime(state);
            click_key(&mut rt, "conn-1");
            let connect_started = Instant::now();
            click_key(&mut rt, "connect");
            let connected_at = perf_wait_until(&mut rt, "Connected", |rt| {
                matches!(rt.state.conn, ConnectionState::Connected(_))
            });
            let connect_ms = connected_at.duration_since(connect_started).as_secs_f64() * 1e3;
            click_key(&mut rt, "run-query");
            if !perf_query_done(&rt) {
                perf_wait_until(&mut rt, "cold query results", |rt| {
                    perf_query_done(rt)
                });
            }
            rt.frame(1.0 / 60.0);
            let rendered_at = Instant::now();
            let connected_to_render_ms =
                rendered_at.duration_since(connected_at).as_secs_f64() * 1e3;
            let click_to_render_ms =
                rendered_at.duration_since(connect_started).as_secs_f64() * 1e3;
            let execution_ms = match active_query(&rt) {
                QueryState::Results(result) => {
                    assert_eq!(result.rows.len(), 1, "cold SELECT 1 should return one row");
                    result.execution_ms
                }
                QueryState::Error(message) => panic!("cold query failed: {message}"),
                other => panic!("cold query did not settle: {other:?}"),
            };
            assert!(
                rt.find("results-table-1").is_some(),
                "cold results grid should mount"
            );
            println!(
                "perf_query_to_render cold run {run}: click_to_connected_ms={connect_ms:.3} connected_to_rendered_ms={connected_to_render_ms:.3} click_connect_to_rendered_ms={click_to_render_ms:.3} worker_execution_ms={execution_ms:.3}"
            );
            cold_connect.push(connect_ms);
            cold_connected_to_render.push(connected_to_render_ms);
            cold_click_to_render.push(click_to_render_ms);
            cold_execution.push(execution_ms);
            if let Some(handle) = rt.state.db.take() {
                handle.shutdown();
            }
        }
        perf_print_series(
            "query_to_render cold click_to_connected",
            "ms",
            &cold_connect,
        );
        perf_print_series(
            "query_to_render cold connected_to_rendered",
            "ms",
            &cold_connected_to_render,
        );
        perf_print_series(
            "query_to_render cold connect_click_to_rendered",
            "ms",
            &cold_click_to_render,
        );
        perf_print_series(
            "query_to_render cold worker_execution",
            "ms",
            &cold_execution,
        );

        let mut rt = test_runtime(State::default());
        let _ = perf_wait_connected_and_catalog(&mut rt);
        let queries = [
            (
                "trivial_select_1",
                "SELECT 1 AS one, 'alpha' AS t",
                1usize,
            ),
            (
                "moderate_10k_rows",
                "SELECT g AS id, 'row-' || g AS payload FROM generate_series(1, 10000) AS g",
                10_000usize,
            ),
        ];
        for (label, sql, expected_rows) in queries {
            replace_into(&mut rt, "query-editor", sql);
            let mut total = Vec::new();
            let mut click = Vec::new();
            let mut state = Vec::new();
            let mut render = Vec::new();
            let mut exec = Vec::new();
            for run in 0..RUNS {
                let result = perf_time_query(&mut rt);
                assert_eq!(
                    result.rows, expected_rows,
                    "{label} run {run} row count mismatch"
                );
                println!(
                    "perf_query_to_render {label} run {run}: total_ms={:.3} click_helper_ms={:.3} state_ms={:.3} render_frame_ms={:.3} worker_execution_ms={:.3}",
                    result.total_ms,
                    result.click_ms,
                    result.state_ms,
                    result.render_frame_ms,
                    result.execution_ms
                );
                total.push(result.total_ms);
                click.push(result.click_ms);
                state.push(result.state_ms);
                render.push(result.render_frame_ms);
                exec.push(result.execution_ms);
            }
            perf_print_series(&format!("query_to_render {label} click_to_rendered"), "ms", &total);
            perf_print_series(&format!("query_to_render {label} click_helper"), "ms", &click);
            perf_print_series(&format!("query_to_render {label} click_to_results_state"), "ms", &state);
            perf_print_series(&format!("query_to_render {label} result_render_frame"), "ms", &render);
            perf_print_series(&format!("query_to_render {label} worker_execution"), "ms", &exec);
        }
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }
    }

    #[test]
    #[ignore = "perf measurement; run explicitly with -- --ignored --nocapture"]
    fn perf_large_result() {
        const RUNS: usize = 5;
        const SQL: &str = "SELECT g AS id, md5(g::text) AS payload FROM generate_series(1, 100000) AS g";
        let mut rt = test_runtime(State::default());
        let _ = perf_wait_connected_and_catalog(&mut rt);
        replace_into(&mut rt, "query-editor", SQL);
        let mut total = Vec::new();
        let mut click = Vec::new();
        let mut state = Vec::new();
        let mut render = Vec::new();
        let mut exec = Vec::new();
        let mut rss_delta = Vec::new();
        let mut first_rss_delta = f64::NAN;
        for run in 0..RUNS {
            let rss_before = perf_rss_mb();
            let result = perf_time_query(&mut rt);
            let rss_after = perf_rss_mb();
            let delta = rss_after - rss_before;
            if run == 0 {
                first_rss_delta = delta;
            }
            assert_eq!(result.rows, 100_000);
            println!(
                "perf_large_result run {run}: total_ms={:.3} click_helper_ms={:.3} state_ms={:.3} render_frame_ms={:.3} worker_execution_ms={:.3} rss_before_mb={rss_before:.1} rss_after_mb={rss_after:.1} rss_delta_mb={delta:.1}",
                result.total_ms,
                result.click_ms,
                result.state_ms,
                result.render_frame_ms,
                result.execution_ms
            );
            total.push(result.total_ms);
            click.push(result.click_ms);
            state.push(result.state_ms);
            render.push(result.render_frame_ms);
            exec.push(result.execution_ms);
            rss_delta.push(delta);
        }
        println!(
            "perf_large_result first_run_rss_delta_mb={first_rss_delta:.1} last_rss_delta_mb={:.1}",
            rss_delta[rss_delta.len() - 1]
        );
        perf_print_series("large_result click_to_rendered", "ms", &total);
        perf_print_series("large_result click_helper", "ms", &click);
        perf_print_series("large_result click_to_results_state", "ms", &state);
        perf_print_series("large_result result_render_frame", "ms", &render);
        perf_print_series("large_result worker_execution", "ms", &exec);
        let non_exec: Vec<f64> = state
            .iter()
            .zip(exec.iter())
            .map(|(s, e)| s - e)
            .collect();
        perf_print_series(
            "large_result non_execute_state_overhead",
            "ms",
            &non_exec,
        );
        if let Some(handle) = rt.state.db.take() {
            handle.shutdown();
        }

        let mut client = connect_test_db();
        let fetch_started = Instant::now();
        let rows = client.query(SQL, &[]).expect("direct 100k query");
        let direct_fetch_ms = fetch_started.elapsed().as_secs_f64() * 1e3;
        assert_eq!(rows.len(), 100_000);
        let mapping_started = Instant::now();
        let mapped = crate::model::rows_from_pg(&rows);
        let mapping_ms = mapping_started.elapsed().as_secs_f64() * 1e3;
        assert_eq!(mapped.len(), 100_000);
        let (exec_median, _, _) = perf_stat_ms(&exec);
        println!(
            "perf_large_result mapping_probe: direct_fetch_ms={direct_fetch_ms:.3} rows_from_pg_ms={mapping_ms:.3} worker_exec_median_plus_mapping_ms={:.3}",
            exec_median + mapping_ms
        );
    }

}
