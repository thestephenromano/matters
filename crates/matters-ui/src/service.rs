//! Matters on the session bus (#203): one instance, started on demand.
//!
//! The app owns its ID as a bus name ([`BUS_NAME`]) and serves two
//! interfaces:
//! - **`org.freedesktop.Application`**, the standard one GApplication
//!   implements and `DBusActivatable` desktop entries use: `Activate` shows
//!   and raises the window, `Open` does the same until `matters://` links
//!   arrive (#69), and `ActivateAction` is not supported.
//! - **The automation interface** (`matters_automation`).
//!
//! Starting Matters while it is already running hands over to the running
//! instance: the new process asks it to `Activate` and exits. A D-Bus call
//! while Matters is closed starts it with [`SERVICE_FLAG`] and no window;
//! that instance quits once nothing has called it for [`IDLE_EXIT`], unless a
//! window is open or sync is on (decided on #203). Without a session bus the
//! app runs as before, alone and unreachable.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use matters_automation::{Automation, Clients, DbClients, MemoryClients, BUS_NAME, OBJECT_PATH};
use matters_core::calendar::{events_by_day, Event};
use matters_core::{CalendarSettings, Database};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::{interface, Connection, OwnedVariant, Variant};

/// The flag a D-Bus service file starts the app with: no window. The name is
/// GApplication's, which desktops already use for `DBusActivatable` apps.
pub const SERVICE_FLAG: &str = "--gapplication-service";

/// How long an instance started by a call stays up after the last one. Long
/// enough that a burst of calls (an agent planning the day, a script) starts
/// Qt once, short enough not to hold a Qt process all day.
pub const IDLE_EXIT: Duration = Duration::from_secs(5 * 60);

/// Where `org.freedesktop.Application` is served: the bus name as a path.
pub const APP_PATH: &str = "/io/github/thestephenromano/Matters";

/// Milliseconds since the Unix epoch of the last call to either interface,
/// or of startup.
static LAST_CALL: AtomicI64 = AtomicI64::new(0);

/// Started with [`SERVICE_FLAG`].
static BACKGROUND: AtomicBool = AtomicBool::new(false);

/// Record how the app was started, before the window loads.
pub fn set_started_in_background(background: bool) {
    BACKGROUND.store(background, Ordering::SeqCst);
}

pub fn started_in_background() -> bool {
    BACKGROUND.load(Ordering::SeqCst)
}

/// What `Activate` does: set by the controller once the window exists.
static ACTIVATE_LISTENER: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn touch() {
    LAST_CALL.store(now_ms(), Ordering::SeqCst);
}

/// What a change made over the interface does: set by the controller,
/// which reloads its lists as it does when sync receives changes, and
/// offers to undo the action recorded (#204), if any.
type ChangedListener = Box<dyn Fn(Option<i64>) + Send>;
static CHANGED_LISTENER: Mutex<Option<ChangedListener>> = Mutex::new(None);

/// Route changes made over the interface to the window, from any thread:
/// the listener is given the number of the action the record keeps.
pub fn on_changed(listener: ChangedListener) {
    *CHANGED_LISTENER.lock().unwrap_or_else(|e| e.into_inner()) = Some(listener);
}

fn changed(action: Option<i64>) {
    if let Some(listener) = CHANGED_LISTENER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        listener(action);
    }
}

/// Route `Activate` to the window, from any thread.
pub fn on_activate(listener: Box<dyn Fn() + Send>) {
    *ACTIVATE_LISTENER.lock().unwrap_or_else(|e| e.into_inner()) = Some(listener);
}

fn activate() {
    touch();
    if let Some(listener) = ACTIVATE_LISTENER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        listener();
    }
}

/// Whether an instance with no window should quit now: nothing has called it
/// for [`IDLE_EXIT`] and sync is off.
pub fn idle_expired(sync_on: bool) -> bool {
    idle_expired_at(now_ms(), LAST_CALL.load(Ordering::SeqCst), sync_on)
}

fn idle_expired_at(now: i64, last_call: i64, sync_on: bool) -> bool {
    !sync_on && now.saturating_sub(last_call) >= IDLE_EXIT.as_millis() as i64
}

/// `org.freedesktop.Application`.
pub struct DesktopApp;

#[interface(interface = "org.freedesktop.Application")]
impl DesktopApp {
    fn activate(&self, _platform_data: HashMap<String, OwnedVariant>) {
        activate();
    }

    /// Links (`matters://`, #69) are not handled yet: show the window.
    fn open(&self, _uris: Vec<String>, _platform_data: HashMap<String, OwnedVariant>) {
        activate();
    }

    fn activate_action(
        &self,
        action_name: String,
        _parameter: Vec<OwnedVariant>,
        _platform_data: HashMap<String, OwnedVariant>,
    ) -> zbus::fdo::Result<()> {
        touch();
        Err(zbus::fdo::Error::NotSupported(format!(
            "Matters has no action {action_name:?}"
        )))
    }
}

/// How this process starts.
pub enum Claim {
    /// This is the instance. Keep the connection (if there is a bus) for as
    /// long as the app runs.
    Primary(Option<Connection>),
    /// Another instance was running and has been asked to show its window
    /// (unless this start was a [`SERVICE_FLAG`] one); exit.
    Running,
}

/// Claim the bus name on the session bus, or hand over to the instance that
/// holds it.
pub fn claim(background: bool) -> Claim {
    touch();
    match zbus::block_on(claim_on(None, background)) {
        Ok(claim) => claim,
        Err(err) => {
            eprintln!("matters: not on the session bus, so not reachable by other programs: {err}");
            Claim::Primary(None)
        }
    }
}

/// [`claim`] on the bus at `address`, or the session bus.
pub async fn claim_on(address: Option<&str>, background: bool) -> zbus::Result<Claim> {
    let builder = match address {
        Some(address) => zbus::connection::Builder::address(address),
        None => zbus::connection::Builder::session(),
    };
    // Served before the name is owned, so no call can arrive first.
    let conn = builder.serve_at(APP_PATH, DesktopApp).build().await?;
    // zbus reports another owner, with DO_NOT_QUEUE, as `NameTaken`.
    match conn
        .request_name_with_flags(BUS_NAME, RequestNameFlags::DO_NOT_QUEUE)
        .await
    {
        Ok(RequestNameReply::PrimaryOwner) => return Ok(Claim::Primary(Some(conn))),
        Ok(_) | Err(zbus::Error::NameTaken) => {}
        Err(err) => return Err(err),
    }
    if !background {
        let platform_data: HashMap<String, Variant> = HashMap::new();
        conn.call_method(
            Some(BUS_NAME),
            APP_PATH,
            Some("org.freedesktop.Application"),
            "Activate",
            &(platform_data,),
        )
        .await?;
    }
    Ok(Claim::Running)
}

/// How long after the interface starts serving a call waits for the
/// window's first calendar read (decided on #205). The call that started
/// Matters can come before it; later ones never wait.
pub const FIRST_READ_WAIT: Duration = Duration::from_secs(3);

/// When the automation interface started serving.
static SERVED_AT: OnceLock<Instant> = OnceLock::new();

/// Today's calendar events for the automation interface: those the window
/// shows, from its own reader and the user's calendar choices, never a
/// second reader. Waits for the first read until [`FIRST_READ_WAIT`] after
/// serving started; without one, why there are none.
fn today_events(today: jiff::civil::Date) -> Result<Vec<Event>, String> {
    let deadline = *SERVED_AT.get_or_init(Instant::now) + FIRST_READ_WAIT;
    events_shown(
        &crate::calendar::wait_for_read(deadline),
        &crate::bridge::calendar_settings(),
        today,
    )
}

/// The events of `today` that `read` holds and `shown` shows, or why
/// there are none.
fn events_shown(
    read: &crate::calendar::Snapshot,
    shown: &CalendarSettings,
    today: jiff::civil::Date,
) -> Result<Vec<Event>, String> {
    if !shown.show_events {
        return Err("calendar events are turned off in Matters' preferences".into());
    }
    if let Some(problem) = &read.problem {
        return Err(format!("calendar events could not be read: {problem}"));
    }
    let tomorrow = today.tomorrow().map_err(|e| e.to_string())?;
    match read.window {
        Some((from, until)) if from <= today && tomorrow <= until => {}
        _ => return Err("calendar events have not been read yet".into()),
    }
    let shown: Vec<Event> = read
        .events
        .iter()
        .filter(|e| shown.shows(&e.calendar_id))
        .cloned()
        .collect();
    Ok(events_by_day(&shown, today, tomorrow)
        .remove(&today)
        .unwrap_or_default()
        .into_iter()
        .map(|day| day.event)
        .collect())
}

/// Serve the automation interface over the app's database, to the clients
/// this device allows (#200). A new install allows none over D-Bus: agent
/// access is off until the user allows a client in preferences. If the
/// clients can't be read, none is allowed.
pub fn serve_automation(conn: &Connection, db: Database) -> zbus::Result<()> {
    let clients: Arc<dyn Clients> = match DbClients::open(db.clone()) {
        Ok(clients) => Arc::new(clients),
        Err(err) => {
            eprintln!("matters: automation clients could not be read, so none is allowed: {err}");
            Arc::new(MemoryClients::default())
        }
    };
    SERVED_AT.get_or_init(Instant::now);
    let automation = Automation::new(db, clients)
        .with_activity(touch)
        .with_changed(changed)
        .with_events(Box::new(today_events));
    zbus::block_on(conn.object_server().at(OBJECT_PATH, automation))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_instance_quits_after_the_idle_period_unless_sync_is_on() {
        let period = IDLE_EXIT.as_millis() as i64;
        assert!(!idle_expired_at(1_000 + period - 1, 1_000, false));
        assert!(idle_expired_at(1_000 + period, 1_000, false));
        assert!(!idle_expired_at(1_000 + period * 10, 1_000, true));
        // A clock that went back never makes it quit early.
        assert!(!idle_expired_at(0, 1_000, false));
    }

    fn event(id: &str, calendar: &str, from: (i16, i8, i8), to: (i16, i8, i8)) -> Event {
        let at = |(y, m, d): (i16, i8, i8)| jiff::civil::date(y, m, d).at(9, 0, 0, 0);
        Event {
            id: id.into(),
            calendar_id: calendar.into(),
            title: id.into(),
            start: at(from),
            end: at(to),
            all_day: false,
        }
    }

    #[test]
    fn the_interface_gets_the_events_the_window_shows_today_or_why_not() {
        let today = jiff::civil::date(2026, 11, 30);
        let read = crate::calendar::Snapshot {
            calendars: Vec::new(),
            events: vec![
                event("today", "work", (2026, 11, 30), (2026, 11, 30)),
                event("hidden", "home", (2026, 11, 30), (2026, 11, 30)),
                event("tomorrow", "work", (2026, 12, 1), (2026, 12, 1)),
                event("trip", "work", (2026, 11, 29), (2026, 12, 2)),
            ],
            problem: None,
            window: Some((today, jiff::civil::date(2026, 12, 15))),
        };
        let shown = CalendarSettings {
            show_events: true,
            hidden: vec!["home".into()],
        };
        let ids = |events: Vec<Event>| events.into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(
            ids(events_shown(&read, &shown, today).unwrap()),
            ["trip", "today"],
            "today's, of the calendars shown, those lasting days included, in the window's order"
        );

        let off = CalendarSettings {
            show_events: false,
            ..shown.clone()
        };
        let why = events_shown(&read, &off, today).unwrap_err();
        assert!(why.contains("turned off"), "{why}");
        let failed = crate::calendar::Snapshot {
            problem: Some("no Evolution Data Server".into()),
            ..read.clone()
        };
        let why = events_shown(&failed, &shown, today).unwrap_err();
        assert!(why.contains("no Evolution Data Server"), "{why}");
        for window in [
            None,
            Some((
                jiff::civil::date(2026, 12, 1),
                jiff::civil::date(2026, 12, 9),
            )),
        ] {
            let unread = crate::calendar::Snapshot {
                window,
                ..read.clone()
            };
            let why = events_shown(&unread, &shown, today).unwrap_err();
            assert!(why.contains("not been read"), "{window:?}: {why}");
        }
    }

    /// A private bus daemon for one test, stopped when dropped.
    struct Bus {
        child: std::process::Child,
        address: String,
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn private_bus() -> Bus {
        use std::io::BufRead;
        let mut child = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("dbus-daemon (ci/fedora-deps.sh installs it)");
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        Bus {
            child,
            address: line.trim().to_owned(),
        }
    }

    // One test, so the process-wide listener and clock aren't shared
    // between threads.
    #[test]
    fn a_second_start_hands_over_and_the_first_serves_activation_and_automation() {
        let bus = private_bus();
        let (tx, rx) = std::sync::mpsc::channel();
        on_activate(Box::new(move || {
            let _ = tx.send(());
        }));

        let Claim::Primary(Some(first)) =
            zbus::block_on(claim_on(Some(&bus.address), false)).unwrap()
        else {
            panic!("the first start should own the name");
        };
        let db = Database::open_in_memory().unwrap();
        serve_automation(&first, db).unwrap();

        // A background start while it runs: hands over without showing.
        let started = zbus::block_on(claim_on(Some(&bus.address), true)).unwrap();
        assert!(matches!(started, Claim::Running));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        // A normal start: hands over and the first shows its window.
        let started = zbus::block_on(claim_on(Some(&bus.address), false)).unwrap();
        assert!(matches!(started, Claim::Running));
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the running instance was asked to activate");

        // The automation interface answers on the name, and a new install
        // allows no client.
        let caller =
            zbus::block_on(zbus::connection::Builder::address(bus.address.as_str()).build())
                .unwrap();
        LAST_CALL.store(0, Ordering::SeqCst);
        let reply = zbus::block_on(caller.call_method(
            Some(BUS_NAME),
            OBJECT_PATH,
            Some(matters_automation::INTERFACE),
            "GetView",
            &("", "today"),
        ));
        match reply {
            Err(zbus::Error::MethodError(name, _, _)) => assert_eq!(
                name.as_str(),
                "io.github.thestephenromano.Matters.Automation1.Error.UnknownToken"
            ),
            other => panic!("{other:?}"),
        }
        // That call counted as activity.
        assert!(!idle_expired(false));

        let refused = zbus::block_on(caller.call_method(
            Some(BUS_NAME),
            APP_PATH,
            Some("org.freedesktop.Application"),
            "ActivateAction",
            &(
                "quit",
                Vec::<Variant>::new(),
                HashMap::<String, Variant>::new(),
            ),
        ));
        let refused = format!("{:?}", refused.expect_err("no actions are supported"));
        assert!(refused.contains("NotSupported"), "{refused}");
        drop(first);
    }
}
