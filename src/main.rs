#![forbid(unsafe_code)]

mod exec;
mod model;
mod view;

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use rune::{AppSpec, Tx};

use model::{
    Action, Auth, ConnEvent, ConnId, ConnectionConfig, ConnectionInfo, ConnectionState, Effects,
    SslMode,
};

pub const SCENES: &[(&str, fn(&mut State))] = &[
    ("disconnected", scene_disconnected),
    ("connecting", scene_connecting),
    ("connected", scene_connected),
    ("failed", scene_failed),
    // Keeps the documented `--scene on` verification snapshot on the connected shell.
    ("on", scene_connected),
];

pub struct State {
    pub conns: Vec<ConnectionConfig>,
    pub selected: Option<ConnId>,
    pub conn: ConnectionState,
    pub events_rx: Receiver<ConnEvent>,
    pub events_tx: Sender<ConnEvent>,
    pub waker: Option<rune::Waker>,
}

impl Default for State {
    fn default() -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        let conns = vec![seed_config()];
        let selected = conns.first().map(|config| config.id);
        Self {
            conns,
            selected,
            conn: ConnectionState::Disconnected,
            events_rx,
            events_tx,
            waker: None,
        }
    }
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
    }
}

fn setup(s: &mut State, waker: rune::Waker) {
    s.waker = Some(waker);
}

pub fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    while let Ok(event) = s.events_rx.try_recv() {
        changed |= step_conn(s, event);
    }
    if matches!(s.conn, ConnectionState::Connecting) {
        tx.wake_after(Duration::from_millis(50));
    }
    changed
}

fn step_conn(s: &mut State, event: ConnEvent) -> bool {
    let before = s.conn.clone();
    let effects = s.conn.step(event);
    apply_effects(s, effects);
    s.conn != before
}

fn apply_effects(s: &mut State, effects: Effects) {
    let Effects { actions, log: _ } = effects;
    for action in actions {
        match action {
            Action::Connect(config) => {
                exec::spawn_connect(config, s.events_tx.clone(), s.waker.clone())
            }
            Action::Disconnect | Action::Execute(_) => {}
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

fn scene_failed(s: &mut State) {
    s.selected = Some(ConnId(1));
    s.conn = ConnectionState::Failed("connection refused: localhost:5434".into());
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: SCENES,
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Rune Boilerplate", (1100.0, 700.0), State::default, view::view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use postgres::{Client, NoTls};
    use rune::{Env, Runtime};
    use std::time::{Duration, Instant};

    const DEFAULT_TEST_DB: &str = "postgresql://grimo:grimo-test@localhost:5433/grimo_test";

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
            .query(
                "SELECT id, name FROM grimo_phase0_scratch ORDER BY id",
                &[],
            )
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
        let (x, y) = rt
            .find(key)
            .unwrap_or_else(|| panic!("missing keyed element {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn connect_reaches_real_postgres() {
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(State::default(), view::view, (1100.0, 700.0), env);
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

        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(state, view::view, (1100.0, 700.0), env);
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
        assert!(!message.contains("grimo-test"), "credentials leaked: {message}");
    }

    #[test]
    fn accessibility_audit_passes_in_every_scene() {
        for (name, apply) in SCENES {
            let mut state = State::default();
            apply(&mut state);
            let env = Env { system_dark: true, scale: 2.0 };
            let mut rt = Runtime::new(state, view::view, (1100.0, 700.0), env);
            rt.frame(0.0);
            let issues = rt.a11y_audit();
            assert!(issues.is_empty(), "scene {name}: {issues:?} a11y issues");
        }
    }
}
