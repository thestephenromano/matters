//! What the organising tools take (#207), and the `Apply` changes each call
//! becomes: all of a call's items in one batch, so they change together
//! and are undone together. The app parses dates, checks places and
//! applies the window's rules; nothing here does.

use std::collections::HashMap;

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use zbus::Variant;

use crate::create::{change, nothing, Change, Repeat};

/// The view the changes were planned from, as `show_view` gave it. If the
/// view has changed since, nothing is changed and the call says so: read
/// it again and plan afresh.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IfUnchanged {
    /// `view` as `show_view` returned it, such as `today` or
    /// `project:<id>`.
    pub view: String,
    /// `revision` as `show_view` returned it.
    pub revision: String,
}

/// Where a task moves to.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "place", rename_all = "snake_case", deny_unknown_fields)]
pub enum Destination {
    /// The Inbox, out of any area or project.
    Inbox,
    /// An area, outside its projects.
    Area { id: String },
    /// A project, under one of its headings or above them.
    Project {
        id: String,
        #[serde(default)]
        heading_id: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Complete it. A repeating task makes its next occurrence, as in the
    /// window.
    Completed,
    /// Reopen a completed or canceled task.
    Open,
}

/// Changes to one task. Only what is given changes.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskEdit {
    /// The task's ID.
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Its notes, replaced whole; `""` clears them.
    #[serde(default)]
    pub notes: Option<String>,
    /// When to do it, as typed in the When field: `today`, `this evening`,
    /// `someday`, `anytime` (no date), a date such as `2026-12-01`, or a
    /// phrase such as `tomorrow`, `fri` or `in 3 days`.
    #[serde(default)]
    pub when: Option<String>,
    /// The day it is due, as `when` takes days, or `none` to clear it.
    #[serde(default)]
    pub deadline: Option<String>,
    /// A time to be reminded, such as `9:30`, `9pm` or `noon`, or `none`
    /// to clear it. A task with no date is scheduled for today.
    #[serde(default)]
    pub reminder: Option<String>,
    /// A new repeat rule. It starts on the task's date, or today for a task
    /// with none, and keeps the old rule's pause.
    #[serde(default)]
    pub repeat: Option<Repeat>,
    /// Stop it repeating.
    #[serde(default)]
    pub end_repeat: bool,
    /// Pause or resume its repeat.
    #[serde(default)]
    pub repeat_paused: Option<bool>,
    /// Move it.
    #[serde(default)]
    pub move_to: Option<Destination>,
    /// Existing tags' names to give it.
    #[serde(default)]
    pub add_tags: Vec<String>,
    /// Tags' names to take off it.
    #[serde(default)]
    pub remove_tags: Vec<String>,
    /// Titles of checklist items to add at the end of its checklist.
    #[serde(default)]
    pub add_checklist: Vec<String>,
    /// Complete or reopen it. Canceling is `cancel_tasks`.
    #[serde(default)]
    pub status: Option<TaskStatus>,
}

/// Where a project is filed.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "place", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProjectDestination {
    /// An area.
    Area { id: String },
    /// No area.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    /// Reopen a completed or canceled project. Finishing one is
    /// `finish_projects`.
    Open,
}

/// Changes to one project. Only what is given changes.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectEdit {
    /// The project's ID.
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Its notes, replaced whole; `""` clears them.
    #[serde(default)]
    pub notes: Option<String>,
    /// As for a task: `today`, `this evening`, `someday`, `anytime`, a
    /// date or a phrase.
    #[serde(default)]
    pub when: Option<String>,
    /// As `when` takes days, or `none` to clear it.
    #[serde(default)]
    pub deadline: Option<String>,
    /// Existing tags' names to give it.
    #[serde(default)]
    pub add_tags: Vec<String>,
    /// Tags' names to take off it.
    #[serde(default)]
    pub remove_tags: Vec<String>,
    /// File it in an area, or in none.
    #[serde(default)]
    pub move_to: Option<ProjectDestination>,
    #[serde(default)]
    pub status: Option<ProjectStatus>,
}

/// Changes to one heading.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeadingEdit {
    /// The heading's ID, from `get` on its project.
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Move it, with the tasks under it, to the end of this project.
    #[serde(default)]
    pub project_id: Option<String>,
}

/// Changes to one checklist item.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChecklistItemEdit {
    /// The checklist item's ID, from `get` on its task.
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Tick or untick it.
    #[serde(default)]
    pub done: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    Complete,
    Cancel,
}

/// One project to finish.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectFinish {
    /// The project's ID.
    pub id: String,
    /// Complete it, or cancel it.
    pub finish: Finish,
    /// What happens to its open tasks: completed or canceled with it, as
    /// the window asks.
    pub open_tasks: Finish,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTasks {
    /// The tasks and their changes, made together as one step the user can
    /// undo.
    pub tasks: Vec<TaskEdit>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelTasks {
    /// The tasks' IDs, canceled together as one step the user can undo.
    pub ids: Vec<String>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateProjects {
    /// The projects and their changes, made together as one step the user
    /// can undo.
    pub projects: Vec<ProjectEdit>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FinishProjects {
    /// The projects, finished together as one step the user can undo.
    pub projects: Vec<ProjectFinish>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateHeadings {
    /// The headings and their changes, made together as one step the user
    /// can undo.
    pub headings: Vec<HeadingEdit>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateChecklistItems {
    /// The checklist items and their changes, made together as one step
    /// the user can undo.
    pub items: Vec<ChecklistItemEdit>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reorder {
    /// Items of one kind, in the order they are to follow one another:
    /// tasks of one list, headings of one project, projects of one area
    /// (or of none), the sidebar's areas, or checklist items of one task.
    pub ids: Vec<String>,
    /// For tasks: the list they are ordered in, `inbox`, `today`,
    /// `project:<id>` or `area:<id>`. This Evening is ordered within
    /// `today`.
    #[serde(default)]
    pub view: Option<String>,
    /// The item the first of `ids` comes right after; without it, the
    /// first goes first (for a task in Today, first in its section).
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub if_unchanged: Option<IfUnchanged>,
}

/// What an organising tool did.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct OrganisedOut {
    /// How many items were given, all changed together.
    pub items: usize,
    /// `update_tasks`: the checklist items added, per task.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checklist_added: Vec<ChecklistAdded>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ChecklistAdded {
    pub task_id: String,
    /// The new items' IDs, in order.
    pub ids: Vec<String>,
}

/// A call's changes, each with the item it is for, so a refusal can name
/// the item rather than the change.
#[derive(Debug, Default)]
pub struct Batch {
    pub changes: Vec<Change>,
    /// For each change, the item it is for: `tasks[2] (<id>)`.
    pub items: Vec<String>,
    /// `update_tasks`: each checklist item added, as its task's ID and its
    /// change's place in `changes`.
    pub checklist: Vec<(String, usize)>,
}

impl Batch {
    pub(crate) fn push(&mut self, item: &str, change: Change) {
        self.changes.push(change);
        self.items.push(item.to_owned());
    }

    /// `message` with the change it names (`change 3: `) named as its
    /// item instead.
    pub fn relabel(&self, message: &str) -> String {
        relabel(&self.items, message)
    }
}

/// `message` with the change it names (`change 3: `) named as its item in
/// `items` instead.
pub fn relabel(items: &[String], message: &str) -> String {
    let Some(at) = message.find("change ") else {
        return message.to_owned();
    };
    let rest = &message[at + "change ".len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    match (
        digits.parse::<usize>(),
        rest[digits.len()..].strip_prefix(": "),
    ) {
        (Ok(n), Some(after)) if n < items.len() => {
            format!("{}{}: {after}", &message[..at], items[n])
        }
        _ => message.to_owned(),
    }
}

impl Batch {
    /// The options `Apply` is given.
    pub fn options(if_unchanged: Option<&IfUnchanged>) -> HashMap<String, Variant<'static>> {
        match if_unchanged {
            None => HashMap::new(),
            Some(read) => HashMap::from([
                ("view".to_owned(), Variant::from(read.view.clone())),
                ("revision".to_owned(), Variant::from(read.revision.clone())),
            ]),
        }
    }
}

pub(crate) fn tags(batch: &mut Batch, label: &str, id: &str, add: &[String], remove: &[String]) {
    let id = id.to_owned();
    for (op, names) in [("tag", add), ("untag", remove)] {
        for name in names {
            batch.push(label, change(op, &[("id", Some(&id)), ("tag", Some(name))]));
        }
    }
}

/// `update_tasks`' changes: for each task, reopening first, then moving,
/// its fields, tags and new checklist items, and completing last.
pub fn task_changes(tasks: &[TaskEdit]) -> Result<Batch, String> {
    if tasks.is_empty() {
        nothing("task")?;
    }
    let mut batch = Batch::default();
    for (i, t) in tasks.iter().enumerate() {
        let label = format!("tasks[{i}] ({})", t.id);
        let id = Some(&t.id);
        let start = batch.changes.len();
        if t.status == Some(TaskStatus::Open) {
            batch.push(&label, change("reopen", &[("id", id)]));
        }
        if let Some(to) = &t.move_to {
            let (to, heading) = match to {
                Destination::Inbox => ("inbox".to_owned(), None),
                Destination::Area { id } => (format!("area:{id}"), None),
                Destination::Project { id, heading_id } => {
                    (format!("project:{id}"), heading_id.as_ref())
                }
            };
            batch.push(
                &label,
                change(
                    "move",
                    &[("id", id), ("to", Some(&to)), ("heading_id", heading)],
                ),
            );
        }
        let repeat = match (&t.repeat, t.end_repeat) {
            (Some(_), true) => {
                return Err(format!(
                    "{label}: give a new `repeat` or `end_repeat`, not both"
                ))
            }
            (None, true) => Some("none".to_owned()),
            (Some(rule), false) => Some(serde_json::to_string(rule).map_err(|e| e.to_string())?),
            (None, false) => None,
        };
        let mut update = change(
            "update",
            &[
                ("id", id),
                ("title", t.title.as_ref()),
                ("notes", t.notes.as_ref()),
                ("when", t.when.as_ref()),
                ("deadline", t.deadline.as_ref()),
                ("reminder", t.reminder.as_ref()),
                ("repeat", repeat.as_ref()),
            ],
        );
        if let Some(paused) = t.repeat_paused {
            update.insert("paused".to_owned(), Variant::from(paused));
        }
        // More than `op` and `id`: something to update.
        if update.len() > 2 {
            batch.push(&label, update);
        }
        tags(&mut batch, &label, &t.id, &t.add_tags, &t.remove_tags);
        for title in &t.add_checklist {
            batch.checklist.push((t.id.clone(), batch.changes.len()));
            batch.push(
                &label,
                change(
                    "add_checklist_item",
                    &[("task_id", id), ("title", Some(title))],
                ),
            );
        }
        if t.status == Some(TaskStatus::Completed) {
            batch.push(&label, change("complete", &[("id", id)]));
        }
        if batch.changes.len() == start {
            return Err(format!("{label}: nothing to change"));
        }
    }
    Ok(batch)
}

/// `update_tasks`' answer: from the IDs `Apply` gave, one per change of
/// the batch, the checklist items added to each task.
pub fn checklist_added(checklist: &[(String, usize)], ids: &[String]) -> Vec<ChecklistAdded> {
    let mut added: Vec<ChecklistAdded> = Vec::new();
    for (task, at) in checklist {
        let id = ids.get(*at).cloned().unwrap_or_default();
        match added.iter_mut().find(|a| a.task_id == *task) {
            Some(entry) => entry.ids.push(id),
            None => added.push(ChecklistAdded {
                task_id: task.clone(),
                ids: vec![id],
            }),
        }
    }
    added
}

/// `cancel_tasks`' changes: one per task.
pub fn cancel_changes(ids: &[String]) -> Result<Batch, String> {
    if ids.is_empty() {
        nothing("task")?;
    }
    let mut batch = Batch::default();
    for (i, id) in ids.iter().enumerate() {
        batch.push(
            &format!("ids[{i}] ({id})"),
            change("cancel", &[("id", Some(id))]),
        );
    }
    Ok(batch)
}

/// `update_projects`' changes: for each project, reopening first, then
/// filing it, then its fields and tags.
pub fn project_changes(projects: &[ProjectEdit]) -> Result<Batch, String> {
    if projects.is_empty() {
        nothing("project")?;
    }
    let mut batch = Batch::default();
    for (i, p) in projects.iter().enumerate() {
        let label = format!("projects[{i}] ({})", p.id);
        let id = Some(&p.id);
        let start = batch.changes.len();
        if p.status == Some(ProjectStatus::Open) {
            batch.push(&label, change("reopen", &[("id", id)]));
        }
        if let Some(to) = &p.move_to {
            let to = match to {
                ProjectDestination::Area { id } => format!("area:{id}"),
                ProjectDestination::None => "none".to_owned(),
            };
            batch.push(&label, change("move", &[("id", id), ("to", Some(&to))]));
        }
        let update = change(
            "update",
            &[
                ("id", id),
                ("title", p.title.as_ref()),
                ("notes", p.notes.as_ref()),
                ("when", p.when.as_ref()),
                ("deadline", p.deadline.as_ref()),
            ],
        );
        if update.len() > 2 {
            batch.push(&label, update);
        }
        tags(&mut batch, &label, &p.id, &p.add_tags, &p.remove_tags);
        if batch.changes.len() == start {
            return Err(format!("{label}: nothing to change"));
        }
    }
    Ok(batch)
}

/// `finish_projects`' changes: one per project.
pub fn finish_changes(projects: &[ProjectFinish]) -> Result<Batch, String> {
    if projects.is_empty() {
        nothing("project")?;
    }
    let word = |f: Finish| match f {
        Finish::Complete => "complete".to_owned(),
        Finish::Cancel => "cancel".to_owned(),
    };
    let mut batch = Batch::default();
    for (i, p) in projects.iter().enumerate() {
        let open_tasks = word(p.open_tasks);
        batch.push(
            &format!("projects[{i}] ({})", p.id),
            change(
                &word(p.finish),
                &[("id", Some(&p.id)), ("open_tasks", Some(&open_tasks))],
            ),
        );
    }
    Ok(batch)
}

/// `update_headings`' changes: for each heading, its title, then its move.
pub fn heading_changes(headings: &[HeadingEdit]) -> Result<Batch, String> {
    if headings.is_empty() {
        nothing("heading")?;
    }
    let mut batch = Batch::default();
    for (i, h) in headings.iter().enumerate() {
        let label = format!("headings[{i}] ({})", h.id);
        let id = Some(&h.id);
        if h.title.is_none() && h.project_id.is_none() {
            return Err(format!("{label}: nothing to change"));
        }
        if let Some(title) = &h.title {
            batch.push(
                &label,
                change("update", &[("id", id), ("title", Some(title))]),
            );
        }
        if let Some(project) = &h.project_id {
            let to = format!("project:{project}");
            batch.push(&label, change("move", &[("id", id), ("to", Some(&to))]));
        }
    }
    Ok(batch)
}

/// `update_checklist_items`' changes: for each item, its title, then
/// whether it is done.
pub fn checklist_changes(items: &[ChecklistItemEdit]) -> Result<Batch, String> {
    if items.is_empty() {
        nothing("checklist item")?;
    }
    let mut batch = Batch::default();
    for (i, c) in items.iter().enumerate() {
        let label = format!("items[{i}] ({})", c.id);
        let id = Some(&c.id);
        if c.title.is_none() && c.done.is_none() {
            return Err(format!("{label}: nothing to change"));
        }
        if let Some(title) = &c.title {
            batch.push(
                &label,
                change("update", &[("id", id), ("title", Some(title))]),
            );
        }
        if let Some(done) = c.done {
            let mut check = change("check", &[("id", id)]);
            check.insert("done".to_owned(), Variant::from(done));
            batch.push(&label, check);
        }
    }
    Ok(batch)
}

/// `reorder`'s changes: each item placed right after the one before it,
/// the first after `after` (or first).
pub fn reorder_changes(order: &Reorder) -> Result<Batch, String> {
    if order.ids.is_empty() {
        nothing("item to order")?;
    }
    let mut batch = Batch::default();
    let mut after = order.after.clone();
    for (i, id) in order.ids.iter().enumerate() {
        batch.push(
            &format!("ids[{i}] ({id})"),
            change(
                "place",
                &[
                    ("id", Some(id)),
                    ("view", order.view.as_ref()),
                    ("after", after.as_ref()),
                ],
            ),
        );
        after = Some(id.clone());
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(batch: &Batch) -> Vec<String> {
        batch
            .changes
            .iter()
            .map(|c| match c.get("op") {
                Some(Variant::Str(op)) => op.to_string(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn text(change: &Change, key: &str) -> Option<String> {
        change.get(key).map(|v| match v {
            Variant::Str(s) => s.to_string(),
            other => format!("{other:?}"),
        })
    }

    #[test]
    fn a_task_s_changes_reopen_first_and_complete_last() {
        let batch = task_changes(&[
            TaskEdit {
                id: "t".into(),
                status: Some(TaskStatus::Open),
                move_to: Some(Destination::Project {
                    id: "p".into(),
                    heading_id: Some("h".into()),
                }),
                when: Some("tomorrow".into()),
                repeat_paused: Some(true),
                add_tags: vec!["Errand".into()],
                remove_tags: vec!["Home".into()],
                add_checklist: vec!["Step".into()],
                ..TaskEdit::default()
            },
            TaskEdit {
                id: "u".into(),
                end_repeat: true,
                status: Some(TaskStatus::Completed),
                ..TaskEdit::default()
            },
        ])
        .unwrap();
        assert_eq!(
            ops(&batch),
            [
                "reopen",
                "move",
                "update",
                "tag",
                "untag",
                "add_checklist_item",
                "update",
                "complete"
            ]
        );
        assert_eq!(text(&batch.changes[1], "to").as_deref(), Some("project:p"));
        assert_eq!(text(&batch.changes[1], "heading_id").as_deref(), Some("h"));
        assert!(matches!(
            batch.changes[2].get("paused"),
            Some(Variant::Bool(true))
        ));
        assert_eq!(text(&batch.changes[6], "repeat").as_deref(), Some("none"));
        assert_eq!(batch.items[7], "tasks[1] (u)");
        assert_eq!(batch.checklist, [("t".to_owned(), 5)]);
        let ids: Vec<String> = (0..8).map(|i| format!("id{i}")).collect();
        assert_eq!(
            checklist_added(&batch.checklist, &ids),
            [ChecklistAdded {
                task_id: "t".into(),
                ids: vec!["id5".into()]
            }]
        );
    }

    #[test]
    fn an_edit_with_nothing_or_two_repeats_is_refused() {
        let nothing = task_changes(&[TaskEdit {
            id: "t".into(),
            ..TaskEdit::default()
        }]);
        assert_eq!(nothing.unwrap_err(), "tasks[0] (t): nothing to change");
        let both = task_changes(&[TaskEdit {
            id: "t".into(),
            end_repeat: true,
            repeat: Some(Repeat {
                every: 1,
                frequency: crate::create::Frequency::Daily,
                after_completion: false,
                until: None,
                count: None,
            }),
            ..TaskEdit::default()
        }]);
        assert!(both.unwrap_err().contains("not both"));
        assert!(task_changes(&[]).is_err());
        assert!(project_changes(&[ProjectEdit {
            id: "p".into(),
            ..ProjectEdit::default()
        }])
        .is_err());
        assert!(heading_changes(&[HeadingEdit {
            id: "h".into(),
            ..HeadingEdit::default()
        }])
        .is_err());
        assert!(checklist_changes(&[ChecklistItemEdit {
            id: "c".into(),
            ..ChecklistItemEdit::default()
        }])
        .is_err());
        assert!(cancel_changes(&[]).is_err());
        assert!(finish_changes(&[]).is_err());
    }

    #[test]
    fn a_project_is_reopened_then_filed_then_changed() {
        let batch = project_changes(&[
            ProjectEdit {
                id: "p".into(),
                status: Some(ProjectStatus::Open),
                move_to: Some(ProjectDestination::Area { id: "a".into() }),
                title: Some("Garden".into()),
                ..ProjectEdit::default()
            },
            ProjectEdit {
                id: "q".into(),
                move_to: Some(ProjectDestination::None),
                ..ProjectEdit::default()
            },
        ])
        .unwrap();
        assert_eq!(ops(&batch), ["reopen", "move", "update", "move"]);
        assert_eq!(text(&batch.changes[1], "to").as_deref(), Some("area:a"));
        assert_eq!(text(&batch.changes[3], "to").as_deref(), Some("none"));
    }

    #[test]
    fn reordering_places_each_after_the_one_before() {
        let batch = reorder_changes(&Reorder {
            ids: vec!["a".into(), "b".into(), "c".into()],
            view: Some("today".into()),
            after: None,
            if_unchanged: None,
        })
        .unwrap();
        let after: Vec<Option<String>> = batch.changes.iter().map(|c| text(c, "after")).collect();
        assert_eq!(after, [None, Some("a".into()), Some("b".into())]);
        assert!(batch
            .changes
            .iter()
            .all(|c| text(c, "view").as_deref() == Some("today")));
    }

    #[test]
    fn a_refusal_names_the_item_not_the_change() {
        let batch = cancel_changes(&["a".into(), "b".into()]).unwrap();
        assert_eq!(
            batch
                .relabel("Matters refused the call (NotFound): change 1: no item has the ID \"b\""),
            "Matters refused the call (NotFound): ids[1] (b): no item has the ID \"b\""
        );
        assert_eq!(
            batch.relabel("change 9: out of range"),
            "change 9: out of range"
        );
        assert_eq!(batch.relabel("no change named"), "no change named");
    }

    #[test]
    fn finishing_and_checklists_become_their_operations() {
        let batch = finish_changes(&[ProjectFinish {
            id: "p".into(),
            finish: Finish::Cancel,
            open_tasks: Finish::Complete,
        }])
        .unwrap();
        assert_eq!(ops(&batch), ["cancel"]);
        assert_eq!(
            text(&batch.changes[0], "open_tasks").as_deref(),
            Some("complete")
        );
        let batch = checklist_changes(&[ChecklistItemEdit {
            id: "c".into(),
            title: Some("Step".into()),
            done: Some(false),
        }])
        .unwrap();
        assert_eq!(ops(&batch), ["update", "check"]);
        let batch = heading_changes(&[HeadingEdit {
            id: "h".into(),
            title: Some("Later".into()),
            project_id: Some("q".into()),
        }])
        .unwrap();
        assert_eq!(ops(&batch), ["update", "move"]);
        assert_eq!(text(&batch.changes[1], "to").as_deref(), Some("project:q"));
    }
}
