//! The internal sync review's authority findings (#45): revocation by
//! closing frontier on removal and recovery, no lifetime caps on
//! transitions or writer incarnations, fresh replays that skip forged
//! objects, a replaced invitation, and a fence between two handles on one
//! database.

use matters_core::storage::membership::{KeyStore, MemoryKeyStore, SyncStanding};
use matters_core::storage::receive::{Received, Waiting};
use matters_core::{Database, MattersError, Task};
use matters_sync::authority::{parse, Body, DeviceKeys, Hash, Invitation, Route};
use matters_sync::record::record_hash;

fn id(n: u128) -> String {
    uuid::Uuid::from_u128(n).to_string()
}

fn route() -> Route {
    Route {
        application: [1; 16],
        tenant: [2; 16],
        collection: [3; 16],
    }
}

fn keys(store: &MemoryKeyStore) -> DeviceKeys {
    let names = store.names();
    store.load(&names[0]).unwrap().unwrap().keys().unwrap()
}

fn device_id(store: &MemoryKeyStore) -> Hash {
    keys(store).id()
}

/// Deliver everything `from` published to `to`, as a relay would: in
/// order, with `to`'s envelope beside each transition. Returns each
/// control's outcome.
fn deliver_controls(from: &Database, to: &Database, to_id: &Hash) -> Vec<Result<(), String>> {
    let outgoing = from.outgoing_controls().unwrap();
    let mut outcomes = Vec::new();
    for o in &outgoing {
        let body = parse(&o.bytes).unwrap().message.body;
        let envelope = match body {
            Body::Membership(_) | Body::RootRecovery(_) => {
                let manifest = record_hash(&o.bytes);
                outgoing
                    .iter()
                    .find_map(|e| match parse(&e.bytes).unwrap().message.body {
                        Body::KeyEnvelope(k) if k.recipient == *to_id && k.manifest == manifest => {
                            Some(e.bytes.clone())
                        }
                        _ => None,
                    })
            }
            _ => None,
        };
        outcomes.push(
            to.apply_control(&o.bytes, envelope.as_deref())
                .map(|_| ())
                .map_err(|e| e.to_string()),
        );
    }
    outcomes
}

fn records(db: &Database) -> Vec<Vec<u8>> {
    db.outgoing_records()
        .unwrap()
        .into_iter()
        .map(|r| r.bytes)
        .collect()
}

fn envelopes_for(admin: &Database, device: &Hash) -> Vec<Vec<u8>> {
    admin
        .outgoing_controls()
        .unwrap()
        .into_iter()
        .filter(|o| {
            matches!(parse(&o.bytes).unwrap().message.body,
                Body::KeyEnvelope(ref k) if k.recipient == *device)
        })
        .map(|o| o.bytes)
        .collect()
}

fn recovery_envelopes(db: &Database) -> Vec<Vec<u8>> {
    db.outgoing_controls()
        .unwrap()
        .into_iter()
        .filter(|o| {
            matches!(parse(&o.bytes).unwrap().message.body,
                Body::KeyEnvelope(ref k) if k.recipient == k.recipient_key_fingerprint)
        })
        .map(|o| o.bytes)
        .collect()
}

fn has(db: &Database, n: u128) -> bool {
    db.get_task(&id(n)).unwrap().is_some()
}

/// Join `joiner` to `admin`'s collection through a fresh invitation.
fn join(admin: &Database, joiner: &Database, store: &MemoryKeyStore) {
    let shown = admin.invite().unwrap();
    let request = joiner.start_enrollment(store, &shown).unwrap();
    admin.admit(&request, &shown).unwrap();
    let me = parse(&request).unwrap().message.signer;
    assert_eq!(
        joiner
            .finish_enrollment(
                store,
                &admin.sync_controls().unwrap(),
                &envelopes_for(admin, &me)
            )
            .unwrap(),
        SyncStanding::Active
    );
    // Its writer is claimed, as its first seal would claim it: the tests
    // close, fence and copy a known writer.
    joiner.claim_writer_now().unwrap();
}

struct Three {
    dir: tempfile::TempDir,
    a: Database,
    a_keys: MemoryKeyStore,
    b: Database,
    b_keys: MemoryKeyStore,
    c: Database,
    c_keys: MemoryKeyStore,
}

/// A (admin), B and C, joined in that order; every control delivered.
fn three() -> Three {
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str| Database::open(dir.path().join(name)).unwrap();
    let (a, b, c) = (open("a.db"), open("b.db"), open("c.db"));
    let (a_keys, b_keys, c_keys) = (
        MemoryKeyStore::default(),
        MemoryKeyStore::default(),
        MemoryKeyStore::default(),
    );
    a.create_collection(&a_keys, route()).unwrap();
    a.claim_writer_now().unwrap();
    join(&a, &b, &b_keys);
    join(&a, &c, &c_keys);
    // B learns of C; A and C learn of B's writer.
    deliver_controls(&a, &b, &device_id(&b_keys));
    deliver_controls(&b, &a, &device_id(&a_keys));
    deliver_controls(&b, &c, &device_id(&c_keys));
    Three {
        dir,
        a,
        a_keys,
        b,
        b_keys,
        c,
        c_keys,
    }
}

#[test]
fn a_removed_devices_records_apply_only_within_the_admins_signed_frontier() {
    let t = three();
    let (a_id, c_id) = (device_id(&t.a_keys), device_id(&t.c_keys));
    // B writes; A holds it, then removes B.
    t.b.add_task(&mut Task::new(id(1), "before", 0.0)).unwrap();
    let first = records(&t.b);
    for r in &first {
        assert_eq!(t.a.receive_record(r).unwrap(), Received::Applied);
    }
    t.a.remove_member(&device_id(&t.b_keys)).unwrap();
    // B has not heard, and keeps sealing under the old epoch, chained on
    // its head.
    t.b.add_task(&mut Task::new(id(2), "after", 1.0)).unwrap();
    let all = records(&t.b);
    let late = all.last().unwrap();
    assert_eq!(
        parse_previous(late),
        Some(record_hash(first.last().unwrap()))
    );
    // A refuses it: it follows the closing head A signed.
    assert_eq!(
        t.a.receive_record(late).unwrap(),
        Received::Pending(Waiting::AfterClose)
    );
    assert!(!has(&t.a, 2));
    // C learns of the removal before any of B's records: the one within
    // the frontier still applies, the later one does not.
    deliver_controls(&t.a, &t.c, &c_id);
    assert_eq!(t.c.sync_membership().unwrap().members.len(), 2);
    for r in &first {
        assert_eq!(t.c.receive_record(r).unwrap(), Received::Applied);
    }
    assert_eq!(
        t.c.receive_record(late).unwrap(),
        Received::Pending(Waiting::AfterClose)
    );
    assert!(has(&t.c, 1) && !has(&t.c, 2));
    // B reopens: its new writer claim is refused by A and by C.
    drop(t.b);
    let b = Database::open(t.dir.path().join("b.db")).unwrap();
    b.resume_sync(&t.b_keys).unwrap();
    b.claim_writer_now().unwrap();
    let claim = b
        .outgoing_controls()
        .unwrap()
        .into_iter()
        .rev()
        .find(|o| {
            matches!(
                parse(&o.bytes).unwrap().message.body,
                Body::WriterHandoff(_)
            )
        })
        .expect("B's reopen hands off");
    for (db, _) in [(&t.a, a_id), (&t.c, c_id)] {
        assert!(matches!(
            db.apply_control(&claim.bytes, None),
            Err(MattersError::Authority(
                matters_sync::authority::Error::Revoked
            ))
        ));
    }
    // A record of that refused writer never applies either: it is kept as
    // revoked, as a later frontier might still name its writer.
    b.add_task(&mut Task::new(id(3), "reopened", 2.0)).unwrap();
    let newest = records(&b).pop().unwrap();
    assert_eq!(
        t.c.receive_record(&newest).unwrap(),
        Received::Pending(Waiting::Revoked)
    );
    assert!(!has(&t.c, 3));
}

fn parse_previous(bytes: &[u8]) -> Option<Hash> {
    let p = matters_sync::wire::parse_for_route(bytes, &[1; 16], &[2; 16], &[3; 16]).unwrap();
    p.header.previous.copied()
}

#[test]
fn a_recovery_closes_the_lost_generations_writers_at_what_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let a = Database::open(dir.path().join("a.db")).unwrap();
    let a_keys = MemoryKeyStore::default();
    let words = a.create_collection(&a_keys, route()).unwrap();
    a.add_task(&mut Task::new(id(1), "held", 0.0)).unwrap();
    let held = records(&a);
    // A is lost (say, stolen). C recovers from the words and what the
    // relay holds, its records included.
    let c = Database::open(dir.path().join("c.db")).unwrap();
    let c_keys = MemoryKeyStore::default();
    c.recover_collection_holding(
        &c_keys,
        &words,
        route(),
        &a.sync_controls().unwrap(),
        &recovery_envelopes(&a),
        &held,
    )
    .unwrap();
    // The stolen A, unaware, keeps writing under generation 0.
    a.add_task(&mut Task::new(id(2), "stolen", 1.0)).unwrap();
    let late = records(&a).pop().unwrap();
    for r in &held {
        assert_eq!(c.receive_record(r).unwrap(), Received::Applied);
    }
    assert_eq!(
        c.receive_record(&late).unwrap(),
        Received::Pending(Waiting::AfterClose)
    );
    assert!(has(&c, 1) && !has(&c, 2));
    // A's new writer claim is refused.
    drop(a);
    let a = Database::open(dir.path().join("a.db")).unwrap();
    a.resume_sync(&a_keys).unwrap();
    a.claim_writer_now().unwrap();
    let claim = a.outgoing_controls().unwrap().pop().unwrap();
    assert!(matches!(
        parse(&claim.bytes).unwrap().message.body,
        Body::WriterHandoff(_)
    ));
    assert!(c.apply_control(&claim.bytes, None).is_err());
}

#[test]
fn forty_reopens_across_two_devices_keep_sealing_and_receiving() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("a.db"), dir.path().join("b.db")];
    let stores = [MemoryKeyStore::default(), MemoryKeyStore::default()];
    let mut dbs = [
        Database::open(&paths[0]).unwrap(),
        Database::open(&paths[1]).unwrap(),
    ];
    dbs[0].create_collection(&stores[0], route()).unwrap();
    join(&dbs[0], &dbs[1], &stores[1]);
    let ids = [device_id(&stores[0]), device_id(&stores[1])];
    for n in 0..40u128 {
        let (me, other) = ((n % 2) as usize, ((n + 1) % 2) as usize);
        // Reopen, as each app start does: a new writer, handed off.
        dbs[me] = Database::open(&paths[me]).unwrap();
        assert_eq!(
            dbs[me].resume_sync(&stores[me]).unwrap(),
            SyncStanding::Active
        );
        dbs[me]
            .add_task(&mut Task::new(id(100 + n), "again", n as f64))
            .unwrap();
        for outcome in deliver_controls(&dbs[me], &dbs[other], &ids[other]) {
            outcome.unwrap();
        }
        for r in records(&dbs[me]) {
            dbs[other].receive_record(&r).unwrap();
        }
        assert!(has(&dbs[other], 100 + n), "cycle {n}");
    }
    for db in &dbs {
        assert!((0..40).all(|n| has(db, 100 + n)));
    }
}

#[test]
fn a_forged_claim_request_or_envelope_does_not_block_joining_or_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let a = Database::open(dir.path().join("a.db")).unwrap();
    let a_keys = MemoryKeyStore::default();
    let words = a.create_collection(&a_keys, route()).unwrap();
    a.add_task(&mut Task::new(id(1), "from A", 0.0)).unwrap();
    let b = Database::open(dir.path().join("b.db")).unwrap();
    let b_keys = MemoryKeyStore::default();
    let shown = a.invite().unwrap();
    let request = b.start_enrollment(&b_keys, &shown).unwrap();
    a.admit(&request, &shown).unwrap();
    let b_id = parse(&request).unwrap().message.signer;
    // A writer claim with its signature broken, and the request itself,
    // injected into the log; a forged envelope ahead of the real ones.
    let mut controls = a.sync_controls().unwrap();
    let mut unsigned = controls
        .iter()
        .find(|c| matches!(parse(c).unwrap().message.body, Body::WriterStart(_)))
        .unwrap()
        .clone();
    let n = unsigned.len();
    unsigned[n - 1] ^= 1;
    controls.insert(1, unsigned);
    controls.insert(2, request.clone());
    let forge = |bytes: &[u8]| {
        let mut f = bytes.to_vec();
        let n = f.len();
        f[n - 2] ^= 1;
        f
    };
    let real = envelopes_for(&a, &b_id);
    let mut envelopes: Vec<Vec<u8>> = real.iter().map(|e| forge(e)).collect();
    envelopes.extend(real);
    assert_eq!(
        b.finish_enrollment(&b_keys, &controls, &envelopes).unwrap(),
        SyncStanding::Active
    );
    // What it stored replays on the next open.
    drop(b);
    let b = Database::open(dir.path().join("b.db")).unwrap();
    assert_eq!(b.resume_sync(&b_keys).unwrap(), SyncStanding::Active);
    for r in records(&a) {
        b.receive_record(&r).unwrap();
    }
    assert!(has(&b, 1));

    // Recovery, with the same injected objects and forged recovery
    // envelopes first.
    let real = recovery_envelopes(&a);
    let mut envelopes: Vec<Vec<u8>> = real.iter().map(|e| forge(e)).collect();
    envelopes.extend(real);
    let r = Database::open(dir.path().join("r.db")).unwrap();
    let recovered = r
        .recover_collection_holding(
            &MemoryKeyStore::default(),
            &words,
            route(),
            &controls,
            &envelopes,
            &records(&a),
        )
        .unwrap();
    assert_eq!(recovered.standing, SyncStanding::Active);
    assert!(recovered.unrecoverable.is_empty());
    for rec in records(&a) {
        r.receive_record(&rec).unwrap();
    }
    assert!(has(&r, 1));
}

#[test]
fn a_new_invitation_replaces_a_missed_one_and_an_enrollment_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let a = Database::open(dir.path().join("a.db")).unwrap();
    a.create_collection(&MemoryKeyStore::default(), route())
        .unwrap();
    let b = Database::open(dir.path().join("b.db")).unwrap();
    let b_keys = MemoryKeyStore::default();
    // The first invitation's request never reaches the admin.
    let missed = a.invite().unwrap();
    let first = b.start_enrollment(&b_keys, &missed).unwrap();
    assert_eq!(b.start_enrollment(&b_keys, &missed).unwrap(), first);
    let second = a.invite().unwrap();
    let request = b.start_enrollment(&b_keys, &second).unwrap();
    assert_ne!(request, first, "bound to the new invitation");
    assert_eq!(b.start_enrollment(&b_keys, &second).unwrap(), request);
    assert_eq!(b_keys.names().len(), 1, "the same device keys");
    assert!(a.admit(&first, &second).is_err());
    a.admit(&request, &second).unwrap();
    let me = parse(&request).unwrap().message.signer;
    assert_eq!(
        b.finish_enrollment(
            &b_keys,
            &a.sync_controls().unwrap(),
            &envelopes_for(&a, &me)
        )
        .unwrap(),
        SyncStanding::Active
    );
    // Another collection's invitation is refused while joining, until the
    // enrollment is cancelled.
    let other = Database::open(dir.path().join("o.db")).unwrap();
    other
        .create_collection(
            &MemoryKeyStore::default(),
            Route {
                collection: [9; 16],
                ..route()
            },
        )
        .unwrap();
    let elsewhere = Invitation::parse(&other.invite().unwrap().encode().unwrap()).unwrap();
    let c = Database::open(dir.path().join("c.db")).unwrap();
    let c_keys = MemoryKeyStore::default();
    c.start_enrollment(&c_keys, &a.invite().unwrap()).unwrap();
    assert!(c.start_enrollment(&c_keys, &elsewhere).is_err());
    assert!(c.cancel_enrollment().unwrap());
    assert!(!c.cancel_enrollment().unwrap());
    assert_eq!(c.enrolling().unwrap(), None);
    c.start_enrollment(&c_keys, &elsewhere).unwrap();
    assert_eq!(c.enrolling().unwrap().unwrap().0.collection, [9; 16]);
}

#[test]
fn an_older_handle_is_fenced_once_a_newer_open_takes_over_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let keys = MemoryKeyStore::default();
    let first = Database::open(&path).unwrap();
    first.create_collection(&keys, route()).unwrap();
    first.add_task(&mut Task::new(id(1), "one", 0.0)).unwrap();
    // A second front end (or the command line) opens the same database.
    let second = Database::open(&path).unwrap();
    second.resume_sync(&keys).unwrap();
    let sealed = records(&second).len();
    assert!(matches!(
        first.add_task(&mut Task::new(id(2), "lost?", 1.0)),
        Err(MattersError::Superseded)
    ));
    assert!(!has(&second, 2), "nothing was written");
    assert_eq!(records(&second).len(), sealed, "nothing was sealed");
    second.add_task(&mut Task::new(id(3), "kept", 2.0)).unwrap();
    assert_eq!(records(&second).len(), sealed + 1);
    // Reloading the first handle makes it the writer again.
    drop(first);
    let first = Database::open(&path).unwrap();
    first.resume_sync(&keys).unwrap();
    first
        .add_task(&mut Task::new(id(4), "after reload", 3.0))
        .unwrap();
    let stale = second.add_task(&mut Task::new(id(5), "stale", 4.0));
    assert!(matches!(stale, Err(MattersError::Superseded)), "{stale:?}");
}

/// A handle another open superseded starts over in place (#45): the app's
/// Reload. It reads in what the other open wrote, seals as the writer
/// again once resumed, and loses nothing: the refused write changed
/// nothing, and every edit sealed before is still queued.
#[test]
fn a_superseded_handle_reopens_in_place_and_becomes_the_writer_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let keys = MemoryKeyStore::default();
    let app = Database::open(&path).unwrap();
    app.create_collection(&keys, route()).unwrap();
    app.add_task(&mut Task::new(id(1), "before", 0.0)).unwrap();
    let queued = records(&app);
    // matters-syncd, or another Matters, opens the same database and edits.
    let other = Database::open(&path).unwrap();
    other.resume_sync(&keys).unwrap();
    other
        .add_task(&mut Task::new(id(2), "elsewhere", 1.0))
        .unwrap();
    assert!(matches!(
        app.add_task(&mut Task::new(id(3), "refused", 2.0)),
        Err(MattersError::Superseded)
    ));
    // Resuming alone keeps the old writer: still refused.
    app.resume_sync(&keys).unwrap();
    assert!(matches!(
        app.add_task(&mut Task::new(id(3), "refused", 2.0)),
        Err(MattersError::Superseded)
    ));

    // Reopened, a clone of the handle (the app shares one) sees it too.
    // Until its keys are loaded again it seals nothing, so writes wait.
    let shared = app.clone();
    shared.reopen().unwrap();
    assert!(app.writer_incarnation().is_none());
    assert!(app
        .add_task(&mut Task::new(id(3), "unsealed?", 2.0))
        .is_err());
    assert!(!has(&app, 3), "nothing written without its keys");
    app.resume_sync(&keys).unwrap();
    app.add_task(&mut Task::new(id(4), "after reload", 3.0))
        .unwrap();
    assert!(has(&app, 1) && has(&app, 2) && has(&app, 4) && !has(&app, 3));
    let after = records(&app);
    assert!(queued.iter().all(|r| after.contains(r)), "nothing lost");
    // Its engine is the journal's: what the other open recorded included.
    let fresh = Database::open(&path).unwrap();
    assert_eq!(
        app.engine_snapshot().unwrap(),
        fresh.engine_snapshot().unwrap()
    );
    // The other open is now the stale one.
    assert!(matches!(
        other.add_task(&mut Task::new(id(5), "stale", 4.0)),
        Err(MattersError::Superseded)
    ));
}

/// Reopening a database a newer Matters has written since is refused, and
/// the handle goes on as it was.
#[test]
fn a_reopen_refuses_a_newer_schema_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let keys = MemoryKeyStore::default();
    let app = Database::open(&path).unwrap();
    app.create_collection(&keys, route()).unwrap();
    let writer = app.writer_incarnation();
    let newer = matters_core::storage::db::LATEST_SCHEMA + 1;
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
            [newer],
        )
        .unwrap();
    assert!(matches!(
        app.reopen(),
        Err(MattersError::NewerSchema { found, .. }) if found == newer
    ));
    assert_eq!(app.writer_incarnation(), writer);
    app.add_task(&mut Task::new(id(1), "still writes", 0.0))
        .unwrap();
}

/// An in-memory database reopens too: the engine and sync state start over
/// on the same connection, and a local-only one stays local-only.
#[test]
fn an_in_memory_database_reopens_on_its_connection() {
    let keys = MemoryKeyStore::default();
    let local = Database::open_in_memory().unwrap();
    local.add_task(&mut Task::new(id(1), "local", 0.0)).unwrap();
    local.reopen().unwrap();
    assert!(!local.sync_enabled());
    local
        .add_task(&mut Task::new(id(2), "still local", 1.0))
        .unwrap();
    assert!(has(&local, 1) && has(&local, 2));

    let synced = Database::open_in_memory().unwrap();
    synced.create_collection(&keys, route()).unwrap();
    let before = synced.writer_incarnation().unwrap();
    synced.reopen().unwrap();
    assert!(synced.sync_enabled());
    synced.resume_sync(&keys).unwrap();
    assert_ne!(synced.writer_incarnation().unwrap(), before, "a new writer");
    let sealed = records(&synced).len();
    synced
        .add_task(&mut Task::new(id(3), "sealed", 0.0))
        .unwrap();
    assert_eq!(records(&synced).len(), sealed + 1);
}

/// The last control of `kind` that `db` signed.
fn last_signed(db: &Database, kind: fn(&Body) -> bool) -> Vec<u8> {
    db.outgoing_controls()
        .unwrap()
        .into_iter()
        .rev()
        .find(|o| kind(&parse(&o.bytes).unwrap().message.body))
        .expect("a control of that kind")
        .bytes
}

/// A copy of the closed database `name`, as `copy`, opened.
fn copy_of(dir: &std::path::Path, name: &str, copy: &str) -> Database {
    for suffix in ["", "-wal", "-shm"] {
        let from = dir.join(format!("{name}{suffix}"));
        if from.exists() {
            std::fs::copy(&from, dir.join(format!("{copy}{suffix}"))).unwrap();
        }
    }
    Database::open(dir.join(copy)).unwrap()
}

#[test]
fn a_removal_closes_a_removed_writer_that_wrote_nothing_at_null() {
    let t = three();
    let (a_id, b_id) = (device_id(&t.a_keys), device_id(&t.b_keys));
    // B's writer is claimed but sealed no data record (as after a
    // checkpoint): A holds nothing of it, and still closes it.
    t.a.remove_member(&b_id).unwrap();
    let removal = last_signed(&t.a, |b| matches!(b, Body::Membership(_)));
    let Body::Membership(m) = parse(&removal).unwrap().message.body else {
        unreachable!()
    };
    assert!(!m.frontier.is_empty(), "the removed writer is closed");
    for closing in &m.frontier {
        assert_eq!(closing.device, b_id, "only the leaving device's writers");
        assert_eq!(closing.head, None, "closed at null: nothing of it held");
    }
    assert!(m.frontier.iter().all(|c| c.device != a_id));
}

#[test]
fn a_competing_claim_past_a_frozen_lineage_is_not_kept() {
    let t = three();
    // B's database, copied twice while closed: each copy's open hands off
    // from the same writer, so the claims compete.
    drop(t.b);
    let copies: Vec<Database> = ["b1.db", "b2.db", "b3.db"]
        .iter()
        .map(|c| copy_of(t.dir.path(), "b.db", c))
        .collect();
    let claims: Vec<Vec<u8>> = copies
        .iter()
        .map(|db| {
            db.resume_sync(&t.b_keys).unwrap();
            db.claim_writer_now().unwrap();
            last_signed(db, |b| matches!(b, Body::WriterHandoff(_)))
        })
        .collect();
    let kept = |db: &Database| db.sync_controls().unwrap().len();
    t.a.apply_control(&claims[0], None).unwrap();
    let before_fork = kept(&t.a);
    // The second freezes B's lineage, and is kept as evidence.
    assert!(t.a.apply_control(&claims[1], None).is_err());
    assert_eq!(t.a.forked_members().unwrap(), [device_id(&t.b_keys)]);
    assert_eq!(kept(&t.a), before_fork + 1);
    // A third adds no evidence: nothing more is kept.
    let _ = t.a.apply_control(&claims[2], None);
    assert_eq!(kept(&t.a), before_fork + 1);
}

#[test]
fn a_claim_reaching_an_authority_a_membership_fork_froze_stops_it() {
    let t = three();
    let (b_id, c_id) = (device_id(&t.b_keys), device_id(&t.c_keys));
    // Two competing transitions from A's one manifest: a removal on A, a
    // rotation on a copy of A.
    drop(t.a);
    let a1 = copy_of(t.dir.path(), "a.db", "a1.db");
    let a2 = copy_of(t.dir.path(), "a.db", "a2.db");
    a1.resume_sync(&t.a_keys).unwrap();
    a1.claim_writer_now().unwrap();
    a2.resume_sync(&t.a_keys).unwrap();
    a1.remove_member(&b_id).unwrap();
    a2.rotate_epoch().unwrap();
    let removal = last_signed(&a1, |b| matches!(b, Body::Membership(_)));
    let rotation = last_signed(&a2, |b| matches!(b, Body::Membership(_)));
    let envelope = |admin: &Database, transition: &[u8]| {
        envelopes_for(admin, &c_id)
            .into_iter()
            .find(|e| match parse(e).unwrap().message.body {
                Body::KeyEnvelope(k) => k.manifest == record_hash(transition),
                _ => false,
            })
            .expect("C's envelope of the new epoch")
    };
    t.c.apply_control(&removal, Some(&envelope(&a1, &removal)))
        .unwrap();
    assert!(matches!(
        t.c.apply_control(&rotation, Some(&envelope(&a2, &rotation))),
        Err(MattersError::Authority(
            matters_sync::authority::Error::Fork
        ))
    ));
    // C's authority is frozen; a writer claim reaching it now is a fork,
    // not a change that went nowhere: sync stops.
    let claim = last_signed(&a1, |b| matches!(b, Body::WriterHandoff(_)));
    assert!(matches!(
        t.c.apply_control(&claim, None),
        Err(MattersError::Authority(
            matters_sync::authority::Error::Fork
        ))
    ));
}

#[test]
fn a_device_holding_past_the_closing_head_applies_nothing_more_of_it() {
    let t = three();
    let c_id = device_id(&t.c_keys);
    // B writes twice; A holds only the first, then removes B.
    t.b.add_task(&mut Task::new(id(1), "one", 0.0)).unwrap();
    t.b.add_task(&mut Task::new(id(2), "two", 1.0)).unwrap();
    let chain = records(&t.b);
    assert_eq!(chain.len(), 2);
    assert_eq!(t.a.receive_record(&chain[0]).unwrap(), Received::Applied);
    t.a.remove_member(&device_id(&t.b_keys)).unwrap();
    // C held both before it learnt of the removal: its head is past the
    // closing head A signed.
    for r in &chain {
        assert_eq!(t.c.receive_record(r).unwrap(), Received::Applied);
    }
    deliver_controls(&t.a, &t.c, &c_id);
    t.b.add_task(&mut Task::new(id(3), "three", 2.0)).unwrap();
    let late = records(&t.b).pop().unwrap();
    assert_eq!(parse_previous(&late), Some(record_hash(&chain[1])));
    assert_eq!(
        t.c.receive_record(&late).unwrap(),
        Received::Pending(Waiting::AfterClose)
    );
    assert!(!has(&t.c, 3));
}

/// Why `db` keeps `record` pending, if it does.
fn pending_reason(db: &Database, record: &[u8]) -> Option<String> {
    let document = db.sync_membership().unwrap().document;
    let rid = *matters_sync::wire::parse(record, route().content(&document))
        .unwrap()
        .header
        .record_id;
    db.pending_records()
        .unwrap()
        .into_iter()
        .find(|(r, _)| *r == rid)
        .map(|(_, why)| why)
}

/// Two copies of B's database both write (#45, docs/SYNC_WRITER_LIFECYCLE.md
/// "Restore and cloning"). A backup of B, restored, reads B's later claim
/// and record and hands B's writer off at the head it holds, while B writes
/// on past it. Every other device freezes B's lineage, whichever copy's
/// record it met first, and neither copy's later records apply; B itself
/// seals nothing more. A removes B: its closing frontier chooses the chain
/// that counts, which then applies, and B's record past the handoff stays
/// after-close. B can join again, as a new device.
#[test]
fn two_copies_of_a_device_writing_freeze_it_until_the_admin_removes_it() {
    let t = three();
    let (a_id, b_id, c_id) = (
        device_id(&t.a_keys),
        device_id(&t.b_keys),
        device_id(&t.c_keys),
    );
    drop(t.b);
    let restored = copy_of(t.dir.path(), "b.db", "b-backup.db");
    let b = Database::open(t.dir.path().join("b.db")).unwrap();
    b.resume_sync(&t.b_keys).unwrap();
    b.add_task(&mut Task::new(id(1), "before the copies part", 0.0))
        .unwrap();
    let first = records(&b).pop().unwrap();
    assert!(t.a.forked_members().unwrap().is_empty());
    // The restored copy reads what B published, then writes.
    restored.resume_sync(&t.b_keys).unwrap();
    deliver_controls(&b, &restored, &b_id);
    assert_eq!(restored.receive_record(&first).unwrap(), Received::Applied);
    restored
        .add_task(&mut Task::new(id(3), "from the restored copy", 2.0))
        .unwrap();
    let theirs = records(&restored).pop().unwrap();
    let handoff = last_signed(&restored, |b| matches!(b, Body::WriterHandoff(_)));
    let Body::WriterHandoff(h) = parse(&handoff).unwrap().message.body else {
        unreachable!()
    };
    assert_eq!(h.closing, Some(record_hash(&first)));
    // B, not knowing, writes on past that head.
    b.add_task(&mut Task::new(id(2), "from B, past the handoff", 1.0))
        .unwrap();
    let past = records(&b).pop().unwrap();
    assert_eq!(parse_previous(&past), Some(record_hash(&first)));
    // A meets B's record past the handoff after the handoff.
    deliver_controls(&b, &t.a, &a_id);
    assert_eq!(t.a.receive_record(&first).unwrap(), Received::Applied);
    deliver_controls(&restored, &t.a, &a_id);
    for r in [&past, &theirs] {
        assert_eq!(
            t.a.receive_record(r).unwrap(),
            Received::Pending(Waiting::Frozen)
        );
    }
    // C applied it before it knew of the handoff: the restored copy's
    // first record is then the evidence.
    deliver_controls(&b, &t.c, &c_id);
    for r in [&first, &past] {
        assert_eq!(t.c.receive_record(r).unwrap(), Received::Applied);
    }
    deliver_controls(&restored, &t.c, &c_id);
    assert_eq!(
        t.c.receive_record(&theirs).unwrap(),
        Received::Pending(Waiting::Frozen)
    );
    for db in [&t.a, &t.c] {
        assert_eq!(db.frozen_lineages().unwrap()[0].0, b_id);
        assert_eq!(db.forked_members().unwrap(), [b_id]);
        assert!(!has(db, 3));
    }
    assert!(!has(&t.a, 2));
    // B learns its writer was closed elsewhere: it seals nothing more.
    deliver_controls(&restored, &b, &b_id);
    assert!(matches!(
        b.add_task(&mut Task::new(id(4), "never sealed", 3.0)),
        Err(MattersError::Forked)
    ));
    assert!(!has(&b, 4));
    // A removes B. Its frontier closes the restored copy's writer at what A
    // holds of it: that chain applies, and B's record past the handoff
    // stays after-close.
    t.a.remove_member(&b_id).unwrap();
    assert!(has(&t.a, 3));
    assert!(!has(&t.a, 2));
    assert_eq!(pending_reason(&t.a, &past).as_deref(), Some("after-close"));
    deliver_controls(&t.a, &t.c, &c_id);
    // C keeps what it applied before the fork was visible.
    assert!(has(&t.c, 3));
    assert!(has(&t.c, 2));
    // The evidence stays; B is no member to show as forked.
    assert_eq!(t.a.frozen_lineages().unwrap()[0].0, b_id);
    assert!(t.a.forked_members().unwrap().is_empty());
    assert!(t.a.diverged_members().unwrap().is_empty());
    assert_eq!(t.c.diverged_members().unwrap(), [b_id]);
    // The removed member is absent from the roster, but the excluded edit
    // is still here. Restarting must not make this copy look healthy.
    let c_path = t.dir.path().join("c.db");
    drop(t.c);
    let c = Database::open(c_path).unwrap();
    c.resume_sync(&t.c_keys).unwrap();
    assert!(has(&c, 2));
    assert_eq!(c.diverged_members().unwrap(), [b_id]);
    // B joins again as a new device, and what it writes applies.
    let again = Database::open(t.dir.path().join("b-again.db")).unwrap();
    assert!(again.forked_members().unwrap().is_empty(), "not joined yet");
    let again_keys = MemoryKeyStore::default();
    join(&t.a, &again, &again_keys);
    again
        .add_task(&mut Task::new(id(5), "B again", 4.0))
        .unwrap();
    deliver_controls(&again, &t.a, &a_id);
    let fresh = records(&again).pop().unwrap();
    assert_eq!(t.a.receive_record(&fresh).unwrap(), Received::Applied);
    assert!(has(&t.a, 5));
}

/// A restored copy that holds nothing of the other copy's writer closes it
/// empty (#45). A device that applied a record of that writer holds the
/// evidence that the close is wrong: the restored copy's first record
/// freezes B's lineage instead of applying.
#[test]
fn a_copy_closing_the_other_copys_writer_empty_freezes_a_device_that_holds_some_of_it() {
    let t = three();
    let (a_id, b_id) = (device_id(&t.a_keys), device_id(&t.b_keys));
    drop(t.b);
    let restored = copy_of(t.dir.path(), "b.db", "b-backup.db");
    let b = Database::open(t.dir.path().join("b.db")).unwrap();
    b.resume_sync(&t.b_keys).unwrap();
    b.add_task(&mut Task::new(id(1), "from B", 0.0)).unwrap();
    let written = records(&b).pop().unwrap();
    // The restored copy reads B's claim but none of its records.
    restored.resume_sync(&t.b_keys).unwrap();
    deliver_controls(&b, &restored, &b_id);
    restored
        .add_task(&mut Task::new(id(2), "from the restored copy", 1.0))
        .unwrap();
    let handoff = last_signed(&restored, |b| matches!(b, Body::WriterHandoff(_)));
    let Body::WriterHandoff(h) = parse(&handoff).unwrap().message.body else {
        unreachable!()
    };
    assert_eq!(h.closing, None, "it holds nothing of B's writer");
    let theirs = records(&restored).pop().unwrap();
    deliver_controls(&b, &t.a, &a_id);
    assert_eq!(t.a.receive_record(&written).unwrap(), Received::Applied);
    deliver_controls(&restored, &t.a, &a_id);
    assert_eq!(
        t.a.receive_record(&theirs).unwrap(),
        Received::Pending(Waiting::Frozen)
    );
    assert_eq!(t.a.forked_members().unwrap(), [b_id]);
    assert!(!has(&t.a, 2));
    assert_eq!(t.a.diverged_members().unwrap(), [b_id]);
}
