use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::model::ConnectionConfig;

pub const HISTORY_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub sql: String,
    pub connection: String,
    pub executed_at: String,
    pub duration_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedQuery {
    pub id: u64,
    pub name: String,
    pub sql: String,
    pub connection: Option<String>,
}

fn env_path(var: &str, file: &str) -> PathBuf {
    if let Some(path) = std::env::var_os(var) {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".config/grimo").join(file)
}

pub fn default_path() -> PathBuf {
    env_path("GRIMO_CONNECTIONS_FILE", "connections.json")
}

pub fn history_path() -> PathBuf {
    env_path("GRIMO_HISTORY_FILE", "history.json")
}

pub fn saved_queries_path() -> PathBuf {
    env_path("GRIMO_SAVED_QUERIES_FILE", "saved_queries.json")
}

fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            eprintln!("store: could not read {}: {err}", path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(err) => {
            eprintln!("store: ignoring corrupt {}: {err}", path.display());
            None
        }
    }
}

fn save_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    std::fs::write(path, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn load_from(path: &Path) -> Option<Vec<ConnectionConfig>> {
    load_json(path)
}

pub fn save_to(path: &Path, conns: &[ConnectionConfig]) -> std::io::Result<()> {
    save_json(path, &conns)
}

pub fn load_history() -> Vec<HistoryEntry> {
    load_history_from(&history_path()).unwrap_or_default()
}

pub fn save_history(entries: &[HistoryEntry]) -> std::io::Result<()> {
    save_history_to(&history_path(), entries)
}

pub fn load_history_from(path: &Path) -> Option<Vec<HistoryEntry>> {
    load_json(path)
}

pub fn save_history_to(path: &Path, entries: &[HistoryEntry]) -> std::io::Result<()> {
    let capped = &entries[..entries.len().min(HISTORY_LIMIT)];
    save_json(path, &capped)
}

pub fn load_saved_queries() -> Vec<SavedQuery> {
    load_saved_queries_from(&saved_queries_path()).unwrap_or_default()
}

pub fn save_saved_queries(queries: &[SavedQuery]) -> std::io::Result<()> {
    save_saved_queries_to(&saved_queries_path(), queries)
}

pub fn load_saved_queries_from(path: &Path) -> Option<Vec<SavedQuery>> {
    load_json(path)
}

pub fn save_saved_queries_to(path: &Path, queries: &[SavedQuery]) -> std::io::Result<()> {
    save_json(path, &queries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Auth, ConnId, SslMode, Tunnel};
    use std::fs;

    fn temp_path(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "grimo-store-test-{}-{name}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        path
    }

    fn sample_conns() -> Vec<ConnectionConfig> {
        vec![
            ConnectionConfig {
                id: ConnId(4),
                name: "Unicode".into(),
                host: "db.internal".into(),
                port: 5432,
                user: "grimo".into(),
                auth: Auth::Password("p@ss word ünïcode".into()),
                database: "app".into(),
                ssl: SslMode::Prefer,
                tunnel: None,
                group: None,
            },
            ConnectionConfig {
                id: ConnId(9),
                name: "Tunnelled".into(),
                host: "db.remote".into(),
                port: 6432,
                user: "reader".into(),
                auth: Auth::Password("".into()),
                database: "analytics".into(),
                ssl: SslMode::Require,
                tunnel: Some(Tunnel::Ssh {
                    host: "bastion.example.com".into(),
                    port: 22,
                    user: "jump".into(),
                    key_path: "~/.ssh/id_ed25519".into(),
                }),
                group: Some("Staging".into()),
            },
        ]
    }

    #[test]
    fn store_round_trips_connections() {
        let path = temp_path("round-trip");
        let conns = sample_conns();
        save_to(&path, &conns).expect("save connections");
        let loaded = load_from(&path).expect("load connections");
        assert_eq!(loaded, conns);
        let _ = fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("permissions");
        save_to(&path, &sample_conns()).expect("save connections");
        let mode = fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn corrupt_file_returns_none_without_panicking() {
        let path = temp_path("corrupt");
        fs::write(&path, b"{ not valid json").expect("write corrupt file");
        assert_eq!(load_from(&path), None);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_returns_none() {
        let path = temp_path("missing");
        assert_eq!(load_from(&path), None);
    }

    #[test]
    fn old_store_file_without_group_loads() {
        let path = temp_path("old-without-group");
        let json = r#"[
            {
                "id": 1,
                "name": "Legacy",
                "host": "localhost",
                "port": 5432,
                "user": "grimo",
                "auth": { "Password": "secret" },
                "database": "app",
                "ssl": "Prefer",
                "tunnel": null
            }
        ]"#;
        fs::write(&path, json).expect("write old store file");
        let loaded = load_from(&path).expect("old store file without group should load");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, ConnId(1));
        assert_eq!(loaded[0].name, "Legacy");
        assert_eq!(loaded[0].group, None);
        let _ = fs::remove_file(&path);
    }

    fn sample_history() -> Vec<HistoryEntry> {
        vec![
            HistoryEntry {
                sql: "SELECT 2".into(),
                connection: "Local".into(),
                executed_at: "2026-12-23T10:00:01Z".into(),
                duration_us: 4_500,
            },
            HistoryEntry {
                sql: "SELECT 1".into(),
                connection: "Local".into(),
                executed_at: "2026-12-23T10:00:00Z".into(),
                duration_us: 1_250,
            },
        ]
    }

    fn sample_saved() -> Vec<SavedQuery> {
        vec![SavedQuery {
            id: 3,
            name: "Count users".into(),
            sql: "SELECT count(*) FROM users".into(),
            connection: Some("Local".into()),
        }]
    }

    #[test]
    fn history_round_trips_and_caps_at_limit() {
        let path = temp_path("history");
        let entries = sample_history();
        save_history_to(&path, &entries).expect("save history");
        assert_eq!(load_history_from(&path), Some(entries));

        let many: Vec<HistoryEntry> = (0..HISTORY_LIMIT + 25)
            .map(|idx| HistoryEntry {
                sql: format!("SELECT {idx}"),
                connection: "Local".into(),
                executed_at: format!("2026-12-23T10:00:{:02}Z", idx % 60),
                duration_us: idx as u64 * 1_000,
            })
            .collect();
        save_history_to(&path, &many).expect("save capped history");
        let loaded = load_history_from(&path).expect("load capped history");
        assert_eq!(loaded.len(), HISTORY_LIMIT);
        assert_eq!(loaded[0], many[0]);
        assert_eq!(loaded[HISTORY_LIMIT - 1], many[HISTORY_LIMIT - 1]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn saved_queries_round_trip() {
        let path = temp_path("saved");
        let queries = sample_saved();
        save_saved_queries_to(&path, &queries).expect("save saved queries");
        assert_eq!(load_saved_queries_from(&path), Some(queries));
        let _ = fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn history_and_saved_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let history = temp_path("history-permissions");
        let saved = temp_path("saved-permissions");
        save_history_to(&history, &sample_history()).expect("save history");
        save_saved_queries_to(&saved, &sample_saved()).expect("save saved queries");
        for path in [history, saved] {
            let mode = fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            let _ = fs::remove_file(&path);
        }
    }
}
