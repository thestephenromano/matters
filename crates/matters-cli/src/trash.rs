//! The Trash tools (#209): moving tasks, projects and areas to the Trash
//! and putting them back, and deleting headings and checklist items, which
//! have no Trash. These are the window's own recoverable actions, and each
//! call's items are one `Apply` batch, one step the user can undo.
//!
//! Every tool here declares MCP's destructive hint, so the client asks the
//! user before running it. None empties the Trash or deletes a task,
//! project or area for good: the interface has no way to, and that stays
//! with the user, in the window.

use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;

use crate::create::{change, nothing};
use crate::organise::{Batch, IfUnchanged};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrashItems {
    /// Tasks', projects' and areas' IDs. A project goes with its headings
    /// and tasks, an area with its projects and tasks, as in the window.
    /// Moving an area needs the Areas permission too.
    pub ids: Vec<String>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PutBackItems {
    /// IDs of tasks, projects and areas in the Trash, from `show_view` on
    /// `trash` or from `get`. Each goes back exactly where it was, with
    /// what went to the Trash with it; what was trashed on its own before
    /// stays there.
    pub ids: Vec<String>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteHeadings {
    /// Headings' IDs, from `get` on their project. The tasks under each
    /// stay in the project, above its headings.
    pub ids: Vec<String>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteChecklistItems {
    /// Checklist items' IDs, from `get` on their task.
    pub ids: Vec<String>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

/// One `op` change per ID, each named by its place in `ids`.
pub fn changes(op: &str, what: &str, ids: &[String]) -> Result<Batch, String> {
    if ids.is_empty() {
        nothing(what)?;
    }
    let mut batch = Batch::default();
    for (i, id) in ids.iter().enumerate() {
        batch.push(&format!("ids[{i}] ({id})"), change(op, &[("id", Some(id))]));
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::Variant;

    #[test]
    fn each_id_is_one_change_named_by_its_place() {
        let batch = changes("restore", "item", &["a".into(), "b".into()]).unwrap();
        assert_eq!(batch.items, ["ids[0] (a)", "ids[1] (b)"]);
        assert!(batch
            .changes
            .iter()
            .all(|c| matches!(c.get("op"), Some(Variant::Str(op)) if op.as_str() == "restore")));
        assert_eq!(
            changes("delete", "heading", &[]).unwrap_err(),
            "give at least one heading"
        );
    }
}
