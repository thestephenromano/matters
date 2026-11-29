//! The clients this device allows (#200), kept in the app's database and
//! checked on every call: over a real D-Bus connection between two peers.

use std::os::unix::net::UnixStream;
use std::sync::Arc;

use matters_automation::{
    Automation, DbClients, Item, Permission, Permissions, COMMAND_LINE_CLIENT, LINKS_CLIENT,
    MAX_CLIENT_NAME, OBJECT_PATH,
};
use matters_core::{Database, MattersError};
use zbus::{connection, proxy, Connection};

#[proxy(
    interface = "io.github.thestephenromano.Matters.Automation1",
    default_service = "io.github.thestephenromano.Matters",
    default_path = "/io/github/thestephenromano/Matters/Automation"
)]
trait Automation1 {
    fn get_view(&self, token: &str, view: &str) -> zbus::Result<(String, Vec<Item>)>;
}

/// The interface over `db`'s clients, and a connection to call it on.
fn serve(db: &Database) -> (Connection, Connection) {
    let clients = Arc::new(DbClients::open(db.clone()).unwrap());
    let automation = Automation::new(db.clone(), clients);
    let (a, b) = UnixStream::pair().unwrap();
    let guid = zbus::Guid::generate();
    let (service, client) = zbus::block_on(futures_join(
        connection::Builder::unix_stream(a)
            .server(guid)
            .p2p()
            .serve_at(OBJECT_PATH, automation)
            .build(),
        connection::Builder::unix_stream(b).p2p().build(),
    ));
    (service.unwrap(), client.unwrap())
}

/// Run both handshakes at once: each side waits for the other.
async fn futures_join<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    let (mut ra, mut rb) = (None, None);
    std::future::poll_fn(|cx| {
        if ra.is_none() {
            if let std::task::Poll::Ready(v) = a.as_mut().poll(cx) {
                ra = Some(v);
            }
        }
        if rb.is_none() {
            if let std::task::Poll::Ready(v) = b.as_mut().poll(cx) {
                rb = Some(v);
            }
        }
        if ra.is_some() && rb.is_some() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    (ra.unwrap(), rb.unwrap())
}

/// The error name a call to the Inbox gets with `token`, or `ok`.
fn inbox(client: &Connection, token: &str) -> String {
    let proxy = zbus::block_on(Automation1Proxy::new(client)).unwrap();
    match zbus::block_on(proxy.get_view(token, "inbox")) {
        Ok(_) => "ok".into(),
        Err(zbus::Error::MethodError(name, _, _)) => name
            .as_str()
            .trim_start_matches("io.github.thestephenromano.Matters.Automation1.Error.")
            .to_owned(),
        Err(other) => panic!("{other:?}"),
    }
}

#[test]
fn a_new_install_allows_no_agent_and_lets_links_add() {
    let db = Database::open_in_memory().unwrap();
    let clients = DbClients::open(db.clone()).unwrap();
    let all = clients.list().unwrap();
    let summary: Vec<_> = all
        .iter()
        .map(|c| {
            (
                c.id.as_str(),
                c.name.as_str(),
                c.permissions.list(),
                c.allowed,
                c.built_in,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (LINKS_CLIENT, "Links", vec![Permission::Create], true, true),
            (
                COMMAND_LINE_CLIENT,
                "Command line",
                vec![Permission::Read],
                false,
                true
            ),
        ]
    );
    // No client has a token: nothing can call over D-Bus.
    assert!(db
        .automation_clients()
        .unwrap()
        .iter()
        .all(|c| c.verifier.is_none()));
    // Opening again adds nothing.
    DbClients::open(db.clone()).unwrap();
    assert_eq!(db.automation_clients().unwrap().len(), 2);
}

#[test]
fn changes_made_in_preferences_apply_on_the_next_call() {
    let db = Database::open_in_memory().unwrap();
    let (_service, client) = serve(&db);
    let clients = DbClients::open(db.clone()).unwrap();

    let (id, token) = clients.allow("  Planner  agent ").unwrap();
    let listed = clients.list().unwrap();
    let planner = listed.iter().find(|c| c.id == id).unwrap();
    assert_eq!(planner.name, "Planner agent");
    assert_eq!(planner.permissions.list(), [Permission::Read]);
    assert!(planner.allowed && !planner.built_in);
    assert_eq!(inbox(&client, token.as_str()), "ok");

    // A permission removed.
    clients
        .set_permissions(&id, Permissions::of(&[Permission::Create]))
        .unwrap();
    assert_eq!(inbox(&client, token.as_str()), "PermissionDenied");
    clients
        .set_permissions(&id, Permissions::of(&[Permission::Read]))
        .unwrap();
    assert_eq!(inbox(&client, token.as_str()), "ok");

    // A token reset: the old one is unknown, the new one works.
    let new = clients.reset(&id).unwrap();
    assert_eq!(inbox(&client, token.as_str()), "UnknownToken");
    assert_eq!(inbox(&client, new.as_str()), "ok");

    // Revoked: refused as revoked, until it is reset.
    clients.revoke(&id).unwrap();
    assert_eq!(inbox(&client, new.as_str()), "RevokedToken");
    assert!(
        !clients
            .list()
            .unwrap()
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .allowed
    );
    let again = clients.reset(&id).unwrap();
    assert_eq!(inbox(&client, new.as_str()), "UnknownToken");
    assert_eq!(inbox(&client, again.as_str()), "ok");

    // Removed only once revoked; then its token is unknown.
    assert!(matches!(
        clients.remove(&id),
        Err(MattersError::Validation(_))
    ));
    clients.revoke(&id).unwrap();
    clients.remove(&id).unwrap();
    assert_eq!(inbox(&client, again.as_str()), "UnknownToken");
    assert!(clients.list().unwrap().iter().all(|c| c.id != id));
    for built_in in [LINKS_CLIENT, COMMAND_LINE_CLIENT] {
        assert!(matches!(
            clients.remove(built_in),
            Err(MattersError::Validation(_))
        ));
    }
}

#[test]
fn the_command_line_is_allowed_by_giving_it_a_token() {
    let db = Database::open_in_memory().unwrap();
    let (_service, client) = serve(&db);
    let clients = DbClients::open(db.clone()).unwrap();
    let token = clients.reset(COMMAND_LINE_CLIENT).unwrap();
    assert!(clients.list().unwrap()[1].allowed);
    assert_eq!(inbox(&client, token.as_str()), "ok");
    clients.revoke(COMMAND_LINE_CLIENT).unwrap();
    assert_eq!(inbox(&client, token.as_str()), "RevokedToken");
}

#[test]
fn links_is_never_given_trash_or_areas_and_has_no_token() {
    let db = Database::open_in_memory().unwrap();
    let clients = DbClients::open(db.clone()).unwrap();
    for p in [Permission::Trash, Permission::Areas] {
        let refused =
            clients.set_permissions(LINKS_CLIENT, Permissions::of(&[Permission::Create, p]));
        assert!(
            matches!(refused, Err(MattersError::Validation(_))),
            "{refused:?}"
        );
    }
    clients
        .set_permissions(
            LINKS_CLIENT,
            Permissions::of(&[Permission::Create, Permission::Organise]),
        )
        .unwrap();
    assert!(clients.reset(LINKS_CLIENT).is_err());
    assert!(clients.revoke(LINKS_CLIENT).is_err());
    // Turned off by taking its permissions away; still listed and built in.
    clients
        .set_permissions(LINKS_CLIENT, Permissions::default())
        .unwrap();
    let links = &clients.list().unwrap()[0];
    assert_eq!(
        (links.id.as_str(), links.permissions.list()),
        (LINKS_CLIENT, vec![])
    );
    // Other clients may have them.
    let (id, _) = clients.allow("Agent").unwrap();
    clients
        .set_permissions(&id, Permissions::of(&Permission::ALL))
        .unwrap();
}

#[test]
fn a_client_needs_a_name_and_unknown_clients_are_refused() {
    let db = Database::open_in_memory().unwrap();
    let clients = DbClients::open(db.clone()).unwrap();
    assert!(matches!(
        clients.allow("   "),
        Err(MattersError::Validation(_))
    ));
    let long = "n".repeat(MAX_CLIENT_NAME + 1);
    assert!(matches!(
        clients.allow(&long),
        Err(MattersError::Validation(_))
    ));
    clients.allow(&"n".repeat(MAX_CLIENT_NAME)).unwrap();
    assert!(matches!(
        clients.reset("missing"),
        Err(MattersError::NotFound { .. })
    ));
    assert!(matches!(
        clients.revoke("missing"),
        Err(MattersError::NotFound { .. })
    ));
    assert!(matches!(
        clients.set_permissions("missing", Permissions::default()),
        Err(MattersError::NotFound { .. })
    ));
    assert_eq!(clients.list().unwrap().len(), 3);
}

/// A joined device whose sync keys are not loaded yet refuses edits, but
/// it still gets its built-in clients, so Links works from the start.
#[test]
fn the_built_in_clients_are_added_before_sync_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matters.db");
    let route = matters_sync::authority::Route {
        application: [1; 16],
        tenant: [2; 16],
        collection: [3; 16],
    };
    Database::open(&path)
        .unwrap()
        .create_collection(
            &matters_core::storage::membership::MemoryKeyStore::default(),
            route,
        )
        .unwrap();
    let db = Database::open(&path).unwrap();
    let clients = DbClients::open(db).unwrap();
    let ids: Vec<String> = clients.list().unwrap().into_iter().map(|c| c.id).collect();
    assert_eq!(ids, [LINKS_CLIENT, COMMAND_LINE_CLIENT]);
    clients.revoke(COMMAND_LINE_CLIENT).unwrap();
}

#[test]
fn permissions_round_trip_as_bits() {
    for set in [
        Permissions::default(),
        Permissions::of(&[Permission::Read]),
        Permissions::of(&[Permission::Create, Permission::Trash]),
        Permissions::of(&Permission::ALL),
    ] {
        assert_eq!(Permissions::from_bits(set.bits()), set);
    }
    let read = Permissions::of(&[Permission::Read]);
    assert_eq!(
        read.with(Permission::Trash),
        Permissions::of(&[Permission::Read, Permission::Trash])
    );
    assert_eq!(read.with(Permission::Read), read);
    assert_eq!(read.without(Permission::Create), read);
    // Bits no permission uses are dropped.
    assert_eq!(
        Permissions::from_bits(0xff),
        Permissions::of(&Permission::ALL)
    );
    assert_eq!(
        Permissions::of(&Permission::ALL)
            .without(Permission::Trash)
            .list(),
        [
            Permission::Read,
            Permission::Create,
            Permission::Organise,
            Permission::Areas
        ]
    );
}

#[test]
fn allowing_the_command_line_writes_its_token_file_and_revoking_removes_it() {
    use matters_automation::cli_token;
    use std::os::unix::fs::PermissionsExt;
    let db = Database::open_in_memory().unwrap();
    let (_service, client) = serve(&db);
    let clients = DbClients::open(db.clone()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config").join("matters").join("cli-token");
    assert_eq!(cli_token::read(&file).unwrap(), None);

    clients.allow_command_line(&file).unwrap();
    let token = cli_token::read(&file)
        .unwrap()
        .expect("the token file is written");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "readable by this user only");
    assert_eq!(inbox(&client, &token), "ok");

    // Allowing it again gives it a new token, and the file follows.
    clients.allow_command_line(&file).unwrap();
    let again = cli_token::read(&file).unwrap().unwrap();
    assert_ne!(again, token);
    assert_eq!(inbox(&client, &token), "UnknownToken");
    assert_eq!(inbox(&client, &again), "ok");

    clients.revoke_command_line(&file).unwrap();
    assert_eq!(
        cli_token::read(&file).unwrap(),
        None,
        "the token file is removed"
    );
    assert_eq!(inbox(&client, &again), "RevokedToken");
    // Revoking what is already gone is fine.
    clients.revoke_command_line(&file).unwrap();
}

#[test]
fn a_token_file_that_cannot_be_written_leaves_the_command_line_revoked() {
    let db = Database::open_in_memory().unwrap();
    let clients = DbClients::open(db.clone()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    // A file where the directory should be.
    let blocker = dir.path().join("matters");
    std::fs::write(&blocker, "not a directory").unwrap();
    assert!(clients
        .allow_command_line(&blocker.join("cli-token"))
        .is_err());
    let cli = &clients.list().unwrap()[1];
    assert_eq!(cli.id, COMMAND_LINE_CLIENT);
    assert!(!cli.allowed);
}

#[test]
fn the_command_line_finds_a_token_a_host_or_a_flatpak_install_wrote() {
    use matters_automation::cli_token;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let config = home.join(".config");
    let paths = cli_token::candidates(Some(&config), Some(&home));
    assert_eq!(
        paths,
        [
            config.join("matters/cli-token"),
            home.join(".var/app/io.github.thestephenromano.Matters/config/matters/cli-token"),
        ]
    );
    // Inside the Flatpak the app's configuration directory is the
    // sandbox's: what it writes there is the second place the host's
    // command line looks.
    let sandbox = home.join(".var/app/io.github.thestephenromano.Matters/config");
    let (token, _) = matters_automation::Token::generate().unwrap();
    cli_token::write(&cli_token::candidates(Some(&sandbox), None)[0], &token).unwrap();
    assert_eq!(cli_token::read(&paths[0]).unwrap(), None);
    assert_eq!(
        cli_token::read(&paths[1]).unwrap().as_deref(),
        Some(token.as_str())
    );
}

#[test]
fn a_failed_write_leaves_no_token_on_disk() {
    use matters_automation::cli_token;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("matters").join("cli-token");
    // A directory where the token file should be: the rename fails.
    std::fs::create_dir_all(file.join("in-the-way")).unwrap();
    let (token, _) = matters_automation::Token::generate().unwrap();
    assert!(cli_token::write(&file, &token).is_err());
    let left: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        left,
        ["cli-token"],
        "only what was in the way: no partial token"
    );
}
