//! The `Apply` tests' fixture: an `Automation` served over a real D-Bus
//! connection between two peers (a socket pair), so no bus daemon is
//! needed.
#![allow(dead_code)]

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use jiff::civil::{date, Date};
use matters_automation::{Automation, Item, MemoryClients, Permission, Permissions, OBJECT_PATH};
use matters_core::{Database, Tag};
use zbus::{connection, proxy, Connection, OwnedVariant, Str};

pub const TODAY: Date = date(2026, 11, 22);

pub type Dict = HashMap<String, OwnedVariant>;

#[proxy(
    interface = "io.github.thestephenromano.Matters.Automation1",
    default_service = "io.github.thestephenromano.Matters",
    default_path = "/io/github/thestephenromano/Matters/Automation"
)]
pub trait Automation1 {
    fn get_view(&self, token: &str, view: &str) -> zbus::Result<(String, Vec<Item>)>;
    fn get(&self, token: &str, id: &str) -> zbus::Result<Item>;
    fn apply(&self, token: &str, changes: Vec<Dict>, options: Dict) -> zbus::Result<Vec<Dict>>;
    fn apply_and_view(
        &self,
        token: &str,
        changes: Vec<Dict>,
        options: Dict,
        view: &str,
    ) -> zbus::Result<(Vec<Dict>, String, Vec<Item>)>;
}

pub struct Fixture {
    pub db: Database,
    pub clients: Arc<MemoryClients>,
    /// Every permission.
    pub all: String,
    /// Each call of the change callback: the action recorded, if any.
    pub changed: Arc<Mutex<Vec<Option<i64>>>>,
    pub _service: Connection,
    pub client: Connection,
}

/// A dictionary of string values, plus `extra` of any type.
pub fn dict(pairs: &[(&str, &str)]) -> Dict {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), OwnedVariant::from(Str::from(*v))))
        .collect()
}

pub fn with(mut d: Dict, key: &str, value: OwnedVariant) -> Dict {
    d.insert(key.to_owned(), value);
    d
}

pub fn strings(values: &[&str]) -> OwnedVariant {
    OwnedVariant::try_from(zbus::Variant::from(
        values.iter().map(|v| v.to_string()).collect::<Vec<_>>(),
    ))
    .unwrap()
}

pub fn every() -> Permissions {
    Permissions::of(&[
        Permission::Read,
        Permission::Create,
        Permission::Organise,
        Permission::Areas,
        Permission::Trash,
    ])
}

pub fn fixture_on(db: Database) -> Fixture {
    db.add_tag(&mut Tag::new(uuid(1), "errand", None)).unwrap();
    let clients = Arc::new(MemoryClients::default());
    let all = clients.add("agent", every()).unwrap().as_str().to_owned();
    let changed = Arc::new(Mutex::new(Vec::new()));
    let seen = changed.clone();
    let automation = Automation::new(db.clone(), clients.clone())
        .with_today(|| TODAY)
        .with_changed(move |action| {
            seen.lock().unwrap().push(action);
        });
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
    Fixture {
        db,
        clients,
        all,
        changed,
        _service: service.unwrap(),
        client: client.unwrap(),
    }
}

/// Run both handshakes at once: each side waits for the other.
pub async fn futures_join<A, B>(a: A, b: B) -> (A::Output, B::Output)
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

pub fn fixture() -> Fixture {
    fixture_on(Database::open_in_memory().unwrap())
}

pub fn uuid(n: u128) -> String {
    uuid::Uuid::from_u128(n).to_string()
}

impl Fixture {
    pub fn proxy(&self) -> Automation1Proxy<'_> {
        zbus::block_on(Automation1Proxy::new(&self.client)).unwrap()
    }

    pub fn apply_as(
        &self,
        token: &str,
        changes: Vec<Dict>,
        options: Dict,
    ) -> zbus::Result<Vec<Dict>> {
        zbus::block_on(self.proxy().apply(token, changes, options))
    }

    /// `ApplyAndView`: the batch's results, and `view` as it leaves it.
    pub fn apply_and_view_as(
        &self,
        token: &str,
        changes: Vec<Dict>,
        options: Dict,
        view: &str,
    ) -> zbus::Result<(Vec<Dict>, String, Vec<Item>)> {
        zbus::block_on(self.proxy().apply_and_view(token, changes, options, view))
    }

    pub fn apply(&self, changes: Vec<Dict>) -> zbus::Result<Vec<Dict>> {
        self.apply_as(&self.all, changes, Dict::new())
    }

    pub fn view(&self, name: &str) -> (String, Vec<Item>) {
        zbus::block_on(self.proxy().get_view(&self.all, name)).unwrap()
    }

    pub fn get(&self, id: &str) -> Item {
        zbus::block_on(self.proxy().get(&self.all, id)).unwrap()
    }

    /// Every view's revision: equal before and after means nothing changed.
    pub fn everything(&self) -> Vec<String> {
        [
            "inbox", "today", "upcoming", "anytime", "someday", "logbook", "trash",
        ]
        .iter()
        .map(|v| self.view(v).0)
        .chain(std::iter::once(format!(
            "{:?}{:?}",
            self.db.list_areas().unwrap(),
            self.db.list_projects().unwrap()
        )))
        .collect()
    }

    /// How many times the change callback was called.
    pub fn changes(&self) -> usize {
        self.changed.lock().unwrap().len()
    }

    /// The action the last batch recorded.
    pub fn last_action(&self) -> i64 {
        self.changed
            .lock()
            .unwrap()
            .last()
            .copied()
            .flatten()
            .expect("an action was recorded")
    }
}

pub fn id_of(result: &[Dict], i: usize) -> String {
    String::try_from(result[i]["id"].try_clone().unwrap()).unwrap()
}

/// The D-Bus error name of a failed call, and its message.
pub fn error<T: std::fmt::Debug>(result: zbus::Result<T>) -> (String, String) {
    match result {
        Err(zbus::Error::MethodError(name, message, _)) => {
            (name.to_string(), message.unwrap_or_default())
        }
        other => panic!("expected a method error, got {other:?}"),
    }
}

pub fn named(result: (String, String), error: &str) -> String {
    assert_eq!(
        result.0,
        format!("io.github.thestephenromano.Matters.Automation1.Error.{error}"),
        "{}",
        result.1
    );
    result.1
}
