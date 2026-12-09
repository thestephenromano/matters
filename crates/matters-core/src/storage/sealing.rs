//! Sealing recorded writes into authenticated records (#36, ADR 0002).
//!
//! With sync on and a sealing identity set, every journalled local update is
//! sealed, signed and stored as a content record inside the write's own
//! transaction, before its single commit. Each record draws a fresh random
//! record ID, so the key it derives is used for exactly one sealing. A crash
//! before the commit leaves no record and no ciphertext outside the process;
//! the retried write draws a new ID. Nothing is ever left to seal later, so
//! no edit can be stranded under a retired writer.
//!
//! Each open that seals is a new writer incarnation with its own record
//! chain: a record's `previous` is the SHA-384 of the incarnation's previous
//! record. Keys live only in memory; the database stores none.
//!
//! An open's writer is claimed in the authority log by the transaction of
//! its first seal, not when it opens (#45, `super::membership::claim`): an
//! open that never seals leaves no signed trace. Every sealing function
//! takes the `Claim` that transaction made or found, so nothing seals
//! before its writer's claim is stored.

use rusqlite::{params, OptionalExtension, Transaction};

use super::db::Database;
use super::membership::{Claim, Joined, HOME_DOCUMENT};
use crate::error::{MattersError, Result};
use matters_sync::{wire, ContentKey, SigningKey};

/// What this device seals as: the route, epoch and membership it writes
/// under, the epoch's content key and its own signing key. Supplied by the
/// caller on each open (enrollment, #37); never stored.
pub struct SealingIdentity {
    pub application: [u8; 16],
    pub tenant: [u8; 16],
    pub collection: [u8; 16],
    pub document: [u8; 16],
    pub epoch: u64,
    pub manifest: [u8; 48],
    pub author: [u8; 48],
    pub content_key: ContentKey,
    pub signing_key: SigningKey,
}

impl SealingIdentity {
    /// The route a receiver expects these records under.
    pub fn context(&self) -> wire::Context<'_> {
        wire::Context {
            application: &self.application,
            tenant: &self.tenant,
            collection: &self.collection,
            document: &self.document,
        }
    }
}

/// How many records one device may seal under one epoch's content key: the
/// collection's budget of 2^32 records per epoch shared by its at most
/// [`matters_sync::authority::MAX_ROSTER`] devices (#301). Each record's
/// key is derived from the epoch key and a fresh 256-bit record ID and
/// encrypts once, so the bound this keeps (`docs/SYNC_RECORD_CONTRACT.md`,
/// "Usage budget") degrades smoothly past it; the allocation is what makes
/// it hold.
pub const SEALS_PER_EPOCH: u64 = (1 << 32) / matters_sync::authority::MAX_ROSTER as u64;

/// An admin device rotates the epoch once it has sealed this many records
/// under it, half its allocation, so no device reaches the allocation in
/// ordinary use.
pub const ROTATE_AFTER_SEALS: u64 = SEALS_PER_EPOCH / 2;

/// A sealing writer's allocation and rotation point: [`SEALS_PER_EPOCH`]
/// and [`ROTATE_AFTER_SEALS`], lowered only in tests.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SealLimits {
    pub(crate) allocation: u64,
    pub(crate) rotate_after: u64,
}

impl Default for SealLimits {
    fn default() -> Self {
        Self {
            allocation: SEALS_PER_EPOCH,
            rotate_after: ROTATE_AFTER_SEALS,
        }
    }
}

/// This open's sealing writer and collection membership.
#[derive(Default)]
pub(crate) struct SyncKeys {
    pub(crate) sealing: Option<Sealing>,
    pub(crate) membership: Option<super::membership::Joined>,
    /// This device has joined a collection and is active in it: every
    /// recorded write must seal, so writes wait for its keys.
    pub(crate) required: bool,
}

/// The identity and this open's writer incarnation.
pub(crate) struct Sealing {
    identity: SealingIdentity,
    incarnation: [u8; 32],
    /// This incarnation's signed claim is stored: a commit sealed under it.
    pub(super) claimed: bool,
    pub(super) limits: SealLimits,
}

/// A sealed record waiting for, or past, delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedRecord {
    /// The journal row it seals.
    pub seq: i64,
    pub record_id: [u8; 32],
    pub bytes: Vec<u8>,
}

/// `N` bytes of fresh OS entropy, all of them uniformly random: record IDs,
/// content keys, device seeds, the recovery secret, the invitation secret
/// and signing randomness all draw from here. Panics if the operating
/// system has no entropy source, as `uuid::Uuid::new_v4` did before it.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).expect("the operating system's entropy source failed");
    out
}

/// 32 bytes of fresh OS entropy (256 bits).
pub(crate) fn random32() -> [u8; 32] {
    random()
}

/// Refuse a write from a handle whose writer another open of the same
/// database has since replaced (#45). That open's first seal claims a
/// handoff closing this writer's chain at its head, so a record sealed here
/// now could be accepted by the relay but never applied anywhere: refuse
/// it instead, so the caller can reload. The newest writer row is the
/// active incarnation, claimed or not: an unclaimed one fences as well.
pub(crate) fn fence(tx: &Transaction<'_>, sealing: &Sealing) -> Result<()> {
    let newest: Option<Vec<u8>> = tx
        .query_row(
            "SELECT incarnation FROM sync_writers ORDER BY opened_at DESC, rowid DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if newest.as_deref() != Some(sealing.incarnation.as_slice()) {
        return Err(MattersError::Superseded);
    }
    Ok(())
}

/// Refuse a write from this open's claimed writer once another copy of
/// this database has closed it (#45): a restored backup or a copy of the
/// file that read this copy's claim hands it off at the head it holds. A
/// record sealed here would contradict that handoff and only freeze this
/// device's lineage everywhere, so it is refused before anything is
/// written ([`MattersError::Forked`]).
pub(crate) fn still_open(sealing: &Sealing, joined: Option<&Joined>) -> Result<()> {
    let closed = joined.is_some_and(|joined| {
        sealing.claimed
            && joined
                .authority
                .writer_history(HOME_DOCUMENT, sealing.incarnation)
                .is_ok_and(|h| h.closed.is_some())
    });
    if closed {
        return Err(MattersError::Forked);
    }
    Ok(())
}

#[cfg(feature = "test-support")]
thread_local! {
    static NEXT_RECORD_ID: std::cell::Cell<Option<[u8; 32]>> = const { std::cell::Cell::new(None) };
}

/// Give the next record sealed on this thread `id` instead of fresh
/// entropy, to test what a collision does (#301). Test builds only: the
/// feature is enabled only by dev-dependencies, never in a shipped binary.
#[cfg(feature = "test-support")]
pub fn force_next_record_id(id: [u8; 32]) {
    NEXT_RECORD_ID.with(|next| next.set(Some(id)));
}

/// A new record's ID: 32 bytes of fresh OS entropy.
fn record_id() -> [u8; 32] {
    #[cfg(feature = "test-support")]
    if let Some(id) = NEXT_RECORD_ID.with(|next| next.take()) {
        return id;
    }
    random32()
}

/// How many records this device has sealed under the epoch `sealing` seals
/// under.
pub(crate) fn sealed_under(conn: &rusqlite::Connection, sealing: &Sealing) -> Result<u64> {
    let sealed: Option<i64> = conn
        .query_row(
            "SELECT sealed FROM sync_seal_counts WHERE collection = ?1 AND epoch = ?2",
            params![
                sealing.identity.collection.as_slice(),
                sealing.identity.epoch as i64
            ],
            |r| r.get(0),
        )
        .optional()?;
    Ok(sealed.unwrap_or(0) as u64)
}

/// Count one more record sealed under `sealing`'s epoch, in the seal's own
/// transaction, or refuse it once the device's allocation is used (#301).
/// A refused seal fails its write whole, as a seal without keys does.
fn count_seal(tx: &Transaction<'_>, sealing: &Sealing) -> Result<()> {
    if sealed_under(tx, sealing)? >= sealing.limits.allocation {
        return Err(MattersError::SealsExhausted {
            allocation: sealing.limits.allocation,
        });
    }
    tx.execute(
        "INSERT INTO sync_seal_counts (collection, epoch, sealed) VALUES (?1, ?2, 1)
         ON CONFLICT (collection, epoch) DO UPDATE SET sealed = sealed + 1",
        params![
            sealing.identity.collection.as_slice(),
            sealing.identity.epoch as i64
        ],
    )?;
    Ok(())
}

fn sealing_error(error: matters_sync::Error) -> MattersError {
    MattersError::Engine(format!("sealing: {error}"))
}

/// Seal journal row `seq` (local update `update`) as the next record of this
/// open's writer, store it and advance the writer's chain head, all in `tx`,
/// whose `_claim` stored or found the writer's claim.
pub(crate) fn seal_update(
    tx: &Transaction<'_>,
    sealing: &Sealing,
    _claim: &Claim,
    seq: i64,
    update: &[u8],
) -> Result<()> {
    fence(tx, sealing)?;
    count_seal(tx, sealing)?;
    let head: Option<Vec<u8>> = tx.query_row(
        "SELECT head FROM sync_writers WHERE incarnation = ?1",
        params![sealing.incarnation.as_slice()],
        |r| r.get(0),
    )?;
    let previous: Option<[u8; 48]> = head
        .map(|h| h.try_into())
        .transpose()
        .map_err(|_| MattersError::Engine("stored chain head".into()))?;
    let id = sealing.identity();
    let record_id = record_id();
    let batch = random32();
    let header = wire::Header {
        context: id.context(),
        kind: wire::Kind::Data,
        epoch: id.epoch,
        manifest: &id.manifest,
        author: &id.author,
        incarnation: &sealing.incarnation,
        record_id: &record_id,
        logical_batch: &batch,
        previous: previous.as_ref(),
    };
    let bytes = matters_sync::seal(header, &id.content_key, update, &id.signing_key, random32())
        .map_err(sealing_error)?;
    // The UNIQUE record ID refuses a locally known collision: the write
    // then fails whole, and its retry draws another ID.
    tx.execute(
        "INSERT INTO sync_records (seq, record_id, incarnation, bytes) VALUES (?1, ?2, ?3, ?4)",
        params![
            seq,
            record_id.as_slice(),
            sealing.incarnation.as_slice(),
            bytes
        ],
    )?;
    tx.execute(
        "UPDATE sync_writers SET head = ?1 WHERE incarnation = ?2",
        params![
            matters_sync::record_hash(&bytes).as_slice(),
            sealing.incarnation.as_slice()
        ],
    )?;
    Ok(())
}

/// Seal one checkpoint part (#40) as a `snapshot` record of this open's
/// writer. Snapshot records stand outside the writer's data chain: no
/// predecessor, and the chain head does not move. Every part of one
/// checkpoint shares `batch`. `_claim` stored or found the writer's claim
/// in `tx`, where the seal is counted. Returns the record ID and bytes.
pub(crate) fn seal_snapshot(
    tx: &Transaction<'_>,
    sealing: &Sealing,
    _claim: &Claim,
    batch: &[u8; 32],
    plaintext: &[u8],
) -> Result<([u8; 32], Vec<u8>)> {
    count_seal(tx, sealing)?;
    let id = sealing.identity();
    let record_id = record_id();
    let header = wire::Header {
        context: id.context(),
        kind: wire::Kind::Snapshot,
        epoch: id.epoch,
        manifest: &id.manifest,
        author: &id.author,
        incarnation: &sealing.incarnation,
        record_id: &record_id,
        logical_batch: batch,
        previous: None,
    };
    let bytes = matters_sync::seal(
        header,
        &id.content_key,
        plaintext,
        &id.signing_key,
        random32(),
    )
    .map_err(sealing_error)?;
    Ok((record_id, bytes))
}

impl Sealing {
    fn identity(&self) -> &SealingIdentity {
        &self.identity
    }

    /// The epoch this writer seals under.
    pub(crate) fn epoch(&self) -> u64 {
        self.identity.epoch
    }

    /// Start sealing as `identity` under a new writer incarnation, which
    /// becomes the database's active one: an older handle's writer stops
    /// sealing (see `fence`). Its opening time never precedes the newest
    /// writer's, so the order holds even if the clock steps back. The row
    /// is local: the incarnation is claimed with its first seal.
    pub(crate) fn begin(conn: &rusqlite::Connection, identity: SealingIdentity) -> Result<Self> {
        let incarnation = random32();
        conn.execute(
            "INSERT INTO sync_writers (incarnation, opened_at)
             VALUES (?1, max(?2, coalesce((SELECT max(opened_at) FROM sync_writers), ?2)))",
            params![incarnation.as_slice(), crate::clock::now_millis()],
        )?;
        Ok(Self {
            identity,
            incarnation,
            claimed: false,
            limits: SealLimits::default(),
        })
    }

    /// This writer's incarnation.
    pub(crate) fn incarnation(&self) -> [u8; 32] {
        self.incarnation
    }

    /// Continue this writer's chain under a new epoch's identity.
    pub(crate) fn rekey(&mut self, identity: SealingIdentity) {
        self.identity = identity;
    }
}

impl Database {
    /// Seal this open's writes as `identity`, as a new writer incarnation.
    /// Sync must be on. Each open that seals calls this again, so a copied
    /// or restored database never continues another copy's chain. With no
    /// membership there is no authority log, so nothing is claimed.
    #[cfg(feature = "test-support")]
    pub fn start_sealing(&self, identity: SealingIdentity) -> Result<()> {
        self.with_sealing(|conn, engine, keys| {
            if engine.is_none() {
                return Err(MattersError::Validation("sync is off".into()));
            }
            keys.sealing = Some(Sealing::begin(conn, identity)?);
            Ok(())
        })
    }

    /// Lower this open's seal allocation and rotation point, to test what
    /// happens at them (#301).
    #[cfg(feature = "test-support")]
    pub fn limit_seals(&self, allocation: u64, rotate_after: u64) -> Result<()> {
        self.with_sealing(|_, _, keys| {
            let sealing = keys
                .sealing
                .as_mut()
                .ok_or_else(|| MattersError::Validation("this open does not seal".into()))?;
            sealing.limits = SealLimits {
                allocation,
                rotate_after,
            };
            Ok(())
        })
    }

    /// How many records this device has sealed under the current epoch's
    /// key, and its allocation (#301); `None` while it does not seal.
    pub fn seal_budget(&self) -> Result<Option<(u64, u64)>> {
        self.with_sealing(|conn, _, keys| match keys.sealing.as_ref() {
            Some(sealing) => Ok(Some((
                sealed_under(conn, sealing)?,
                sealing.limits.allocation,
            ))),
            None => Ok(None),
        })
    }

    /// This open's writer incarnation, while it seals.
    pub fn writer_incarnation(&self) -> Option<[u8; 32]> {
        self.with_sealing(|_, _, keys| Ok(keys.sealing.as_ref().map(|s| s.incarnation)))
            .unwrap_or(None)
    }

    /// Sealed records not yet acknowledged, oldest first: exactly the bytes
    /// first stored, however often they are asked for.
    pub fn outgoing_records(&self) -> Result<Vec<SealedRecord>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT seq, record_id, bytes FROM sync_records WHERE acked = 0 ORDER BY seq",
            )?;
            let rows = stmt.query_map([], |r| {
                let id: Vec<u8> = r.get(1)?;
                Ok((r.get(0)?, id, r.get(2)?))
            })?;
            let mut records = Vec::new();
            for row in rows {
                let (seq, id, bytes) = row?;
                records.push(SealedRecord {
                    seq,
                    record_id: id
                        .try_into()
                        .map_err(|_| MattersError::Engine("stored record ID".into()))?,
                    bytes,
                });
            }
            Ok(records)
        })
    }

    /// Mark a record as durably received by the relay. Acknowledging again
    /// changes nothing; the record stays stored.
    pub fn acknowledge_record(&self, record_id: &[u8; 32]) -> Result<()> {
        self.write(
            crate::clock::now_millis(),
            |tx| {
                let known: Option<i64> = tx
                    .query_row(
                        "SELECT seq FROM sync_records WHERE record_id = ?1",
                        params![record_id.as_slice()],
                        |r| r.get(0),
                    )
                    .optional()?;
                if known.is_none() {
                    return Err(MattersError::NotFound {
                        entity: "record",
                        id: record_id.iter().map(|b| format!("{b:02x}")).collect(),
                    });
                }
                tx.execute(
                    "UPDATE sync_records SET acked = 1 WHERE record_id = ?1",
                    params![record_id.as_slice()],
                )?;
                Ok(())
            },
            |_, ()| Ok(Vec::new()),
        )
    }
}
