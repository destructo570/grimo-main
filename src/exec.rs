//! Persistent worker-thread database executor.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Sender};
use std::thread;

use postgres::{Client, NoTls};

use crate::model::{Auth, ConnEvent, ConnectionConfig, ConnectionInfo};

pub enum DbCommand {
    Shutdown,
}

pub struct DbHandle {
    commands: Sender<DbCommand>,
}

impl DbHandle {
    pub fn shutdown(&self) {
        let _ = self.commands.send(DbCommand::Shutdown);
    }
}

/// Connects on a dedicated thread, owns the client, and serves commands until shut down.
pub fn spawn_worker(
    config: ConnectionConfig,
    events: Sender<ConnEvent>,
    waker: Option<rune::Waker>,
) -> DbHandle {
    let (commands_tx, commands_rx) = mpsc::channel();
    let thread_events = events.clone();
    let thread_config = config.clone();
    let thread_waker = waker.clone();
    let spawned = thread::Builder::new()
        .name("grimo-db-worker".into())
        .spawn(move || match connect_worker_client(&thread_config) {
            Ok((client, info)) => {
                send_event(&thread_events, ConnEvent::Connected(info), &thread_waker);
                loop {
                    match commands_rx.recv() {
                        Ok(DbCommand::Shutdown) | Err(_) => break,
                    }
                }
                drop(client);
            }
            Err(event) => send_event(&thread_events, event, &thread_waker),
        });
    if let Err(err) = spawned {
        send_event(
            &events,
            ConnEvent::Failed(format!("could not start connection worker: {err}")),
            &waker,
        );
    }
    DbHandle {
        commands: commands_tx,
    }
}

fn send_event(events: &Sender<ConnEvent>, event: ConnEvent, waker: &Option<rune::Waker>) {
    let _ = events.send(event);
    if let Some(wake) = waker.clone() {
        let _ = catch_unwind(AssertUnwindSafe(|| wake()));
    }
}

fn connect_worker_client(
    config: &ConnectionConfig,
) -> Result<(Client, ConnectionInfo), ConnEvent> {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut client = Client::connect(&config.url(), NoTls)
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        let row = client
            .query_one("SELECT version()", &[])
            .map_err(|err| redact_credentials(&err.to_string(), config))?;
        let server_version: String = row.get(0);
        Ok::<(Client, String), String>((client, server_version))
    }));
    match outcome {
        Ok(Ok((client, server_version))) => Ok((
            client,
            ConnectionInfo {
                config: config.clone(),
                server_version,
            },
        )),
        Ok(Err(message)) => Err(ConnEvent::Failed(message)),
        Err(_) => Err(ConnEvent::Failed("connection worker panicked".into())),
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
