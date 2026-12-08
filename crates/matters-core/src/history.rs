//! The record of outside actions (#204): each batch an automation client
//! applied, kept on this device so it can be undone as one step after the
//! window's Undo notice has gone.
//!
//! While the batch runs, a [`Recorder`] keeps an image of each item before
//! the first change that may touch it; when the batch is done it stores
//! those images with images of the same items after, in the batch's own
//! transaction, so a batch that commits is always recorded and a refused
//! one never is. Items the batch left as they were are not recorded.
//!
//! Undo ([`Database::undo_outside_action`]) puts every recorded item back
//! through the same typed operations the window uses, and only where it
//! differs. An item changed since the action (in the window, by another
//! client or by sync), one gone since, and one the action made that now
//! holds items it did not make are left as they are and reported. Order
//! positions are not compared: placing other items can renumber them
//! without anyone touching the item. Items the action made go to the
//! Trash; a checklist item, which has no Trash, is deleted, as the window's
//! own delete does. A heading or checklist item the action deleted (#209)
//! is made again, with its ID, as the window's own Undo makes it; the
//! tasks that were under a heading go back under it as items of their own.
//! A repeating task the action completed is reopened as
//! the window reopens one: the next occurrence it made stays.
//!
//! The record keeps the newest [`KEEP_ACTIONS`] actions of the last
//! [`KEEP_DAYS`] days (decided on #204), and is never synced.

use std::collections::HashSet;

use jiff::civil::Date;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::domain::{
    Area, ChecklistItem, DeletedHeading, Heading, Outcome, Project, Schedule, Status, Tagged, Task,
};
use crate::error::{MattersError, Result};
use crate::ordering::Ordered;
use crate::storage::{Database, Writer};
use crate::undo::{own_tags, restore_tags, restore_task};

/// How many days an outside action can be undone for.
pub const KEEP_DAYS: i64 = 14;

/// How many outside actions are kept at most.
pub const KEEP_ACTIONS: usize = 100;

const KEEP_MS: i64 = KEEP_DAYS * 24 * 60 * 60 * 1000;

/// What kind of item a record names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Area,
    Project,
    Heading,
    Task,
    ChecklistItem,
}

impl ItemKind {
    pub fn name(self) -> &'static str {
        match self {
            ItemKind::Area => "area",
            ItemKind::Project => "project",
            ItemKind::Heading => "heading",
            ItemKind::Task => "task",
            ItemKind::ChecklistItem => "checklist_item",
        }
    }

    fn parse(name: &str) -> Result<ItemKind> {
        Ok(match name {
            "area" => ItemKind::Area,
            "project" => ItemKind::Project,
            "heading" => ItemKind::Heading,
            "task" => ItemKind::Task,
            "checklist_item" => ItemKind::ChecklistItem,
            other => {
                return Err(MattersError::Validation(format!(
                    "the record names an unknown kind of item '{other}'"
                )))
            }
        })
    }

    /// Containers before what they hold: the order items are put back in.
    fn rank(self) -> u8 {
        match self {
            ItemKind::Area => 0,
            ItemKind::Project => 1,
            ItemKind::Heading => 2,
            ItemKind::Task => 3,
            ItemKind::ChecklistItem => 4,
        }
    }
}

/// One item as it was at a moment, with its own tags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Image {
    Area { area: Area, tags: Vec<String> },
    Project { project: Project, tags: Vec<String> },
    Heading { heading: Heading },
    Task { task: Task, tags: Vec<String> },
    ChecklistItem { item: ChecklistItem },
}

impl Image {
    /// Item `id` as batch `w` sees it now, whatever kind it is; `None` if
    /// there is no such item.
    fn take(w: &Writer<'_>, id: &str) -> Result<Option<Image>> {
        let q = w.query();
        if let Some(task) = q.task(id)? {
            let tags = own_tags(w, Tagged::Task(id))?;
            return Ok(Some(Image::Task { task, tags }));
        }
        if let Some(project) = q.project(id)? {
            let tags = own_tags(w, Tagged::Project(id))?;
            return Ok(Some(Image::Project { project, tags }));
        }
        if let Some(area) = q.area(id)? {
            let tags = own_tags(w, Tagged::Area(id))?;
            return Ok(Some(Image::Area { area, tags }));
        }
        if let Some(heading) = w.get_heading(id)? {
            return Ok(Some(Image::Heading { heading }));
        }
        Ok(w.get_checklist_item(id)?
            .map(|item| Image::ChecklistItem { item }))
    }

    /// In the Trash itself (not only through what holds it).
    fn trashed(&self) -> bool {
        match self {
            Image::Area { area, .. } => area.trashed_at.is_some(),
            Image::Project { project, .. } => project.trashed_at.is_some(),
            Image::Task { task, .. } => task.trashed_at.is_some(),
            Image::Heading { .. } | Image::ChecklistItem { .. } => false,
        }
    }

    fn kind(&self) -> ItemKind {
        match self {
            Image::Area { .. } => ItemKind::Area,
            Image::Project { .. } => ItemKind::Project,
            Image::Heading { .. } => ItemKind::Heading,
            Image::Task { .. } => ItemKind::Task,
            Image::ChecklistItem { .. } => ItemKind::ChecklistItem,
        }
    }

    fn title(&self) -> &str {
        match self {
            Image::Area { area, .. } => &area.title,
            Image::Project { project, .. } => &project.title,
            Image::Heading { heading } => &heading.title,
            Image::Task { task, .. } => &task.title,
            Image::ChecklistItem { item } => &item.title,
        }
    }

    /// This image without what changes when nobody touched the item: its
    /// order positions and its last-changed time.
    fn settled(&self) -> Image {
        let mut image = self.clone();
        match &mut image {
            Image::Area { area, .. } => {
                area.sort_order = 0.0;
                area.updated_at = 0;
            }
            Image::Project { project, .. } => {
                project.sort_order = 0.0;
                project.updated_at = 0;
            }
            Image::Heading { heading } => {
                heading.sort_order = 0.0;
                heading.updated_at = 0;
            }
            Image::Task { task, .. } => {
                task.sort_order = 0.0;
                task.today_order = 0.0;
                task.updated_at = 0;
            }
            Image::ChecklistItem { item } => {
                item.sort_order = 0.0;
                item.updated_at = 0;
            }
        }
        image
    }

    /// Whether `self` and `other` show the item alike, order aside.
    fn same(&self, other: &Image) -> bool {
        self.settled() == other.settled()
    }

    /// Whether `self` and `other` are the item alike, in its place too:
    /// only its last-changed time aside (#207).
    fn unmoved(&self, other: &Image) -> bool {
        let mut a = self.clone();
        let mut b = other.clone();
        for image in [&mut a, &mut b] {
            match image {
                Image::Area { area, .. } => area.updated_at = 0,
                Image::Project { project, .. } => project.updated_at = 0,
                Image::Heading { heading } => heading.updated_at = 0,
                Image::Task { task, .. } => task.updated_at = 0,
                Image::ChecklistItem { item } => item.updated_at = 0,
            }
        }
        a == b
    }

    fn to_json(&self) -> Result<String> {
        serde_json::to_string(self)
            .map_err(|e| MattersError::Validation(format!("could not record an item: {e}")))
    }

    fn from_json(text: &str) -> Result<Image> {
        serde_json::from_str(text).map_err(|e| {
            MattersError::Validation(format!("the record holds an unreadable item: {e}"))
        })
    }
}

/// What an outside action changes, while its batch runs.
#[derive(Debug, Default)]
pub struct Recorder {
    /// Each item, in the order first touched, as it was before: `None` for
    /// one the action created.
    items: Vec<(String, Option<Image>)>,
    seen: HashSet<String>,
}

impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember item `id` as batch `w` sees it now, unless it is
    /// remembered already: call this before each change that may touch
    /// it. An ID that names nothing is skipped (the change will refuse it).
    pub fn touch(&mut self, w: &Writer<'_>, id: &str) -> Result<()> {
        if self.seen.contains(id) {
            return Ok(());
        }
        if let Some(image) = Image::take(w, id)? {
            self.seen.insert(id.to_owned());
            self.items.push((id.to_owned(), Some(image)));
        }
        Ok(())
    }

    /// Remember every task of project `id` (finishing or reopening it
    /// closes or opens them too).
    pub fn touch_project_tasks(&mut self, w: &Writer<'_>, id: &str) -> Result<()> {
        for task in ids(
            w,
            "SELECT id FROM tasks WHERE project_id = ?1 ORDER BY id",
            id,
        )? {
            self.touch(w, &task)?;
        }
        Ok(())
    }

    /// Remember every task under heading `id` (moving it to another
    /// project moves them too, #207).
    pub fn touch_heading_tasks(&mut self, w: &Writer<'_>, id: &str) -> Result<()> {
        for task in ids(
            w,
            "SELECT id FROM tasks WHERE heading_id = ?1 ORDER BY id",
            id,
        )? {
            self.touch(w, &task)?;
        }
        Ok(())
    }

    /// Remember the other tasks of task `id`'s repeating series that hold
    /// a rule: giving `id` a rule takes it from them (#207).
    pub fn touch_series(&mut self, w: &Writer<'_>, id: &str) -> Result<()> {
        for task in ids(
            w,
            "SELECT id FROM tasks WHERE repeat_rule IS NOT NULL AND id != ?1
                AND repeat_series = (SELECT COALESCE(repeat_series, id) FROM tasks WHERE id = ?1)
             ORDER BY id",
            id,
        )? {
            self.touch(w, &task)?;
        }
        Ok(())
    }

    /// Item `id` was created by the action.
    pub fn created(&mut self, id: &str) {
        if self.seen.insert(id.to_owned()) {
            self.items.push((id.to_owned(), None));
        }
    }

    /// Store what the action changed, made by client `client_id` (named
    /// `client_name`), in batch `w`'s transaction, and drop actions past
    /// the record's limits. Returns the action's number, or `None` when it
    /// changed nothing and so is not recorded.
    pub fn store(self, w: &Writer<'_>, client_id: &str, client_name: &str) -> Result<Option<i64>> {
        self.store_at(w, client_id, client_name, crate::clock::now_millis())
    }

    fn store_at(
        self,
        w: &Writer<'_>,
        client_id: &str,
        client_name: &str,
        now: i64,
    ) -> Result<Option<i64>> {
        let mut rows = Vec::new();
        for (id, before) in self.items {
            let after = Image::take(w, &id)?;
            // An item only moved in its list was changed: a reorder is an
            // action too (#207).
            let unchanged = match (&before, &after) {
                (Some(before), Some(after)) => before.unmoved(after),
                (None, None) => true,
                _ => false,
            };
            if !unchanged {
                rows.push((id, before, after));
            }
        }
        if rows.is_empty() {
            return Ok(None);
        }
        w.with_conn(|conn| {
            conn.execute(
                "INSERT INTO outside_actions (client_id, client_name, created_at)
                 VALUES (?1, ?2, ?3)",
                params![client_id, client_name, now],
            )?;
            let action = conn.last_insert_rowid();
            let mut insert = conn.prepare(
                "INSERT INTO outside_action_items
                    (action_id, position, item_id, kind, title, before, after)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for (position, (id, before, after)) in rows.iter().enumerate() {
                let shown = after.as_ref().or(before.as_ref()).ok_or_else(|| {
                    MattersError::Validation("a recorded item has no image".into())
                })?;
                insert.execute(params![
                    action,
                    position as i64,
                    id,
                    shown.kind().name(),
                    shown.title(),
                    before.as_ref().map(Image::to_json).transpose()?,
                    after.as_ref().map(Image::to_json).transpose()?,
                ])?;
            }
            prune(conn, now)?;
            Ok(Some(action))
        })
    }
}

/// Drop actions older than [`KEEP_DAYS`] or past the newest
/// [`KEEP_ACTIONS`], with their items.
fn prune(conn: &Connection, now: i64) -> Result<()> {
    let doomed = "SELECT id FROM outside_actions
                  WHERE created_at < ?1
                     OR id NOT IN (SELECT id FROM outside_actions ORDER BY id DESC LIMIT ?2)";
    let args = params![now - KEEP_MS, KEEP_ACTIONS as i64];
    conn.execute(
        &format!("DELETE FROM outside_action_items WHERE action_id IN ({doomed})"),
        args,
    )?;
    conn.execute(
        &format!("DELETE FROM outside_actions WHERE id IN ({doomed})"),
        args,
    )?;
    Ok(())
}

/// An outside action, as the record keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct OutsideAction {
    pub id: i64,
    pub client_id: String,
    /// The client's name when it made the action.
    pub client_name: String,
    /// When it was made, in milliseconds since the Unix epoch.
    pub at: i64,
    pub undone_at: Option<i64>,
    /// What it changed, in the order it first touched them.
    pub items: Vec<ActionItem>,
}

/// One item an outside action changed.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionItem {
    pub id: String,
    pub kind: ItemKind,
    /// Its title after the action.
    pub title: String,
    /// The action created it.
    pub created: bool,
}

/// What undoing an outside action did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Undone {
    /// How many items were put back (or, if the action made them, moved to
    /// the Trash or deleted).
    pub restored: usize,
    /// The items left as they are, and why.
    pub left: Vec<LeftItem>,
}

/// An item undo left as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct LeftItem {
    pub id: String,
    pub kind: ItemKind,
    pub title: String,
    pub why: Why,
}

/// Why undo left an item as it is.
#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    /// It was changed after the action.
    ChangedSince,
    /// It no longer exists (the Trash was emptied, say).
    Gone,
    /// Putting it back would also change items the action did not touch:
    /// it made a project, area, heading or task that now holds others, it
    /// reopened a project that now has other open tasks, or it moved a
    /// heading that now holds other tasks.
    Holds,
    /// It moved with a heading that is left where it is, and can only go
    /// back under it (#207).
    UnderHeading,
    /// The app refused to put it back: the reason.
    Refused(String),
}

/// One recorded item, with its images.
struct Recorded {
    id: String,
    kind: ItemKind,
    title: String,
    before: Option<Image>,
    after: Option<Image>,
}

/// Undo's steps, each with its item, in the order they are taken, and the
/// items it leaves.
type Plan<'i> = (Vec<(&'i Recorded, Step)>, Vec<LeftItem>);

/// What undo will do with an item.
enum Step {
    /// Put it back as `before` was, apart from going back to the Trash.
    Restore(Image),
    /// Back to the Trash, where it was before: after everything has gone
    /// back, since nothing goes back into a trashed project or area.
    Retrash(Image),
    /// The action made it: to the Trash (or deleted).
    Remove(Image),
    /// The action deleted it, a heading or checklist item: make it again,
    /// as `before` was (#209).
    Recreate(Image),
}

impl Database {
    /// The outside actions the record keeps, newest first.
    pub fn outside_actions(&self) -> Result<Vec<OutsideAction>> {
        self.outside_actions_at(crate::clock::now_millis())
    }

    fn outside_actions_at(&self, now: i64) -> Result<Vec<OutsideAction>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id FROM outside_actions WHERE created_at >= ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let ids: Vec<i64> = stmt
            .query_map(params![now - KEEP_MS, KEEP_ACTIONS as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.into_iter()
            .filter_map(|id| action_in(&conn, id, now).transpose())
            .collect()
    }

    /// Outside action `id`, if the record still keeps it.
    pub fn outside_action(&self, id: i64) -> Result<Option<OutsideAction>> {
        action_in(&self.lock_conn(), id, crate::clock::now_millis())
    }

    /// Undo outside action `id` as one step, on local day `today`: every
    /// item it changed goes back as it was, except those changed since,
    /// gone, or holding items the action did not touch, which are left and
    /// reported. The action is then marked undone, and cannot be undone
    /// again.
    pub fn undo_outside_action(&self, id: i64, today: Date) -> Result<Undone> {
        self.undo_outside_action_at(id, today, crate::clock::now_millis())
    }

    fn undo_outside_action_at(&self, id: i64, today: Date, now: i64) -> Result<Undone> {
        let items = {
            let conn = self.lock_conn();
            let Some(action) = action_in(&conn, id, now)? else {
                return Err(MattersError::NotFound {
                    entity: "outside action",
                    id: id.to_string(),
                });
            };
            if action.undone_at.is_some() {
                return Err(MattersError::Validation(
                    "this action was undone already".into(),
                ));
            }
            recorded_in(&conn, id)?
        };
        // Undoing the whole action in one batch: what to leave is judged
        // first, against the state before anything goes back, since putting
        // one item back can change another (reopening a project reopens
        // its tasks).
        let all = self.batch(|w| {
            let (planned, left) = plan(w, &items)?;
            for (_, step) in &planned {
                apply(w, step, today)?;
            }
            mark_undone(w, id, now)?;
            Ok((planned, left))
        });
        let (planned, mut left, refused) = match all {
            Ok((planned, left)) => (planned, left, Vec::new()),
            Err(_) => {
                // Something refused: put back what can be, one step at a
                // time, and report the rest.
                let (planned, left) = self.batch(|w| plan(w, &items))?;
                let mut refused: Vec<(&Recorded, String)> = Vec::new();
                for (item, step) in &planned {
                    if refused.iter().any(|(r, _)| r.id == item.id) {
                        continue;
                    }
                    if let Err(e) = self.batch(|w| apply(w, step, today)) {
                        refused.push((item, e.to_string()));
                    }
                }
                self.write_local(|tx| {
                    tx.execute(
                        "UPDATE outside_actions SET undone_at = ?1 WHERE id = ?2",
                        params![now, id],
                    )?;
                    Ok(())
                })?;
                (planned, left, refused)
            }
        };
        let mut done: Vec<&str> = planned.iter().map(|(item, _)| item.id.as_str()).collect();
        done.sort_unstable();
        done.dedup();
        done.retain(|id| !refused.iter().any(|(r, _)| r.id == *id));
        for (item, why) in refused {
            left.push(left_item(item, Why::Refused(why)));
        }
        Ok(Undone {
            restored: done.len(),
            left,
        })
    }
}

fn mark_undone(w: &Writer<'_>, id: i64, now: i64) -> Result<()> {
    w.with_conn(|conn| {
        conn.execute(
            "UPDATE outside_actions SET undone_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        Ok(())
    })
}

/// Outside action `id`, if kept at `now`.
fn action_in(conn: &Connection, id: i64, now: i64) -> Result<Option<OutsideAction>> {
    let head = conn
        .query_row(
            "SELECT client_id, client_name, created_at, undone_at FROM outside_actions
             WHERE id = ?1 AND created_at >= ?2",
            params![id, now - KEEP_MS],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((client_id, client_name, at, undone_at)) = head else {
        return Ok(None);
    };
    let items = recorded_in(conn, id)?
        .into_iter()
        .map(|r| ActionItem {
            created: r.before.is_none(),
            id: r.id,
            kind: r.kind,
            title: r.title,
        })
        .collect();
    Ok(Some(OutsideAction {
        id,
        client_id,
        client_name,
        at,
        undone_at,
        items,
    }))
}

fn recorded_in(conn: &Connection, action: i64) -> Result<Vec<Recorded>> {
    let mut stmt = conn.prepare(
        "SELECT item_id, kind, title, before, after FROM outside_action_items
         WHERE action_id = ?1 ORDER BY position",
    )?;
    let rows = stmt.query_map(params![action], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (id, kind, title, before, after) = row?;
        Ok(Recorded {
            id,
            kind: ItemKind::parse(&kind)?,
            title,
            before: before.as_deref().map(Image::from_json).transpose()?,
            after: after.as_deref().map(Image::from_json).transpose()?,
        })
    })
    .collect()
}

fn left_item(item: &Recorded, why: Why) -> LeftItem {
    LeftItem {
        id: item.id.clone(),
        kind: item.kind,
        title: item.title.clone(),
        why,
    }
}

/// What undo does with each of `items`, as batch `w` sees them now, in the
/// order it does it, and what it leaves.
fn plan<'i>(w: &Writer<'_>, items: &'i [Recorded]) -> Result<Plan<'i>> {
    let recorded: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let created: HashSet<&str> = items
        .iter()
        .filter(|i| i.before.is_none())
        .map(|i| i.id.as_str())
        .collect();
    let mut restore = Vec::new();
    // Back to the Trash, or removed: contents before what holds them.
    let mut remove = Vec::new();
    let mut left = Vec::new();
    for item in items {
        let now = Image::take(w, &item.id)?;
        let Some(now) = now else {
            match (&item.before, &item.after) {
                // Made and gone again: nothing to undo.
                (None, _) => {}
                // Deleted by the action, and nothing has made it since:
                // only undo makes a deleted ID again.
                (Some(before @ (Image::Heading { .. } | Image::ChecklistItem { .. })), None) => {
                    restore.push((item, Step::Recreate(before.clone())))
                }
                (Some(_), _) => left.push(left_item(item, Why::Gone)),
            }
            continue;
        };
        if !item.after.as_ref().is_some_and(|after| after.same(&now)) {
            left.push(left_item(item, Why::ChangedSince));
            continue;
        }
        match &item.before {
            None if holds_others(w, &now, &created)? => left.push(left_item(item, Why::Holds)),
            None => remove.push((item, Step::Remove(now))),
            Some(before) if takes_others(w, before, &now, &recorded)? => {
                left.push(left_item(item, Why::Holds))
            }
            Some(before) => {
                // A task goes back to the Trash in its own restore too;
                // trashing it again changes nothing.
                if before.trashed() && !now.trashed() {
                    remove.push((item, Step::Retrash(now.clone())));
                }
                restore.push((item, Step::Restore(before.clone())));
            }
        }
    }
    // A moved heading that stays where it is keeps the tasks it took with
    // it (#207): each can only go back under it.
    let kept: Vec<&str> = left
        .iter()
        .filter(|l| l.kind == ItemKind::Heading)
        .filter(|l| {
            items.iter().any(|i| {
                i.id == l.id
                    && matches!(
                        (&i.before, &i.after),
                        (Some(Image::Heading { heading: b }), Some(Image::Heading { heading: a }))
                            if b.project_id != a.project_id
                    )
            })
        })
        .map(|l| l.id.as_str())
        .collect();
    let mut stays = Vec::new();
    restore.retain(|(item, _)| {
        let under = match &item.before {
            Some(Image::Task { task, .. }) => task.heading_id.as_deref(),
            _ => None,
        };
        let stays_under = under.is_some_and(|heading| kept.contains(&heading));
        if stays_under {
            stays.push(left_item(item, Why::UnderHeading));
        }
        !stays_under
    });
    left.extend(stays);
    // Containers first when putting back (a task can't go back into a
    // project still in the Trash), and last when removing.
    restore.sort_by_key(|(item, _)| item.kind.rank());
    remove.sort_by_key(|(item, _)| std::cmp::Reverse(item.kind.rank()));
    restore.extend(remove);
    Ok((restore, left))
}

/// Whether `now`, an item the action made, holds items it did not make,
/// trashed or not.
fn holds_others(w: &Writer<'_>, now: &Image, created: &HashSet<&str>) -> Result<bool> {
    let sql = match now {
        Image::Area { .. } => {
            "SELECT id FROM projects WHERE area_id = ?1 UNION ALL SELECT id FROM tasks WHERE area_id = ?1"
        }
        Image::Project { .. } => {
            "SELECT id FROM tasks WHERE project_id = ?1 UNION ALL SELECT id FROM headings WHERE project_id = ?1"
        }
        Image::Heading { .. } => "SELECT id FROM tasks WHERE heading_id = ?1",
        Image::Task { .. } => "SELECT id FROM checklist_items WHERE task_id = ?1",
        Image::ChecklistItem { .. } => return Ok(false),
    };
    let id = match now {
        Image::Area { area, .. } => &area.id,
        Image::Project { project, .. } => &project.id,
        Image::Heading { heading } => &heading.id,
        Image::Task { task, .. } => &task.id,
        Image::ChecklistItem { item } => &item.id,
    };
    let inside = ids(w, sql, id)?;
    Ok(inside.iter().any(|i| !created.contains(i.as_str())))
}

/// Whether putting `before` back would also change items the action did
/// not touch: project `before`, finished again, would close open tasks
/// added to it since it was reopened; a heading moved back to its old
/// project would take tasks filed under it since it moved (#207).
fn takes_others(
    w: &Writer<'_>,
    before: &Image,
    now: &Image,
    recorded: &HashSet<&str>,
) -> Result<bool> {
    let inside = match (before, now) {
        (Image::Project { project: old, .. }, Image::Project { project: now, .. })
            if old.status != Status::Open && now.status == Status::Open =>
        {
            ids(
                w,
                "SELECT id FROM tasks WHERE project_id = ?1 AND status = 'open' AND trashed_at IS NULL",
                &now.id,
            )?
        }
        (Image::Heading { heading: old }, Image::Heading { heading: now })
            if old.project_id != now.project_id =>
        {
            ids(w, "SELECT id FROM tasks WHERE heading_id = ?1", &now.id)?
        }
        _ => return Ok(false),
    };
    Ok(inside.iter().any(|i| !recorded.contains(i.as_str())))
}

fn ids(w: &Writer<'_>, sql: &str, id: &str) -> Result<Vec<String>> {
    w.with_conn(|conn| {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params![id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
}

fn apply(w: &mut Writer<'_>, step: &Step, today: Date) -> Result<()> {
    match step {
        Step::Restore(Image::Task { task, tags }) => restore_task(w, task, tags, today),
        Step::Restore(Image::Project { project, tags }) => restore_project(w, project, tags, today),
        Step::Restore(Image::Area { area, tags }) => restore_area(w, area, tags),
        Step::Restore(Image::Heading { heading }) => restore_heading(w, heading),
        Step::Restore(Image::ChecklistItem { item }) => restore_checklist_item(w, item),
        // Trashing an item in the Trash already changes nothing.
        Step::Retrash(image) | Step::Remove(image) => match image {
            Image::Task { task, .. } => w.trash_task(&task.id),
            Image::Project { project, .. } => w.trash_project(&project.id),
            Image::Area { area, .. } => w.trash_area(&area.id),
            Image::Heading { heading } => w.delete_heading(&heading.id).map(|_| ()),
            Image::ChecklistItem { item } => w.delete_checklist_item(&item.id),
        },
        Step::Recreate(Image::Heading { heading }) => w.restore_heading(&DeletedHeading {
            heading: heading.clone(),
            // Each task under it goes back under it in its own step.
            task_ids: Vec::new(),
        }),
        Step::Recreate(Image::ChecklistItem { item }) => w.create_checklist_item(item),
        Step::Recreate(_) => Err(MattersError::Validation(
            "only a heading or checklist item is deleted, and made again".into(),
        )),
    }
}

/// Put project `old.id` back as `old`, with own tags `tags`, apart from
/// going back to the Trash.
fn restore_project(w: &mut Writer<'_>, old: &Project, tags: &[String], today: Date) -> Result<()> {
    let Some(now) = w.query().project(&old.id)? else {
        return Ok(());
    };
    let id = old.id.as_str();
    // Out of the Trash if it was out before: putting back one that isn't
    // in the Trash changes nothing.
    if old.trashed_at.is_none() {
        w.restore_project(id)?;
    }
    if old.area_id != now.area_id {
        w.set_project_area(id, old.area_id.as_deref())?;
    }
    if old.title != now.title {
        w.rename_project(id, &old.title)?;
    }
    if old.notes != now.notes {
        w.set_project_notes(id, &old.notes)?;
    }
    if (old.start_date, &old.time_of_day, old.is_someday)
        != (now.start_date, &now.time_of_day, now.is_someday)
    {
        let evening = old.time_of_day.as_deref() == Some("evening");
        let schedule = match (old.is_someday, old.start_date) {
            (true, _) => Schedule::Someday,
            (false, Some(date)) if date == today => Schedule::Today { evening },
            (false, Some(date)) => Schedule::Date(date),
            (false, None) => Schedule::None,
        };
        w.set_project_schedule(id, &schedule, today)?;
    }
    if old.deadline != now.deadline {
        w.set_project_deadline(id, old.deadline)?;
    }
    // After a refiling, which can give it a new key.
    let now = w.query().project(id)?.unwrap_or(now);
    if old.sort_order != now.sort_order {
        w.restore_order(Ordered::Project, id, old.sort_order)?;
    }
    if old.status != now.status {
        if now.status != Status::Open {
            w.reopen_project(id)?;
        }
        match old.status {
            Status::Open => {}
            Status::Completed => w.finish_project(id, Outcome::Completed, Outcome::Completed)?,
            Status::Canceled => w.finish_project(id, Outcome::Canceled, Outcome::Completed)?,
        }
    }
    restore_tags(w, Tagged::Project(id), tags)
    // Back to the Trash, if it was there, last ([`Step::Retrash`]).
}

/// Put area `old.id` back as `old`, with own tags `tags`, apart from going
/// back to the Trash.
fn restore_area(w: &mut Writer<'_>, old: &Area, tags: &[String]) -> Result<()> {
    let Some(now) = w.query().area(&old.id)? else {
        return Ok(());
    };
    let id = old.id.as_str();
    // Out of the Trash if it was out before: putting back one that isn't
    // in the Trash changes nothing.
    if old.trashed_at.is_none() {
        w.restore_area(id)?;
    }
    if old.title != now.title {
        w.rename_area(id, &old.title)?;
    }
    if old.sort_order != now.sort_order {
        w.restore_order(Ordered::Area, id, old.sort_order)?;
    }
    restore_tags(w, Tagged::Area(id), tags)
    // Back to the Trash, if it was there, last ([`Step::Retrash`]).
}

/// Put heading `old.id` back as `old`: in its old project, with the tasks
/// under it (#207), and with its old title.
fn restore_heading(w: &mut Writer<'_>, old: &Heading) -> Result<()> {
    let Some(now) = w.get_heading(&old.id)? else {
        return Ok(());
    };
    if now.project_id != old.project_id {
        w.move_heading_to_project(&old.id, &old.project_id)?;
    }
    if now.title != old.title {
        w.rename_heading(&old.id, &old.title)?;
    }
    // After a move back, which puts it last.
    let now = w.get_heading(&old.id)?.unwrap_or(now);
    if now.sort_order != old.sort_order {
        w.restore_order(Ordered::Heading, &old.id, old.sort_order)?;
    }
    Ok(())
}

fn restore_checklist_item(w: &mut Writer<'_>, old: &ChecklistItem) -> Result<()> {
    let Some(now) = w.get_checklist_item(&old.id)? else {
        return Ok(());
    };
    if now.title != old.title {
        w.rename_checklist_item(&old.id, &old.title)?;
    }
    if now.is_completed != old.is_completed {
        w.set_checklist_item_done(&old.id, old.is_completed)?;
    }
    if now.sort_order != old.sort_order {
        w.restore_order(Ordered::ChecklistItem, &old.id, old.sort_order)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn record(db: &Database, title: &str, now: i64) -> i64 {
        let id = uuid::Uuid::new_v4().to_string();
        db.batch(|w| {
            let mut rec = Recorder::new();
            w.add_task(&mut Task::new(&id, title, 0.0))?;
            rec.created(&id);
            rec.store_at(w, "agent", "Agent", now)
        })
        .unwrap()
        .unwrap()
    }

    /// The newest [`KEEP_ACTIONS`] are kept; the one more pushes out the
    /// oldest.
    #[test]
    fn the_record_keeps_the_newest_hundred_actions() {
        let db = Database::open_in_memory().unwrap();
        let now = 1_800_000_000_000;
        let ids: Vec<i64> = (0..KEEP_ACTIONS)
            .map(|i| record(&db, &format!("t{i}"), now + i as i64))
            .collect();
        let kept = db.outside_actions_at(now + 1_000).unwrap();
        assert_eq!(kept.len(), KEEP_ACTIONS);
        assert_eq!(kept.last().unwrap().id, ids[0]);
        let newest = record(&db, "one more", now + 1_000);
        let kept = db.outside_actions_at(now + 1_000).unwrap();
        assert_eq!(kept.len(), KEEP_ACTIONS);
        assert_eq!(kept[0].id, newest);
        assert_eq!(kept.last().unwrap().id, ids[1]);
        let stored: i64 = db
            .lock_conn()
            .query_row(
                "SELECT COUNT(DISTINCT action_id) FROM outside_action_items",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stored, KEEP_ACTIONS as i64,
            "the dropped action's items go too"
        );
    }

    /// An action exactly [`KEEP_DAYS`] old is kept and can be undone; a
    /// millisecond later it is not listed, can't be undone, and the next
    /// action recorded drops it.
    #[test]
    fn the_record_keeps_fourteen_days() {
        let db = Database::open_in_memory().unwrap();
        let then = 1_800_000_000_000;
        let old = record(&db, "old", then);
        let edge = then + KEEP_DAYS * DAY;
        assert_eq!(db.outside_actions_at(edge).unwrap().len(), 1);
        assert!(action_in(&db.lock_conn(), old, edge).unwrap().is_some());
        assert!(db.outside_actions_at(edge + 1).unwrap().is_empty());
        let today = jiff::civil::date(2027, 1, 15);
        assert!(matches!(
            db.undo_outside_action_at(old, today, edge + 1),
            Err(MattersError::NotFound { .. })
        ));
        record(&db, "new", edge + 1);
        let rows: i64 = db
            .lock_conn()
            .query_row(
                "SELECT COUNT(*) FROM outside_actions WHERE id = ?1",
                [old],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
        let undone = db.undo_outside_action_at(old + 1, today, edge + 1).unwrap();
        assert_eq!(undone.restored, 1);
    }

    /// A batch that changed nothing is not recorded.
    #[test]
    fn an_action_that_changed_nothing_is_not_recorded() {
        let db = Database::open_in_memory().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        db.add_task(&mut Task::new(&id, "same", 0.0)).unwrap();
        let stored = db
            .batch(|w| {
                let mut rec = Recorder::new();
                rec.touch(w, &id)?;
                w.rename_task(&id, "same")?;
                rec.store(w, "agent", "Agent")
            })
            .unwrap();
        assert_eq!(stored, None);
        assert!(db.outside_actions().unwrap().is_empty());
    }
}
