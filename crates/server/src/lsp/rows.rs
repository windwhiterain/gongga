//! A language server's row, its documents' versions, and its last diagnostics.
//!
//! See `docs/notes/server-lsp.md`.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

/// A language server's row: the program is a channel the harness itself holds.
#[derive(Debug, Clone)]
pub(crate) struct ServerRow {
    pub id: i64,
    pub channel: i64,
    /// `None` is this machine, and a peer's operator name is its one spelling.
    pub machine: Option<String>,
    /// The project's root, as the machine that holds it spells it.
    pub root: String,
    pub language: String,
    pub server: String,
    /// `None` until `initialize` answered; a kept server keeps it across a restart.
    pub capabilities: Option<Value>,
    /// The relay pair its channel was started under: another one is not adopted.
    pub relay_protocol: u32,
}

/// Adds the language server tables beside the channel table.
///
/// # Invariant
///
/// The channel's deletion takes these rows with it: a program gone is a server gone,
/// so no sweep has to guess which row belongs to a relay that stopped answering.
pub(crate) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS language_servers (
             id             INTEGER PRIMARY KEY,
             channel        INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
             machine        TEXT,
             root           TEXT NOT NULL,
             language       TEXT NOT NULL,
             server         TEXT NOT NULL,
             capabilities   TEXT,
             relay_protocol INTEGER NOT NULL,
             UNIQUE (machine, root, language)
         );
         CREATE INDEX IF NOT EXISTS language_servers_by_channel
             ON language_servers(channel);
         CREATE TABLE IF NOT EXISTS lsp_documents (
             server   INTEGER NOT NULL REFERENCES language_servers(id) ON DELETE CASCADE,
             uri      TEXT NOT NULL,
             version  INTEGER NOT NULL,
             digest   TEXT NOT NULL,
             PRIMARY KEY (server, uri)
         );
         CREATE TABLE IF NOT EXISTS lsp_diagnostics (
             server      INTEGER NOT NULL REFERENCES language_servers(id) ON DELETE CASCADE,
             uri         TEXT NOT NULL,
             version     INTEGER NOT NULL,
             diagnostics TEXT NOT NULL,
             PRIMARY KEY (server, uri)
         );",
    )
}

fn server_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ServerRow> {
    Ok(ServerRow {
        id: row.get(0)?,
        channel: row.get(1)?,
        machine: row.get(2)?,
        root: row.get(3)?,
        language: row.get(4)?,
        server: row.get(5)?,
        capabilities: row
            .get::<_, Option<String>>(6)?
            .map(|text| serde_json::from_str(&text))
            .transpose()
            .map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    6,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?,
        relay_protocol: row.get::<_, i64>(7)?.max(0) as u32,
    })
}

const COLUMNS: &str = "id, channel, machine, root, language, server, capabilities, relay_protocol";

impl crate::store::Store {
    /// One server of one project and language, when its program still has a row.
    pub(crate) fn language_server(
        &self,
        machine: Option<&str>,
        root: &str,
        language: &str,
    ) -> anyhow::Result<Option<ServerRow>> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let mut statement = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM language_servers
             WHERE machine IS ?1 AND root = ?2 AND language = ?3"
        ))?;
        Ok(statement
            .query(params![machine, root, language])?
            .next()?
            .map(server_row)
            .transpose()?)
    }

    /// Every server row: what a start adopts and a listing answers from.
    pub(crate) fn every_language_server(&self) -> anyhow::Result<Vec<ServerRow>> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let mut statement = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM language_servers ORDER BY id"
        ))?;
        Ok(statement
            .query_map([], server_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The server whose program is one channel row.
    pub(crate) fn language_server_of_channel(
        &self,
        channel: i64,
    ) -> anyhow::Result<Option<ServerRow>> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let mut statement = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM language_servers WHERE channel = ?1"
        ))?;
        Ok(statement
            .query(params![channel])?
            .next()?
            .map(server_row)
            .transpose()?)
    }

    /// States one server row. A second one for the project and language is refused.
    pub(crate) fn put_language_server(
        &self,
        channel: i64,
        machine: Option<&str>,
        root: &str,
        language: &str,
        server: &str,
    ) -> anyhow::Result<i64> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        connection.execute(
            "INSERT INTO language_servers
                 (channel, machine, root, language, server, capabilities, relay_protocol)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
            params![
                channel,
                machine,
                root,
                language,
                server,
                crate::relay::PROTOCOL
            ],
        )?;
        Ok(connection.last_insert_rowid())
    }

    /// The handshake's answer, which a successor reads without asking the server again.
    pub(crate) fn set_lsp_capabilities(&self, id: i64, capabilities: &Value) -> anyhow::Result<()> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        connection.execute(
            "UPDATE language_servers SET capabilities = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(capabilities)?],
        )?;
        Ok(())
    }

    /// What a server was last told one document holds: its version and digest.
    pub(crate) fn lsp_document(
        &self,
        server: i64,
        uri: &str,
    ) -> anyhow::Result<Option<(i64, String)>> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        Ok(connection
            .query_row(
                "SELECT version, digest FROM lsp_documents WHERE server = ?1 AND uri = ?2",
                params![server, uri],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Remembers a document only after its notification reached the channel's command file.
    pub(crate) fn set_lsp_document(
        &self,
        server: i64,
        uri: &str,
        version: i64,
        digest: &str,
    ) -> anyhow::Result<()> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        connection.execute(
            "INSERT INTO lsp_documents (server, uri, version, digest) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (server, uri) DO UPDATE SET version = ?3, digest = ?4",
            params![server, uri, version, digest],
        )?;
        Ok(())
    }

    /// The diagnostics a server last published for a document, with the version they describe.
    pub(crate) fn lsp_diagnostics(
        &self,
        server: i64,
        uri: &str,
    ) -> anyhow::Result<Option<(i64, Value)>> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        Ok(connection
            .query_row(
                "SELECT version, diagnostics FROM lsp_diagnostics WHERE server = ?1 AND uri = ?2",
                params![server, uri],
                |row| {
                    let version = row.get(0)?;
                    let text: String = row.get(1)?;
                    let diagnostics = serde_json::from_str(&text).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?;
                    Ok((version, diagnostics))
                },
            )
            .optional()?)
    }

    /// Replaces the last publish: one answer per document, the one an editor would show.
    pub(crate) fn set_lsp_diagnostics(
        &self,
        server: i64,
        uri: &str,
        version: Option<i64>,
        diagnostics: &Value,
    ) -> anyhow::Result<()> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        connection.execute(
            "INSERT INTO lsp_diagnostics (server, uri, version, diagnostics) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (server, uri) DO UPDATE SET version = ?3, diagnostics = ?4",
            params![server, uri, version, serde_json::to_string(diagnostics)?],
        )?;
        Ok(())
    }
}
