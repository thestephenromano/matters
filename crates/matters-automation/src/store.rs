//! The clients this device allows, kept in the app's database (#200,
//! decided there: a device-local table, never synced). Every call looks
//! its client up afresh, so a permission removed, or a token reset or
//! revoked, is refused on the client's next call.
//!
//! Two clients are built in and always listed:
//! - **Links** ([`LINKS_CLIENT`]), for `matters://` links (#69). It starts
//!   with Create, so a link can add a task straight after install. It has
//!   no token: the app acts as it itself, for the links it is given. It is
//!   never given Trash or Areas.
//! - **Command line** ([`COMMAND_LINE_CLIENT`]), for `matters` (#69). It
//!   starts not allowed; allowing it gives it a token.
//!
//! Any other client is one the user allowed, starting with Read only.

use matters_core::storage::automation_clients::StoredClient;
use matters_core::{Database, MattersError, Result};

use crate::clients::{Client, Clients, Permission, Permissions, Token, Verifier, LINKS_CLIENT};

/// The ID of the command line's client (#69).
pub const COMMAND_LINE_CLIENT: &str = "command-line";

/// A client as the preferences page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    pub id: String,
    pub name: String,
    pub permissions: Permissions,
    /// It may call the interface now: Links always (with whatever it may
    /// do), any other client while it has a token that is not revoked.
    pub allowed: bool,
    /// Links or the command line: listed always, never removed.
    pub built_in: bool,
}

/// The longest name a client may have: it is shown in preferences and in
/// the interface's refusals.
pub const MAX_CLIENT_NAME: usize = 100;

/// What a client may never be given, whatever the user chooses.
fn never(id: &str) -> &'static [Permission] {
    match id {
        LINKS_CLIENT => &[Permission::Trash, Permission::Areas],
        _ => &[],
    }
}

fn refused(message: impl Into<String>) -> MattersError {
    MattersError::Validation(message.into())
}

/// The clients in the app's database.
pub struct DbClients {
    db: Database,
}

impl DbClients {
    /// The clients in `db`, adding the built-in ones a new install starts
    /// with: Links, which may add, and the command line, not allowed.
    pub fn open(db: Database) -> Result<Self> {
        let have: Vec<String> = db.automation_clients()?.into_iter().map(|c| c.id).collect();
        let now = matters_core::clock::now_millis();
        let built_in = [
            (
                LINKS_CLIENT,
                "Links",
                Permissions::of(&[Permission::Create]),
            ),
            (
                COMMAND_LINE_CLIENT,
                "Command line",
                Permissions::of(&[Permission::Read]),
            ),
        ];
        for (id, name, permissions) in built_in {
            if !have.iter().any(|h| h == id) {
                db.add_automation_client(&StoredClient {
                    id: id.into(),
                    name: name.into(),
                    permissions: permissions.bits(),
                    verifier: None,
                    revoked: false,
                    created_at: now,
                })?;
            }
        }
        Ok(DbClients { db })
    }

    /// Every client, the built-in ones first.
    pub fn list(&self) -> Result<Vec<ClientInfo>> {
        let mut all: Vec<ClientInfo> = self
            .db
            .automation_clients()?
            .into_iter()
            .map(|c| ClientInfo {
                allowed: c.id == LINKS_CLIENT || (c.verifier.is_some() && !c.revoked),
                built_in: c.id == LINKS_CLIENT || c.id == COMMAND_LINE_CLIENT,
                permissions: Permissions::from_bits(c.permissions),
                id: c.id,
                name: c.name,
            })
            .collect();
        all.sort_by_key(|c| match c.id.as_str() {
            LINKS_CLIENT => 0,
            COMMAND_LINE_CLIENT => 1,
            _ => 2,
        });
        Ok(all)
    }

    /// Allow a new client called `name`, with Read only. Returns its ID and
    /// its token, which the app shows once: only its verifier is kept.
    pub fn allow(&self, name: &str) -> Result<(String, Token)> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err(refused("a client needs a name"));
        }
        if name.chars().count() > MAX_CLIENT_NAME {
            return Err(refused(format!(
                "a client's name is at most {MAX_CLIENT_NAME} characters"
            )));
        }
        let (token, Verifier(verifier)) = Token::generate()?;
        let id = uuid::Uuid::new_v4().to_string();
        self.db.add_automation_client(&StoredClient {
            id: id.clone(),
            name,
            permissions: Permissions::of(&[Permission::Read]).bits(),
            verifier: Some(verifier),
            revoked: false,
            created_at: matters_core::clock::now_millis(),
        })?;
        Ok((id, token))
    }

    /// Set client `id`'s permissions. Links is never given Trash or Areas.
    pub fn set_permissions(&self, id: &str, permissions: Permissions) -> Result<()> {
        if let Some(p) = never(id).iter().find(|p| permissions.allows(**p)) {
            return Err(refused(format!("Links is never given {}", p.name())));
        }
        self.db
            .set_automation_client_permissions(id, permissions.bits())
    }

    /// A new token for client `id`, which also allows it again if it was
    /// revoked: its old token is refused from then on. Links has none.
    pub fn reset(&self, id: &str) -> Result<Token> {
        if id == LINKS_CLIENT {
            return Err(refused("Links has no token: the app acts as it for links"));
        }
        let (token, Verifier(verifier)) = Token::generate()?;
        self.db.set_automation_client_token(id, &verifier)?;
        Ok(token)
    }

    /// Allow the command line, or give it a new token: the token goes to
    /// its token file at `file` ([`crate::cli_token`]), for `matters` to
    /// read. If the file can't be written, the command line is left
    /// revoked, so no token is live that nothing holds.
    pub fn allow_command_line(&self, file: &std::path::Path) -> Result<()> {
        let token = self.reset(COMMAND_LINE_CLIENT)?;
        if let Err(err) = crate::cli_token::write(file, &token) {
            self.revoke(COMMAND_LINE_CLIENT)?;
            return Err(err.into());
        }
        Ok(())
    }

    /// Revoke the command line and remove its token file at `file`. The
    /// token is refused first, so it is never live once this returns, even
    /// if the file can't be removed.
    pub fn revoke_command_line(&self, file: &std::path::Path) -> Result<()> {
        self.revoke(COMMAND_LINE_CLIENT)?;
        Ok(crate::cli_token::remove(file)?)
    }

    /// Forget client `id`, once it is revoked: a client that may still
    /// call is revoked first, so removing never leaves a token working
    /// unseen. The built-in clients are always listed.
    pub fn remove(&self, id: &str) -> Result<()> {
        if id == LINKS_CLIENT || id == COMMAND_LINE_CLIENT {
            return Err(refused("the built-in clients are always listed"));
        }
        let listed = self.list()?.into_iter().find(|c| c.id == id);
        if listed.is_some_and(|c| c.allowed) {
            return Err(refused("revoke a client before removing it"));
        }
        self.db.remove_automation_client(id)
    }

    /// Revoke client `id`: its token is refused until it is reset. Links
    /// is turned off by taking its permissions away instead.
    pub fn revoke(&self, id: &str) -> Result<()> {
        if id == LINKS_CLIENT {
            return Err(refused(
                "Links has no token to revoke; turn its permissions off",
            ));
        }
        self.db.revoke_automation_client(id)
    }
}

impl Clients for DbClients {
    /// The client with this token. A database that can't be read refuses
    /// the call, as an unknown token.
    fn by_verifier(&self, verifier: &Verifier) -> Option<Client> {
        let stored = self.db.automation_client_by_verifier(&verifier.0).ok()??;
        Some(Client {
            permissions: Permissions::from_bits(stored.permissions),
            revoked: stored.revoked,
            id: stored.id,
            name: stored.name,
        })
    }
}
