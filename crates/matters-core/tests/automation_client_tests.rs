//! Automation clients as this device stores them (#200): device-local rows,
//! never journalled, with unique verifiers.

use matters_core::storage::automation_clients::StoredClient;
use matters_core::{Database, MattersError};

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
    for refused in [
        db.set_automation_client_permissions("missing", 1),
        db.set_automation_client_token("missing", &[9; 32]),
        db.revoke_automation_client("missing"),
    ] {
        assert!(
            matches!(refused, Err(MattersError::NotFound { .. })),
            "{refused:?}"
        );
    }
    assert_eq!(db.automation_clients().unwrap().len(), 2);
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
