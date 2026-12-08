use jiff::civil::Date;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use super::batch::Writer;
use super::schema::{fingerprint, BASELINE, BASELINE_VERSION, MIGRATIONS};
use super::trash;
use crate::domain::{
    Area, ChecklistItem, ChecklistProgress, DeletedHeading, Heading, Home, Outcome, Project,
    Schedule, Status, Task,
};
use crate::error::{MattersError, Result};

/// Columns read by [`Database::map_task_row`], in its expected order.
pub(crate) const TASK_COLUMNS: &str =
    "id, area_id, project_id, heading_id, title, notes, start_date,
     time_of_day, is_someday, deadline, status, completed_at, sort_order,
     created_at, updated_at, trashed_at, today_order, reminder_time,
     repeat_rule, repeat_series, repeat_date, goal_id";

/// Columns read by [`Database::map_area_row`], in its expected order.
pub(crate) const AREA_COLUMNS: &str = "id, title, sort_order, created_at, updated_at, trashed_at";

/// The newest schema version this build knows: the baseline's, or the
/// last migration's after it.
pub const LATEST_SCHEMA: i64 = latest_version(MIGRATIONS);

/// The version a database is at once `migrations` have all run.
const fn latest_version(migrations: &[(i64, &str)]) -> i64 {
    match migrations.last() {
        Some(&(version, _)) => version,
        None => BASELINE_VERSION,
    }
}

/// Columns read by [`Database::map_project_row`], in its expected order.
pub(crate) const PROJECT_COLUMNS: &str =
    "id, area_id, title, notes, start_date, time_of_day, is_someday,
     deadline, status, completed_at, sort_order, created_at, updated_at, trashed_at, goal_id";

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    /// The sync engine's document while sync is on (`super::sync`). Locked
    /// after `conn`, never before it.
    engine: Arc<Mutex<Option<crate::crdt::Document>>>,
    /// This open's sealing writer and collection membership, if any
    /// (`super::sealing`, `super::membership`). Locked after `engine`.
    sealing: Arc<Mutex<super::sealing::SyncKeys>>,
}

impl Database {
    /// The per-user database location: `<data dir>/matters/matters.db`.
    ///
    /// The data dir follows the platform convention (`dirs::data_dir`); on
    /// Linux that is `$XDG_DATA_HOME` when it is an absolute path, otherwise
    /// `$HOME/.local/share`, as the XDG Base Directory spec requires.
    pub fn default_path() -> Result<PathBuf> {
        dirs::data_dir()
            .map(|dir| dir.join("matters").join("matters.db"))
            .ok_or(MattersError::NoDataDir)
    }

    /// Open (creating if needed) the per-user database at [`Self::default_path`].
    ///
    /// Any failure is returned to the caller; there is deliberately no silent
    /// fallback to an in-memory store, which would discard the user's work.
    pub fn open_default() -> Result<Self> {
        Self::open(Self::default_path()?)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::with_connection(conn)
    }

    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        if mode != "wal" {
            return Err(MattersError::Validation(format!(
                "file-backed storage requires WAL journal mode; SQLite selected {mode}"
            )));
        }
        Self::with_connection(conn)
    }

    fn with_connection(conn: Connection) -> Result<Self> {
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            engine: Arc::new(Mutex::new(None)),
            sealing: Arc::new(Mutex::new(Default::default())),
        };
        db.init_schema()?;
        let engine = super::sync::load_engine(&db.lock_conn())?;
        *db.lock_engine(&db.lock_conn())? = engine;
        let required = super::membership::joined_and_active(&db.lock_conn())?;
        db.lock_sealing().required = required;
        Ok(db)
    }

    /// The connection, locked. A panic while it was held (#45) poisons the
    /// lock; the connection is then taken back as SQLite left it: whatever
    /// the panicking call had not committed is rolled back, and writes are
    /// allowed again, so one panic does not disable every later call.
    pub(crate) fn lock_conn(&self) -> MutexGuard<'_, Connection> {
        match self.conn.lock() {
            Ok(conn) => conn,
            Err(poisoned) => {
                self.conn.clear_poison();
                let conn = poisoned.into_inner();
                if !conn.is_autocommit() {
                    let _ = conn.execute_batch("ROLLBACK");
                }
                let _ = conn.pragma_update(None, "query_only", false);
                conn
            }
        }
    }

    /// The engine, locked after `conn`. A panic while it was held may have
    /// left it half-changed, so it is rebuilt from the journal, as the
    /// connection now holds it.
    fn lock_engine(
        &self,
        conn: &Connection,
    ) -> Result<MutexGuard<'_, Option<crate::crdt::Document>>> {
        match self.engine.lock() {
            Ok(engine) => Ok(engine),
            Err(poisoned) => {
                self.engine.clear_poison();
                let mut engine = poisoned.into_inner();
                super::receive::reload(conn, &mut engine)?;
                Ok(engine)
            }
        }
    }

    /// The sealing and membership state, locked after `engine`. It holds
    /// keys and the authority as last committed; a call that panicked
    /// while it held them changed nothing durable, and a membership it had
    /// taken out reads as sync not resumed until the next resume.
    fn lock_sealing(&self) -> MutexGuard<'_, super::sealing::SyncKeys> {
        self.sealing.lock().unwrap_or_else(|poisoned| {
            self.sealing.clear_poison();
            poisoned.into_inner()
        })
    }

    /// The connection and the engine, locked in that order.
    pub(crate) fn with_engine<T>(
        &self,
        f: impl FnOnce(&mut Connection, &mut Option<crate::crdt::Document>) -> Result<T>,
    ) -> Result<T> {
        let mut conn = self.lock_conn();
        let mut engine = self.lock_engine(&conn)?;
        f(&mut conn, &mut engine)
    }

    /// The connection, the engine and the sealing and membership state,
    /// locked in that order.
    pub(crate) fn with_sealing<T>(
        &self,
        f: impl FnOnce(
            &mut Connection,
            &mut Option<crate::crdt::Document>,
            &mut super::sealing::SyncKeys,
        ) -> Result<T>,
    ) -> Result<T> {
        let mut conn = self.lock_conn();
        let mut engine = self.lock_engine(&conn)?;
        let mut sealing = self.lock_sealing();
        f(&mut conn, &mut engine, &mut sealing)
    }

    fn init_schema(&self) -> Result<()> {
        let mut conn = self.lock_conn();
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
        make_or_check_baseline(&mut conn)?;
        migrate(&mut conn, MIGRATIONS)
    }

    /// Start this open over from the database as it is now (#45), as a
    /// fresh open would: the sync engine is rebuilt from the journal, and
    /// this open's sealing writer and membership are dropped. Every clone
    /// of this handle sees it. The SQLite connection is kept: it already
    /// reads what other opens commit.
    ///
    /// This is how a handle that another open superseded
    /// ([`MattersError::Superseded`]) goes on: nothing is lost, since each
    /// refused write changed nothing. A joined device then calls
    /// `resume_sync` again, which makes this open its writer once more;
    /// until then its writes wait for the keys, as after any open.
    ///
    /// A database a newer Matters has written since is refused with
    /// [`MattersError::NewerSchema`], and nothing changes.
    pub fn reopen(&self) -> Result<()> {
        self.with_sealing(|conn, engine, sync| {
            schema_version(conn, LATEST_SCHEMA)?;
            let fresh = super::sync::load_engine(conn)?;
            let required = super::membership::joined_and_active(conn)?;
            *engine = fresh;
            *sync = Default::default();
            sync.required = required;
            Ok(())
        })
    }

    /// Read through the connection. SQLite refuses any write for the
    /// duration (`PRAGMA query_only`), so this can't bypass the typed
    /// operations.
    pub fn with_conn<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let conn = self.lock_conn();
        conn.pragma_update(None, "query_only", true)?;
        let result = f(&conn);
        conn.pragma_update(None, "query_only", false)?;
        result
    }

    /// Raw read-write access, for tests that stage states the typed
    /// operations never produce. Only with the `test-support` feature.
    #[cfg(feature = "test-support")]
    pub fn with_raw_conn<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T>,
    {
        let mut conn = self.lock_conn();
        f(&mut conn)
    }

    /// Panic while holding every lock, halfway through an explicit write
    /// transaction, as a bug inside a call would: tests check that the
    /// database recovers (#45). Only with the `test-support` feature.
    #[cfg(feature = "test-support")]
    pub fn panic_holding_locks(&self) {
        let _ = self.with_sealing(|conn, _, _| -> Result<()> {
            conn.execute_batch("BEGIN; DELETE FROM tasks;")?;
            panic!("a bug while every lock is held");
        });
    }

    // =========================================================================
    // Area Operations
    // =========================================================================

    /// Create an area at the end of the sidebar list.
    pub fn add_area(&self, area: &mut Area) -> Result<()> {
        self.batch(|w| w.add_area(area))
    }

    pub fn create_area(&self, area: &Area) -> Result<()> {
        self.batch(|w| w.create_area(area))
    }

    pub fn get_area(&self, id: &str) -> Result<Option<Area>> {
        Self::area_in(&self.lock_conn(), id)
    }

    /// [`Self::get_area`] in `conn`.
    pub(crate) fn area_in(conn: &Connection, id: &str) -> Result<Option<Area>> {
        let mut stmt = conn.prepare(&format!("SELECT {AREA_COLUMNS} FROM areas WHERE id = ?1"))?;
        let area = stmt.query_row(params![id], Self::map_area_row).optional()?;
        Ok(area)
    }

    /// Areas not in the Trash, in sidebar order.
    pub fn list_areas(&self) -> Result<Vec<Area>> {
        Self::live_areas_in(&self.lock_conn())
    }

    /// [`Self::list_areas`] in `conn`.
    pub(crate) fn live_areas_in(conn: &Connection) -> Result<Vec<Area>> {
        Self::select_areas(
            conn,
            &format!(
                "{} ORDER BY sort_order ASC, created_at ASC, id ASC",
                trash::LIVE_AREA
            ),
        )
    }

    /// Trashed areas, most recently trashed first.
    pub fn list_trashed_areas(&self) -> Result<Vec<Area>> {
        Self::select_areas(
            &self.lock_conn(),
            &format!("{} ORDER BY trashed_at DESC, id ASC", trash::TRASHED_AREA),
        )
    }

    fn select_areas(conn: &Connection, filter_and_order: &str) -> Result<Vec<Area>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {AREA_COLUMNS} FROM areas WHERE {filter_and_order}"
        ))?;
        let rows = stmt.query_map([], Self::map_area_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Rename an area. The name is cleaned like a task title
    /// ([`Task::clean_title`]); a blank name is refused.
    pub fn rename_area(&self, id: &str, title: &str) -> Result<()> {
        self.batch(|w| w.rename_area(id, title))
    }

    /// Rename a project. The name is cleaned like a task title
    /// ([`Task::clean_title`]); a blank name is refused.
    pub fn rename_project(&self, id: &str, title: &str) -> Result<()> {
        self.batch(|w| w.rename_project(id, title))
    }

    /// File a project in an area, or take it out of one (`None`), at the
    /// end of the area's projects. Neither the project nor the area may be
    /// in the Trash, the project itself or through its area, so a project
    /// in the Trash is put back only with Put Back. This is the only way a
    /// project changes area; filing it where it already is changes nothing.
    pub fn set_project_area(&self, project_id: &str, area_id: Option<&str>) -> Result<()> {
        self.batch(|w| w.set_project_area(project_id, area_id))
    }

    /// Move an area to the Trash, taking its projects and tasks with it: they
    /// leave every view, and the Trash lists the area in their place. Its
    /// contents keep their own state, so Put Back restores them as they were.
    pub fn trash_area(&self, id: &str) -> Result<()> {
        self.batch(|w| w.trash_area(id))
    }

    /// Put a trashed area back with its projects and tasks. Anything trashed
    /// on its own before the area stays in the Trash.
    pub fn restore_area(&self, id: &str) -> Result<()> {
        self.batch(|w| w.restore_area(id))
    }

    // =========================================================================
    // Project Operations
    // =========================================================================

    /// Create a project at the end of the sidebar list.
    pub fn add_project(&self, project: &mut Project) -> Result<()> {
        self.batch(|w| w.add_project(project))
    }

    pub fn create_project(&self, project: &Project) -> Result<()> {
        self.batch(|w| w.create_project(project))
    }

    pub fn get_project(&self, id: &str) -> Result<Option<Project>> {
        Self::project_in(&self.lock_conn(), id)
    }

    /// [`Self::get_project`] in `conn`.
    pub(crate) fn project_in(conn: &Connection, id: &str) -> Result<Option<Project>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1"
        ))?;
        let project = stmt
            .query_row(params![id], Self::map_project_row)
            .optional()?;
        Ok(project)
    }

    /// The open projects not in the Trash (themselves or through their
    /// area), in sidebar order. Finished projects are listed by
    /// [`Self::list_finished_projects`].
    pub fn list_projects(&self) -> Result<Vec<Project>> {
        Self::open_projects_in(&self.lock_conn())
    }

    /// [`Self::list_projects`] in `conn`.
    pub(crate) fn open_projects_in(conn: &Connection) -> Result<Vec<Project>> {
        Self::select_projects(
            conn,
            &format!(
                "{} AND status = 'open' ORDER BY sort_order ASC, created_at ASC, id ASC",
                trash::LIVE_PROJECT
            ),
        )
    }

    /// Completed and canceled projects not in the Trash, most recently
    /// finished first, as the Logbook lists them.
    pub fn list_finished_projects(&self) -> Result<Vec<Project>> {
        Self::finished_projects_in(&self.lock_conn())
    }

    /// [`Self::list_finished_projects`] in `conn`.
    pub(crate) fn finished_projects_in(conn: &Connection) -> Result<Vec<Project>> {
        Self::select_projects(
            conn,
            &format!(
                "{} AND status IN ('completed', 'canceled')
             ORDER BY completed_at DESC, updated_at DESC, id ASC",
                trash::LIVE_PROJECT
            ),
        )
    }

    /// Complete or cancel a project (`outcome`), closing its open tasks as
    /// `open_tasks` says: the caller must choose, so no task is closed
    /// without being asked about (#55). The tasks this closes are marked,
    /// and [`Self::reopen_project`] reopens exactly those; tasks finished
    /// before keep their state. Tasks in the Trash are left as they are.
    ///
    /// The project must be open and not in the Trash, itself or through its
    /// area.
    pub fn finish_project(&self, id: &str, outcome: Outcome, open_tasks: Outcome) -> Result<()> {
        self.batch(|w| w.finish_project(id, outcome, open_tasks))
    }

    /// Undo [`Self::finish_project`]: the project is open again, and so are
    /// the tasks finishing it closed, unless they were reopened or finished
    /// by hand since. The project must be finished and not in the Trash.
    pub fn reopen_project(&self, id: &str) -> Result<()> {
        self.batch(|w| w.reopen_project(id))
    }

    /// The status of project `id`; `NotFound` when it doesn't exist or is in
    /// the Trash, itself or through its area.
    fn live_project_status(conn: &Connection, id: &str) -> Result<Status> {
        let status: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT status FROM projects WHERE id = ?1 AND {}",
                    trash::LIVE_PROJECT
                ),
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        status
            .map(|s| Status::from_str_loose(&s))
            .ok_or_else(|| MattersError::NotFound {
                entity: "project",
                id: id.to_string(),
            })
    }

    /// Projects the Trash lists, most recently trashed first. A project in a
    /// trashed area is represented by the area (`list_trashed_areas`).
    pub fn list_trashed_projects(&self) -> Result<Vec<Project>> {
        Self::select_projects(
            &self.lock_conn(),
            &format!(
                "{} ORDER BY trashed_at DESC, id ASC",
                trash::LISTED_TRASHED_PROJECT
            ),
        )
    }

    fn select_projects(conn: &Connection, filter_and_order: &str) -> Result<Vec<Project>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE {filter_and_order}"
        ))?;
        let rows = stmt.query_map([], Self::map_project_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Replace a project's notes.
    pub fn set_project_notes(&self, id: &str, notes: &str) -> Result<()> {
        self.batch(|w| w.set_project_notes(id, notes))
    }

    /// Set a project's When ([`Project::apply_schedule`]): start date,
    /// evening and Someday change together.
    pub fn set_project_schedule(&self, id: &str, schedule: &Schedule, today: Date) -> Result<()> {
        self.batch(|w| w.set_project_schedule(id, schedule, today))
    }

    /// Set or clear a project's deadline.
    pub fn set_project_deadline(&self, id: &str, deadline: Option<Date>) -> Result<()> {
        self.batch(|w| w.set_project_deadline(id, deadline))
    }

    /// Move a project to the Trash, taking its tasks with it: they leave
    /// every view, and the Trash lists the project in their place. Tasks keep
    /// their own state, so Put Back restores the project as it was.
    pub fn trash_project(&self, id: &str) -> Result<()> {
        self.batch(|w| w.trash_project(id))
    }

    /// Put a trashed project back with its tasks. A task that was trashed on
    /// its own before the project stays in the Trash.
    pub fn restore_project(&self, id: &str) -> Result<()> {
        self.batch(|w| w.restore_project(id))
    }

    // =========================================================================
    // Heading Operations
    // =========================================================================

    pub fn create_heading(&self, heading: &Heading) -> Result<()> {
        self.batch(|w| w.create_heading(heading))
    }

    /// Add `heading` at the end of its project's headings. Its title is
    /// cleaned like a task's ([`Task::clean_title`]); a blank one, or a
    /// project that doesn't exist, is refused and nothing is added.
    pub fn add_heading(&self, heading: &mut Heading) -> Result<()> {
        self.batch(|w| w.add_heading(heading))
    }

    pub fn get_heading(&self, id: &str) -> Result<Option<Heading>> {
        Self::heading_in(&self.lock_conn(), id)
    }

    /// [`Self::get_heading`] in `conn`.
    pub(crate) fn heading_in(conn: &Connection, id: &str) -> Result<Option<Heading>> {
        Ok(conn
            .query_row(
                "SELECT id, project_id, title, sort_order, created_at, updated_at
                 FROM headings WHERE id = ?1",
                params![id],
                Self::map_heading_row,
            )
            .optional()?)
    }

    /// Rename a heading; the title is cleaned and a blank one refused, as
    /// for [`Self::add_heading`].
    pub fn rename_heading(&self, id: &str, title: &str) -> Result<()> {
        self.batch(|w| w.rename_heading(id, title))
    }

    /// A project's headings in their order. Tied keys (headings never
    /// arranged) fall back to the order they were added.
    pub fn list_headings_for_project(&self, project_id: &str) -> Result<Vec<Heading>> {
        Self::headings_of(&self.lock_conn(), project_id)
    }

    /// [`Self::list_headings_for_project`] in `conn`.
    pub(crate) fn headings_of(conn: &Connection, project_id: &str) -> Result<Vec<Heading>> {
        let mut stmt = conn.prepare(
            "SELECT id, project_id, title, sort_order, created_at, updated_at
             FROM headings WHERE project_id = ?1
             ORDER BY sort_order ASC, created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![project_id], Self::map_heading_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Delete a heading. Its tasks stay in the project, in the part above
    /// the headings (decided on #22). Returns what [`Self::restore_heading`]
    /// needs to undo it.
    pub fn delete_heading(&self, id: &str) -> Result<DeletedHeading> {
        self.batch(|w| w.delete_heading(id))
    }

    /// Undo [`Self::delete_heading`]: the heading comes back, with the tasks
    /// that were under it and are still in its project without a heading.
    pub fn restore_heading(&self, deleted: &DeletedHeading) -> Result<()> {
        self.batch(|w| w.restore_heading(deleted))
    }

    // =========================================================================
    // Task Operations
    // =========================================================================

    /// Create a task at the end of its lists: its home list (Inbox, area or
    /// project) and Today. Frontends capture tasks with this; `create_task`
    /// keeps the order it is given.
    pub fn add_task(&self, task: &mut Task) -> Result<()> {
        self.batch(|w| w.add_task(task))
    }

    /// Store a new task as given, order keys included. Its home must be
    /// valid: at most one of an area or a project, and a heading only of
    /// its own project ([`Home::of`]); nothing is stored otherwise.
    pub fn create_task(&self, task: &Task) -> Result<()> {
        self.batch(|w| w.create_task(task))
    }

    pub fn get_task(&self, id: &str) -> Result<Option<Task>> {
        Self::task_in(&self.lock_conn(), id)
    }

    /// [`Self::get_task`] in `conn`.
    pub(crate) fn task_in(conn: &Connection, id: &str) -> Result<Option<Task>> {
        let mut stmt = conn.prepare(&format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"))?;
        let task = stmt.query_row(params![id], Self::map_task_row).optional()?;
        Ok(task)
    }

    /// Replace a task's notes.
    ///
    /// Tasks change field by field, never by saving a whole copy: a stale
    /// copy can't undo another edit, and each change is one intent a sync
    /// layer can record. Order, trash state and home change only through
    /// the ordering operations (`crate::ordering`), [`Self::trash_task`] /
    /// [`Self::restore_task`] and [`Self::set_task_home`].
    pub fn set_task_notes(&self, id: &str, notes: &str) -> Result<()> {
        self.batch(|w| w.set_task_notes(id, notes))
    }

    /// Set a task's When ([`Task::apply_schedule`]): start date, evening
    /// and Someday change together.
    pub fn set_task_schedule(&self, id: &str, schedule: &Schedule, today: Date) -> Result<()> {
        self.batch(|w| w.set_task_schedule(id, schedule, today))
    }

    /// Set or clear a task's reminder (#60): the time of day it is due on
    /// the task's start date. Seconds are dropped.
    pub fn set_task_reminder(&self, id: &str, time: Option<jiff::civil::Time>) -> Result<()> {
        self.batch(|w| w.set_task_reminder(id, time))
    }

    /// Remind about task `id` at `time` (to the minute) on its start date.
    /// A reminder needs a date: a task with none, or deferred to Someday, is
    /// scheduled for `today` in the same change.
    pub fn remind_task_at(&self, id: &str, time: jiff::civil::Time, today: Date) -> Result<()> {
        self.batch(|w| w.remind_task_at(id, time, today))
    }

    /// Set or clear a task's deadline.
    pub fn set_task_deadline(&self, id: &str, deadline: Option<Date>) -> Result<()> {
        self.batch(|w| w.set_task_deadline(id, deadline))
    }

    /// Rename a task. The title is cleaned ([`Task::clean_title`]); a blank
    /// title is refused and the task keeps its name.
    pub fn rename_task(&self, id: &str, title: &str) -> Result<()> {
        self.batch(|w| w.rename_task(id, title))
    }

    /// File a task in `home` (the Move popover, SPEC §4), at the end of
    /// that list: under a heading, at the end of the heading's tasks. The
    /// task keeps everything else: its schedule, deadline, notes and
    /// checklist. So a scheduled task sent to the Inbox shows where its
    /// schedule puts it, as the Inbox lists only unscheduled tasks.
    ///
    /// The task must not be in the Trash, and neither may the destination,
    /// itself or through its area; a heading must belong to the project
    /// named with it. Moving a task to where it already is changes nothing,
    /// not even its place in the list.
    ///
    /// This is the only way a task changes home. (`crate::ordering::move_task`
    /// moves a task up or down within a list.)
    pub fn set_task_home(&self, id: &str, home: &Home) -> Result<()> {
        self.batch(|w| w.set_task_home(id, home))
    }

    /// Refuse a new task whose ids name no valid home: both an area and a
    /// project, a heading without a project ([`Home::of`]), or a heading of
    /// another project. Only [`Self::create_task`] and
    /// [`Self::set_task_home`] write a task's home, and both check it, so no
    /// path can store a broken hierarchy.
    fn check_home(conn: &Connection, task: &Task) -> Result<()> {
        if let Home::Project {
            project,
            heading: Some(heading),
        } = Home::of(task)?
        {
            Self::check_heading(conn, &project, &heading)?;
        }
        Ok(())
    }

    /// Refuse `home` unless a task can be filed there now: an area or
    /// project that is not in the Trash, and a heading of that project.
    fn check_destination(conn: &Connection, home: &Home) -> Result<()> {
        match home {
            Home::Inbox => Ok(()),
            Home::Area(area) => Database::check_live(conn, "areas", trash::LIVE_AREA, "area", area),
            Home::Project { project, heading } => {
                Database::check_live(conn, "projects", trash::LIVE_PROJECT, "project", project)?;
                match heading {
                    Some(heading) => Database::check_heading(conn, project, heading),
                    None => Ok(()),
                }
            }
        }
    }

    /// `NotFound` unless heading `heading` exists, `Validation` unless it
    /// belongs to `project`.
    fn check_heading(conn: &Connection, project: &str, heading: &str) -> Result<()> {
        let owner: Option<String> = conn
            .query_row(
                "SELECT project_id FROM headings WHERE id = ?1",
                params![heading],
                |r| r.get(0),
            )
            .optional()?;
        match owner {
            None => Err(MattersError::NotFound {
                entity: "heading",
                id: heading.to_string(),
            }),
            Some(owner) if owner != project => Err(MattersError::Validation(format!(
                "heading '{heading}' is not in project '{project}'"
            ))),
            Some(_) => Ok(()),
        }
    }

    /// `NotFound` unless `table` has a row `id` meeting `live`, one of the
    /// [`trash`] conditions.
    fn check_live(
        conn: &Connection,
        table: &str,
        live: &str,
        entity: &'static str,
        id: &str,
    ) -> Result<()> {
        let found = conn
            .query_row(
                &format!("SELECT 1 FROM {table} WHERE id = ?1 AND {live}"),
                params![id],
                |_| Ok(()),
            )
            .optional()?;
        found.ok_or_else(|| MattersError::NotFound {
            entity,
            id: id.to_string(),
        })
    }

    /// Complete task `id` today; a task repeating after completion gets
    /// its next occurrence (`Database::complete_task_on`, #61).
    pub fn complete_task(&self, id: &str) -> Result<()> {
        self.batch(|w| w.complete_task(id))
    }

    /// Cancel a task: it is finished without being done, and goes to the
    /// Logbook like a completed one.
    pub fn cancel_task(&self, id: &str) -> Result<()> {
        self.batch(|w| w.cancel_task(id))
    }

    pub fn uncomplete_task(&self, id: &str) -> Result<()> {
        self.batch(|w| w.uncomplete_task(id))
    }

    /// Move a task to the Trash. It keeps its status and place, and leaves
    /// every view except the Trash until it is put back. Trashing a task that
    /// is already in the Trash leaves its original trash time.
    pub fn trash_task(&self, id: &str) -> Result<()> {
        self.batch(|w| w.trash_task(id))
    }

    /// Put a trashed task back where it was.
    pub fn restore_task(&self, id: &str) -> Result<()> {
        self.batch(|w| w.restore_task(id))
    }

    /// Permanently delete everything in the Trash: trashed tasks, trashed
    /// projects and trashed areas, with everything inside them (headings,
    /// tasks, and the tasks' checklist items and tags). This is the only way
    /// a task, project or area is destroyed. Returns how many tasks were
    /// deleted.
    pub fn empty_trash(&self) -> Result<usize> {
        self.write(
            crate::clock::now_millis(),
            |tx| {
                // Everything this deletes, cascades included, for sync: the
                // exact set this device saw (ADR 0001, Empty Trash).
                let doomed = super::sync::trashed_entities(tx)?;
                // Innermost first: each pass reads the trash state of the
                // containers that later passes delete.
                let tasks = tx.execute(
                    &format!("DELETE FROM tasks WHERE {}", trash::ANY_TRASHED_TASK),
                    [],
                )?;
                tx.execute(
                    &format!("DELETE FROM projects WHERE {}", trash::ANY_TRASHED_PROJECT),
                    [],
                )?;
                tx.execute(
                    &format!("DELETE FROM areas WHERE {}", trash::TRASHED_AREA),
                    [],
                )?;
                Ok((tasks, doomed))
            },
            |_, (_, doomed)| {
                Ok(if doomed.is_empty() {
                    Vec::new()
                } else {
                    vec![crate::crdt::Command::Purge {
                        ids: doomed.clone(),
                    }]
                })
            },
        )
        .map(|(tasks, _)| tasks)
    }

    // =========================================================================
    // Checklist Operations
    // =========================================================================

    pub fn create_checklist_item(&self, item: &ChecklistItem) -> Result<()> {
        self.batch(|w| w.create_checklist_item(item))
    }

    /// Add `item` at the end of its task's checklist. Its title is cleaned
    /// like a task's ([`Task::clean_title`]); a blank one is refused.
    pub fn add_checklist_item(&self, item: &mut ChecklistItem) -> Result<()> {
        self.batch(|w| w.add_checklist_item(item))
    }

    pub fn get_checklist_item(&self, id: &str) -> Result<Option<ChecklistItem>> {
        Self::checklist_item_in(&self.lock_conn(), id)
    }

    /// [`Self::get_checklist_item`] in `conn`.
    pub(crate) fn checklist_item_in(conn: &Connection, id: &str) -> Result<Option<ChecklistItem>> {
        Ok(conn
            .query_row(
                "SELECT id, task_id, title, is_completed, sort_order, created_at, updated_at
                 FROM checklist_items WHERE id = ?1",
                params![id],
                Self::map_checklist_row,
            )
            .optional()?)
    }

    /// A task's checklist in its order. Tied keys (items never arranged)
    /// fall back to the order they were added.
    pub fn list_checklist_items(&self, task_id: &str) -> Result<Vec<ChecklistItem>> {
        Self::checklist_in(&self.lock_conn(), task_id)
    }

    /// [`Self::list_checklist_items`] in `conn`.
    pub(crate) fn checklist_in(conn: &Connection, task_id: &str) -> Result<Vec<ChecklistItem>> {
        let mut stmt = conn.prepare(
            "SELECT id, task_id, title, is_completed, sort_order, created_at, updated_at
             FROM checklist_items WHERE task_id = ?1
             ORDER BY sort_order ASC, created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![task_id], Self::map_checklist_row)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    /// Rename a checklist item; the title is cleaned and a blank one refused,
    /// as for [`Self::add_checklist_item`].
    pub fn rename_checklist_item(&self, id: &str, title: &str) -> Result<()> {
        self.batch(|w| w.rename_checklist_item(id, title))
    }

    /// Tick or untick a checklist item. Setting the state, rather than
    /// flipping it, means a click on a stale row can't undo what it shows.
    pub fn set_checklist_item_done(&self, id: &str, done: bool) -> Result<()> {
        self.batch(|w| w.set_checklist_item_done(id, done))
    }

    /// How many of each task's checklist items are done, for the tasks in
    /// `task_ids` that have a checklist. One indexed, grouped query per
    /// 500 tasks, not one per task.
    pub fn checklist_progress(
        &self,
        task_ids: &[&str],
    ) -> Result<std::collections::HashMap<String, ChecklistProgress>> {
        Self::checklist_progress_in(&self.lock_conn(), task_ids)
    }

    /// [`Self::checklist_progress`] in `conn`.
    pub(crate) fn checklist_progress_in(
        conn: &Connection,
        task_ids: &[&str],
    ) -> Result<std::collections::HashMap<String, ChecklistProgress>> {
        let mut progress = std::collections::HashMap::new();
        for chunk in task_ids.chunks(PROGRESS_CHUNK) {
            let marks = vec!["?"; chunk.len()].join(",");
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT task_id, COALESCE(SUM(is_completed), 0), COUNT(*) FROM checklist_items
                 WHERE task_id IN ({marks}) GROUP BY task_id"
            ))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (id, done, total) = row?;
                progress.insert(
                    id,
                    ChecklistProgress {
                        done: done as usize,
                        total: total as usize,
                    },
                );
            }
        }
        Ok(progress)
    }

    /// Delete a checklist item. Creating it again with the same id
    /// ([`Self::create_checklist_item`]) is how Undo puts it back.
    pub fn delete_checklist_item(&self, id: &str) -> Result<()> {
        self.batch(|w| w.delete_checklist_item(id))
    }

    // =========================================================================
    // Row Mappers
    // =========================================================================

    pub(crate) fn map_area_row(row: &Row) -> rusqlite::Result<Area> {
        Ok(Area {
            id: row.get(0)?,
            title: row.get(1)?,
            sort_order: row.get(2)?,
            created_at: row.get(3)?,
            updated_at: row.get(4)?,
            trashed_at: row.get(5)?,
        })
    }

    pub(crate) fn map_project_row(row: &Row) -> rusqlite::Result<Project> {
        let start_date_str: Option<String> = row.get(4)?;
        let start_date = start_date_str.and_then(|s| crate::clock::parse_iso_date(&s));

        let is_someday_int: i64 = row.get(6)?;
        let is_someday = is_someday_int == 1;

        let deadline_str: Option<String> = row.get(7)?;
        let deadline = deadline_str.and_then(|s| crate::clock::parse_iso_date(&s));

        let status_str: String = row.get(8)?;
        let status = Status::from_str_loose(&status_str);

        Ok(Project {
            id: row.get(0)?,
            area_id: row.get(1)?,
            title: row.get(2)?,
            notes: row.get(3)?,
            start_date,
            time_of_day: row.get(5)?,
            is_someday,
            deadline,
            status,
            completed_at: row.get(9)?,
            sort_order: row.get(10)?,
            created_at: row.get(11)?,
            updated_at: row.get(12)?,
            trashed_at: row.get(13)?,
            goal_id: row.get(14)?,
        })
    }

    pub(crate) fn map_heading_row(row: &Row) -> rusqlite::Result<Heading> {
        Ok(Heading {
            id: row.get(0)?,
            project_id: row.get(1)?,
            title: row.get(2)?,
            sort_order: row.get(3)?,
            created_at: row.get(4)?,
            updated_at: row.get(5)?,
        })
    }

    pub(crate) fn map_task_row(row: &Row) -> rusqlite::Result<Task> {
        let start_date_str: Option<String> = row.get(6)?;
        let start_date = start_date_str.and_then(|s| crate::clock::parse_iso_date(&s));

        let is_someday_int: i64 = row.get(8)?;
        let is_someday = is_someday_int == 1;

        let deadline_str: Option<String> = row.get(9)?;
        let deadline = deadline_str.and_then(|s| crate::clock::parse_iso_date(&s));

        let status_str: String = row.get(10)?;
        let status = Status::from_str_loose(&status_str);

        Ok(Task {
            id: row.get(0)?,
            area_id: row.get(1)?,
            project_id: row.get(2)?,
            heading_id: row.get(3)?,
            title: row.get(4)?,
            notes: row.get(5)?,
            start_date,
            time_of_day: row.get(7)?,
            is_someday,
            deadline,
            status,
            completed_at: row.get(11)?,
            sort_order: row.get(12)?,
            created_at: row.get(13)?,
            updated_at: row.get(14)?,
            trashed_at: row.get(15)?,
            today_order: row.get(16)?,
            reminder: row
                .get::<_, Option<String>>(17)?
                .and_then(|s| crate::reminders::parse_stored_time(&s)),
            repeat: row
                .get::<_, Option<String>>(18)?
                .and_then(|s| serde_json::from_str(&s).ok()),
            series: row.get(19)?,
            occurrence: row
                .get::<_, Option<String>>(20)?
                .and_then(|s| crate::clock::parse_iso_date(&s)),
            goal_id: row.get(21)?,
        })
    }

    pub(crate) fn map_checklist_row(row: &Row) -> rusqlite::Result<ChecklistItem> {
        let is_completed_int: i64 = row.get(3)?;
        Ok(ChecklistItem {
            id: row.get(0)?,
            task_id: row.get(1)?,
            title: row.get(2)?,
            is_completed: is_completed_int == 1,
            sort_order: row.get(4)?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
        })
    }
}

impl Writer<'_> {
    /// [`Database::add_area`], in this batch.
    pub fn add_area(&mut self, area: &mut Area) -> Result<()> {
        self.op(|w| {
            area.sort_order = w.next_order("areas")?;
            w.create_area(area)
        })
    }

    /// [`Database::create_area`], in this batch.
    pub fn create_area(&mut self, area: &Area) -> Result<()> {
        self.op(|w| {
            w.write(
                area.updated_at,
                |conn| {
                    conn.execute(
                    "INSERT INTO areas (id, title, sort_order, created_at, updated_at, trashed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        area.id,
                        area.title,
                        area.sort_order,
                        area.created_at,
                        area.updated_at,
                        area.trashed_at
                    ],
                )?;
                    Ok(())
                },
                |tx, ()| super::sync::create_area(tx, area),
            )
        })
    }

    /// [`Database::rename_area`], in this batch.
    pub fn rename_area(&mut self, id: &str, title: &str) -> Result<()> {
        self.op(|w| {
            let Some(title) = Task::clean_title(title) else {
                return Err(MattersError::Validation("an area needs a name".into()));
            };
            w.update_fields("areas", "area", id, "title = ?1", &[&title], |_, _| {
                Ok(vec![crate::crdt::Command::Rename {
                    id: id.into(),
                    title: title.clone(),
                }])
            })
        })
    }

    /// [`Database::rename_project`], in this batch.
    pub fn rename_project(&mut self, id: &str, title: &str) -> Result<()> {
        self.op(|w| {
            let Some(title) = Task::clean_title(title) else {
                return Err(MattersError::Validation("a project needs a name".into()));
            };
            w.update_fields(
                "projects",
                "project",
                id,
                "title = ?1",
                &[&title],
                |_, _| {
                    Ok(vec![crate::crdt::Command::Rename {
                        id: id.into(),
                        title: title.clone(),
                    }])
                },
            )
        })
    }

    /// [`Database::set_project_area`], in this batch.
    pub fn set_project_area(&mut self, project_id: &str, area_id: Option<&str>) -> Result<()> {
        self.op(|w| {
            let now = crate::clock::now_millis();
            w.write(
                now,
                |tx| {
                    if let Some(area_id) = area_id {
                        Database::check_live(tx, "areas", trash::LIVE_AREA, "area", area_id)?;
                    }
                    let current: Option<Option<String>> = tx
                        .query_row(
                            &format!(
                                "SELECT area_id FROM projects WHERE id = ?1 AND {}",
                                trash::LIVE_PROJECT
                            ),
                            params![project_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(current) = current else {
                        return Err(MattersError::NotFound {
                            entity: "project",
                            id: project_id.to_string(),
                        });
                    };
                    if current.as_deref() == area_id {
                        return Ok(false);
                    }
                    tx.execute(
                        "UPDATE projects SET area_id = ?1, updated_at = ?2,
                        sort_order = (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM projects)
                     WHERE id = ?3",
                        params![area_id, now, project_id],
                    )?;
                    Ok(true)
                },
                |_, moved| {
                    Ok(if *moved {
                        vec![crate::crdt::Command::Move {
                            id: project_id.into(),
                            parent: area_id.map(str::to_string),
                            at: crate::crdt::Anchor::Last,
                        }]
                    } else {
                        Vec::new()
                    })
                },
            )
            .map(|_| ())
        })
    }

    /// [`Database::trash_area`], in this batch.
    pub fn trash_area(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.update_if(
            "UPDATE areas SET trashed_at = ?1, updated_at = ?1 WHERE id = ?2 AND trashed_at IS NULL",
            &[&now, &id],
            now,
            || {
                vec![crate::crdt::Command::SetTrashed {
                    id: id.into(),
                    trashed_at: Some(now),
                }]
            },
        )
        })
    }

    /// [`Database::restore_area`], in this batch.
    pub fn restore_area(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.update_if(
            "UPDATE areas SET trashed_at = NULL, updated_at = ?1 WHERE id = ?2 AND trashed_at IS NOT NULL",
            &[&now, &id],
            now,
            || {
                vec![crate::crdt::Command::SetTrashed {
                    id: id.into(),
                    trashed_at: None,
                }]
            },
        )
        })
    }

    /// [`Database::add_project`], in this batch.
    pub fn add_project(&mut self, project: &mut Project) -> Result<()> {
        self.op(|w| {
            project.sort_order = w.next_order("projects")?;
            w.create_project(project)
        })
    }

    /// [`Database::create_project`], in this batch.
    pub fn create_project(&mut self, project: &Project) -> Result<()> {
        self.op(|w| {
            super::goals::check_goal(project.goal_id.as_deref())?;
            w.write(
                project.updated_at,
                |conn| {
                    let start_date = project.start_date.map(|d| d.to_string());
                    let deadline = project.deadline.map(|d| d.to_string());
                    let is_someday = if project.is_someday { 1 } else { 0 };

                    conn.execute(
                        "INSERT INTO projects (
                id, area_id, title, notes, start_date, time_of_day, is_someday,
                deadline, status, completed_at, sort_order, created_at, updated_at, trashed_at,
                goal_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                        params![
                            project.id,
                            project.area_id,
                            project.title,
                            project.notes,
                            start_date,
                            project.time_of_day,
                            is_someday,
                            deadline,
                            project.status.as_str(),
                            project.completed_at,
                            project.sort_order,
                            project.created_at,
                            project.updated_at,
                            project.trashed_at,
                            project.goal_id,
                        ],
                    )?;
                    Ok(())
                },
                |tx, ()| super::sync::create_project(tx, project),
            )
        })
    }

    /// [`Database::finish_project`], in this batch.
    pub fn finish_project(
        &mut self,
        id: &str,
        outcome: Outcome,
        open_tasks: Outcome,
    ) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.write(
            now,
            |tx| {
                if Database::live_project_status(tx, id)? != Status::Open {
                    return Err(MattersError::Validation(format!(
                        "project '{id}' is already finished"
                    )));
                }
                let closing = super::sync::task_ids(
                    tx,
                    "SELECT id FROM tasks WHERE project_id = ?1 AND status = 'open' AND trashed_at IS NULL",
                    id,
                )?;
                tx.execute(
                    "UPDATE projects SET status = ?1, completed_at = ?2, updated_at = ?2 WHERE id = ?3",
                    params![Status::from(outcome).as_str(), now, id],
                )?;
                tx.execute(
                    "UPDATE tasks SET status = ?1, completed_at = ?2, updated_at = ?2, closed_by_project = 1
                     WHERE project_id = ?3 AND status = 'open' AND trashed_at IS NULL",
                    params![Status::from(open_tasks).as_str(), now, id],
                )?;
                Ok(closing)
            },
            |tx, closing| super::sync::project_and_tasks_status(tx, id, closing),
        )
        .map(|_| ())
        })
    }

    /// [`Database::reopen_project`], in this batch.
    pub fn reopen_project(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.write(
            now,
            |tx| {
                if Database::live_project_status(tx, id)? == Status::Open {
                    return Err(MattersError::Validation(format!(
                        "project '{id}' is not finished"
                    )));
                }
                let reopening = super::sync::task_ids(
                    tx,
                    "SELECT id FROM tasks WHERE project_id = ?1 AND closed_by_project = 1",
                    id,
                )?;
                tx.execute(
                    "UPDATE projects SET status = 'open', completed_at = NULL, updated_at = ?1 WHERE id = ?2",
                    params![now, id],
                )?;
                tx.execute(
                    "UPDATE tasks SET status = 'open', completed_at = NULL, updated_at = ?1, closed_by_project = 0
                     WHERE project_id = ?2 AND closed_by_project = 1",
                    params![now, id],
                )?;
                Ok(reopening)
            },
            |tx, reopening| super::sync::project_and_tasks_status(tx, id, reopening),
        )
        .map(|_| ())
        })
    }

    /// [`Database::set_project_notes`], in this batch.
    pub fn set_project_notes(&mut self, id: &str, notes: &str) -> Result<()> {
        self.op(|w| {
            w.update_fields(
                "projects",
                "project",
                id,
                "notes = ?1",
                &[&notes],
                |_, _| {
                    Ok(vec![crate::crdt::Command::SetNotes {
                        id: id.into(),
                        notes: notes.into(),
                    }])
                },
            )
        })
    }

    /// [`Database::set_project_schedule`], in this batch.
    pub fn set_project_schedule(
        &mut self,
        id: &str,
        schedule: &Schedule,
        today: Date,
    ) -> Result<()> {
        self.op(|w| {
            let (start_date, time_of_day, is_someday) = schedule.to_db_fields(today);
            w.update_fields(
                "projects",
                "project",
                id,
                "start_date = ?1, time_of_day = ?2, is_someday = ?3",
                &[
                    &start_date.map(|d| d.to_string()),
                    &time_of_day,
                    &is_someday,
                ],
                |_, _| {
                    Ok(vec![crate::crdt::Command::SetSchedule {
                        id: id.into(),
                        start_date,
                        evening: time_of_day.is_some(),
                        someday: is_someday,
                    }])
                },
            )
        })
    }

    /// [`Database::set_project_deadline`], in this batch.
    pub fn set_project_deadline(&mut self, id: &str, deadline: Option<Date>) -> Result<()> {
        self.op(|w| {
            w.update_fields(
                "projects",
                "project",
                id,
                "deadline = ?1",
                &[&deadline.map(|d| d.to_string())],
                |_, _| {
                    Ok(vec![crate::crdt::Command::SetDeadline {
                        id: id.into(),
                        deadline,
                    }])
                },
            )
        })
    }

    /// [`Database::trash_project`], in this batch.
    pub fn trash_project(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.update_if(
            "UPDATE projects SET trashed_at = ?1, updated_at = ?1 WHERE id = ?2 AND trashed_at IS NULL",
            &[&now, &id],
            now,
            || {
                vec![crate::crdt::Command::SetTrashed {
                    id: id.into(),
                    trashed_at: Some(now),
                }]
            },
        )
        })
    }

    /// [`Database::restore_project`], in this batch.
    pub fn restore_project(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.update_if(
            "UPDATE projects SET trashed_at = NULL, updated_at = ?1 WHERE id = ?2 AND trashed_at IS NOT NULL",
            &[&now, &id],
            now,
            || {
                vec![crate::crdt::Command::SetTrashed {
                    id: id.into(),
                    trashed_at: None,
                }]
            },
        )
        })
    }

    /// [`Database::create_heading`], in this batch.
    pub fn create_heading(&mut self, heading: &Heading) -> Result<()> {
        self.op(|w| {
            w.write(
                heading.updated_at,
                |conn| {
                    conn.execute(
            "INSERT INTO headings (id, project_id, title, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                heading.id,
                heading.project_id,
                heading.title,
                heading.sort_order,
                heading.created_at,
                heading.updated_at,
            ],
        )?;
                    Ok(())
                },
                |tx, ()| super::sync::create_heading(tx, heading),
            )
        })
    }

    /// [`Database::add_heading`], in this batch.
    pub fn add_heading(&mut self, heading: &mut Heading) -> Result<()> {
        self.op(|w| {
            let Some(title) = Task::clean_title(&heading.title) else {
                return Err(MattersError::Validation("a heading needs a title".into()));
            };
            heading.title = title;
            heading.sort_order = w.with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM headings WHERE project_id = ?1",
                    params![heading.project_id],
                    |r| r.get(0),
                )?)
            })?;
            w.create_heading(heading)
        })
    }

    /// [`Database::restore_heading`], in this batch: undoing an outside
    /// action that deleted a heading too (#209).
    pub fn restore_heading(&mut self, deleted: &DeletedHeading) -> Result<()> {
        let now = crate::clock::now_millis();
        let h = &Heading {
            updated_at: now,
            ..deleted.heading.clone()
        };
        self.write(
            now,
            |tx| {
                tx.execute(
                    "INSERT INTO headings (id, project_id, title, sort_order, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        h.id,
                        h.project_id,
                        h.title,
                        h.sort_order,
                        h.created_at,
                        h.updated_at
                    ],
                )?;
                let mut stmt = tx.prepare(
                    "UPDATE tasks SET heading_id = ?1, updated_at = ?4
                     WHERE id = ?2 AND project_id = ?3 AND heading_id IS NULL",
                )?;
                let mut back = Vec::new();
                for task in &deleted.task_ids {
                    if stmt.execute(params![h.id, task, h.project_id, now])? > 0 {
                        back.push(task.clone());
                    }
                }
                Ok(back)
            },
            |tx, back| {
                let mut commands = super::sync::create_heading(tx, h)?;
                commands.extend(super::sync::refile_in_order(tx, back)?);
                Ok(commands)
            },
        )
        .map(|_| ())
    }

    /// [`Database::delete_heading`], in this batch.
    pub fn delete_heading(&mut self, id: &str) -> Result<DeletedHeading> {
        let now = crate::clock::now_millis();
        self.write(
            now,
            |tx| {
                let heading = tx
                    .query_row(
                        "SELECT id, project_id, title, sort_order, created_at, updated_at
                         FROM headings WHERE id = ?1",
                        params![id],
                        Database::map_heading_row,
                    )
                    .optional()?
                    .ok_or_else(|| MattersError::NotFound {
                        entity: "heading",
                        id: id.to_string(),
                    })?;
                let task_ids = super::sync::task_ids(
                    tx,
                    "SELECT id FROM tasks WHERE heading_id = ?1 ORDER BY id",
                    id,
                )?;
                // Tasks lose the heading through `ON DELETE SET NULL`;
                // clearing it here too keeps that true without the pragma.
                tx.execute(
                    "UPDATE tasks SET heading_id = NULL, updated_at = ?2 WHERE heading_id = ?1",
                    params![id, now],
                )?;
                tx.execute("DELETE FROM headings WHERE id = ?1", params![id])?;
                Ok(DeletedHeading { heading, task_ids })
            },
            |tx, deleted| {
                let mut commands = vec![crate::crdt::Command::SetRemoved {
                    id: id.into(),
                    removed: true,
                }];
                commands.extend(super::sync::refile_in_order(tx, &deleted.task_ids)?);
                Ok(commands)
            },
        )
    }

    /// [`Database::rename_heading`], in this batch.
    pub fn rename_heading(&mut self, id: &str, title: &str) -> Result<()> {
        self.op(|w| {
            let Some(title) = Task::clean_title(title) else {
                return Err(MattersError::Validation("a heading needs a title".into()));
            };
            w.update_fields(
                "headings",
                "heading",
                id,
                "title = ?1",
                &[&title],
                |_, _| {
                    Ok(vec![crate::crdt::Command::Rename {
                        id: id.into(),
                        title: title.clone(),
                    }])
                },
            )
        })
    }

    /// [`Database::add_task`], in this batch.
    pub fn add_task(&mut self, task: &mut Task) -> Result<()> {
        self.op(|w| {
        let (home, today) = w.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COALESCE(MAX(sort_order), 0) + 1, COALESCE(MAX(today_order), 0) + 1 FROM tasks",
                [],
                |r| Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?)),
            )?)
        })?;
        task.sort_order = home;
        task.today_order = today;
        w.create_task(task)
        })
    }

    /// [`Database::create_task`], in this batch.
    pub fn create_task(&mut self, task: &Task) -> Result<()> {
        self.op(|w| {
            super::goals::check_goal(task.goal_id.as_deref())?;
            w.write(
                task.updated_at,
                |conn| {
                    Database::check_home(conn, task)?;
                    let start_date = task.start_date.map(|d| d.to_string());
                    let deadline = task.deadline.map(|d| d.to_string());
                    let is_someday = if task.is_someday { 1 } else { 0 };

                    conn.execute(
                        "INSERT INTO tasks (
                id, area_id, project_id, heading_id, title, notes, start_date,
                time_of_day, is_someday, deadline, status, completed_at, sort_order,
                created_at, updated_at, trashed_at, today_order, reminder_time,
                repeat_rule, repeat_series, repeat_date, goal_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22)",
                        params![
                            task.id,
                            task.area_id,
                            task.project_id,
                            task.heading_id,
                            task.title,
                            task.notes,
                            start_date,
                            task.time_of_day,
                            is_someday,
                            deadline,
                            task.status.as_str(),
                            task.completed_at,
                            task.sort_order,
                            task.created_at,
                            task.updated_at,
                            task.trashed_at,
                            task.today_order,
                            task.reminder.map(crate::reminders::stored_time),
                            crate::repeat::stored_rule(task.repeat.as_ref()),
                            task.series,
                            task.occurrence.map(|d| d.to_string()),
                            task.goal_id,
                        ],
                    )?;
                    Ok(())
                },
                |tx, ()| super::sync::create_task(tx, task),
            )
        })
    }

    /// [`Database::set_task_notes`], in this batch.
    pub fn set_task_notes(&mut self, id: &str, notes: &str) -> Result<()> {
        self.op(|w| {
            w.update_fields("tasks", "task", id, "notes = ?1", &[&notes], |_, _| {
                Ok(vec![crate::crdt::Command::SetNotes {
                    id: id.into(),
                    notes: notes.into(),
                }])
            })
        })
    }

    /// [`Database::set_task_schedule`], in this batch.
    pub fn set_task_schedule(&mut self, id: &str, schedule: &Schedule, today: Date) -> Result<()> {
        self.op(|w| {
            let (start_date, time_of_day, is_someday) = schedule.to_db_fields(today);
            w.update_fields(
                "tasks",
                "task",
                id,
                "start_date = ?1, time_of_day = ?2, is_someday = ?3",
                &[
                    &start_date.map(|d| d.to_string()),
                    &time_of_day,
                    &is_someday,
                ],
                |tx, _| super::sync::rescheduled(tx, id),
            )
        })
    }

    /// [`Database::set_task_evening`], in this batch.
    pub(crate) fn set_task_evening(&mut self, id: &str, evening: bool, today: Date) -> Result<()> {
        self.op(|w| {
            w.update_fields(
                "tasks",
                "task",
                id,
                "time_of_day = CASE WHEN ?1 THEN 'evening' END,
             start_date = CASE WHEN ?1 THEN COALESCE(start_date, ?2) ELSE start_date END",
                &[&evening, &today.to_string()],
                |tx, _| super::sync::rescheduled(tx, id),
            )
        })
    }

    /// [`Database::set_task_reminder`], in this batch.
    pub fn set_task_reminder(&mut self, id: &str, time: Option<jiff::civil::Time>) -> Result<()> {
        self.op(|w| {
            let time = time.map(crate::reminders::to_minute);
            w.update_fields(
                "tasks",
                "task",
                id,
                "reminder_time = ?1",
                &[&time.map(crate::reminders::stored_time)],
                |_, _| {
                    Ok(vec![crate::crdt::Command::SetReminder {
                        id: id.into(),
                        time,
                    }])
                },
            )
        })
    }

    /// [`Database::remind_task_at`], in this batch.
    pub fn remind_task_at(&mut self, id: &str, time: jiff::civil::Time, today: Date) -> Result<()> {
        self.op(|w| {
            let time = crate::reminders::to_minute(time);
            w.update_fields(
                "tasks",
                "task",
                id,
                "reminder_time = ?1,
             time_of_day = CASE WHEN start_date IS NULL OR is_someday = 1 THEN NULL
                                ELSE time_of_day END,
             start_date = CASE WHEN start_date IS NULL OR is_someday = 1 THEN ?2
                               ELSE start_date END,
             is_someday = 0",
                &[&crate::reminders::stored_time(time), &today.to_string()],
                |tx, _| {
                    let mut commands = super::sync::rescheduled(tx, id)?;
                    commands.push(crate::crdt::Command::SetReminder {
                        id: id.into(),
                        time: Some(time),
                    });
                    Ok(commands)
                },
            )
        })
    }

    /// [`Database::set_task_deadline`], in this batch.
    pub fn set_task_deadline(&mut self, id: &str, deadline: Option<Date>) -> Result<()> {
        self.op(|w| {
            w.update_fields(
                "tasks",
                "task",
                id,
                "deadline = ?1",
                &[&deadline.map(|d| d.to_string())],
                |_, _| {
                    Ok(vec![crate::crdt::Command::SetDeadline {
                        id: id.into(),
                        deadline,
                    }])
                },
            )
        })
    }

    /// [`Database::rename_task`], in this batch.
    pub fn rename_task(&mut self, id: &str, title: &str) -> Result<()> {
        self.op(|w| {
            let Some(title) = Task::clean_title(title) else {
                return Err(MattersError::Validation("a task needs a title".into()));
            };
            w.update_fields("tasks", "task", id, "title = ?1", &[&title], |_, _| {
                Ok(vec![crate::crdt::Command::Rename {
                    id: id.into(),
                    title: title.clone(),
                }])
            })
        })
    }

    /// Refuse `home` unless a task could be moved there now
    /// ([`Database::set_task_home`]'s check): for a caller that files a new
    /// item, so a missing or trashed place is refused by name.
    pub fn check_destination(&self, home: &Home) -> Result<()> {
        self.with_conn(|conn| Database::check_destination(conn, home))
    }

    /// [`Database::set_task_home`], in this batch.
    pub fn set_task_home(&mut self, id: &str, home: &Home) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.write(
            now,
            |tx| {
                let mut task = tx
                    .query_row(
                        &format!(
                            "SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1 AND {}",
                            trash::LIVE_TASK
                        ),
                        params![id],
                        Database::map_task_row,
                    )
                    .optional()?
                    .ok_or_else(|| MattersError::NotFound {
                        entity: "task",
                        id: id.to_string(),
                    })?;
                Database::check_destination(tx, home)?;
                if Home::of(&task).ok().as_ref() == Some(home) {
                    return Ok(None);
                }
                home.apply(&mut task);
                tx.execute(
                    "UPDATE tasks SET area_id = ?1, project_id = ?2, heading_id = ?3, updated_at = ?4,
                        sort_order = (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM tasks)
                     WHERE id = ?5",
                    params![task.area_id, task.project_id, task.heading_id, now, id],
                )?;
                Ok(Some(task))
            },
            |_, moved| {
                Ok(moved
                    .iter()
                    .map(|task| crate::crdt::Command::Move {
                        id: task.id.clone(),
                        parent: super::sync::task_parent(task),
                        at: crate::crdt::Anchor::Last,
                    })
                    .collect())
            },
        )
        .map(|_| ())
        })
    }

    /// [`Database::complete_task`], in this batch.
    pub fn complete_task(&mut self, id: &str) -> Result<()> {
        self.op(|w| w.complete_task_on(id, crate::clock::local_today()))
    }

    /// [`Database::cancel_task`], in this batch.
    pub fn cancel_task(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
            w.update_fields(
                "tasks",
                "task",
                id,
                "status = 'canceled', completed_at = ?1, closed_by_project = 0",
                &[&crate::clock::now_millis()],
                |tx, _| super::sync::task_status(tx, id),
            )
        })
    }

    /// [`Database::uncomplete_task`], in this batch.
    pub fn uncomplete_task(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
            let now = crate::clock::now_millis();
            w.update_if(
                "UPDATE tasks SET status = 'open', completed_at = NULL, updated_at = ?1,
                closed_by_project = 0 WHERE id = ?2",
                &[&now, &id],
                now,
                || {
                    vec![crate::crdt::Command::SetStatus {
                        id: id.into(),
                        status: Status::Open,
                        completed_at: None,
                        closed_by_project: false,
                    }]
                },
            )
        })
    }

    /// [`Database::trash_task`], in this batch.
    pub fn trash_task(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.update_if(
            "UPDATE tasks SET trashed_at = ?1, updated_at = ?1 WHERE id = ?2 AND trashed_at IS NULL",
            &[&now, &id],
            now,
            || {
                vec![crate::crdt::Command::SetTrashed {
                    id: id.into(),
                    trashed_at: Some(now),
                }]
            },
        )
        })
    }

    /// [`Database::restore_task`], in this batch.
    pub fn restore_task(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
        let now = crate::clock::now_millis();
        w.update_if(
            "UPDATE tasks SET trashed_at = NULL, updated_at = ?1 WHERE id = ?2 AND trashed_at IS NOT NULL",
            &[&now, &id],
            now,
            || {
                vec![crate::crdt::Command::SetTrashed {
                    id: id.into(),
                    trashed_at: None,
                }]
            },
        )
        })
    }

    /// [`Database::create_checklist_item`], in this batch.
    pub fn create_checklist_item(&mut self, item: &ChecklistItem) -> Result<()> {
        self.op(|w| {
            w.write(
                item.updated_at,
                |conn| insert_checklist_item(conn, item),
                |tx, ()| super::sync::create_checklist_item(tx, item),
            )
        })
    }

    /// [`Database::add_checklist_item`], in this batch.
    pub fn add_checklist_item(&mut self, item: &mut ChecklistItem) -> Result<()> {
        self.op(|w| {
            item.title = checklist_title(&item.title)?;
            w.write(
                item.updated_at,
                |tx| {
                    item.sort_order = checklist_end_key(tx, &item.task_id)?;
                    insert_checklist_item(tx, item)?;
                    Ok(item.clone())
                },
                super::sync::create_checklist_item,
            )
            .map(|_| ())
        })
    }

    /// [`Database::rename_checklist_item`], in this batch.
    pub fn rename_checklist_item(&mut self, id: &str, title: &str) -> Result<()> {
        self.op(|w| {
            let title = checklist_title(title)?;
            w.update_fields(
                "checklist_items",
                "checklist item",
                id,
                "title = ?1",
                &[&title],
                |_, _| {
                    Ok(vec![crate::crdt::Command::Rename {
                        id: id.into(),
                        title: title.clone(),
                    }])
                },
            )
        })
    }

    /// [`Database::set_checklist_item_done`], in this batch.
    pub fn set_checklist_item_done(&mut self, id: &str, done: bool) -> Result<()> {
        self.op(|w| {
            w.update_fields(
                "checklist_items",
                "checklist item",
                id,
                "is_completed = ?1",
                &[&done],
                |_, _| {
                    Ok(vec![crate::crdt::Command::SetDone {
                        id: id.into(),
                        done,
                    }])
                },
            )
        })
    }

    /// [`Database::delete_checklist_item`], in this batch.
    pub fn delete_checklist_item(&mut self, id: &str) -> Result<()> {
        self.op(|w| {
            w.update_if(
                "DELETE FROM checklist_items WHERE id = ?1",
                &[&id],
                crate::clock::now_millis(),
                || {
                    vec![crate::crdt::Command::SetRemoved {
                        id: id.into(),
                        removed: true,
                    }]
                },
            )
        })
    }

    /// Run one `UPDATE … WHERE id = ?` that sets `assignments` (with
    /// `updated_at`), or `NotFound` when there is no such row. `values`
    /// fill the assignments' placeholders, `?1` onwards; the id and the
    /// time take the next two. With sync on, `commands` gives the engine
    /// commands for the change, from the updated row and the time.
    fn update_fields(
        &mut self,
        table: &str,
        entity: &'static str,
        id: &str,
        assignments: &str,
        values: &[&dyn rusqlite::ToSql],
        commands: impl FnOnce(&rusqlite::Transaction<'_>, i64) -> Result<Vec<crate::crdt::Command>>,
    ) -> Result<()> {
        let now = crate::clock::now_millis();
        self.write(
            now,
            |conn| {
                let n = values.len();
                let sql = format!(
                    "UPDATE {table} SET {assignments}, updated_at = ?{} WHERE id = ?{}",
                    n + 2,
                    n + 1
                );
                let mut all: Vec<&dyn rusqlite::ToSql> = values.to_vec();
                all.push(&id);
                all.push(&now);
                if conn.execute(&sql, all.as_slice())? == 0 {
                    return Err(MattersError::NotFound {
                        entity,
                        id: id.to_string(),
                    });
                }
                Ok(())
            },
            |tx, ()| commands(tx, now),
        )
    }

    /// Run one `UPDATE` that may match no row (an already trashed item,
    /// say). With sync on, `commands` describes the change only when a row
    /// changed.
    fn update_if(
        &mut self,
        sql: &str,
        args: &[&dyn rusqlite::ToSql],
        at: i64,
        commands: impl FnOnce() -> Vec<crate::crdt::Command>,
    ) -> Result<()> {
        self.write(
            at,
            |conn| Ok(conn.execute(sql, args)? > 0),
            |_, changed| Ok(if *changed { commands() } else { Vec::new() }),
        )
        .map(|_| ())
    }

    /// One past the largest `sort_order` in `table` (a fixed table name).
    fn next_order(&mut self, table: &str) -> Result<f64> {
        self.with_conn(|conn| {
            Ok(conn.query_row(
                &format!("SELECT COALESCE(MAX(sort_order), 0) + 1 FROM {table}"),
                [],
                |r| r.get(0),
            )?)
        })
    }
}

/// `Ok` when an update found checklist item `id` (`changed` rows).
/// Tasks per [`Database::checklist_progress`] query: well inside SQLite's
/// bound-parameter limit.
const PROGRESS_CHUNK: usize = 500;

/// A checklist item's title, cleaned like a task's; a blank one is refused.
pub(crate) fn checklist_title(title: &str) -> Result<String> {
    Task::clean_title(title)
        .ok_or_else(|| MattersError::Validation("a checklist item needs a title".into()))
}

/// The key that puts a new item at the end of `task_id`'s checklist.
pub(crate) fn checklist_end_key(conn: &Connection, task_id: &str) -> Result<f64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM checklist_items WHERE task_id = ?1",
        params![task_id],
        |r| r.get(0),
    )?)
}

/// Make the baseline in a database that holds nothing yet, or check that
/// `conn` holds this build's baseline (#45). A database made from another
/// baseline, or before there was one (no fingerprint, the numbered
/// migrations of earlier pre-releases), is refused with
/// [`MattersError::PreReleaseSchema`], and nothing in it is changed.
///
/// One immediate transaction, so two opens of a new file never both make
/// it, and a crash leaves either nothing or the whole baseline.
fn make_or_check_baseline(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let objects: i64 = tx.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0))?;
    if objects > 0 {
        // Read only: the transaction is rolled back as it is dropped.
        return check_baseline(&tx);
    }
    tx.execute_batch(BASELINE)?;
    let now = crate::clock::now_millis();
    tx.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
        params![BASELINE_VERSION, now],
    )?;
    tx.execute(
        "INSERT INTO schema_baseline (singleton, fingerprint, created_at) VALUES (1, ?1, ?2)",
        params![fingerprint().as_slice(), now],
    )?;
    super::sync::crash_point("baseline-before-commit");
    tx.commit()?;
    Ok(())
}

/// Whether `conn` was made from this build's baseline: it holds the
/// baseline's fingerprint.
fn check_baseline(conn: &Connection) -> Result<()> {
    let kept: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master
                        WHERE type = 'table' AND name = 'schema_baseline')",
        [],
        |r| r.get(0),
    )?;
    let stored: Option<Vec<u8>> = match kept {
        true => conn
            .query_row("SELECT fingerprint FROM schema_baseline", [], |r| r.get(0))
            .optional()?,
        false => None,
    };
    if stored.as_deref() != Some(fingerprint().as_slice()) {
        return Err(MattersError::PreReleaseSchema);
    }
    Ok(())
}

/// Run each of `migrations` past the version `conn` holds, in order. Each
/// runs in its own transaction with its version row, so a crash leaves the
/// database at one version or the next, never between them. A database
/// past the last of them is refused ([`schema_version`]).
fn migrate(conn: &mut Connection, migrations: &[(i64, &str)]) -> Result<()> {
    let version = schema_version(conn, latest_version(migrations))?;
    for &(target, migration) in migrations {
        if version < target {
            let tx = conn.transaction()?;
            tx.execute_batch(migration)?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![target, crate::clock::now_millis()],
            )?;
            super::sync::crash_point("migration-before-commit");
            tx.commit()?;
        }
    }
    Ok(())
}

/// The schema version `conn` holds. A newer Matters wrote this database
/// when it is past `latest`: refuse it, rather than write around tables
/// (sync's among them) this version does not know.
fn schema_version(conn: &Connection, latest: i64) -> Result<i64> {
    let version: i64 = conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
        r.get(0)
    })?;
    if version > latest {
        return Err(MattersError::NewerSchema {
            found: version,
            supported: latest,
        });
    }
    Ok(version)
}

/// Each item of `task_id`'s checklist with its key, in displayed order (as
/// [`Database::list_checklist_items`]).
pub(crate) fn checklist_keys(conn: &Connection, task_id: &str) -> Result<Vec<(String, f64)>> {
    let mut stmt = conn.prepare(
        "SELECT id, sort_order FROM checklist_items WHERE task_id = ?1
         ORDER BY sort_order ASC, created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![task_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn insert_checklist_item(conn: &Connection, item: &ChecklistItem) -> Result<()> {
    conn.execute(
        "INSERT INTO checklist_items (id, task_id, title, is_completed, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            item.id,
            item.task_id,
            item.title,
            item.is_completed,
            item.sort_order,
            item.created_at,
            item.updated_at,
        ],
    )?;
    Ok(())
}

/// The migration machinery, run over the baseline with later migrations
/// made up here: there are none yet (#45).
#[cfg(test)]
mod migration_tests {
    use super::{make_or_check_baseline, migrate, MattersError};
    use rusqlite::Connection;

    const LATER: &[(i64, &str)] = &[
        (
            2,
            "CREATE TABLE later (n INTEGER NOT NULL); INSERT INTO later VALUES (2);",
        ),
        (3, "INSERT INTO later VALUES (3);"),
    ];

    fn baseline(path: &std::path::Path) -> Connection {
        let mut conn = Connection::open(path).unwrap();
        make_or_check_baseline(&mut conn).unwrap();
        conn
    }

    fn versions(conn: &Connection) -> Vec<i64> {
        let mut stmt = conn
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn later(conn: &Connection) -> Vec<i64> {
        let Ok(mut stmt) = conn.prepare("SELECT n FROM later ORDER BY n") else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    #[test]
    fn later_migrations_run_once_each_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = baseline(&dir.path().join("m.db"));
        migrate(&mut conn, &[]).unwrap();
        assert_eq!(versions(&conn), [1]);
        migrate(&mut conn, &LATER[..1]).unwrap();
        assert_eq!((versions(&conn), later(&conn)), (vec![1, 2], vec![2]));
        migrate(&mut conn, LATER).unwrap();
        migrate(&mut conn, LATER).unwrap();
        assert_eq!((versions(&conn), later(&conn)), (vec![1, 2, 3], vec![2, 3]));
    }

    #[test]
    fn a_failing_migration_leaves_the_version_before_it_whole() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = baseline(&dir.path().join("m.db"));
        let failing = [
            LATER[0],
            (
                3,
                "INSERT INTO later VALUES (3); INSERT INTO nowhere VALUES (1);",
            ),
        ];
        assert!(migrate(&mut conn, &failing).is_err());
        assert_eq!((versions(&conn), later(&conn)), (vec![1, 2], vec![2]));
        migrate(&mut conn, LATER).unwrap();
        assert_eq!((versions(&conn), later(&conn)), (vec![1, 2, 3], vec![2, 3]));
    }

    #[test]
    fn a_database_past_the_last_migration_is_refused_before_any_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = baseline(&dir.path().join("m.db"));
        migrate(&mut conn, LATER).unwrap();
        for (known, supported) in [(&[][..], 1), (&LATER[..1], 2)] {
            match migrate(&mut conn, known) {
                Err(MattersError::NewerSchema {
                    found,
                    supported: s,
                }) => {
                    assert_eq!((found, s), (3, supported))
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!((versions(&conn), later(&conn)), (vec![1, 2, 3], vec![2, 3]));
    }

    /// Child process for the crash test: migrate, crashing at
    /// `MATTERS_CRASH_AT`.
    #[test]
    #[ignore]
    fn migration_crash_worker() {
        let Ok(path) = std::env::var("MATTERS_CRASH_DB") else {
            return;
        };
        let mut conn = Connection::open(path).unwrap();
        migrate(&mut conn, LATER).unwrap();
        unreachable!("the crash point exits the process");
    }

    #[test]
    fn a_crash_inside_a_migration_leaves_the_version_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.db");
        drop(baseline(&path));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "storage::db::migration_tests::migration_crash_worker",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env("MATTERS_CRASH_DB", &path)
            .env("MATTERS_CRASH_AT", "migration-before-commit")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(86));
        let mut conn = Connection::open(&path).unwrap();
        assert_eq!((versions(&conn), later(&conn)), (vec![1], vec![]));
        migrate(&mut conn, LATER).unwrap();
        assert_eq!((versions(&conn), later(&conn)), (vec![1, 2, 3], vec![2, 3]));
    }
}
