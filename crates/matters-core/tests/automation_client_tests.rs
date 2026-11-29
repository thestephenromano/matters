//! Automation clients as this device stores them (#200): device-local rows,
//! never journalled, with unique verifiers.

use matters_core::storage::automation_clients::StoredClient;
use matters_core::storage::membership::MemoryKeyStore;
use matters_core::{Database, MattersError, Task};
use matters_sync::authority::Route;

fn client(id: &str, verifier: Option<u8>) -> StoredClient {
    StoredClient {
        id: id.into(),
        name: format!("client {id}"),
        permissions: 0b1,
        verifier: verifier.map(|b| [b; 32]),
        revoked: false,
        created_at: 100,
    }
}

fn journal(db: &Database) -> i64 {
    db.with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM sync_journal", [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn clients_are_stored_changed_and_found_by_verifier() {
    let db = Database::open_in_memory().unwrap();
    db.add_automation_client(&client("a", Some(1))).unwrap();
    db.add_automation_client(&client("b", None)).unwrap();
    assert_eq!(
        db.automation_clients().unwrap(),
        [client("a", Some(1)), client("b", None)]
    );

    assert_eq!(
        db.automation_client_by_verifier(&[1; 32]).unwrap(),
        Some(client("a", Some(1)))
    );
    assert_eq!(db.automation_client_by_verifier(&[2; 32]).unwrap(), None);

    db.set_automation_client_permissions("a", 0b101).unwrap();
    db.revoke_automation_client("a").unwrap();
    let a = db.automation_client_by_verifier(&[1; 32]).unwrap().unwrap();
    assert_eq!((a.permissions, a.revoked), (0b101, true));

    // A new token replaces the old one and allows it again.
    db.set_automation_client_token("a", &[3; 32]).unwrap();
    assert_eq!(db.automation_client_by_verifier(&[1; 32]).unwrap(), None);
    let a = db.automation_client_by_verifier(&[3; 32]).unwrap().unwrap();
    assert!(!a.revoked);
    db.set_automation_client_token("b", &[4; 32]).unwrap();
    assert_eq!(
        db.automation_client_by_verifier(&[4; 32])
            .unwrap()
            .map(|c| c.id),
        Some("b".to_owned())
    );
}

#[test]
fn ids_and_verifiers_are_unique_and_unknown_clients_are_not_found() {
    let db = Database::open_in_memory().unwrap();
    db.add_automation_client(&client("a", Some(1))).unwrap();
    assert!(db.add_automation_client(&client("a", Some(2))).is_err());
    assert!(db.add_automation_client(&client("b", Some(1))).is_err());
    assert!(db.set_automation_client_token("a", &[1; 32]).is_ok());
    db.add_automation_client(&client("c", None)).unwrap();
    assert!(db.set_automation_client_token("c", &[1; 32]).is_err());
    // A client that can still call is not removed; revoked, it is, and
    // its ID and verifier are free again.
    assert!(matches!(
        db.remove_automation_client("a"),
        Err(MattersError::Validation(_))
    ));
    db.revoke_automation_client("a").unwrap();
    db.remove_automation_client("a").unwrap();
    db.add_automation_client(&client("b", Some(1))).unwrap();
    for refused in [
        db.remove_automation_client("a"),
        db.set_automation_client_permissions("missing", 1),
        db.set_automation_client_token("missing", &[9; 32]),
        db.revoke_automation_client("missing"),
    ] {
        assert!(
            matches!(refused, Err(MattersError::NotFound { .. })),
            "{refused:?}"
        );
    }
    let ids: Vec<String> = db
        .automation_clients()
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids, ["b", "c"]);
}

#[test]
fn clients_are_never_recorded_for_sync() {
    let db = Database::open_in_memory().unwrap();
    db.enable_sync().unwrap();
    let before = journal(&db);
    db.add_automation_client(&client("a", Some(1))).unwrap();
    db.set_automation_client_permissions("a", 3).unwrap();
    db.set_automation_client_token("a", &[2; 32]).unwrap();
    db.revoke_automation_client("a").unwrap();
    assert_eq!(journal(&db), before);
    db.verify_rows_match_engine().unwrap();
}

#[test]
fn clients_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    Database::open(&path)
        .unwrap()
        .add_automation_client(&client("a", Some(1)))
        .unwrap();
    let db = Database::open(&path).unwrap();
    assert_eq!(db.automation_clients().unwrap(), [client("a", Some(1))]);
}

/// A joined, active device whose sync keys are not loaded yet (or whose
/// keyring is locked) refuses edits, but its clients can still be added,
/// changed and revoked: revoking is the user's control, whatever sync does.
#[test]
fn clients_change_while_sync_keys_are_not_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    let route = Route {
        application: [1; 16],
        tenant: [2; 16],
        collection: [3; 16],
    };
    Database::open(&path)
        .unwrap()
        .create_collection(&MemoryKeyStore::default(), route)
        .unwrap();
    let db = Database::open(&path).unwrap();
    let id = uuid::Uuid::from_u128(1).to_string();
    assert!(matches!(
        db.add_task(&mut Task::new(id, "edit", 0.0)),
        Err(MattersError::Validation(_))
    ));

    db.add_automation_client(&client("a", Some(1))).unwrap();
    db.set_automation_client_permissions("a", 0b11).unwrap();
    db.set_automation_client_token("a", &[2; 32]).unwrap();
    db.revoke_automation_client("a").unwrap();
    let a = db.automation_client_by_verifier(&[2; 32]).unwrap().unwrap();
    assert_eq!((a.permissions, a.revoked), (0b11, true));
}

fn seal(db: &Database) {
    let (signing_key, _) = matters_sync::generate_signing_key([7; 32]);
    db.start_sealing(matters_core::storage::sealing::SealingIdentity {
        application: [1; 16],
        tenant: [2; 16],
        collection: [3; 16],
        document: [4; 16],
        epoch: 0,
        manifest: [5; 48],
        author: [6; 48],
        content_key: matters_sync::ContentKey::new([9; 32]),
        signing_key,
    })
    .unwrap();
}

/// Like every write, a client change is refused on a handle another open
/// of the file has taken over as this device's writer (#45).
#[test]
fn a_taken_over_handle_cannot_change_clients() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    let a = Database::open(&path).unwrap();
    a.enable_sync().unwrap();
    seal(&a);
    a.add_automation_client(&client("a", Some(1))).unwrap();
    let b = Database::open(&path).unwrap();
    seal(&b);
    b.add_task(&mut Task::new(
        uuid::Uuid::from_u128(1).to_string(),
        "b writes",
        0.0,
    ))
    .unwrap();
    for refused in [
        a.add_automation_client(&client("b", None)),
        a.revoke_automation_client("a"),
    ] {
        assert!(
            matches!(refused, Err(MattersError::Superseded)),
            "{refused:?}"
        );
    }
    b.revoke_automation_client("a").unwrap();
}
