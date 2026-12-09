use thiserror::Error;

#[derive(Error, Debug)]
pub enum MattersError {
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Entity not found: {entity} with id '{id}'")]
    NotFound { entity: &'static str, id: String },

    #[error("Invalid data: {0}")]
    Validation(String),

    #[error("No per-user data directory could be determined (is HOME set?)")]
    NoDataDir,

    #[error("No per-user configuration directory could be determined (is HOME set?)")]
    NoConfigDir,

    /// The sync engine refused or failed an operation.
    #[error("Sync engine error: {0}")]
    Engine(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// The database was written by a newer Matters (#41): it is left
    /// untouched; use that version, or restore an older backup.
    #[error("This database needs a newer Matters (schema {found}; this version knows up to {supported})")]
    NewerSchema { found: i64, supported: i64 },

    /// The database was made by a pre-release Matters with another
    /// baseline schema, or before there was one (#45). Pre-release
    /// databases are not converted: it is refused, with nothing in it
    /// changed, and a new one is started in its place.
    #[error("This database was made by a different pre-release version of Matters and can't be opened. Nothing in it was changed. Move it aside to start a new one")]
    PreReleaseSchema,

    /// Leaving sync would leave this many edits on this device only: the
    /// relay has not acknowledged them. Nothing changed (#42).
    #[error("{0} edits have not reached the relay yet")]
    UnsentWork(usize),

    /// A transition keeps this device a member, but its envelope of the
    /// new epoch's key was not supplied: nothing changed (#39).
    #[error("The new epoch's key envelope is missing")]
    EnvelopeMissing,

    /// Another open of this database (another window, front end or the
    /// command line) has since become this device's writer: this handle
    /// can no longer seal, and nothing was written. Reload (#45).
    #[error("This database was opened again elsewhere; reload it to keep editing")]
    Superseded,

    /// Another copy of this database (a restored backup, or a copy of the
    /// file) has written as this device and closed this copy's writer
    /// (#45). Its edits past that point fork the device's history on every
    /// other device, so this copy seals nothing more, and nothing was
    /// written. The collection's admin removes the device to choose which
    /// history counts; it can then join again.
    #[error("Another copy of this database has synced as this device, so this device's history forked. Nothing was written. Ask the collection's admin to remove this device, then join again")]
    Forked,

    /// This device has sealed its allocation of records under the
    /// collection's current content key (#301): nothing was written. The
    /// collection's admin rotates the key, after which sealing resumes.
    #[error("This device has sealed its share of records under the collection's current key ({allocation}). Nothing was written. Open Matters on the collection's admin device so it rotates the key")]
    SealsExhausted { allocation: u64 },

    /// A batch of changes would record more than one sync record holds:
    /// nothing changed. It is never split; send smaller batches (#203).
    #[error("These changes are too large to record at once ({bytes} bytes; the limit is {limit})")]
    BatchTooLarge { bytes: usize, limit: usize },

    /// A sync control record, envelope or key was refused (#37). Carries
    /// no key material.
    #[error("Sync authority error: {0}")]
    Authority(#[from] matters_sync::authority::Error),
}

pub type Result<T> = std::result::Result<T, MattersError>;
