//! Manual order of tasks, projects and areas (#53).
//!
//! Each list the user arranges by hand keeps a numeric key per item:
//!
//! * a task's home list (the Inbox, its area or its project) uses
//!   `tasks.sort_order`;
//! * Today keeps its own order, `tasks.today_order`, so planning the day never
//!   rearranges a project, and the reverse. This Evening is ordered within
//!   itself; moving a task past its boundary moves the task into the other
//!   section, switching This Evening on or off (decided on #53);
//! * a project's headings are ordered by their `sort_order`, and its tasks
//!   within their heading (or the part above the headings). Moving a task past
//!   a heading files it under that heading, as with This Evening (decided on
//!   #22);
//! * the sidebar orders projects and areas by their `sort_order`;
//! * a task's checklist orders its items by their `sort_order`.
//!
//! A moved item takes the midpoint of its new neighbours' keys. When the
//! list has tied keys (a list never arranged before, whose ties are broken by
//! another order), or the neighbours are too close for a midpoint, the whole
//! list is renumbered in its new displayed order, so from then on its order
//! depends only on its own keys. Only these operations (and appending new
//! items, `Database::add_*`) change order keys; saving an item never does.

use jiff::civil::Date;
use rusqlite::params;

use crate::domain::{ChecklistItem, Home, Task, View};
use crate::error::{MattersError, Result};
use crate::query::QueryEngine;
use crate::storage::db::{
    checklist_end_key, checklist_keys, checklist_title, insert_checklist_item,
};
use crate::storage::{Database, Writer};

/// Smallest gap between neighbouring keys that still takes a midpoint.
const MIN_GAP: f64 = 1e-6;

/// Move a task within `view` (Inbox, Today or a project) so it follows
/// `after`, or comes first when `after` is `None`. In Today, both tasks must
/// be in the same section (daytime or This Evening).
pub fn place_task(
    db: &Database,
    view: &View,
    today: Date,
    id: &str,
    after: Option<&str>,
) -> Result<()> {
    db.batch(|w| w.place_task(view, today, id, after))
}

/// Move a task `step` places up (negative) or down (positive) in `view`,
/// stopping at the ends of the list. A task moved past the end of its
/// section goes into the next one (Today: daytime, This Evening; a project:
/// above the headings, then each heading): one step down from the
/// last daytime task is the top of This Evening, and one step up from a
/// heading's first task is the end of the section above it.
pub fn move_task(db: &Database, view: &View, today: Date, id: &str, step: isize) -> Result<()> {
    db.batch(|w| w.move_task(view, today, id, step))
}

/// Put a task of project `project_id` under `heading` (`None` for the part
/// above the headings), right after `after` within it (first when `None`).
/// `after` must be under that heading already.
pub fn place_in_heading(
    db: &Database,
    project_id: &str,
    today: Date,
    id: &str,
    heading: Option<&str>,
    after: Option<&str>,
) -> Result<()> {
    db.batch(|w| w.place_in_heading(project_id, today, id, heading, after))
}

/// Move a heading, with its tasks, so it follows `after` (or comes first)
/// among its project's headings.
pub fn place_heading(db: &Database, id: &str, after: Option<&str>) -> Result<()> {
    db.batch(|w| w.place_heading(id, after))
}

/// Move a heading `step` places up (negative) or down (positive) among its
/// project's headings, stopping at the ends.
pub fn move_heading(db: &Database, id: &str, step: isize) -> Result<()> {
    db.batch(|w| w.move_heading(id, step))
}

/// Move heading `id`, with the tasks under it, to project `project_id`,
/// last among its headings (#169), in one transaction. The project must be
/// live and not the heading's own.
pub fn move_heading_to_project(db: &Database, id: &str, project_id: &str) -> Result<()> {
    db.batch(|w| w.move_heading_to_project(id, project_id))
}

/// Add a captured task (from `View::new_task`) right below `below` in
/// `view` (Enter on a selected task, SPEC §4). In Today the new task joins
/// `below`'s section, so a task added below an evening task is scheduled for
/// This Evening too. `below` must be listed in `view`, which must be arranged
/// by hand; nothing is created otherwise.
pub fn add_task_below(
    db: &Database,
    view: &View,
    today: Date,
    task: &mut Task,
    below: &str,
) -> Result<()> {
    db.batch(|w| w.add_task_below(view, today, task, below))
}

/// Give task `id` back the order keys it had, in its home list
/// (`sort_order`) and in Today (`today_order`), so it is listed where it
/// was: Undo (#64, [`crate::TaskSnapshot`]).
pub fn restore_task_order(
    db: &Database,
    id: &str,
    sort_order: f64,
    today_order: f64,
) -> Result<()> {
    db.batch(|w| w.restore_task_order(id, sort_order, today_order))
}

/// Put a Today task in the daytime section or This Evening, right after
/// `after` within that section (first when `None`). Changing section changes
/// only This Evening: the task's date is kept, so an overdue task stays
/// overdue. A task listed in Today only because of a due deadline has no
/// start date; moving it into This Evening schedules it for `today`.
pub fn place_in_today(
    db: &Database,
    today: Date,
    id: &str,
    evening: bool,
    after: Option<&str>,
) -> Result<()> {
    db.batch(|w| w.place_in_today(today, id, evening, after))
}

/// Move a project in the sidebar so it follows `after` (or comes first).
pub fn place_project(db: &Database, id: &str, after: Option<&str>) -> Result<()> {
    db.batch(|w| w.place_project(id, after))
}

/// File project `id` in `area` (or in none) and place it right after
/// `after` among that area's projects, or first when `after` is `None`
/// (dragging in the sidebar, #164), in one transaction. The area must be
/// live, and `after` one of its projects.
pub fn place_project_in_area(
    db: &Database,
    id: &str,
    area: Option<&str>,
    after: Option<&str>,
) -> Result<()> {
    db.batch(|w| w.place_project_in_area(id, area, after))
}

/// Move an area in the sidebar so it follows `after` (or comes first).
pub fn place_area(db: &Database, id: &str, after: Option<&str>) -> Result<()> {
    db.batch(|w| w.place_area(id, after))
}

/// Move a checklist item so it follows `after` (or comes first) in its
/// task's checklist.
pub fn place_checklist_item(db: &Database, id: &str, after: Option<&str>) -> Result<()> {
    db.batch(|w| w.place_checklist_item(id, after))
}

/// Move a checklist item `step` places up (negative) or down (positive),
/// stopping at the ends of its checklist.
pub fn move_checklist_item(db: &Database, id: &str, step: isize) -> Result<()> {
    db.batch(|w| w.move_checklist_item(id, step))
}

/// Add `item` to its task's checklist right below `below`, which must be in
/// that checklist; nothing is added otherwise. The item is stored with its
/// final key in one transaction, so a failure leaves the checklist unchanged.
pub fn add_checklist_item_below(
    db: &Database,
    item: &mut ChecklistItem,
    below: &str,
) -> Result<()> {
    db.batch(|w| w.add_checklist_item_below(item, below))
}

/// A list arranged by hand whose items keep one key each in `sort_order`,
/// for [`Writer::restore_order`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ordered {
    /// The sidebar's projects.
    Project,
    /// The sidebar's areas.
    Area,
    /// A project's headings.
    Heading,
    /// A task's checklist.
    ChecklistItem,
}

impl Ordered {
    fn table(self) -> &'static str {
        match self {
            Ordered::Project => "projects",
            Ordered::Area => "areas",
            Ordered::Heading => "headings",
            Ordered::ChecklistItem => "checklist_items",
        }
    }
}

impl Writer<'_> {
    /// Give item `id` of list `kind` back the order key it had, so it is
    /// listed where it was: undoing an outside action (#207), as
    /// [`restore_task_order`] does for a task.
    pub fn restore_order(&mut self, kind: Ordered, id: &str, key: f64) -> Result<()> {
        self.op(|w| write(w, kind.table(), "sort_order", &[(id.to_string(), key)]))
    }

    /// [`place_task`], in this batch.
    pub fn place_task(
        &mut self,
        view: &View,
        today: Date,
        id: &str,
        after: Option<&str>,
    ) -> Result<()> {
        self.op(|w| place_task_in(w, view, today, id, after))
    }

    /// [`move_task`], in this batch.
    pub fn move_task(&mut self, view: &View, today: Date, id: &str, step: isize) -> Result<()> {
        self.op(|w| move_task_in(w, view, today, id, step))
    }

    /// [`place_in_heading`], in this batch.
    pub fn place_in_heading(
        &mut self,
        project_id: &str,
        today: Date,
        id: &str,
        heading: Option<&str>,
        after: Option<&str>,
    ) -> Result<()> {
        self.op(|w| place_in_heading_in(w, project_id, today, id, heading, after))
    }

    /// [`place_heading`], in this batch.
    pub fn place_heading(&mut self, id: &str, after: Option<&str>) -> Result<()> {
        self.op(|w| place_heading_in(w, id, after))
    }

    /// [`move_heading`], in this batch.
    pub fn move_heading(&mut self, id: &str, step: isize) -> Result<()> {
        self.op(|w| move_heading_in(w, id, step))
    }

    /// [`move_heading_to_project`], in this batch.
    pub fn move_heading_to_project(&mut self, id: &str, project_id: &str) -> Result<()> {
        self.op(|w| move_heading_to_project_in(w, id, project_id))
    }

    /// [`add_task_below`], in this batch.
    pub fn add_task_below(
        &mut self,
        view: &View,
        today: Date,
        task: &mut Task,
        below: &str,
    ) -> Result<()> {
        self.op(|w| add_task_below_in(w, view, today, task, below))
    }

    /// [`restore_task_order`], in this batch.
    pub fn restore_task_order(
        &mut self,
        id: &str,
        sort_order: f64,
        today_order: f64,
    ) -> Result<()> {
        self.op(|w| restore_task_order_in(w, id, sort_order, today_order))
    }

    /// [`place_in_today`], in this batch.
    pub fn place_in_today(
        &mut self,
        today: Date,
        id: &str,
        evening: bool,
        after: Option<&str>,
    ) -> Result<()> {
        self.op(|w| place_in_today_in(w, today, id, evening, after))
    }

    /// [`place_project`], in this batch.
    pub fn place_project(&mut self, id: &str, after: Option<&str>) -> Result<()> {
        self.op(|w| place_project_in(w, id, after))
    }

    /// [`place_project_in_area`], in this batch.
    pub fn place_project_in_area(
        &mut self,
        id: &str,
        area: Option<&str>,
        after: Option<&str>,
    ) -> Result<()> {
        self.op(|w| place_project_in_area_in(w, id, area, after))
    }

    /// [`place_area`], in this batch.
    pub fn place_area(&mut self, id: &str, after: Option<&str>) -> Result<()> {
        self.op(|w| place_area_in(w, id, after))
    }

    /// [`place_checklist_item`], in this batch.
    pub fn place_checklist_item(&mut self, id: &str, after: Option<&str>) -> Result<()> {
        self.op(|w| place_checklist_item_in(w, id, after))
    }

    /// [`move_checklist_item`], in this batch.
    pub fn move_checklist_item(&mut self, id: &str, step: isize) -> Result<()> {
        self.op(|w| move_checklist_item_in(w, id, step))
    }

    /// [`add_checklist_item_below`], in this batch.
    pub fn add_checklist_item_below(
        &mut self,
        item: &mut ChecklistItem,
        below: &str,
    ) -> Result<()> {
        self.op(|w| add_checklist_item_below_in(w, item, below))
    }
}

fn place_task_in(
    w: &mut Writer<'_>,
    view: &View,
    today: Date,
    id: &str,
    after: Option<&str>,
) -> Result<()> {
    let (column, list) = section_of(w, view, today, id)?;
    if let Some(after) = after {
        if !list.iter().any(|t| t.id == after) {
            return Err(invalid(format!(
                "'{after}' is not next to '{id}' in this list"
            )));
        }
    }
    let keyed: Vec<(String, f64)> = list
        .iter()
        .map(|t| (t.id.clone(), key(t, column)))
        .collect();
    write(w, "tasks", column, &place(&keyed, id, after))
}

fn move_task_in(w: &mut Writer<'_>, view: &View, today: Date, id: &str, step: isize) -> Result<()> {
    if matches!(view, View::Today | View::Project(_)) {
        return move_across_sections(w, view, today, id, step);
    }
    let (_, list) = section_of(w, view, today, id)?;
    let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
    match after_step(&ids, id, step) {
        Some(after) => place_task_in(w, view, today, id, after),
        None => Ok(()),
    }
}

/// Where `id` goes when moved `step` places in `ids` (which holds it),
/// stopping at the ends: the item to follow (`None` for first), or `None`
/// when it doesn't move.
fn after_step<'a>(ids: &[&'a str], id: &str, step: isize) -> Option<Option<&'a str>> {
    let from = ids.iter().position(|i| *i == id)?;
    let to = from.saturating_add_signed(step).min(ids.len() - 1);
    if to == from {
        return None;
    }
    let rest: Vec<&str> = ids.iter().copied().filter(|i| *i != id).collect();
    Some(to.checked_sub(1).map(|i| rest[i]))
}

/// A part of a list arranged by hand that is ordered within itself: Today's
/// daytime tasks or This Evening, or a project's tasks above the headings
/// (`Heading(None)`) or under one.
#[derive(Debug, Clone, PartialEq)]
enum Section {
    Today { evening: bool },
    Heading(Option<String>),
}

/// The sections of Today (daytime, This Evening) or of a project (above the
/// headings, then each heading, empty ones included), in order, each with
/// its tasks' ids in order.
fn sections(w: &mut Writer<'_>, view: &View, today: Date) -> Result<Vec<(Section, Vec<String>)>> {
    let list = QueryEngine::within(w.tx()).tasks_in(view, today)?;
    let ids_where = |keep: &dyn Fn(&Task) -> bool| -> Vec<String> {
        list.iter()
            .filter(|t| keep(t))
            .map(|t| t.id.clone())
            .collect()
    };
    Ok(match view {
        View::Today => [false, true]
            .into_iter()
            .map(|evening| {
                (
                    Section::Today { evening },
                    ids_where(&|t: &Task| t.is_evening() == evening),
                )
            })
            .collect(),
        View::Project(project_id) => {
            let headings = w.list_headings_for_project(project_id)?;
            // Whether `t` is under `heading`; a heading that no longer
            // exists counts as none.
            let under = |t: &Task, heading: Option<&str>| {
                let known = t
                    .heading_id
                    .as_deref()
                    .filter(|h| headings.iter().any(|x| x.id == *h));
                known == heading
            };
            let mut sections = vec![(
                Section::Heading(None),
                ids_where(&|t: &Task| under(t, None)),
            )];
            for h in &headings {
                sections.push((
                    Section::Heading(Some(h.id.clone())),
                    ids_where(&|t: &Task| under(t, Some(&h.id))),
                ));
            }
            sections
        }
        _ => Vec::new(),
    })
}

/// [`move_task`] in a list with sections: within the task's section, or
/// into the next or previous one when moved past its end.
fn move_across_sections(
    w: &mut Writer<'_>,
    view: &View,
    today: Date,
    id: &str,
    step: isize,
) -> Result<()> {
    let sections = sections(w, view, today)?;
    let Some(s) = sections
        .iter()
        .position(|(_, ids)| ids.iter().any(|i| i == id))
    else {
        return Err(invalid(format!("task '{id}' is not in {}", view.title())));
    };
    let ids: Vec<&str> = sections[s].1.iter().map(String::as_str).collect();
    let from = ids
        .iter()
        .position(|i| *i == id)
        .expect("the task is in its own section") as isize;
    let target = from + step;
    let len = ids.len() as isize;

    // Within the section, or past an end of the list: stop at the end.
    let within = |w: &mut Writer<'_>, step| match after_step(&ids, id, step) {
        Some(after) => place_task_in(w, view, today, id, after),
        None => Ok(()),
    };
    if (0..len).contains(&target) {
        return within(w, step);
    }
    if target >= len {
        // Down past the section's last task: into the next section, `k`
        // places below its top.
        let Some((next, others)) = sections.get(s + 1) else {
            return within(w, step);
        };
        let k = ((target - len) as usize).min(others.len());
        let after = k.checked_sub(1).map(|i| others[i].as_str());
        return place_in_section(w, view, today, id, next, after);
    }
    // Up past the section's first task (`target` is negative): into the
    // previous section, `k` places above its end.
    let Some(previous) = s.checked_sub(1) else {
        return within(w, step);
    };
    let (section, others) = &sections[previous];
    let k = (-target - 1) as usize;
    let at = others.len().saturating_sub(k);
    let after = at.checked_sub(1).map(|i| others[i].as_str());
    place_in_section(w, view, today, id, section, after)
}

fn place_in_section(
    w: &mut Writer<'_>,
    view: &View,
    today: Date,
    id: &str,
    section: &Section,
    after: Option<&str>,
) -> Result<()> {
    match (section, view) {
        (Section::Today { evening }, _) => place_in_today_in(w, today, id, *evening, after),
        (Section::Heading(heading), View::Project(project_id)) => {
            place_in_heading_in(w, project_id, today, id, heading.as_deref(), after)
        }
        (Section::Heading(_), _) => Err(invalid(format!("{} has no headings", view.title()))),
    }
}

fn place_in_heading_in(
    w: &mut Writer<'_>,
    project_id: &str,
    today: Date,
    id: &str,
    heading: Option<&str>,
    after: Option<&str>,
) -> Result<()> {
    let list = QueryEngine::within(w.tx()).project_tasks(project_id)?;
    let Some(task) = list.iter().find(|t| t.id == id) else {
        return Err(invalid(format!("task '{id}' is not in this project")));
    };
    if let Some(after) = after {
        if !list
            .iter()
            .any(|t| t.id == after && t.heading_id.as_deref() == heading && t.id != id)
        {
            return Err(invalid(format!(
                "'{after}' is not under the heading '{id}' is moving to"
            )));
        }
    }
    if task.heading_id.as_deref() != heading {
        // Checks that the heading is in this project.
        let home = Home::Project {
            project: project_id.to_string(),
            heading: heading.map(str::to_string),
        };
        w.set_task_home(id, &home)?;
    }
    place_task_in(w, &View::Project(project_id.to_string()), today, id, after)
}

fn place_heading_in(w: &mut Writer<'_>, id: &str, after: Option<&str>) -> Result<()> {
    let list = headings_beside(w, id)?;
    check_member(&list, id, after)?;
    write(w, "headings", "sort_order", &place(&list, id, after))
}

fn move_heading_in(w: &mut Writer<'_>, id: &str, step: isize) -> Result<()> {
    let list = headings_beside(w, id)?;
    let ids: Vec<&str> = list.iter().map(|(i, _)| i.as_str()).collect();
    match after_step(&ids, id, step) {
        Some(after) => place_heading_in(w, id, after),
        None => Ok(()),
    }
}

fn move_heading_to_project_in(w: &mut Writer<'_>, id: &str, project_id: &str) -> Result<()> {
    let Some(heading) = w.get_heading(id)? else {
        return Err(MattersError::NotFound {
            entity: "heading",
            id: id.to_string(),
        });
    };
    if heading.project_id == project_id {
        return Err(invalid(format!(
            "heading '{id}' is already in project '{project_id}'"
        )));
    }
    if !QueryEngine::within(w.tx()).project_is_live(project_id)? {
        return Err(MattersError::NotFound {
            entity: "project",
            id: project_id.to_string(),
        });
    }
    let key = w
        .list_headings_for_project(project_id)?
        .last()
        .map_or(1.0, |h| h.sort_order + 1.0);
    let now = crate::clock::now_millis();
    w.write(
        now,
        |tx| {
            tx.execute(
                "UPDATE headings SET project_id = ?1, sort_order = ?2, updated_at = ?3 WHERE id = ?4",
                params![project_id, key, now, id],
            )?;
            tx.execute(
                "UPDATE tasks SET project_id = ?1, updated_at = ?2 WHERE heading_id = ?3",
                params![project_id, now, id],
            )?;
            Ok(())
        },
        |tx, ()| crate::storage::sync::moved_heading(tx, id),
    )
}

/// The headings of heading `id`'s project, in order, with their keys.
fn headings_beside(w: &mut Writer<'_>, id: &str) -> Result<Vec<(String, f64)>> {
    let Some(heading) = w.get_heading(id)? else {
        return Err(MattersError::NotFound {
            entity: "heading",
            id: id.to_string(),
        });
    };
    Ok(w.list_headings_for_project(&heading.project_id)?
        .into_iter()
        .map(|h| (h.id, h.sort_order))
        .collect())
}

fn add_task_below_in(
    w: &mut Writer<'_>,
    view: &View,
    today: Date,
    task: &mut Task,
    below: &str,
) -> Result<()> {
    if !view.is_reorderable() {
        return Err(invalid(format!("{} is not arranged by hand", view.title())));
    }
    let list = QueryEngine::within(w.tx()).tasks_in(view, today)?;
    let Some(anchor) = list.iter().find(|t| t.id == below) else {
        return Err(invalid(format!(
            "task '{below}' is not in {}",
            view.title()
        )));
    };
    let evening = anchor.is_evening();
    if matches!(view, View::Project(_)) {
        task.heading_id = anchor.heading_id.clone();
    }
    w.add_task(task)?;
    if *view == View::Today {
        place_in_today_in(w, today, &task.id, evening, Some(below))
    } else {
        place_task_in(w, view, today, &task.id, Some(below))
    }
}

fn restore_task_order_in(
    w: &mut Writer<'_>,
    id: &str,
    sort_order: f64,
    today_order: f64,
) -> Result<()> {
    let id = id.to_string();
    w.write(
        crate::clock::now_millis(),
        |tx| {
            update_keys(tx, "tasks", "sort_order", &[(id.clone(), sort_order)])?;
            update_keys(tx, "tasks", "today_order", &[(id.clone(), today_order)])
        },
        |tx, ()| {
            let ids = std::slice::from_ref(&id);
            let mut commands = crate::storage::sync::reorder(tx, "tasks", "sort_order", ids)?;
            commands.extend(crate::storage::sync::reorder(
                tx,
                "tasks",
                "today_order",
                ids,
            )?);
            Ok(commands)
        },
    )
}

fn place_in_today_in(
    w: &mut Writer<'_>,
    today: Date,
    id: &str,
    evening: bool,
    after: Option<&str>,
) -> Result<()> {
    let list = QueryEngine::within(w.tx()).tasks_in(&View::Today, today)?;
    let Some(task) = list.iter().find(|t| t.id == id) else {
        return Err(invalid(format!("task '{id}' is not in Today")));
    };
    if let Some(after) = after {
        if !list
            .iter()
            .any(|t| t.id == after && t.is_evening() == evening && t.id != id)
        {
            return Err(invalid(format!(
                "'{after}' is not in the section '{id}' is moving to"
            )));
        }
    }
    if task.is_evening() != evening {
        w.set_task_evening(id, evening, today)?;
    }
    place_task_in(w, &View::Today, today, id, after)
}

fn place_project_in(w: &mut Writer<'_>, id: &str, after: Option<&str>) -> Result<()> {
    let list: Vec<(String, f64)> = w
        .list_projects()?
        .into_iter()
        .map(|p| (p.id, p.sort_order))
        .collect();
    check_member(&list, id, after)?;
    write(w, "projects", "sort_order", &place(&list, id, after))
}

fn place_project_in_area_in(
    w: &mut Writer<'_>,
    id: &str,
    area: Option<&str>,
    after: Option<&str>,
) -> Result<()> {
    let projects = w.list_projects()?;
    let Some(project) = projects.iter().find(|p| p.id == id) else {
        return Err(MattersError::NotFound {
            entity: "project",
            id: id.to_string(),
        });
    };
    if let Some(area) = area {
        if !w.list_areas()?.iter().any(|a| a.id == area) {
            return Err(MattersError::NotFound {
                entity: "area",
                id: area.to_string(),
            });
        }
    }
    // The area's other projects in order, then this one: `place` gives it
    // a key between its new neighbours (or renumbers the area, leaving out
    // any key that stays as it is).
    let mut list: Vec<(String, f64)> = projects
        .iter()
        .filter(|p| p.area_id.as_deref() == area && p.id != id)
        .map(|p| (p.id.clone(), p.sort_order))
        .collect();
    list.push((id.to_string(), project.sort_order));
    check_member(&list, id, after)?;
    let changes = place(&list, id, after);
    let now = crate::clock::now_millis();
    w.write(
        now,
        |tx| {
            tx.execute(
                "UPDATE projects SET area_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![area, now, id],
            )?;
            update_keys(tx, "projects", "sort_order", &changes)
        },
        |tx, ()| {
            let mut commands = vec![crate::crdt::Command::Move {
                id: id.to_string(),
                parent: area.map(str::to_string),
                at: crate::crdt::Anchor::Last,
            }];
            // The project's own key is among the changes: it lands after
            // its new predecessor in the area.
            commands.extend(crate::storage::sync::reorder(
                tx,
                "projects",
                "sort_order",
                &changed(&changes),
            )?);
            Ok(commands)
        },
    )
}

fn place_area_in(w: &mut Writer<'_>, id: &str, after: Option<&str>) -> Result<()> {
    let list: Vec<(String, f64)> = w
        .list_areas()?
        .into_iter()
        .map(|a| (a.id, a.sort_order))
        .collect();
    check_member(&list, id, after)?;
    write(w, "areas", "sort_order", &place(&list, id, after))
}

fn place_checklist_item_in(w: &mut Writer<'_>, id: &str, after: Option<&str>) -> Result<()> {
    let list = checklist_of(w, id)?;
    check_member(&list, id, after)?;
    write(w, "checklist_items", "sort_order", &place(&list, id, after))
}

fn move_checklist_item_in(w: &mut Writer<'_>, id: &str, step: isize) -> Result<()> {
    let list = checklist_of(w, id)?;
    let ids: Vec<&str> = list.iter().map(|(i, _)| i.as_str()).collect();
    match after_step(&ids, id, step) {
        Some(after) => place_checklist_item_in(w, id, after),
        None => Ok(()),
    }
}

fn add_checklist_item_below_in(
    w: &mut Writer<'_>,
    item: &mut ChecklistItem,
    below: &str,
) -> Result<()> {
    item.title = checklist_title(&item.title)?;
    let at = item.updated_at;
    w.write(
        at,
        |tx| {
            let mut list = checklist_keys(tx, &item.task_id)?;
            if !list.iter().any(|(i, _)| i == below) {
                return Err(invalid(format!(
                    "'{below}' is not in the checklist of task '{}'",
                    item.task_id
                )));
            }
            let end = checklist_end_key(tx, &item.task_id)?;
            list.push((item.id.clone(), end));
            let mut changes = place(&list, &item.id, Some(below));
            item.sort_order = end;
            changes.retain(|(id, key)| {
                let own = *id == item.id;
                if own {
                    item.sort_order = *key;
                }
                !own
            });
            insert_checklist_item(tx, item)?;
            update_keys(tx, "checklist_items", "sort_order", &changes)?;
            Ok((item.clone(), changed(&changes)))
        },
        |tx, (item, others)| {
            let mut commands = crate::storage::sync::create_checklist_item(tx, item)?;
            commands.extend(crate::storage::sync::reorder(
                tx,
                "checklist_items",
                "sort_order",
                others,
            )?);
            Ok(commands)
        },
    )
    .map(|_| ())
}

/// The checklist holding item `id`, in order, with each item's key.
fn checklist_of(w: &mut Writer<'_>, id: &str) -> Result<Vec<(String, f64)>> {
    let Some(item) = w.get_checklist_item(id)? else {
        return Err(MattersError::NotFound {
            entity: "checklist item",
            id: id.to_string(),
        });
    };
    Ok(w.list_checklist_items(&item.task_id)?
        .into_iter()
        .map(|i| (i.id, i.sort_order))
        .collect())
}

/// The tasks `id` is ordered among in `view`, and the key column for it.
fn section_of(
    w: &mut Writer<'_>,
    view: &View,
    today: Date,
    id: &str,
) -> Result<(&'static str, Vec<Task>)> {
    if !view.is_reorderable() {
        return Err(invalid(format!("{} is not arranged by hand", view.title())));
    }
    let mut list = QueryEngine::within(w.tx()).tasks_in(view, today)?;
    let Some(task) = list.iter().find(|t| t.id == id) else {
        return Err(invalid(format!("task '{id}' is not in {}", view.title())));
    };
    match view {
        View::Today => {
            let evening = task.is_evening();
            list.retain(|t| t.is_evening() == evening);
            Ok(("today_order", list))
        }
        View::Project(_) => {
            let heading = task.heading_id.clone();
            list.retain(|t| t.heading_id == heading);
            Ok(("sort_order", list))
        }
        _ => Ok(("sort_order", list)),
    }
}

fn key(task: &Task, column: &str) -> f64 {
    if column == "today_order" {
        task.today_order
    } else {
        task.sort_order
    }
}

fn check_member(list: &[(String, f64)], id: &str, after: Option<&str>) -> Result<()> {
    for wanted in std::iter::once(id).chain(after) {
        if !list.iter().any(|(i, _)| i == wanted) {
            return Err(invalid(format!("'{wanted}' is not in this list")));
        }
    }
    Ok(())
}

fn invalid(message: String) -> MattersError {
    MattersError::Validation(message)
}

/// The key changes that put `id` right after `after` (first when `None`) in
/// `list`, which is in displayed order. Usually one change; a renumbering of
/// the whole list when the neighbours leave no room.
fn place(list: &[(String, f64)], id: &str, after: Option<&str>) -> Vec<(String, f64)> {
    let mut rest: Vec<(String, f64)> = list.iter().filter(|(i, _)| i != id).cloned().collect();
    let at = match after {
        None => 0,
        Some(a) if a == id => return Vec::new(),
        Some(a) => rest
            .iter()
            .position(|(i, _)| i == a)
            .map_or(rest.len(), |p| p + 1),
    };
    let prev = at.checked_sub(1).map(|i| rest[i].1);
    let next = rest.get(at).map(|(_, k)| *k);
    // `prev` and `next` are neighbours in `rest`, so when no two keys there
    // are tied, they are more than `MIN_GAP` apart and have room between.
    let tied = rest.windows(2).any(|w| w[1].1 - w[0].1 <= MIN_GAP);
    if tied {
        // Renumber in the new displayed order.
        rest.insert(at, (id.to_string(), 0.0));
        return rest
            .iter()
            .enumerate()
            .map(|(i, (item, _))| (item.clone(), (i + 1) as f64))
            .filter(|(item, new)| {
                list.iter().find(|(i, _)| i == item).map(|(_, old)| old) != Some(new)
            })
            .collect();
    }
    let key = match (prev, next) {
        (None, None) => 1.0,
        (Some(p), None) => p + 1.0,
        (None, Some(n)) => n - 1.0,
        (Some(p), Some(n)) => p + (n - p) / 2.0,
    };
    vec![(id.to_string(), key)]
}

/// Apply key changes in one transaction, recording the new order for sync.
/// `table` and `column` are fixed names.
fn write(w: &mut Writer<'_>, table: &str, column: &str, changes: &[(String, f64)]) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    w.write(
        crate::clock::now_millis(),
        |tx| update_keys(tx, table, column, changes),
        |tx, ()| crate::storage::sync::reorder(tx, table, column, &changed(changes)),
    )
}

fn changed(changes: &[(String, f64)]) -> Vec<String> {
    changes.iter().map(|(id, _)| id.clone()).collect()
}

fn update_keys(
    conn: &rusqlite::Connection,
    table: &str,
    column: &str,
    changes: &[(String, f64)],
) -> Result<()> {
    let mut stmt = conn.prepare(&format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"))?;
    for (id, key) in changes {
        stmt.execute(params![key, id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::place;

    fn list(keys: &[(&str, f64)]) -> Vec<(String, f64)> {
        keys.iter().map(|(i, k)| (i.to_string(), *k)).collect()
    }

    #[test]
    fn takes_the_midpoint_or_extends_past_an_end() {
        let l = list(&[("a", 1.0), ("b", 2.0), ("c", 3.0)]);
        assert_eq!(place(&l, "c", Some("a")), list(&[("c", 1.5)]));
        assert_eq!(
            place(&l, "a", None),
            list(&[("a", 1.0)]),
            "already first: key kept"
        );
        assert_eq!(place(&l, "b", None), list(&[("b", 0.0)]));
        assert_eq!(place(&l, "a", Some("c")), list(&[("a", 4.0)]));
        assert_eq!(place(&list(&[("a", 5.0)]), "a", None), list(&[("a", 1.0)]));
        let negative = list(&[("a", -5.0), ("b", -3.0), ("c", 0.0)]);
        assert_eq!(place(&negative, "c", Some("a")), list(&[("c", -4.0)]));
        let around_zero = list(&[("a", -1.0), ("b", 1.0), ("c", 2.0)]);
        assert_eq!(place(&around_zero, "c", Some("a")), list(&[("c", 0.0)]));
    }

    #[test]
    fn placing_an_item_after_itself_changes_nothing() {
        let l = list(&[("a", 1.0), ("b", 2.0), ("c", 3.0)]);
        assert_eq!(place(&l, "a", Some("a")), list(&[]));
        assert_eq!(place(&l, "c", Some("c")), list(&[]));
    }

    #[test]
    fn a_tie_anywhere_in_the_list_renumbers_it() {
        // Room at the end, but `a` and `b` are tied: renumber, so the order
        // stops depending on whatever broke the tie.
        let l = list(&[("a", 1.0), ("b", 1.0), ("c", 2.0), ("d", 5.0)]);
        assert_eq!(
            place(&l, "d", Some("c")),
            list(&[("b", 2.0), ("c", 3.0), ("d", 4.0)])
        );
    }

    #[test]
    fn renumbering_writes_only_keys_that_change() {
        // New order b, a, c, d: b keeps 1 and c keeps 3.
        let l = list(&[("a", 1.0), ("b", 1.0), ("c", 3.0), ("d", 3.0)]);
        assert_eq!(place(&l, "a", Some("b")), list(&[("a", 2.0), ("d", 4.0)]));
    }

    #[test]
    fn renumbers_when_neighbours_are_equal() {
        let l = list(&[("a", 0.0), ("b", 0.0), ("c", 0.0)]);
        // c between a and b: new order a, c, b.
        assert_eq!(
            place(&l, "c", Some("a")),
            list(&[("a", 1.0), ("c", 2.0), ("b", 3.0)])
        );
    }
}
