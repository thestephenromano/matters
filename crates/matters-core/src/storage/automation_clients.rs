//! Automation clients as this device stores them (#200, #203).
//!
//! The automation interface (`matters-automation`) decides what the
//! permission bits mean and which clients are built in; this module only
//! keeps the rows. They are device-local: never journalled or synced, and
//! untouched by leaving a collection. They are written with
//! `Database::write_local`: refused on a handle another open took over
//! (#45), but never waiting for sync keys, so revoking a client works
//! whatever state sync is in. Being in the database file, they travel with
//! a copy of it.

use rusqlite::{params, OptionalExtension, Row};

use super::db::Database;
use crate::error::{MattersError, Result};

/// One client, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredClient {
    pub id: String,
    pub name: String,
    /// The interface's permission bits.
    pub permissions: u8,
    /// The SHA-256 of its token; `None` while it has no token.
    pub verifier: Option<[u8; 32]>,
    pub revoked: bool,
    pub created_at: i64,
}

const COLUMNS: &str = "id, name, permissions, verifier, revoked, created_at";

fn map_row(row: &Row<'_>) -> rusqlite::Result<StoredClient> {
    let verifier: Option<Vec<u8>> = row.get(3)?;
    Ok(StoredClient {
        id: row.get(0)?,
        name: row.get(1)?,
        permissions: row.get(2)?,
        // The table's CHECK keeps verifiers 32 bytes long.
        verifier: verifier.and_then(|v| v.try_into().ok()),
        revoked: row.get(4)?,
        created_at: row.get(5)?,
    })
}

fn not_found(id: &str) -> MattersError {
    MattersError::NotFound {
        entity: "automation client",
        id: id.to_string(),
    }
}

impl Database {
    /// Every client, oldest first.
    pub fn automation_clients(&self) -> Result<Vec<StoredClient>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM automation_clients ORDER BY created_at, id"
            ))?;
            let rows = stmt.query_map([], map_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The client whose token has `verifier`, revoked or not.
    pub fn automation_client_by_verifier(
        &self,
        verifier: &[u8; 32],
    ) -> Result<Option<StoredClient>> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {COLUMNS} FROM automation_clients WHERE verifier = ?1"),
                    params![verifier.as_slice()],
                    map_row,
                )
                .optional()?)
        })
    }

    /// Store a new client. Its ID must be unused, and so must its
    /// verifier.
    pub fn add_automation_client(&self, client: &StoredClient) -> Result<()> {
        self.write_local(|tx| {
            tx.execute(
                &format!(
                    "INSERT INTO automation_clients ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
                ),
                params![
                    client.id,
                    client.name,
                    client.permissions,
                    client.verifier.as_ref().map(|v| v.as_slice()),
                    client.revoked,
                    client.created_at
                ],
            )?;
            Ok(())
        })
    }

    /// Change client `id`'s permissions.
    pub fn set_automation_client_permissions(&self, id: &str, permissions: u8) -> Result<()> {
        self.update_client(id, "permissions = ?2", params![id, permissions])
    }

    /// Give client `id` a new token's verifier, and allow it again if it
    /// was revoked: its old token is refused from then on.
    pub fn set_automation_client_token(&self, id: &str, verifier: &[u8; 32]) -> Result<()> {
        self.update_client(
            id,
            "verifier = ?2, revoked = 0",
            params![id, verifier.as_slice()],
        )
    }

    /// Revoke client `id`: its token is refused, as revoked, until it is
    /// given a new one.
    pub fn revoke_automation_client(&self, id: &str) -> Result<()> {
        self.update_client(id, "revoked = 1", params![id])
    }

    /// Forget client `id`, if it can't call: it has no token, or its token
    /// is revoked. The condition is part of the delete, so it holds however
    /// many callers there are; a client that can still call is refused.
    pub fn remove_automation_client(&self, id: &str) -> Result<()> {
        self.write_local(|tx| {
            let removed = tx.execute(
                "DELETE FROM automation_clients
                 WHERE id = ?1 AND (verifier IS NULL OR revoked = 1)",
                params![id],
            )?;
            if removed > 0 {
                return Ok(());
            }
            let exists = tx
                .query_row(
                    "SELECT 1 FROM automation_clients WHERE id = ?1",
                    params![id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            match exists {
                true => Err(MattersError::Validation(
                    "revoke a client before removing it".into(),
                )),
                false => Err(not_found(id)),
            }
        })
    }

    fn update_client(&self, id: &str, set: &str, args: impl rusqlite::Params) -> Result<()> {
        self.write_local(|tx| {
            let changed = tx.execute(
                &format!("UPDATE automation_clients SET {set} WHERE id = ?1"),
                args,
            )?;
            match changed {
                0 => Err(not_found(id)),
                _ => Ok(()),
            }
        })
    }
}
