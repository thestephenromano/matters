//! What the creating tools take (#206), and the `Apply` changes each call
//! becomes: all of a call's items in one batch, so they are added together
//! and undone together. The app parses dates, checks places and makes new
//! tags; nothing here does.

use std::collections::HashMap;

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use zbus::Variant;

/// One `Apply` change: its `op` and arguments.
pub type Change = HashMap<String, Variant<'static>>;

/// Where a new task goes. Without any, it goes to the Inbox.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewTask {
    pub title: String,
    #[serde(default)]
    pub notes: Option<String>,
    /// An area's ID, for a task in an area outside any project.
    #[serde(default)]
    pub area_id: Option<String>,
    /// A project's ID, for a task in a project.
    #[serde(default)]
    pub project_id: Option<String>,
    /// One of the project's headings, with `project_id`.
    #[serde(default)]
    pub heading_id: Option<String>,
    /// When to do it, as typed in the When field: `today`, `this evening`,
    /// `someday`, a date such as `2026-12-01`, or a phrase such as
    /// `tomorrow`, `fri` or `in 3 days`.
    #[serde(default)]
    pub when: Option<String>,
    /// The day it is due, as `when` takes days.
    #[serde(default)]
    pub deadline: Option<String>,
    /// A time to be reminded on its day, such as `9:30`, `9pm` or `noon`.
    /// A task with no date is scheduled for today.
    #[serde(default)]
    pub reminder: Option<String>,
    /// Tag names. A name no tag has yet makes a new tag.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Checklist item titles, in order.
    #[serde(default)]
    pub checklist: Vec<String>,
    /// Make it repeat.
    #[serde(default)]
    pub repeat: Option<Repeat>,
}

/// A repeat rule. It starts on the task's date, or today for a task with
/// none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Repeat {
    /// Every this many days, weeks, months or years: 1 to 999.
    #[serde(default = "one")]
    pub every: u16,
    pub frequency: Frequency,
    /// Repeat `every` units after each one is completed, rather than on
    /// a schedule; `frequency` then gives only the unit.
    #[serde(default)]
    pub after_completion: bool,
    /// The last day it may repeat on, as `deadline` takes days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// How many times it happens in all, at least 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

fn one() -> u16 {
    1
}

/// What a rule repeats on. Days of the week are 1 (Monday) to 7 (Sunday).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Frequency {
    Daily,
    /// On these days of the week.
    Weekly {
        days: Vec<i8>,
    },
    /// On this day of the month, 1 to 31, or -1 for the last.
    MonthlyOnDay {
        day: i8,
    },
    /// On the `nth` (1 to 5, or -1 for the last) `weekday` of the month.
    MonthlyOnWeekday {
        nth: i8,
        weekday: i8,
    },
    /// On this day of the year.
    Yearly {
        month: i8,
        day: i8,
    },
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    pub title: String,
    #[serde(default)]
    pub notes: Option<String>,
    /// The area's ID; without one the project is in no area.
    #[serde(default)]
    pub area_id: Option<String>,
    /// As for a task: `today`, `this evening`, `someday`, a date or a
    /// phrase.
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default)]
    pub deadline: Option<String>,
    /// Tag names. A name no tag has yet makes a new tag.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Its first headings' titles, in order.
    #[serde(default)]
    pub headings: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewHeading {
    /// The project's ID.
    pub project_id: String,
    pub title: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddTasks {
    /// The tasks, added together as one step the user can undo.
    pub tasks: Vec<NewTask>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddProjects {
    /// The projects, added together with their headings as one step the
    /// user can undo.
    pub projects: Vec<NewProject>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddHeadings {
    /// The headings, added together as one step the user can undo.
    pub headings: Vec<NewHeading>,
}

/// What `add_task` and `add_heading` made: one ID per item, in order.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct AddedOut {
    pub ids: Vec<String>,
}

/// What `add_project` made, one entry per project, in order.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ProjectsAddedOut {
    pub projects: Vec<AddedProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct AddedProject {
    pub id: String,
    /// Its headings' IDs, in order.
    pub heading_ids: Vec<String>,
}

/// A change with `op` and the text arguments given.
pub(crate) fn change(op: &str, args: &[(&str, Option<&String>)]) -> Change {
    let mut change = Change::from([("op".to_owned(), Variant::from(op.to_owned()))]);
    for (key, value) in args {
        if let Some(value) = value {
            change.insert((*key).to_owned(), Variant::from((*value).clone()));
        }
    }
    change
}

/// Add list argument `key`, unless it is empty.
fn list(mut change: Change, key: &str, values: &[String]) -> Change {
    if !values.is_empty() {
        change.insert(key.to_owned(), Variant::from(values.to_vec()));
    }
    change
}

pub(crate) fn nothing(what: &str) -> Result<(), String> {
    Err(format!("give at least one {what}"))
}

/// `add_task`'s changes: one per task.
pub fn task_changes(tasks: &[NewTask]) -> Result<Vec<Change>, String> {
    if tasks.is_empty() {
        nothing("task")?;
    }
    tasks
        .iter()
        .map(|t| {
            let repeat = t
                .repeat
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| e.to_string())?;
            let c = change(
                "create_task",
                &[
                    ("title", Some(&t.title)),
                    ("notes", t.notes.as_ref()),
                    ("area_id", t.area_id.as_ref()),
                    ("project_id", t.project_id.as_ref()),
                    ("heading_id", t.heading_id.as_ref()),
                    ("when", t.when.as_ref()),
                    ("deadline", t.deadline.as_ref()),
                    ("reminder", t.reminder.as_ref()),
                    ("repeat", repeat.as_ref()),
                ],
            );
            Ok(list(list(c, "tags", &t.tags), "checklist", &t.checklist))
        })
        .collect()
}

/// `add_project`'s changes: each project, then its headings, named by a
/// ref to the project made just before.
pub fn project_changes(projects: &[NewProject]) -> Result<Vec<Change>, String> {
    if projects.is_empty() {
        nothing("project")?;
    }
    let mut changes = Vec::new();
    for (i, p) in projects.iter().enumerate() {
        let reference = format!("p{i}");
        // Its headings name it by this ref.
        let named = (!p.headings.is_empty()).then_some(&reference);
        changes.push(list(
            change(
                "create_project",
                &[
                    ("title", Some(&p.title)),
                    ("notes", p.notes.as_ref()),
                    ("area_id", p.area_id.as_ref()),
                    ("when", p.when.as_ref()),
                    ("deadline", p.deadline.as_ref()),
                    ("ref", named),
                ],
            ),
            "tags",
            &p.tags,
        ));
        let project = format!("ref:{reference}");
        for title in &p.headings {
            changes.push(change(
                "create_heading",
                &[("project_id", Some(&project)), ("title", Some(title))],
            ));
        }
    }
    Ok(changes)
}

/// `add_heading`'s changes: one per heading.
pub fn heading_changes(headings: &[NewHeading]) -> Result<Vec<Change>, String> {
    if headings.is_empty() {
        nothing("heading")?;
    }
    Ok(headings
        .iter()
        .map(|h| {
            change(
                "create_heading",
                &[
                    ("project_id", Some(&h.project_id)),
                    ("title", Some(&h.title)),
                ],
            )
        })
        .collect())
}

/// `add_project`'s answer: `ids`, one per change of
/// [`project_changes`]`(projects)`, regrouped by project.
pub fn projects_added(projects: &[NewProject], ids: Vec<String>) -> ProjectsAddedOut {
    let mut ids = ids.into_iter();
    ProjectsAddedOut {
        projects: projects
            .iter()
            .map(|p| AddedProject {
                id: ids.next().unwrap_or_default(),
                heading_ids: ids.by_ref().take(p.headings.len()).collect(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(change: &Change, key: &str) -> Option<String> {
        change.get(key).map(|v| match v {
            Variant::Str(s) => s.to_string(),
            other => format!("{other:?}"),
        })
    }

    #[test]
    fn a_task_becomes_one_change_with_only_the_fields_given() {
        let changes = task_changes(&[NewTask {
            title: "Water".into(),
            project_id: Some("p".into()),
            heading_id: Some("h".into()),
            checklist: vec!["Ferns".into()],
            repeat: Some(Repeat {
                every: 2,
                frequency: Frequency::MonthlyOnWeekday {
                    nth: -1,
                    weekday: 5,
                },
                after_completion: false,
                until: None,
                count: Some(3),
            }),
            ..NewTask::default()
        }])
        .unwrap();
        assert_eq!(changes.len(), 1);
        let c = &changes[0];
        let mut keys: Vec<&str> = c.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "checklist",
                "heading_id",
                "op",
                "project_id",
                "repeat",
                "title"
            ]
        );
        assert_eq!(text(c, "op").as_deref(), Some("create_task"));
        let rule: serde_json::Value = serde_json::from_str(&text(c, "repeat").unwrap()).unwrap();
        assert_eq!(
            rule,
            serde_json::json!({
                "every": 2,
                "frequency": {"kind": "monthly_on_weekday", "nth": -1, "weekday": 5},
                "after_completion": false,
                "count": 3
            })
        );
    }

    #[test]
    fn a_project_s_headings_follow_it_by_ref_and_ids_regroup() {
        let projects = [
            NewProject {
                title: "A".into(),
                headings: vec!["One".into(), "Two".into()],
                ..NewProject::default()
            },
            NewProject {
                title: "B".into(),
                ..NewProject::default()
            },
        ];
        let changes = project_changes(&projects).unwrap();
        let ops: Vec<String> = changes.iter().map(|c| text(c, "op").unwrap()).collect();
        assert_eq!(
            ops,
            [
                "create_project",
                "create_heading",
                "create_heading",
                "create_project"
            ]
        );
        assert_eq!(text(&changes[0], "ref").as_deref(), Some("p0"));
        assert_eq!(text(&changes[2], "project_id").as_deref(), Some("ref:p0"));
        assert_eq!(text(&changes[3], "ref"), None);

        let ids = ["a", "1", "2", "b"].map(String::from).to_vec();
        assert_eq!(
            projects_added(&projects, ids),
            ProjectsAddedOut {
                projects: vec![
                    AddedProject {
                        id: "a".into(),
                        heading_ids: vec!["1".into(), "2".into()]
                    },
                    AddedProject {
                        id: "b".into(),
                        heading_ids: vec![]
                    },
                ]
            }
        );
    }

    #[test]
    fn a_call_with_nothing_to_add_is_refused() {
        assert!(task_changes(&[]).is_err());
        assert!(project_changes(&[]).is_err());
        assert!(heading_changes(&[]).is_err());
    }
}
