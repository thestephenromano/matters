//! Undoing an action on several tasks at once (#64).
//!
//! Before a batch action (complete, cancel, trash, schedule, set a
//! deadline, move or tag the selected tasks) a frontend takes a
//! [`TaskSnapshot`] of them; Undo restores it. Each part of a task goes back
//! through the same typed operation that changes it, and only where it
//! differs, so restoring never touches what the action left alone. The
//! batch actions themselves are the single-task operations, applied to each
//! selected task.

use jiff::civil::Date;

use crate::domain::{Home, Schedule, Status, Tagged, Task};
use crate::error::{MattersError, Result};
use crate::storage::{Database, Writer};

/// Tasks as they were, with their own tags.
#[derive(Debug, Clone, Default)]
pub struct TaskSnapshot {
    saved: Vec<(Task, Vec<String>)>,
}

impl TaskSnapshot {
    /// Remember tasks `ids` as they are now. Ids of missing tasks are
    /// skipped.
    pub fn take(db: &Database, ids: &[String]) -> Result<Self> {
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let mut tags = db.tags_of_tasks(&refs)?;
        let mut saved = Vec::new();
        for id in ids {
            if let Some(task) = db.get_task(id)? {
                let own = tags
                    .remove(id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|t| t.id)
                    .collect();
                saved.push((task, own));
            }
        }
        Ok(Self { saved })
    }

    /// How many tasks are remembered.
    pub fn len(&self) -> usize {
        self.saved.len()
    }

    pub fn is_empty(&self) -> bool {
        self.saved.is_empty()
    }

    /// Put every remembered task back as it was, on local day `today`:
    /// in or out of the Trash, its home and place in its lists, When,
    /// deadline, repeat rule, status and tags. A task deleted since (the Trash emptied)
    /// stays deleted, and a tag deleted since isn't given back. A task that
    /// can't go back (its old project is in the Trash, say) doesn't stop the
    /// others; the first such error is returned once they are done.
    pub fn restore(&self, db: &Database, today: Date) -> Result<()> {
        let mut first_error = None;
        for (old, tags) in &self.saved {
            if let Err(err) = db.batch(|w| restore_task(w, old, tags, today)) {
                first_error.get_or_insert(err);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

/// Put task `old.id` back as `old`, with own tags `tags`, in batch `w`:
/// each part through the operation that changes it, and only where it
/// differs. Its title and notes too, which the window's batch actions
/// leave alone but an outside action may change (#204).
pub(crate) fn restore_task(
    w: &mut Writer<'_>,
    old: &Task,
    tags: &[String],
    today: Date,
) -> Result<()> {
    let Some(now) = w.query().task(&old.id)? else {
        return Ok(());
    };
    let id = old.id.as_str();
    if old.trashed_at.is_none() && now.trashed_at.is_some() {
        w.restore_task(id)?;
    }
    if old.title != now.title {
        w.rename_task(id, &old.title)?;
    }
    if old.notes != now.notes {
        w.set_task_notes(id, &old.notes)?;
    }
    let home = Home::of(old)?;
    if Home::of(&now)? != home {
        w.set_task_home(id, &home)?;
    }
    // A repeat rule set, changed or ended (#207). Finishing a repeating
    // task hands its rule on to the next occurrence, which keeps it: the
    // rule goes back only when the status stays. An ended rule goes first,
    // so the old When goes back on a task that no longer repeats, and a
    // rule last, so it starts on the old date as the window's editor
    // starts one.
    let repeat = (old.status == now.status)
        .then_some(&old.repeat)
        .filter(|rule| **rule != now.repeat);
    if let Some(None) = repeat {
        w.set_task_repeat(id, None, today)?;
    }
    if (old.start_date, &old.time_of_day, old.is_someday)
        != (now.start_date, &now.time_of_day, now.is_someday)
    {
        restore_when(w, old, today)?;
    }
    if let Some(Some(rule)) = repeat {
        w.set_task_repeat(id, Some(rule.clone()), today)?;
    }
    if old.deadline != now.deadline {
        w.set_task_deadline(id, old.deadline)?;
    }
    if old.reminder != now.reminder {
        w.set_task_reminder(id, old.reminder)?;
    }
    // Only a series' newest occurrence changes its goal (ADR 0004).
    if old.goal_id != now.goal_id && now.repeat.is_some() {
        w.set_series_goal(id, old.goal_id.as_deref())?;
    }
    if old.status != now.status {
        match old.status {
            Status::Open => w.uncomplete_task(id)?,
            Status::Completed => w.complete_task(id)?,
            Status::Canceled => w.cancel_task(id)?,
        }
    }
    restore_tags(w, Tagged::Task(id), tags)?;
    let now = w.query().task(id)?.unwrap_or(now);
    if (old.sort_order, old.today_order) != (now.sort_order, now.today_order) {
        w.restore_task_order(id, old.sort_order, old.today_order)?;
    }
    if old.trashed_at.is_some() && now.trashed_at.is_none() {
        w.trash_task(id)?;
    }
    Ok(())
}

/// Give task `old.id` the When `old` had: its date (or none, or Someday),
/// and This Evening.
fn restore_when(w: &mut Writer<'_>, old: &Task, today: Date) -> Result<()> {
    let schedule = match (old.is_someday, old.start_date) {
        (true, _) => Schedule::Someday,
        (false, Some(date)) => Schedule::Date(date),
        (false, None) => Schedule::None,
    };
    w.set_task_schedule(&old.id, &schedule, today)?;
    if old.is_evening() {
        w.set_task_evening(&old.id, true, today)?;
    }
    Ok(())
}

/// The IDs of the tags given to `item` itself, as batch `w` sees them.
pub(crate) fn own_tags(w: &Writer<'_>, item: Tagged<'_>) -> Result<Vec<String>> {
    let (table, column) = item.table();
    let (_, _, id) = item.item();
    w.with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT tag_id FROM {table} WHERE {column} = ?1 ORDER BY tag_id"
        ))?;
        let rows = stmt.query_map([id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    })
}

/// Give `item` exactly the tags `tags` again; a tag deleted since is left
/// out.
pub(crate) fn restore_tags(w: &mut Writer<'_>, item: Tagged<'_>, tags: &[String]) -> Result<()> {
    let now = own_tags(w, item)?;
    for tag in now.iter().filter(|t| !tags.contains(t)) {
        w.remove_tag_from(item, tag)?;
    }
    for tag in tags.iter().filter(|t| !now.contains(t)) {
        match w.add_tag_to(item, tag) {
            Err(MattersError::NotFound { entity: "tag", .. }) => {}
            other => other?,
        }
    }
    Ok(())
}
