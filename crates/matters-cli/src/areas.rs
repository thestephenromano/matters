//! The area tools (#208): adding areas, renaming and tagging them. Each
//! call's items are one `Apply` batch, one step the user can undo. Areas
//! are ordered with `reorder`, and projects filed in them with
//! `update_projects`.
//!
//! Every change to an area needs the client's Areas permission, which the
//! app checks; the Links client never has it, whatever it was allowed.

use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use zbus::Variant;

use crate::create::{change, nothing, Change};
use crate::organise::{tags, Batch, IfUnchanged};

/// A new area, last in the sidebar.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewArea {
    pub title: String,
    /// Tags' names to give it. A name no tag has yet makes a new tag.
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddAreas {
    /// The areas, added together as one step the user can undo.
    pub areas: Vec<NewArea>,
}

/// Changes to one area. Only what is given changes.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AreaEdit {
    /// The area's ID, from `find` or `get`.
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Existing tags' names to give it.
    #[serde(default)]
    pub add_tags: Vec<String>,
    /// Tags' names to take off it.
    #[serde(default)]
    pub remove_tags: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAreas {
    /// The areas and their changes, made together as one step the user
    /// can undo.
    pub areas: Vec<AreaEdit>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

/// `add_area`'s changes: one per area, with its tags.
pub fn add_changes(areas: &[NewArea]) -> Result<Vec<Change>, String> {
    if areas.is_empty() {
        nothing("area")?;
    }
    Ok(areas
        .iter()
        .map(|a| {
            let mut c = change("create_area", &[("title", Some(&a.title))]);
            if !a.tags.is_empty() {
                c.insert("tags".to_owned(), Variant::from(a.tags.clone()));
            }
            c
        })
        .collect())
}

/// `update_areas`' changes: for each area, its title, then its tags.
pub fn update_changes(areas: &[AreaEdit]) -> Result<Batch, String> {
    if areas.is_empty() {
        nothing("area")?;
    }
    let mut batch = Batch::default();
    for (i, a) in areas.iter().enumerate() {
        let label = format!("areas[{i}] ({})", a.id);
        let start = batch.changes.len();
        if let Some(title) = &a.title {
            batch.push(
                &label,
                change(
                    "rename_area",
                    &[("id", Some(&a.id)), ("title", Some(title))],
                ),
            );
        }
        tags(&mut batch, &label, &a.id, &a.add_tags, &a.remove_tags);
        if batch.changes.len() == start {
            return Err(format!("{label}: nothing to change"));
        }
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(c: &Change) -> String {
        match c.get("op") {
            Some(Variant::Str(s)) => s.to_string(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn an_area_is_renamed_then_tagged_and_a_new_one_carries_its_tags() {
        let batch = update_changes(&[AreaEdit {
            id: "a".into(),
            title: Some("House".into()),
            add_tags: vec!["Home".into()],
            remove_tags: vec!["Work".into()],
        }])
        .unwrap();
        let ops: Vec<String> = batch.changes.iter().map(op).collect();
        assert_eq!(ops, ["rename_area", "tag", "untag"]);
        assert!(batch.items.iter().all(|i| i == "areas[0] (a)"));

        let added = add_changes(&[
            NewArea {
                title: "Home".into(),
                tags: vec!["Family".into()],
            },
            NewArea {
                title: "Work".into(),
                tags: Vec::new(),
            },
        ])
        .unwrap();
        assert!(matches!(added[0].get("tags"), Some(Variant::Array(_))));
        assert!(!added[1].contains_key("tags"));
    }

    #[test]
    fn an_area_with_nothing_to_change_or_no_areas_is_refused() {
        let nothing = update_changes(&[AreaEdit {
            id: "a".into(),
            ..AreaEdit::default()
        }]);
        assert_eq!(nothing.unwrap_err(), "areas[0] (a): nothing to change");
        assert!(update_changes(&[]).is_err());
        assert!(add_changes(&[]).is_err());
    }
}
