//! Changes as `Apply` takes them (#203): each one a dictionary naming its
//! operation (`op`) and that operation's arguments.
//!
//! Every change is parsed, and its permission checked, before anything is
//! changed. A whole batch then runs in one `matters_core` batch: one
//! transaction, one sync record, or nothing at all.

use std::collections::{BTreeMap, HashMap};

use jiff::civil::Date;
use jiff::civil::Time;
use matters_core::reminders::parse_typed_time;
use matters_core::repeat::{Frequency, RepeatRule};
use matters_core::{
    Area, ChecklistItem, DateOrder, Heading, Home, Outcome, Project, Schedule, Tag, Tagged, Task,
    View, Writer,
};
use serde::Deserialize;
use zbus::OwnedVariant;

use matters_core::history::Recorder;

use crate::clients::Permission;
use crate::error::{Error, Result};

/// The most changes one `Apply` may carry. The batch holds the database
/// for its whole run, and its record must stay well inside the 1 MiB a
/// record holds; larger work is sent as several batches.
pub const MAX_CHANGES: usize = 200;

/// The longest request ID a caller may give.
pub const MAX_REQUEST_ID: usize = 128;

/// An item named in a change: by its ID, or by the `ref` an earlier change
/// in the same batch gave the item it created.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Id(String),
    Ref(String),
}

impl Target {
    fn parse(text: String) -> Target {
        match text.strip_prefix("ref:") {
            Some(name) => Target::Ref(name.to_owned()),
            None => Target::Id(text),
        }
    }
}

/// Where `move` files an item.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Destination {
    Inbox,
    /// No area, for a project.
    None,
    Area(Target),
    Project(Target, Option<Target>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Op {
    CreateTask {
        title: String,
        notes: Option<String>,
        when: Option<String>,
        deadline: Option<String>,
        home: Destination,
        tags: Vec<String>,
        reminder: Option<String>,
        repeat: Option<String>,
        checklist: Vec<String>,
    },
    CreateProject {
        title: String,
        notes: Option<String>,
        when: Option<String>,
        deadline: Option<String>,
        area: Option<Target>,
        tags: Vec<String>,
    },
    CreateHeading {
        project: Target,
        title: String,
    },
    AddChecklistItem {
        task: Target,
        title: String,
    },
    CreateArea {
        title: String,
        tags: Vec<String>,
    },
    Update {
        id: Target,
        title: Option<String>,
        notes: Option<String>,
        when: Option<String>,
        deadline: Option<String>,
        reminder: Option<String>,
        repeat: Option<String>,
        paused: Option<bool>,
    },
    RenameArea {
        id: Target,
        title: String,
    },
    Finish {
        id: Target,
        outcome: Outcome,
        open_tasks: Option<Outcome>,
    },
    Reopen {
        id: Target,
    },
    Move {
        id: Target,
        to: Destination,
    },
    Place {
        id: Target,
        view: Option<String>,
        after: Option<Target>,
    },
    Tag {
        id: Target,
        tag: String,
        on: bool,
    },
    Check {
        id: Target,
        done: bool,
    },
    Trash {
        id: Target,
        restore: bool,
    },
    /// Delete a heading or a checklist item, which have no Trash (#209).
    Delete {
        id: Target,
    },
}

/// One parsed change: its operation, and the `ref` it names what it
/// creates by, if any.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Change {
    pub op: Op,
    pub reference: Option<String>,
}

/// A change's dictionary, taken key by key: a key left over is refused,
/// so a misspelt argument is never silently ignored.
struct Fields(HashMap<String, OwnedVariant>);

impl Fields {
    fn string(&mut self, key: &str) -> Result<Option<String>> {
        match self.0.remove(key) {
            None => Ok(None),
            Some(v) => String::try_from(v)
                .map(Some)
                .map_err(|_| invalid(format!("{key:?} must be a string (s)"))),
        }
    }

    fn required(&mut self, key: &str) -> Result<String> {
        self.string(key)?
            .ok_or_else(|| invalid(format!("{key:?} is required")))
    }

    fn boolean(&mut self, key: &str) -> Result<Option<bool>> {
        match self.0.remove(key) {
            None => Ok(None),
            Some(v) => bool::try_from(v)
                .map(Some)
                .map_err(|_| invalid(format!("{key:?} must be a boolean (b)"))),
        }
    }

    fn strings(&mut self, key: &str) -> Result<Vec<String>> {
        match self.0.remove(key) {
            None => Ok(Vec::new()),
            Some(v) => Vec::<String>::try_from(v)
                .map_err(|_| invalid(format!("{key:?} must be a list of strings (as)"))),
        }
    }

    fn target(&mut self, key: &str) -> Result<Option<Target>> {
        Ok(self.string(key)?.map(Target::parse))
    }

    fn required_target(&mut self, key: &str) -> Result<Target> {
        Ok(Target::parse(self.required(key)?))
    }

    fn done(self) -> Result<()> {
        let mut left: Vec<&String> = self.0.keys().collect();
        left.sort();
        match left.first() {
            None => Ok(()),
            Some(_) => Err(invalid(format!("unknown keys {left:?}"))),
        }
    }
}

fn invalid(message: String) -> Error {
    Error::InvalidChange(message)
}

fn outcome(text: &str) -> Result<Outcome> {
    match text {
        "complete" => Ok(Outcome::Completed),
        "cancel" => Ok(Outcome::Canceled),
        other => Err(invalid(format!(
            "\"open_tasks\" is \"complete\" or \"cancel\", not {other:?}"
        ))),
    }
}

/// `inbox`, `none`, `area:<id>` or `project:<id>`, with `heading_id` for a
/// heading of that project.
fn destination(to: &str, heading: Option<Target>) -> Result<Destination> {
    let to = match to {
        "inbox" => Destination::Inbox,
        "none" => Destination::None,
        _ => match to.split_once(':') {
            Some(("area", id)) if !id.is_empty() => Destination::Area(Target::parse(id.into())),
            Some(("project", id)) if !id.is_empty() => {
                return Ok(Destination::Project(Target::parse(id.into()), heading))
            }
            _ => {
                return Err(invalid(format!(
                    "\"to\" is \"inbox\", \"none\", \"area:<id>\" or \"project:<id>\", not {to:?}"
                )))
            }
        },
    };
    match heading {
        Some(_) => Err(invalid("\"heading_id\" goes with \"project:<id>\"".into())),
        None => Ok(to),
    }
}

impl Change {
    /// Parse one change's dictionary.
    pub fn parse(map: HashMap<String, OwnedVariant>) -> Result<Change> {
        let mut f = Fields(map);
        let op_name = f.required("op")?;
        let reference = f.string("ref")?;
        let op = match op_name.as_str() {
            "create_task" => {
                let area = f.target("area_id")?;
                let project = f.target("project_id")?;
                let heading = f.target("heading_id")?;
                let home = match (area, project) {
                    (None, None) => destination("inbox", heading)?,
                    (Some(area), None) => {
                        destination("inbox", heading)?;
                        Destination::Area(area)
                    }
                    (None, Some(project)) => Destination::Project(project, heading),
                    (Some(_), Some(_)) => {
                        return Err(invalid(
                            "a task is in an area or a project, not both".into(),
                        ))
                    }
                };
                Op::CreateTask {
                    title: f.required("title")?,
                    notes: f.string("notes")?,
                    when: f.string("when")?,
                    deadline: f.string("deadline")?,
                    home,
                    tags: f.strings("tags")?,
                    reminder: f.string("reminder")?,
                    repeat: f.string("repeat")?,
                    checklist: f.strings("checklist")?,
                }
            }
            "create_project" => Op::CreateProject {
                title: f.required("title")?,
                notes: f.string("notes")?,
                when: f.string("when")?,
                deadline: f.string("deadline")?,
                area: f.target("area_id")?,
                tags: f.strings("tags")?,
            },
            "create_heading" => Op::CreateHeading {
                project: f.required_target("project_id")?,
                title: f.required("title")?,
            },
            "add_checklist_item" => Op::AddChecklistItem {
                task: f.required_target("task_id")?,
                title: f.required("title")?,
            },
            "create_area" => Op::CreateArea {
                title: f.required("title")?,
                tags: f.strings("tags")?,
            },
            "update" => Op::Update {
                id: f.required_target("id")?,
                title: f.string("title")?,
                notes: f.string("notes")?,
                when: f.string("when")?,
                deadline: f.string("deadline")?,
                reminder: f.string("reminder")?,
                repeat: f.string("repeat")?,
                paused: f.boolean("paused")?,
            },
            "rename_area" => Op::RenameArea {
                id: f.required_target("id")?,
                title: f.required("title")?,
            },
            "complete" | "cancel" => Op::Finish {
                id: f.required_target("id")?,
                outcome: outcome(&op_name)?,
                open_tasks: f.string("open_tasks")?.map(|o| outcome(&o)).transpose()?,
            },
            "reopen" => Op::Reopen {
                id: f.required_target("id")?,
            },
            "move" => {
                let id = f.required_target("id")?;
                let heading = f.target("heading_id")?;
                Op::Move {
                    id,
                    to: destination(&f.required("to")?, heading)?,
                }
            }
            "place" => Op::Place {
                id: f.required_target("id")?,
                view: f.string("view")?,
                after: f.target("after")?,
            },
            "tag" | "untag" => Op::Tag {
                id: f.required_target("id")?,
                tag: f.required("tag")?,
                on: op_name == "tag",
            },
            "check" => Op::Check {
                id: f.required_target("id")?,
                done: f.boolean("done")?.unwrap_or(true),
            },
            "trash" | "restore" => Op::Trash {
                id: f.required_target("id")?,
                restore: op_name == "restore",
            },
            "delete" => Op::Delete {
                id: f.required_target("id")?,
            },
            other => return Err(invalid(format!("{other:?} is not an operation"))),
        };
        let creates = matches!(
            op,
            Op::CreateTask { .. }
                | Op::CreateProject { .. }
                | Op::CreateHeading { .. }
                | Op::AddChecklistItem { .. }
                | Op::CreateArea { .. }
        );
        if reference.is_some() && !creates {
            return Err(invalid(format!(
                "{op_name:?} creates nothing to give a ref"
            )));
        }
        f.done()?;
        Ok(Change { op, reference })
    }

    /// The permissions this change may need, checked before anything
    /// changes: the client needs one of them. Where it is more than one,
    /// the item named decides which, once the batch finds it: tagging or
    /// ordering an area needs Areas, any other item Organise (#208). An
    /// area's trash needs Areas too.
    pub fn needs(&self) -> &'static [Permission] {
        match self.op {
            Op::CreateTask { .. } | Op::CreateProject { .. } | Op::CreateHeading { .. } => {
                &[Permission::Create]
            }
            Op::CreateArea { .. } | Op::RenameArea { .. } => &[Permission::Areas],
            Op::Trash { .. } | Op::Delete { .. } => &[Permission::Trash],
            Op::Place { .. } | Op::Tag { .. } => &[Permission::Organise, Permission::Areas],
            // A checklist item is part of the task it is added to: adding
            // one changes that task (#207).
            Op::AddChecklistItem { .. }
            | Op::Update { .. }
            | Op::Finish { .. }
            | Op::Reopen { .. }
            | Op::Move { .. }
            | Op::Check { .. } => &[Permission::Organise],
        }
    }
}

/// What a batch knows while it runs.
pub(crate) struct Run {
    pub today: Date,
    /// What each `ref` named so far stands for.
    pub refs: BTreeMap<String, String>,
    /// May the client change areas: tagging, ordering or trashing one
    /// needs Areas.
    pub areas: bool,
    /// May the client change other existing items: tagging or ordering
    /// one needs Organise.
    pub organise: bool,
    /// The client's name, for a refusal.
    pub client: String,
}

/// What a typed When or deadline means. A numeric date that month-first
/// and day-first read as different days (`3/4`) is refused, since a
/// program calling the interface has no locale the app could trust; one
/// only one order can read (`30/12`), or both read alike, is accepted.
fn typed<T: PartialEq>(
    text: &str,
    what: &str,
    parse: impl Fn(DateOrder) -> Option<T>,
) -> Result<T> {
    match (parse(DateOrder::MonthFirst), parse(DateOrder::DayFirst)) {
        (Some(a), Some(b)) if a != b => Err(invalid(format!(
            "{what} {text:?} reads differently month first and day first; use YYYY-MM-DD"
        ))),
        (Some(a), _) | (None, Some(a)) => Ok(a),
        (None, None) => Err(invalid(format!("{what} {text:?}: {}", refused_as(what)))),
    }
}

/// What the window says of a typed `what` it cannot read.
fn refused_as(what: &str) -> &'static str {
    match what {
        "reminder" => "Not a time",
        _ => "Not a date",
    }
}

/// A repeat rule as `create_task` takes it: [`RepeatRule`] without the
/// parts Matters sets itself. The rule starts on the task's date (today
/// for a task with none); `until` is a typed day, and `count` the number
/// of occurrences in all, as the window's repeat editor has them.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepeatInput {
    #[serde(default = "one")]
    every: u16,
    frequency: Frequency,
    #[serde(default)]
    after_completion: bool,
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    count: Option<u32>,
}

fn one() -> u16 {
    1
}

impl Run {
    fn id(&self, target: &Target) -> Result<String> {
        match target {
            Target::Id(id) => Ok(id.clone()),
            Target::Ref(name) => self
                .refs
                .get(name)
                .cloned()
                .ok_or_else(|| invalid(format!("no earlier change has ref {name:?}"))),
        }
    }

    fn when(&self, text: &str) -> Result<Schedule> {
        match text.trim().to_lowercase().as_str() {
            "anytime" | "none" => Ok(Schedule::None),
            _ => typed(text, "When", |order| {
                Schedule::parse_typed(text, self.today, order)
            }),
        }
    }

    /// A deadline, or `None` for `""` or `none` (no deadline).
    fn deadline(&self, text: &str) -> Result<Option<Date>> {
        match text.trim().to_lowercase().as_str() {
            "" | "none" => Ok(None),
            _ => typed(text, "deadline", |order| {
                Schedule::parse_typed_deadline(text, self.today, order)
            })
            .map(Some),
        }
    }

    /// A typed reminder time.
    fn reminder(&self, text: &str) -> Result<Time> {
        parse_typed_time(text)
            .ok_or_else(|| invalid(format!("reminder {text:?}: {}", refused_as("reminder"))))
    }

    /// A typed reminder time, or `None` for `none` (no reminder).
    fn reminder_or_none(&self, text: &str) -> Result<Option<Time>> {
        match text.trim().to_lowercase().as_str() {
            "none" => Ok(None),
            _ => self.reminder(text).map(Some),
        }
    }

    /// The rule `update` gives task `id`: `Some(None)` to end its repeat,
    /// `None` to leave it. A new rule keeps the old one's pause unless
    /// `paused` says otherwise, as the window's repeat editor does, and
    /// `paused` alone pauses or resumes the rule the task has.
    fn repeat_change(
        &self,
        w: &Writer<'_>,
        id: &str,
        repeat: Option<&str>,
        paused: Option<bool>,
    ) -> Result<Option<Option<RepeatRule>>> {
        let old = w.query().task(id)?.and_then(|t| t.repeat);
        let rule = match repeat.map(|r| r.trim()) {
            None => match (paused, old) {
                (None, _) => return Ok(None),
                (Some(_), Some(old)) => old,
                (Some(_), None) => {
                    return Err(invalid(format!(
                        "task {id:?} does not repeat, so it has no repeat to pause"
                    )))
                }
            },
            Some(text) if text.eq_ignore_ascii_case("none") => match paused {
                None => return Ok(Some(None)),
                Some(_) => {
                    return Err(invalid(
                        "\"paused\" goes with a repeat, not with \"repeat\": \"none\"".into(),
                    ))
                }
            },
            Some(json) => RepeatRule {
                paused: old.is_some_and(|o| o.paused),
                ..self.repeat(json)?
            },
        };
        Ok(Some(Some(RepeatRule {
            paused: paused.unwrap_or(rule.paused),
            ..rule
        })))
    }

    /// The items of the list `place` orders item `id` in, as batch `w` sees
    /// them now: its neighbours, whose keys placing it can renumber. None
    /// for an item that isn't there, which the change will refuse.
    fn list_of(&self, w: &Writer<'_>, id: &str, view: Option<&str>) -> Result<Vec<String>> {
        let Ok(kind) = self.kind(w, id) else {
            return Ok(Vec::new());
        };
        Ok(match (kind, view) {
            (Kind::Task, Some(view)) => match self.task_list(view) {
                Ok(view) => w
                    .query()
                    .tasks_in(&view, self.today)?
                    .into_iter()
                    .map(|t| t.id)
                    .collect(),
                Err(_) => Vec::new(),
            },
            (Kind::Heading, None) => match w.get_heading(id)? {
                Some(h) => w
                    .list_headings_for_project(&h.project_id)?
                    .into_iter()
                    .map(|h| h.id)
                    .collect(),
                None => Vec::new(),
            },
            (Kind::ChecklistItem, None) => match w.get_checklist_item(id)? {
                Some(c) => w
                    .list_checklist_items(&c.task_id)?
                    .into_iter()
                    .map(|c| c.id)
                    .collect(),
                None => Vec::new(),
            },
            (Kind::Project, None) => {
                let area = w.query().project(id)?.and_then(|p| p.area_id);
                w.list_projects()?
                    .into_iter()
                    .filter(|p| p.area_id == area)
                    .map(|p| p.id)
                    .collect()
            }
            (Kind::Area, None) => w.list_areas()?.into_iter().map(|a| a.id).collect(),
            _ => Vec::new(),
        })
    }

    /// A list tasks are ordered in by hand, for `place`.
    fn task_list(&self, view: &str) -> Result<View> {
        Ok(match view {
            "inbox" => View::Inbox,
            "today" => View::Today,
            other => match other.split_once(':') {
                Some(("project", p)) if !p.is_empty() => {
                    View::Project(self.id(&Target::parse(p.into()))?)
                }
                Some(("area", a)) if !a.is_empty() => View::Area(self.id(&Target::parse(a.into()))?),
                _ => {
                    return Err(invalid(format!(
                        "tasks are placed in \"inbox\", \"today\", \"project:<id>\" or \"area:<id>\", not {other:?}"
                    )))
                }
            },
        })
    }

    /// A repeat rule given as JSON ([`RepeatInput`]), checked as the
    /// window checks one.
    fn repeat(&self, json: &str) -> Result<RepeatRule> {
        let input: RepeatInput = serde_json::from_str(json)
            .map_err(|e| invalid(format!("\"repeat\" is not a repeat rule: {e}")))?;
        let until = input
            .until
            .as_deref()
            .map(|text| self.deadline(text))
            .transpose()?
            .flatten();
        let left = match input.count {
            None => None,
            Some(0) => return Err(invalid("a repeat's \"count\" is at least 1".into())),
            Some(count) => Some(count - 1),
        };
        let rule = RepeatRule {
            every: input.every,
            frequency: input.frequency,
            after_completion: input.after_completion,
            // Set from the task's date when the rule is given to it.
            start: self.today,
            until,
            left,
            paused: false,
        };
        rule.check()
            .map_err(|why| invalid(format!("repeat: {why}")))?;
        Ok(rule)
    }

    fn home(&self, to: &Destination) -> Result<Home> {
        Ok(match to {
            Destination::Inbox | Destination::None => Home::Inbox,
            Destination::Area(area) => Home::Area(self.id(area)?),
            Destination::Project(project, heading) => Home::Project {
                project: self.id(project)?,
                heading: heading.as_ref().map(|h| self.id(h)).transpose()?,
            },
        })
    }

    /// What kind of item `id` is, as the batch sees it now.
    fn kind(&self, w: &Writer<'_>, id: &str) -> Result<Kind> {
        let q = w.query();
        if q.task(id)?.is_some() {
            return Ok(Kind::Task);
        }
        if q.project(id)?.is_some() {
            return Ok(Kind::Project);
        }
        if q.area(id)?.is_some() {
            return Ok(Kind::Area);
        }
        if w.get_heading(id)?.is_some() {
            return Ok(Kind::Heading);
        }
        if w.get_checklist_item(id)?.is_some() {
            return Ok(Kind::ChecklistItem);
        }
        Err(Error::NotFound(format!("no item has the ID {id:?}")))
    }

    /// Refuse a change to an item of `kind` the client may not change:
    /// an area needs Areas, anything else Organise (#208).
    fn may_change(&self, kind: Kind) -> Result<()> {
        let (allowed, needs) = match kind {
            Kind::Area => (self.areas, Permission::Areas),
            _ => (self.organise, Permission::Organise),
        };
        match allowed {
            true => Ok(()),
            false => Err(Error::PermissionDenied(format!(
                "{} does not have the {} permission",
                self.client,
                needs.name()
            ))),
        }
    }

    fn not(&self, kind: Kind, op: &str, id: &str) -> Error {
        invalid(format!("{op} does not apply to {} {id:?}", kind.name()))
    }

    fn tag_id(&self, w: &Writer<'_>, name: &str) -> Result<String> {
        w.query().tag_named(name)?.map(|t| t.id).ok_or_else(|| {
            invalid(format!(
                "there is no tag {name:?}; `tag` takes an existing tag; a new task or project can make one"
            ))
        })
    }

    /// Give `item`, just made, the tags named: each once, whatever its
    /// case, and any that does not exist yet made first (#206).
    fn tag_new(&self, w: &mut Writer<'_>, item: Tagged<'_>, names: &[String]) -> Result<()> {
        let mut given = Vec::new();
        for name in names {
            let id = match w.query().tag_named(name)? {
                Some(tag) => tag.id,
                None => {
                    let mut tag = Tag::new(new_id(), name.as_str(), None);
                    w.add_tag(&mut tag)?;
                    tag.id
                }
            };
            if !given.contains(&id) {
                w.add_tag_to(item, &id)?;
                given.push(id);
            }
        }
        Ok(())
    }

    /// Remember in `record` each item `change` may change, before it is
    /// made (#204): its target; a project's tasks when finishing or
    /// reopening it closes or opens them; a heading's tasks when it moves
    /// with them; a series' rule holders when a task takes the rule; and a
    /// placed item's list, which placing can renumber (#207). What it
    /// creates is recorded once made. Completing a repeating task makes its
    /// next occurrence, which is the series' doing and is not part of the
    /// action: undo reopens the task as the window does, and the occurrence
    /// stays.
    pub fn touch(&self, w: &Writer<'_>, record: &mut Recorder, change: &Change) -> Result<()> {
        let target = match &change.op {
            Op::CreateTask { .. }
            | Op::CreateProject { .. }
            | Op::CreateHeading { .. }
            | Op::AddChecklistItem { .. }
            | Op::CreateArea { .. } => return Ok(()),
            // Giving a task a rule takes it from the rest of its series.
            Op::Update {
                id,
                repeat: Some(_),
                ..
            } => {
                let id = self.id(id)?;
                record.touch(w, &id)?;
                return Ok(record.touch_series(w, &id)?);
            }
            // A heading moves with the tasks under it.
            Op::Move { id, .. } => {
                let id = self.id(id)?;
                record.touch(w, &id)?;
                return Ok(record.touch_heading_tasks(w, &id)?);
            }
            // Deleting a heading takes it off the tasks under it.
            Op::Delete { id } => {
                let id = self.id(id)?;
                record.touch(w, &id)?;
                return Ok(record.touch_heading_tasks(w, &id)?);
            }
            // Placing an item can renumber its whole list.
            Op::Place { id, view, .. } => {
                let id = self.id(id)?;
                for item in self.list_of(w, &id, view.as_deref())? {
                    record.touch(w, &item)?;
                }
                return Ok(record.touch(w, &id)?);
            }
            Op::Update { id, .. }
            | Op::RenameArea { id, .. }
            | Op::Tag { id, .. }
            | Op::Check { id, .. }
            | Op::Trash { id, .. } => id,
            Op::Finish { id, .. } | Op::Reopen { id } => {
                let id = self.id(id)?;
                record.touch(w, &id)?;
                if w.query().project(&id)?.is_some() {
                    record.touch_project_tasks(w, &id)?;
                }
                return Ok(());
            }
        };
        Ok(record.touch(w, &self.id(target)?)?)
    }

    /// Make one change in batch `w`. Returns the ID of what it created,
    /// with the IDs of anything made inside it (a new task's checklist).
    pub fn apply(&mut self, w: &mut Writer<'_>, change: &Change) -> Result<Created> {
        let mut inside = Vec::new();
        let created = match &change.op {
            Op::CreateTask {
                title,
                notes,
                when,
                deadline,
                home,
                tags,
                reminder,
                repeat,
                checklist,
            } => {
                // Everything typed is read before anything is made.
                let when = when.as_deref().map(|w| self.when(w)).transpose()?;
                let deadline = deadline.as_deref().map(|d| self.deadline(d)).transpose()?;
                let reminder = reminder.as_deref().map(|r| self.reminder(r)).transpose()?;
                let repeat = repeat.as_deref().map(|r| self.repeat(r)).transpose()?;
                let id = new_id();
                let mut task = Task::new(&id, title.as_str(), 0.0);
                let home = self.home(home)?;
                w.check_destination(&home)?;
                home.apply(&mut task);
                task.notes = notes.clone().unwrap_or_default();
                w.add_task(&mut task)?;
                if let Some(when) = &when {
                    w.set_task_schedule(&id, when, self.today)?;
                }
                if let Some(deadline) = deadline {
                    w.set_task_deadline(&id, deadline)?;
                }
                // A repeat starts on the task's date, and a reminder dates
                // an undated task today, as in the window.
                if let Some(rule) = repeat {
                    w.set_task_repeat(&id, Some(rule), self.today)?;
                }
                if let Some(time) = reminder {
                    w.remind_task_at(&id, time, self.today)?;
                }
                self.tag_new(w, Tagged::Task(&id), tags)?;
                for (i, title) in checklist.iter().enumerate() {
                    let item = new_id();
                    w.add_checklist_item(&mut ChecklistItem::new(
                        &item,
                        id.as_str(),
                        title.as_str(),
                        i as f64,
                    ))?;
                    inside.push(item);
                }
                Some(id)
            }
            Op::CreateProject {
                title,
                notes,
                when,
                deadline,
                area,
                tags,
            } => {
                let id = new_id();
                let mut project = Project::new(&id, title.as_str(), 0.0);
                project.area_id = area.as_ref().map(|a| self.id(a)).transpose()?;
                if let Some(area) = &project.area_id {
                    w.check_destination(&Home::Area(area.clone()))?;
                }
                project.notes = notes.clone().unwrap_or_default();
                w.add_project(&mut project)?;
                if let Some(when) = when {
                    w.set_project_schedule(&id, &self.when(when)?, self.today)?;
                }
                if let Some(deadline) = deadline {
                    w.set_project_deadline(&id, self.deadline(deadline)?)?;
                }
                self.tag_new(w, Tagged::Project(&id), tags)?;
                Some(id)
            }
            Op::CreateHeading { project, title } => {
                let id = new_id();
                let project = self.id(project)?;
                w.check_destination(&Home::Project {
                    project: project.clone(),
                    heading: None,
                })?;
                w.add_heading(&mut Heading::new(&id, project, title.as_str(), 0.0))?;
                Some(id)
            }
            Op::AddChecklistItem { task, title } => {
                let id = new_id();
                w.add_checklist_item(&mut ChecklistItem::new(
                    &id,
                    self.id(task)?,
                    title.as_str(),
                    0.0,
                ))?;
                Some(id)
            }
            Op::CreateArea { title, tags } => {
                let id = new_id();
                w.add_area(&mut Area::new(&id, title.as_str(), 0.0))?;
                self.tag_new(w, Tagged::Area(&id), tags)?;
                Some(id)
            }
            Op::Update {
                id,
                title,
                notes,
                when,
                deadline,
                reminder,
                repeat,
                paused,
            } => {
                let id = self.id(id)?;
                let kind = self.kind(w, &id)?;
                // What only a task has, and what only a title is to a
                // heading or checklist item.
                fn given(fields: &[(&'static str, bool)]) -> Option<&'static str> {
                    fields
                        .iter()
                        .find(|(_, given)| *given)
                        .map(|(name, _)| *name)
                }
                let task_only = given(&[
                    ("reminder", reminder.is_some()),
                    ("repeat", repeat.is_some()),
                    ("paused", paused.is_some()),
                ]);
                let more_than_a_title = task_only.or(given(&[
                    ("notes", notes.is_some()),
                    ("when", when.is_some()),
                    ("deadline", deadline.is_some()),
                ]));
                match (kind, task_only, more_than_a_title) {
                    (Kind::Project, Some(field), _)
                    | (Kind::Heading | Kind::ChecklistItem, _, Some(field)) => {
                        return Err(invalid(format!("a {} has no {field:?}", kind.name())))
                    }
                    _ => {}
                }
                match kind {
                    Kind::Task => {
                        // Everything typed is read before anything changes.
                        let when = when.as_deref().map(|w| self.when(w)).transpose()?;
                        let deadline = deadline.as_deref().map(|d| self.deadline(d)).transpose()?;
                        let reminder = reminder
                            .as_deref()
                            .map(|r| self.reminder_or_none(r))
                            .transpose()?;
                        let repeat = self.repeat_change(w, &id, repeat.as_deref(), *paused)?;
                        if let Some(title) = title {
                            w.rename_task(&id, title)?;
                        }
                        if let Some(notes) = notes {
                            w.set_task_notes(&id, notes)?;
                        }
                        if let Some(when) = &when {
                            w.set_task_schedule(&id, when, self.today)?;
                        }
                        if let Some(deadline) = deadline {
                            w.set_task_deadline(&id, deadline)?;
                        }
                        // As for a new task: the rule starts on the task's
                        // date, and a reminder dates an undated task today.
                        if let Some(rule) = repeat {
                            w.set_task_repeat(&id, rule, self.today)?;
                        }
                        match reminder {
                            None => {}
                            Some(None) => w.set_task_reminder(&id, None)?,
                            Some(Some(time)) => w.remind_task_at(&id, time, self.today)?,
                        }
                    }
                    Kind::Heading => {
                        if let Some(title) = title {
                            w.rename_heading(&id, title)?;
                        }
                    }
                    Kind::ChecklistItem => {
                        if let Some(title) = title {
                            w.rename_checklist_item(&id, title)?;
                        }
                    }
                    Kind::Project => {
                        if let Some(title) = title {
                            w.rename_project(&id, title)?;
                        }
                        if let Some(notes) = notes {
                            w.set_project_notes(&id, notes)?;
                        }
                        if let Some(when) = when {
                            w.set_project_schedule(&id, &self.when(when)?, self.today)?;
                        }
                        if let Some(deadline) = deadline {
                            w.set_project_deadline(&id, self.deadline(deadline)?)?;
                        }
                    }
                    kind => return Err(self.not(kind, "update", &id)),
                }
                None
            }
            Op::RenameArea { id, title } => {
                let id = self.id(id)?;
                w.rename_area(&id, title)?;
                None
            }
            Op::Finish {
                id,
                outcome,
                open_tasks,
            } => {
                let id = self.id(id)?;
                match (self.kind(w, &id)?, outcome, open_tasks) {
                    (Kind::Task, Outcome::Completed, None) => {
                        w.complete_task_on(&id, self.today)?
                    }
                    (Kind::Task, Outcome::Canceled, None) => w.cancel_task(&id)?,
                    (Kind::Task, _, Some(_)) => {
                        return Err(invalid("\"open_tasks\" is for projects".into()))
                    }
                    (Kind::Project, outcome, Some(open_tasks)) => {
                        w.finish_project(&id, *outcome, *open_tasks)?
                    }
                    (Kind::Project, _, None) => {
                        return Err(invalid(
                            "finishing a project needs \"open_tasks\": \"complete\" or \"cancel\""
                                .into(),
                        ))
                    }
                    (kind, _, _) => return Err(self.not(kind, "finishing", &id)),
                }
                None
            }
            Op::Reopen { id } => {
                let id = self.id(id)?;
                match self.kind(w, &id)? {
                    Kind::Task => w.uncomplete_task(&id)?,
                    Kind::Project => w.reopen_project(&id)?,
                    kind => return Err(self.not(kind, "reopen", &id)),
                }
                None
            }
            Op::Move { id, to } => {
                let id = self.id(id)?;
                match (self.kind(w, &id)?, to) {
                    (Kind::Task, Destination::None) => {
                        return Err(invalid("a task moves to \"inbox\", not \"none\"".into()))
                    }
                    (Kind::Task, to) => w.set_task_home(&id, &self.home(to)?)?,
                    (Kind::Project, Destination::None) => w.set_project_area(&id, None)?,
                    (Kind::Project, Destination::Area(area)) => {
                        w.set_project_area(&id, Some(&self.id(area)?))?
                    }
                    (Kind::Project, _) => {
                        return Err(invalid(
                            "a project moves to \"area:<id>\" or \"none\"".into(),
                        ))
                    }
                    // With the tasks under it, last among the project's
                    // headings, as the window moves one.
                    (Kind::Heading, Destination::Project(project, None)) => {
                        w.move_heading_to_project(&id, &self.id(project)?)?
                    }
                    (Kind::Heading, _) => {
                        return Err(invalid(
                            "a heading moves to \"project:<id>\", with no \"heading_id\"".into(),
                        ))
                    }
                    (kind, _) => return Err(self.not(kind, "move", &id)),
                }
                None
            }
            Op::Place { id, view, after } => {
                let id = self.id(id)?;
                let after = after.as_ref().map(|a| self.id(a)).transpose()?;
                let after = after.as_deref();
                let kind = self.kind(w, &id)?;
                self.may_change(kind)?;
                match (kind, view) {
                    (Kind::Task, Some(view)) => {
                        let view = self.task_list(view)?;
                        w.place_task(&view, self.today, &id, after)?
                    }
                    (Kind::Task, None) => {
                        return Err(invalid(
                            "placing a task needs the \"view\" it is ordered in".into(),
                        ))
                    }
                    (Kind::Heading, None) => w.place_heading(&id, after)?,
                    (Kind::ChecklistItem, None) => w.place_checklist_item(&id, after)?,
                    // Among its area's projects, or those in no area; filing
                    // it elsewhere is `move`.
                    (Kind::Project, None) => {
                        let area = w.query().project(&id)?.and_then(|p| p.area_id);
                        w.place_project_in_area(&id, area.as_deref(), after)?
                    }
                    // Among the sidebar's areas.
                    (Kind::Area, None) => w.place_area(&id, after)?,
                    (kind, Some(_)) => {
                        return Err(invalid(format!(
                            "\"view\" is for tasks; a {} is placed among its own",
                            kind.name()
                        )))
                    }
                }
                None
            }
            Op::Tag { id, tag, on } => {
                let id = self.id(id)?;
                let kind = self.kind(w, &id)?;
                self.may_change(kind)?;
                let tag = self.tag_id(w, tag)?;
                let item = match kind {
                    Kind::Task => Tagged::Task(&id),
                    Kind::Project => Tagged::Project(&id),
                    Kind::Area => Tagged::Area(&id),
                    kind => return Err(self.not(kind, "tag", &id)),
                };
                match on {
                    true => w.add_tag_to(item, &tag)?,
                    false => w.remove_tag_from(item, &tag)?,
                }
                None
            }
            Op::Check { id, done } => {
                w.set_checklist_item_done(&self.id(id)?, *done)?;
                None
            }
            Op::Trash { id, restore } => {
                let id = self.id(id)?;
                match (self.kind(w, &id)?, restore) {
                    (Kind::Task, false) => w.trash_task(&id)?,
                    (Kind::Task, true) => w.restore_task(&id)?,
                    (Kind::Project, false) => w.trash_project(&id)?,
                    (Kind::Project, true) => w.restore_project(&id)?,
                    (Kind::Area, _) if !self.areas => {
                        return Err(Error::PermissionDenied(
                            "trashing or restoring an area needs the Areas permission too".into(),
                        ))
                    }
                    (Kind::Area, false) => w.trash_area(&id)?,
                    (Kind::Area, true) => w.restore_area(&id)?,
                    (kind, _) => return Err(self.not(kind, "trash", &id)),
                }
                None
            }
            // As the window deletes them: a heading's tasks stay in its
            // project, above the headings. A task, project or area is
            // never deleted, only moved to the Trash, and nothing here
            // empties the Trash.
            Op::Delete { id } => {
                let id = self.id(id)?;
                match self.kind(w, &id)? {
                    Kind::Heading => w.delete_heading(&id).map(|_| ())?,
                    Kind::ChecklistItem => w.delete_checklist_item(&id)?,
                    kind => {
                        return Err(invalid(format!(
                            "a {} is not deleted: it goes to the Trash with \"trash\"; \"delete\" is for headings and checklist items",
                            kind.name()
                        )))
                    }
                }
                None
            }
        };
        if let (Some(name), Some(id)) = (&change.reference, &created) {
            if self.refs.insert(name.clone(), id.clone()).is_some() {
                return Err(invalid(format!("ref {name:?} is given twice")));
            }
        }
        Ok(Created {
            id: created,
            inside,
        })
    }
}

/// What one change created.
#[derive(Debug, Default)]
pub(crate) struct Created {
    /// The item the change made, returned to the caller.
    pub id: Option<String>,
    /// Items made inside it, recorded so undo takes them too.
    pub inside: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Task,
    Project,
    Area,
    Heading,
    ChecklistItem,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Task => "task",
            Kind::Project => "project",
            Kind::Area => "area",
            Kind::Heading => "heading",
            Kind::ChecklistItem => "checklist item",
        }
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
