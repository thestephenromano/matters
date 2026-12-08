//! The app's automation interface, as a caller sees it
//! (docs/AUTOMATION.md). A call to the bus name starts Matters with no
//! window when it is closed (D-Bus activation).

use std::collections::HashMap;

use matters_automation::Item;
use zbus::{OwnedVariant, Variant};

#[zbus::proxy(
    interface = "io.github.thestephenromano.Matters.Automation1",
    default_service = "io.github.thestephenromano.Matters",
    default_path = "/io/github/thestephenromano/Matters/Automation"
)]
pub trait Automation1 {
    fn get_view(&self, token: &str, view: &str) -> zbus::Result<(String, Vec<Item>)>;
    fn get_view_with_tag(
        &self,
        token: &str,
        view: &str,
        tag: &str,
    ) -> zbus::Result<(String, Vec<Item>)>;
    fn calendar_state(&self, token: &str) -> zbus::Result<(bool, String)>;
    fn find(&self, token: &str, query: &str) -> zbus::Result<Vec<Item>>;
    fn get(&self, token: &str, id: &str) -> zbus::Result<Item>;
    fn apply(
        &self,
        token: &str,
        changes: Vec<HashMap<String, Variant<'_>>>,
        options: HashMap<String, Variant<'_>>,
    ) -> zbus::Result<Vec<HashMap<String, OwnedVariant>>>;
    fn apply_and_view(
        &self,
        token: &str,
        changes: Vec<HashMap<String, Variant<'_>>>,
        options: HashMap<String, Variant<'_>>,
        view: &str,
    ) -> zbus::Result<(Vec<HashMap<String, OwnedVariant>>, String, Vec<Item>)>;
}

/// The IDs `Apply` gave, one per change; an error if a change that should
/// have made something came back without an ID.
pub fn made(answer: Vec<HashMap<String, OwnedVariant>>) -> Result<Vec<String>, String> {
    answer
        .into_iter()
        .map(|made| {
            made.get("id")
                .and_then(|id| id.downcast_ref::<String>().ok())
                .ok_or_else(|| "Matters gave no ID for an item it was asked to add".to_owned())
        })
        .collect()
}

/// The IDs `Apply` gave, one per change: `""` for a change that made
/// nothing.
pub fn ids(answer: Vec<HashMap<String, OwnedVariant>>) -> Vec<String> {
    answer
        .into_iter()
        .map(|made| {
            made.get("id")
                .and_then(|id| id.downcast_ref::<String>().ok())
                .unwrap_or_default()
        })
        .collect()
}

/// What an MCP client's model is told when a call fails: the app's own
/// reason, and what the user can do about it.
pub fn describe(err: &zbus::Error) -> String {
    use zbus::fdo::Error as Bus;
    match err {
        zbus::Error::MethodError(name, message, _) => {
            let message = message.as_deref().unwrap_or("no reason given");
            match name.rsplit('.').next().unwrap_or_default() {
                "UnknownToken" => format!(
                    "Matters doesn't know this client's token ({message}). In Matters, \
                     allow the client under Preferences → Manage Agents and Tools…, then \
                     put its token in MATTERS_TOKEN in the MCP client's configuration."
                ),
                kind => format!("Matters refused the call ({kind}): {message}"),
            }
        }
        // The bus's own errors: Matters isn't installed where the bus can
        // start it, or failed to start.
        zbus::Error::FDO(bus) => match bus.as_ref() {
            Bus::ServiceUnknown(why)
            | Bus::NameHasNoOwner(why)
            | Bus::SpawnExecFailed(why)
            | Bus::SpawnChildExited(why)
            | Bus::SpawnFailed(why)
            | Bus::SpawnFailedToSetup(why) => {
                format!("Matters could not be started over D-Bus ({why}). Is Matters installed?")
            }
            other => format!("Matters could not be reached over D-Bus: {other}"),
        },
        other => format!("Matters could not be reached over D-Bus: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::proxy::Defaults;

    #[test]
    fn a_failure_says_what_the_user_can_do() {
        let refused = |name: &str, message: &str| {
            describe(&zbus::Error::MethodError(
                zbus::names::OwnedErrorName::try_from(name).unwrap(),
                Some(message.to_owned()),
                zbus::message::Message::method_call("/", "M")
                    .build(&())
                    .unwrap(),
            ))
        };
        let unknown = refused(
            "io.github.thestephenromano.Matters.Automation1.Error.UnknownToken",
            "no client has this token",
        );
        assert!(unknown.contains("no client has this token"), "{unknown}");
        assert!(unknown.contains("MATTERS_TOKEN"), "{unknown}");
        let denied = refused(
            "io.github.thestephenromano.Matters.Automation1.Error.PermissionDenied",
            "needs Read",
        );
        assert_eq!(
            denied,
            "Matters refused the call (PermissionDenied): needs Read"
        );
        let missing = describe(&zbus::Error::FDO(Box::new(
            zbus::fdo::Error::ServiceUnknown("no such name".into()),
        )));
        assert!(missing.contains("Is Matters installed?"), "{missing}");
        let other = describe(&zbus::Error::FDO(Box::new(zbus::fdo::Error::NoReply(
            "timed out".into(),
        ))));
        assert!(other.contains("could not be reached"), "{other}");
    }

    #[test]
    fn the_proxy_names_the_interface_the_app_serves() {
        assert_eq!(
            Automation1Proxy::INTERFACE.as_ref().map(|i| i.as_str()),
            Some(matters_automation::INTERFACE)
        );
        assert_eq!(
            Automation1Proxy::DESTINATION.as_ref().map(|d| d.as_str()),
            Some(matters_automation::BUS_NAME)
        );
        assert_eq!(
            Automation1Proxy::PATH.as_ref().map(|p| p.as_str()),
            Some(matters_automation::OBJECT_PATH)
        );
    }
}
