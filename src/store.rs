use std::path::{Path, PathBuf};

use crate::model::ConnectionConfig;

pub fn default_path() -> PathBuf {
    if let Some(path) = std::env::var_os("GRIMO_CONNECTIONS_FILE") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".config/grimo/connections.json")
}

pub fn load_from(path: &Path) -> Option<Vec<ConnectionConfig>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            eprintln!("store: could not read {}: {err}", path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(conns) => Some(conns),
        Err(err) => {
            eprintln!("store: ignoring corrupt {}: {err}", path.display());
            None
        }
    }
}

pub fn save_to(path: &Path, conns: &[ConnectionConfig]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(conns).map_err(std::io::Error::other)?;
    std::fs::write(path, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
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
}
