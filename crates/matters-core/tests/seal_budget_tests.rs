//! The record-key usage budget (#301): each device counts the records it
//! seals under an epoch's content key, refuses to seal past its
//! allocation, and the admin rotates the epoch at half of it. The bound
//! the allocation keeps is in docs/SYNC_RECORD_CONTRACT.md, "Usage budget".

use matters_core::storage::membership::{MemoryKeyStore, SyncStanding};
use matters_core::storage::sealing::{force_next_record_id, ROTATE_AFTER_SEALS, SEALS_PER_EPOCH};
use matters_core::{Database, MattersError, Task};
use matters_sync::authority::{parse, Body, Hash, Invitation, Route};
use matters_sync::store::LocalStore;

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

/// `admin`'s outgoing controls of `kind` for `device`: its envelopes, or
/// (with `None`) its transitions.
fn controls(admin: &Database, device: Option<&Hash>) -> Vec<Vec<u8>> {
    admin
        .outgoing_controls()
        .unwrap()
        .into_iter()
        .filter(|o| match (parse(&o.bytes).unwrap().message.body, device) {
            (Body::KeyEnvelope(k), Some(d)) => k.recipient == *d,
            (Body::Membership(_), None) => true,
            _ => false,
        })
        .map(|o| o.bytes)
        .collect()
}

/// An admin `a` and a member `b` of one collection, both sealing.
struct Pair {
    _dir: tempfile::TempDir,
    a: Database,
    b: Database,
    b_id: Hash,
}

fn joined() -> Pair {
    let dir = tempfile::tempdir().unwrap();
    let a = Database::open(dir.path().join("a.db")).unwrap();
    a.create_collection(&MemoryKeyStore::default(), route())
        .unwrap();
    let b = Database::open(dir.path().join("b.db")).unwrap();
    let b_keys = MemoryKeyStore::default();
    let shown = a.invite().unwrap();
    let scanned = Invitation::parse(&shown.encode().unwrap()).unwrap();
    let request = b.start_enrollment(&b_keys, &scanned).unwrap();
    let b_id = parse(&request).unwrap().message.signer;
    a.admit(&request, &shown).unwrap();
    let standing = b
        .finish_enrollment(
            &b_keys,
            &a.sync_controls().unwrap(),
            &controls(&a, Some(&b_id)),
        )
        .unwrap();
    assert_eq!(standing, SyncStanding::Active);
    Pair {
        _dir: dir,
        a,
        b,
        b_id,
    }
}

/// Deliver `a`'s newest transition, with `b`'s newest envelope, to `b`.
fn follow(p: &Pair) {
    let transition = controls(&p.a, None).pop().unwrap();
    let envelope = controls(&p.a, Some(&p.b_id)).pop().unwrap();
    assert_eq!(
        p.b.apply_control(&transition, Some(&envelope)).unwrap(),
        SyncStanding::Active
    );
}

fn sealed(db: &Database) -> u64 {
    db.seal_budget().unwrap().unwrap().0
}

fn epoch(db: &Database) -> Option<u64> {
    db.sync_membership().unwrap().epoch
}

#[test]
fn the_allocation_is_the_epoch_budget_shared_by_a_full_roster() {
    assert_eq!(
        SEALS_PER_EPOCH,
        1 << 28,
        "2^32 records per epoch / 16 devices"
    );
    assert_eq!(ROTATE_AFTER_SEALS, 1 << 27);
}

#[test]
fn each_seal_is_counted_under_its_epoch_checkpoint_parts_too() {
    let p = joined();
    let (before, allocation) = p.a.seal_budget().unwrap().unwrap();
    assert_eq!(allocation, SEALS_PER_EPOCH);
    for n in 0..3 {
        p.a.add_task(&mut Task::new(id(10 + n), "edit", n as f64))
            .unwrap();
    }
    assert_eq!(sealed(&p.a), before + 3);
    // A checkpoint is made once every record is acknowledged; each of its
    // snapshot parts is sealed under the epoch's key too.
    for record in p.a.outgoing_records().unwrap() {
        p.a.acknowledge_record(&record.record_id).unwrap();
    }
    p.a.create_checkpoint(None).unwrap().expect("a checkpoint");
    assert!(sealed(&p.a) > before + 3, "its parts count");
    // A new epoch starts its own count.
    p.a.rotate_epoch().unwrap();
    p.a.add_task(&mut Task::new(id(20), "after", 9.0)).unwrap();
    assert_eq!(sealed(&p.a), 1);
}

#[test]
fn at_its_allocation_a_member_seals_nothing_until_the_admin_rotates() {
    let p = joined();
    let now = sealed(&p.b);
    p.b.limit_seals(now + 2, now + 1).unwrap();
    for n in 0..2 {
        p.b.add_task(&mut Task::new(id(30 + n), "fits", n as f64))
            .unwrap();
    }
    let records = p.b.outgoing_records().unwrap().len();
    let refused = p.b.add_task(&mut Task::new(id(40), "one too many", 5.0));
    assert!(
        matches!(refused, Err(MattersError::SealsExhausted { allocation }) if allocation == now + 2),
        "{refused:?}"
    );
    assert!(
        p.b.get_task(&id(40)).unwrap().is_none(),
        "nothing was written"
    );
    assert_eq!(p.b.outgoing_records().unwrap().len(), records);
    assert_eq!(sealed(&p.b), now + 2);
    // A member never rotates, however far past the rotation point.
    let at = epoch(&p.b);
    assert!(!p.b.rotate_if_due().unwrap());
    assert_eq!(epoch(&p.b), at);
    // The admin's rotation lets it seal again, under the new key.
    p.a.rotate_epoch().unwrap();
    follow(&p);
    assert_ne!(epoch(&p.b), at);
    p.b.add_task(&mut Task::new(id(40), "one too many", 5.0))
        .unwrap();
    assert_eq!(sealed(&p.b), 1);
}

#[test]
fn the_admin_rotates_at_half_its_allocation() {
    let p = joined();
    let now = sealed(&p.a);
    p.a.limit_seals(now + 4, now + 2).unwrap();
    p.a.add_task(&mut Task::new(id(50), "one", 0.0)).unwrap();
    let at = epoch(&p.a);
    // As the sync client asks it, at the end of each round.
    assert!(!LocalStore::rotate_if_due(&p.a).unwrap(), "not yet");
    p.a.add_task(&mut Task::new(id(51), "two", 1.0)).unwrap();
    let transitions = controls(&p.a, None).len();
    assert!(LocalStore::rotate_if_due(&p.a).unwrap());
    assert_eq!(epoch(&p.a), at.map(|e| e + 1));
    assert_eq!(
        controls(&p.a, None).len(),
        transitions + 1,
        "a transition to publish"
    );
    assert_eq!(sealed(&p.a), 0);
    assert!(!p.a.rotate_if_due().unwrap(), "once");
    // The member follows, and both seal under the new key.
    follow(&p);
    p.b.add_task(&mut Task::new(id(52), "member", 2.0)).unwrap();
    p.a.add_task(&mut Task::new(id(53), "admin", 3.0)).unwrap();
    assert_eq!((sealed(&p.a), sealed(&p.b)), (1, 1));
}

#[test]
fn a_record_id_collision_fails_the_write_whole_and_counts_nothing() {
    let p = joined();
    force_next_record_id([7; 32]);
    p.a.add_task(&mut Task::new(id(60), "first", 0.0)).unwrap();
    let (records, count) = (p.a.outgoing_records().unwrap().len(), sealed(&p.a));
    force_next_record_id([7; 32]);
    let refused = p.a.add_task(&mut Task::new(id(61), "collides", 1.0));
    assert!(
        matches!(refused, Err(MattersError::Database(_))),
        "{refused:?}"
    );
    assert!(p.a.get_task(&id(61)).unwrap().is_none());
    assert_eq!(p.a.outgoing_records().unwrap().len(), records);
    assert_eq!(sealed(&p.a), count, "the refused seal is not counted");
    // The retry draws a fresh ID.
    p.a.add_task(&mut Task::new(id(61), "collides", 1.0))
        .unwrap();
    assert_eq!(sealed(&p.a), count + 1);
}
