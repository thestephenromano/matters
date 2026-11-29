//! The baseline schema (#45): a new database is made from it, with its
//! fingerprint, and a database made from another baseline, or by the
//! numbered migrations of earlier pre-releases, is refused with nothing in
//! it changed.

use std::path::{Path, PathBuf};
use std::process::Command;

use matters_core::storage::schema::{fingerprint, BASELINE_VERSION};
use matters_core::{Database, MattersError, Task};
use rusqlite::Connection;

/// Every file in `dir`, with its bytes.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| {
            let bytes = std::fs::read(&p).unwrap();
            (p, bytes)
        })
        .collect();
    out.sort();
    out
}

/// Opening `path` is refused as another pre-release's, and no file beside
/// it was changed, deleted or added (a backup, say).
fn refused_untouched(path: &Path) {
    let dir = path.parent().unwrap();
    let before = files(dir);
    match Database::open(path) {
        Err(error @ MattersError::PreReleaseSchema) => assert_eq!(
            error.to_string(),
            "This database was made by a different pre-release version of Matters and \
             can't be opened. Nothing in it was changed. Move it aside to start a new one"
        ),
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert!(files(dir) == before, "nothing changed");
}

fn title(path: &Path) -> String {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT title FROM tasks", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_new_database_is_made_from_the_baseline_and_opens_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    Database::open(&path)
        .unwrap()
        .add_task(&mut Task::new("t", "kept", 0.0))
        .unwrap();
    let conn = Connection::open(&path).unwrap();
    let stored: Vec<u8> = conn
        .query_row("SELECT fingerprint FROM schema_baseline", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, fingerprint());
    let versions: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT version FROM schema_migrations")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    assert_eq!(versions, [BASELINE_VERSION]);
    drop(conn);
    let db = Database::open(&path).unwrap();
    assert_eq!(db.get_task("t").unwrap().unwrap().title, "kept");
}

#[test]
fn a_database_from_another_baseline_is_refused_and_left_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    Database::open(&path)
        .unwrap()
        .add_task(&mut Task::new("t", "kept", 0.0))
        .unwrap();
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE schema_baseline SET fingerprint = zeroblob(32)", [])
        .unwrap();
    refused_untouched(&path);
    // Without its fingerprint row, too.
    Connection::open(&path)
        .unwrap()
        .execute("DELETE FROM schema_baseline", [])
        .unwrap();
    refused_untouched(&path);
    assert_eq!(title(&path), "kept");
}

#[test]
fn a_database_from_the_numbered_migrations_of_earlier_pre_releases_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    {
        // As those builds left it: versions 1 to 22, no fingerprint.
        let conn = Connection::open(&path).unwrap();
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );
             WITH RECURSIVE v(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM v WHERE n < 22)
             INSERT INTO schema_migrations SELECT n, 0 FROM v;
             CREATE TABLE tasks (id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL);
             INSERT INTO tasks VALUES ('t', 'kept');",
        )
        .unwrap();
    }
    refused_untouched(&path);
    assert_eq!(title(&path), "kept");
}

/// Child process for the crash test: make a new database, crashing at
/// `MATTERS_CRASH_AT`.
#[test]
#[ignore]
fn baseline_crash_worker() {
    let Ok(path) = std::env::var("MATTERS_CRASH_DB") else {
        return;
    };
    let _ = Database::open(path);
    unreachable!("the crash point exits the process");
}

#[test]
fn a_crash_while_the_baseline_is_made_leaves_nothing_and_the_next_open_makes_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "baseline_crash_worker",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env("MATTERS_CRASH_DB", &path)
        .env("MATTERS_CRASH_AT", "baseline-before-commit")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(86));
    let objects: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0))
        .unwrap();
    assert_eq!(objects, 0, "nothing half-made");
    let db = Database::open(&path).unwrap();
    db.add_task(&mut Task::new("t", "kept", 0.0)).unwrap();
}
