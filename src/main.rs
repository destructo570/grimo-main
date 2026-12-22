#![forbid(unsafe_code)]

mod model;
mod view;

use rune::AppSpec;

/// Demo options for the kit `Select`.
pub const MODELS: &[&str] = &["glm-5.3", "glm-5.3-air", "glm-5.4"];

#[derive(Default)]
pub struct State {
    /// The kit `Switch`.
    pub on: bool,
    /// Kit `Button` press count.
    pub presses: u32,
    /// Kit `Select` choice.
    pub model: String,
    /// Which keyed overlay is open; `Select` menus mount above the body.
    pub open: Option<&'static str>,
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[
            ("on", |s| s.on = true),
            ("menu", |s| s.open = Some("model")),
            ("picked", |s| {
                s.on = true;
                s.presses = 7;
                s.model = MODELS[2].into();
            }),
        ],
        ..AppSpec::new("Rune Boilerplate", (420.0, 320.0), State::default, view::view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use postgres::{Client, NoTls};
    use rune::{Env, Runtime};
    use std::time::Instant;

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

    #[test]
    fn tapping_the_kit_switch_flips_state() {
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(State::default(), view::view, (420.0, 320.0), env);
        rt.frame(0.0);

        let (x, y) = rt.find("lights").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.on, "tapping the switch should flip it on");
    }

    #[test]
    fn accessibility_audit_passes_in_every_scene() {
        let scenes: &[(&str, fn(&mut State))] = &[
            ("on", |s| s.on = true),
            ("menu", |s| s.open = Some("model")),
            ("picked", |s| {
                s.on = true;
                s.presses = 7;
                s.model = MODELS[2].into();
            }),
        ];
        for (name, apply) in scenes {
            let mut state = State::default();
            apply(&mut state);
            let env = Env { system_dark: true, scale: 2.0 };
            let mut rt = Runtime::new(state, view::view, (420.0, 320.0), env);
            rt.frame(0.0);
            let issues = rt.a11y_audit();
            assert!(issues.is_empty(), "scene {name}: {issues:?} a11y issues");
        }
    }
}
