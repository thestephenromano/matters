//! The baseline schema (#45): a database made from it has exactly the
//! schema the numbered migrations v1 to v23 built.

use matters_core::storage::schema::BASELINE;
use rusqlite::Connection;

/// SQL text without comments, quotes or layout, so two spellings of one
/// statement compare equal.
fn normalised(sql: &str) -> String {
    let text: String = sql
        .lines()
        .map(|line| line.split("--").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
        .replace('"', "");
    let mut out = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for p in ["(", ")", ","] {
        out = out
            .replace(&format!(" {p}"), p)
            .replace(&format!("{p} "), p);
    }
    out
}

/// Everything SQLite holds of `conn`'s schema, in a stable order: each
/// object's statement, and each table's columns, foreign keys and indexes
/// (automatic ones included) as the pragmas report them.
fn schema_of(conn: &Connection, skip: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let objects: Vec<(String, String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    };
    for (kind, name, table, sql) in &objects {
        if skip.contains(&table.as_str()) {
            continue;
        }
        out.push(format!(
            "{kind} {name} on {table}: {}",
            sql.as_deref().map(normalised).unwrap_or_default()
        ));
        if kind != "table" {
            continue;
        }
        let pragma = |q: &str, out: &mut Vec<String>| {
            let mut stmt = conn.prepare(q).unwrap();
            let n = stmt.column_count();
            let rows = stmt
                .query_map([], |r| {
                    (0..n)
                        .map(|i| {
                            r.get::<_, rusqlite::types::Value>(i)
                                .map(|v| format!("{v:?}"))
                        })
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap();
            for row in rows {
                out.push(format!("  {q}: {}", row.unwrap().join(" ")));
            }
        };
        pragma(&format!("PRAGMA table_xinfo('{name}')"), &mut out);
        pragma(&format!("PRAGMA foreign_key_list('{name}')"), &mut out);
        let indexes: Vec<String> = {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT name FROM pragma_index_list('{name}') ORDER BY name"
                ))
                .unwrap();
            let rows = stmt.query_map([], |r| r.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        };
        pragma(
            &format!("SELECT name, \"unique\", origin, partial FROM pragma_index_list('{name}') ORDER BY name"),
            &mut out,
        );
        for index in indexes {
            pragma(&format!("PRAGMA index_xinfo('{index}')"), &mut out);
        }
    }
    out
}

/// How many rows each table holds, but `skip`.
fn rows_of(conn: &Connection, skip: &[&str]) -> Vec<(String, i64)> {
    let tables: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    tables
        .into_iter()
        .filter(|t| !skip.contains(&t.as_str()))
        .map(|t| {
            let n = conn
                .query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get(0))
                .unwrap();
            (t, n)
        })
        .collect()
}

#[test]
fn the_baseline_is_the_schema_the_migration_chain_built() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chain.db");
    drop(matters_core::Database::open(&path).unwrap());
    let chain = Connection::open(&path).unwrap();
    let baseline = Connection::open_in_memory().unwrap();
    baseline.execute_batch(BASELINE).unwrap();

    // The baseline's own bookkeeping is new; the rest must match exactly.
    let new = ["schema_baseline"];
    let (a, b) = (schema_of(&chain, &new), schema_of(&baseline, &new));
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x, y);
    }
    assert_eq!(a.len(), b.len());
    assert!(a.len() > 300, "{} lines compared", a.len());

    // No seed rows but the chain's own version rows.
    let versions: Vec<i64> = {
        let mut stmt = chain
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    assert_eq!(versions, (1..=23).collect::<Vec<_>>());
    let rows = |c: &Connection| rows_of(c, &["schema_migrations", "schema_baseline"]);
    assert!(
        rows(&chain).iter().all(|(_, n)| *n == 0),
        "{:?}",
        rows(&chain)
    );
    assert_eq!(rows(&chain), rows(&baseline));
}
