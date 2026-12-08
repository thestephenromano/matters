//! The app is the only writer to the database (#203). `matters`, the
//! command line and the MCP server, reaches Matters only through the
//! automation interface: it can't open the database, because nothing it
//! is built with can. matters-core is its dependency only in tests (a test
//! instance of the app), it has no SQLite of its own, and the automation
//! crate it uses opens no database: everything there that touches one is
//! handed a `Database`, which only matters-core makes.
//!
//! The app's side, that a second start hands over to the running instance
//! rather than opening the database again, is `matters-ui`'s
//! `a_second_start_hands_over_and_the_first_serves_activation_and_automation`.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// The workspace's packages, as `cargo metadata` describes them.
fn packages() -> Vec<Value> {
    let out = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let metadata: Value = serde_json::from_slice(&out.stdout).unwrap();
    metadata["packages"].as_array().unwrap().clone()
}

/// The dependencies `package` is built with, outside its tests.
fn built_with(packages: &[Value], package: &str) -> Vec<String> {
    let found = packages
        .iter()
        .find(|p| p["name"] == package)
        .unwrap_or_else(|| panic!("no package {package}"));
    found["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] != "dev")
        .map(|d| d["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn matters_is_built_with_nothing_that_opens_the_database() {
    let packages = packages();
    let cli = built_with(&packages, "matters-cli");
    for forbidden in ["matters-core", "rusqlite", "libsqlite3-sys"] {
        assert!(
            !cli.iter().any(|d| d == forbidden),
            "matters-cli is built with {forbidden}: it must reach Matters only over D-Bus"
        );
    }
    assert!(
        cli.iter().any(|d| d == "matters-automation"),
        "its names and items come from the interface's crate"
    );
    // The interface's crate needs matters-core for the app's side, and
    // must not open a database itself.
    let automation = Path::new(env!("CARGO_MANIFEST_DIR")).join("../matters-automation/src");
    for entry in std::fs::read_dir(automation).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        for opens in ["Database::open", "open_in_memory", "Connection::open"] {
            assert!(
                !text.contains(opens),
                "{} calls {opens}: the interface is handed the app's database",
                path.display()
            );
        }
    }
}
