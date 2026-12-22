//! Worker-thread executor for connection actions.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::Sender;
use std::thread;

use postgres::{Client, NoTls};

use crate::model::{Auth, ConnEvent, ConnectionConfig, ConnectionInfo};

/// Runs the blocking connect/version query on its own thread and sends the outcome back.
pub fn spawn_connect(config: ConnectionConfig, events: Sender<ConnEvent>, waker: Option<rune::Waker>) {
    let thread_events = events.clone();
    let thread_config = config.clone();
    let spawned = thread::Builder::new()
        .name("grimo-connect".into())
        .spawn(move || {
            let event = connect_and_query(&thread_config);
            let _ = thread_events.send(event);
            if let Some(wake) = waker {
                let _ = catch_unwind(AssertUnwindSafe(|| wake()));
            }
        });
    if let Err(err) = spawned {
        let _ = events.send(ConnEvent::Failed(format!(
            "could not start connection worker: {err}"
        )));
    }
}

fn connect_and_query(config: &ConnectionConfig) -> ConnEvent {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut client = Client::connect(&config.url(), NoTls)
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        let row = client
            .query_one("SELECT version()", &[])
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        Ok::<String, String>(row.get(0))
    }));
    match outcome {
        Ok(Ok(server_version)) => ConnEvent::Connected(ConnectionInfo {
            config: config.clone(),
            server_version,
        }),
        Ok(Err(message)) => ConnEvent::Failed(message),
        Err(_) => ConnEvent::Failed("connection worker panicked".into()),
    }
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
        }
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
