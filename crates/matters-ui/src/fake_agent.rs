//! An agent for the QML tests (#204), the `ui-tests` feature only: it
//! calls `Apply` over a real D-Bus connection, peer to peer over a socket
//! pair, on the automation interface the app serves
//! (`crate::service::serve_automation`). So the tests follow an outside
//! change from the call to the window, as an agent's would go.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    #[auto_cxx_name]
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type FakeAgent = super::FakeAgentRust;

        /// Apply `changes`, a JSON list of change dictionaries (strings,
        /// booleans and lists of strings), with client token `token`. As
        /// JSON: the `ids` created, one per change, and the `error`, ""
        /// when there was none.
        #[qinvokable]
        fn apply(self: &FakeAgent, token: &QString, changes: &QString) -> QString;
    }
}

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;

use cxx_qt_lib::QString;
use zbus::{connection, Connection, OwnedVariant};

#[derive(Default)]
pub struct FakeAgentRust;

/// The agent's end of the connection; the app's end serves the interface.
static AGENT: OnceLock<(Connection, Connection)> = OnceLock::new();

fn agent() -> &'static Connection {
    &AGENT
        .get_or_init(|| {
            let (app, agent) = UnixStream::pair().expect("a socket pair");
            let guid = zbus::Guid::generate();
            // Each end's handshake waits for the other's.
            let served = std::thread::spawn(move || {
                zbus::block_on(
                    connection::Builder::unix_stream(app)
                        .server(guid)
                        .p2p()
                        .build(),
                )
            });
            // A call that never returns fails the test instead of hanging
            // it.
            let agent = zbus::block_on(
                connection::Builder::unix_stream(agent)
                    .p2p()
                    .method_timeout(std::time::Duration::from_secs(10))
                    .build(),
            )
            .expect("the agent's end");
            let app = served.join().unwrap().expect("the app's end");
            crate::service::serve_automation(&app, crate::bridge::database())
                .expect("the interface is served");
            (app, agent)
        })
        .1
}

type Dict = HashMap<String, OwnedVariant>;

fn variant(value: &serde_json::Value) -> Result<OwnedVariant, String> {
    use serde_json::Value;
    Ok(match value {
        Value::String(s) => OwnedVariant::from(zbus::Str::from(s.as_str())),
        Value::Bool(b) => OwnedVariant::from(*b),
        Value::Array(items) => {
            let strings: Vec<String> = items
                .iter()
                .map(|i| {
                    i.as_str()
                        .map(str::to_owned)
                        .ok_or("a list holds strings only")
                })
                .collect::<Result<_, _>>()?;
            OwnedVariant::try_from(zbus::Variant::from(strings)).map_err(|e| e.to_string())?
        }
        other => return Err(format!("no D-Bus value for {other}")),
    })
}

fn changes(json: &str) -> Result<Vec<Dict>, String> {
    let list: Vec<serde_json::Map<String, serde_json::Value>> =
        serde_json::from_str(json).map_err(|e| e.to_string())?;
    list.iter()
        .map(|change| {
            change
                .iter()
                .map(|(k, v)| Ok((k.clone(), variant(v)?)))
                .collect()
        })
        .collect()
}

impl qobject::FakeAgent {
    pub fn apply(&self, token: &QString, changes_json: &QString) -> QString {
        let outcome = changes(&String::from(changes_json)).and_then(|changes| {
            let reply = zbus::block_on(agent().call_method(
                None::<&str>,
                matters_automation::OBJECT_PATH,
                Some(matters_automation::INTERFACE),
                "Apply",
                &(String::from(token), changes, Dict::new()),
            ))
            .map_err(|e| e.to_string())?;
            let made: Vec<Dict> = reply.body().deserialize().map_err(|e| e.to_string())?;
            Ok(made
                .into_iter()
                .map(|d| {
                    d.get("id")
                        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>())
        });
        let json = match outcome {
            Ok(ids) => serde_json::json!({ "ids": ids, "error": "" }),
            Err(error) => serde_json::json!({ "ids": [], "error": error }),
        };
        QString::from(json.to_string().as_str())
    }
}
