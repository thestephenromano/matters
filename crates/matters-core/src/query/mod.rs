use jiff::civil::Date;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, HashMap};

use crate::domain::{Area, Heading, Project, ProjectProgress, Tag, Task, View};
use crate::error::Result;
use crate::storage::db::{Database, AREA_COLUMNS, PROJECT_COLUMNS, TASK_COLUMNS};
use crate::storage::trash::{self, LISTED_TRASHED_TASK as TRASH_WHERE, LIVE_TASK as LIVE};

#[derive(Debug, Clone, Default)]
pub struct TodayView {
    pub daytime: Vec<Task>,
    pub evening: Vec<Task>,
}

#[derive(Debug, Clone, Default)]
pub struct UpcomingGroup {
    pub date: Date,
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, Default)]
pub struct ProjectView {
    pub project: Project,
    pub progress: ProjectProgress,
    pub headings: Vec<(String, Vec<Task>)>, // (heading_title, tasks)
    pub unsectioned_tasks: Vec<Task>,
}

/// A row of a task list as frontends show it ([`QueryEngine::list_rows`]):
/// a task; a project's heading with no tasks listed under it (#22), as a
/// heading with tasks needs no row of its own, being their section
/// ([`QueryEngine::section_keys`]); or a finished project in the Logbook,
/// which stands for its tasks (#55); or a calendar event on one of its days,
/// in Today and Upcoming (#62, [`crate::calendar::merge_events`]).
#[derive(Debug, Clone, PartialEq)]
pub enum ListRow {
    Task(Task),
    EmptyHeading(Heading),
    Project(Project),
    Event(crate::calendar::DayEvent),
    /// A repeating task's future occurrence, in Upcoming: shown, not yet
    /// created (#61, [`crate::repeat::merge_previews`]).
    Preview(crate::repeat::Preview),
}

/// The section key of tasks under heading `id` titled `title`.
pub fn heading_section_key(id: &str, title: &str) -> String {
    format!("heading:{id}:{title}")
}

/// The section a project's row sits in, in `view` ([`QueryEngine::list_rows`]):
/// in Upcoming, the day it starts; in the Logbook, the day it was finished;
/// elsewhere none.
pub fn project_section_key(view: &View, project: &Project) -> String {
    match view {
        View::Upcoming => project
            .start_date
            .map_or(String::new(), |d| format!("date:{d}")),
        View::Logbook => logbook_section_key(project.completed_at),
        _ => String::new(),
    }
}

/// The Logbook's section key for something finished at `completed_at`
/// (milliseconds): `done:YYYY-MM-DD`, its local day, or `done:` when that
/// is unknown.
pub fn logbook_section_key(completed_at: Option<i64>) -> String {
    let day = completed_at
        .and_then(crate::clock::local_day_of_millis)
        .map(|day| day.to_string());
    format!("done:{}", day.unwrap_or_default())
}

#[derive(Debug, Clone, Default)]
pub struct QuickFindResult {
    pub tasks: Vec<Task>,
    pub projects: Vec<Project>,
    pub areas: Vec<Area>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewCounts {
    pub inbox: usize,
    pub today: usize,
    pub upcoming: usize,
    pub anytime: usize,
    pub someday: usize,
    pub logbook: usize,
}

// Membership rule for each view, written once and shared by the list query and
// the count query so the sidebar badge always matches what the view shows.
// `?1` is the reference date (YYYY-MM-DD) wherever a rule depends on it.
// These rules apply to live tasks only: `select_live` and `counts` exclude the
// Trash, whose tasks belong to no other view.
//
// The rules for Inbox, Today, Upcoming, Anytime and Someday say where a task
// belongs, not whether it is finished: the list shows its open tasks and the
// finished ones not yet logged (`QueryEngine::listed`, #67), and the badge
// counts the open ones (`OPEN`). The Logbook lists the logged ones
// (`QueryEngine::logged`).

/// The badges count open tasks only.
const OPEN: &str = "status = 'open'";

/// A finished task.
const FINISHED: &str = "status IN ('completed', 'canceled')";

// `LIVE` and `TRASH_WHERE` (the tasks the Trash lists one by one) come from
// `storage::trash`, which defines trash membership for every query.

/// INBOX: unassigned tasks with no project, area, date, or Someday flag.
const INBOX_WHERE: &str = "project_id IS NULL AND area_id IS NULL
    AND start_date IS NULL AND is_someday = 0";

/// The task is in no project, or in an open one. A finished project's tasks
/// are listed only in the project itself; the Logbook lists the project as
/// one row (#55).
macro_rules! outside_finished_projects {
    () => {
        "(project_id IS NULL OR project_id IN (SELECT id FROM projects WHERE status = 'open'))"
    };
}

/// The task's project, if any, doesn't hold it back: a project that is
/// Someday, or starts after the reference date `?1`, keeps its tasks out of
/// Today and Anytime until then (#56). The project itself is listed instead
/// ([`QueryEngine::list_rows`]).
macro_rules! not_held_by_project {
    () => {
        "(project_id IS NULL OR project_id NOT IN (SELECT id FROM projects
            WHERE status = 'open' AND (is_someday = 1 OR start_date > ?1)))"
    };
}

/// The task's project, if any, is not Someday: a Someday project keeps its
/// tasks out of Upcoming too.
macro_rules! not_in_someday_project {
    () => {
        "(project_id IS NULL OR project_id NOT IN (SELECT id FROM projects
            WHERE status = 'open' AND is_someday = 1))"
    };
}

/// The task (the row of `tasks` being tested) has the tag `?2` (#57): through
/// its own tags, its project's, or its area's (filed in the area directly
/// or through its project), and matching a tag matches the tags nested
/// under it, at any depth. The one definition of tag matching; the tag
/// filter (#58) joins it to the view rules.
macro_rules! has_tag {
    () => {
        "EXISTS (
            WITH RECURSIVE wanted(id) AS (
                SELECT ?2
                UNION SELECT t.id FROM tags t JOIN wanted ON t.parent_id = wanted.id
            )
            SELECT 1 FROM wanted WHERE wanted.id IN (
                SELECT tag_id FROM task_tags WHERE task_id = tasks.id
                UNION SELECT tag_id FROM project_tags WHERE project_id = tasks.project_id
                UNION SELECT tag_id FROM area_tags WHERE area_id = tasks.area_id
                UNION SELECT tag_id FROM area_tags WHERE area_id =
                    (SELECT area_id FROM projects WHERE id = tasks.project_id)
            )
        )"
    };
}

/// The project (the row of `projects` being tested) has the tag `?2`:
/// through its own tags or its area's, a tag matching those nested under
/// it, as for tasks (`has_tag!`). Filtering a list by tag keeps the project
/// rows that match (#58).
macro_rules! project_has_tag {
    () => {
        "EXISTS (
            WITH RECURSIVE wanted(id) AS (
                SELECT ?2
                UNION SELECT t.id FROM tags t JOIN wanted ON t.parent_id = wanted.id
            )
            SELECT 1 FROM wanted WHERE wanted.id IN (
                SELECT tag_id FROM project_tags WHERE project_id = projects.id
                UNION SELECT tag_id FROM area_tags WHERE area_id = projects.area_id
            )
        )"
    };
}

/// TODAY: scheduled for today or earlier (overdue), or undated with a deadline
/// today or earlier.
const TODAY_WHERE: &str = concat!(
    "is_someday = 0
    AND (start_date <= ?1 OR (start_date IS NULL AND deadline <= ?1)) AND ",
    outside_finished_projects!(),
    " AND ",
    not_held_by_project!()
);

/// UPCOMING: start date strictly after the reference date.
const UPCOMING_WHERE: &str = concat!(
    "is_someday = 0 AND start_date > ?1 AND ",
    outside_finished_projects!(),
    " AND ",
    not_in_someday_project!()
);

/// ANYTIME: actionable now and organised under an area or project.
const ANYTIME_WHERE: &str = concat!(
    "is_someday = 0
    AND (start_date IS NULL OR start_date <= ?1)
    AND (project_id IS NOT NULL OR area_id IS NOT NULL) AND ",
    outside_finished_projects!(),
    " AND ",
    not_held_by_project!()
);

/// SOMEDAY: explicitly deferred.
const SOMEDAY_WHERE: &str = concat!("is_someday = 1 AND ", outside_finished_projects!());

/// LOGBOOK: the logged tasks (`QueryEngine::logged`), apart from those of
/// finished projects, which the Logbook lists as the project
/// ([`QueryEngine::list_rows`]).
const LOGBOOK_WHERE: &str = outside_finished_projects!();

// Projects listed as rows of their own (#56), beside the tasks, for live
// projects only. `?1` is the reference date.

/// Today lists an open project whose deadline is today or past.
const PROJECT_TODAY_WHERE: &str = "status = 'open' AND deadline <= ?1";

/// Upcoming lists an open project on the day it starts.
const PROJECT_UPCOMING_WHERE: &str = "status = 'open' AND is_someday = 0 AND start_date > ?1";

/// Someday lists the open projects deferred to Someday.
const PROJECT_SOMEDAY_WHERE: &str = "status = 'open' AND is_someday = 1";

/// The sidebar's order for projects listed beside tasks.
const PROJECT_ROW_ORDER: &str = "sort_order ASC, created_at ASC, id ASC";

/// PROJECT: a project's live tasks, open or finished (completed or
/// canceled, #65): the same set its progress ring counts. `?1` is the
/// project id.
const PROJECT_WHERE: &str = "project_id = ?1";

/// AREA: the tasks filed directly in an area, open or finished; its
/// projects' tasks belong to the projects. `?1` is the area id.
const AREA_WHERE: &str = "area_id = ?1 AND project_id IS NULL";

/// Stable order for manually sorted lists; `id` breaks exact ties.
const MANUAL_ORDER: &str = "sort_order ASC, created_at ASC, id ASC";

/// A project's order: the tasks without a heading, then each heading's
/// tasks in the headings' order (#22); within each, the manual order.
const PROJECT_ORDER: &str =
    "(SELECT h.sort_order FROM headings h WHERE h.id = tasks.heading_id) ASC, \
     (SELECT h.created_at FROM headings h WHERE h.id = tasks.heading_id) ASC, \
     heading_id ASC, sort_order ASC, created_at ASC, id ASC";

/// Today's own manual order (`crate::ordering`), then the home order.
const TODAY_ORDER: &str = "today_order ASC, sort_order ASC, created_at ASC, id ASC";

/// Logbook order: most recently finished first.
const LOGBOOK_ORDER: &str = "completed_at DESC, updated_at DESC, id ASC";

/// Trash order: most recently trashed first.
const TRASH_ORDER: &str = "trashed_at DESC, id ASC";

/// Where a [`QueryEngine`] reads: through the database's lock, or in a
/// batch's transaction (`crate::storage::Writer`), which already holds it.
#[derive(Clone, Copy)]
enum Source<'a> {
    Db(&'a Database),
    Conn(&'a Connection),
}

impl Source<'_> {
    fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        match self {
            Source::Db(db) => db.with_conn(f),
            Source::Conn(conn) => f(conn),
        }
    }

    fn list_areas(&self) -> Result<Vec<Area>> {
        self.with_conn(Database::live_areas_in)
    }

    fn list_projects(&self) -> Result<Vec<Project>> {
        self.with_conn(Database::open_projects_in)
    }

    fn list_headings_for_project(&self, project_id: &str) -> Result<Vec<Heading>> {
        self.with_conn(|conn| Database::headings_of(conn, project_id))
    }
}

pub struct QueryEngine<'a> {
    db: Source<'a>,
    /// Finished tasks are logged up to this time (milliseconds); `None`:
    /// all of them.
    logged_until: Option<i64>,
}

impl<'a> QueryEngine<'a> {
    /// Queries in which every finished task is in the Logbook.
    pub fn new(db: &'a Database) -> Self {
        Self {
            db: Source::Db(db),
            logged_until: None,
        }
    }

    /// Queries in `conn`, a batch's transaction: they see what the batch
    /// has changed so far.
    pub(crate) fn within(conn: &'a Connection) -> Self {
        Self {
            db: Source::Conn(conn),
            logged_until: None,
        }
    }

    /// A task by its ID.
    pub fn task(&self, id: &str) -> Result<Option<Task>> {
        self.db.with_conn(|conn| Database::task_in(conn, id))
    }

    /// A project by its ID, wherever it is (finished or trashed too).
    pub fn project(&self, id: &str) -> Result<Option<Project>> {
        self.db.with_conn(|conn| Database::project_in(conn, id))
    }

    /// An area by its ID, trashed or not.
    pub fn area(&self, id: &str) -> Result<Option<Area>> {
        self.db.with_conn(|conn| Database::area_in(conn, id))
    }

    /// The tag named `name`, ignoring case ([`Database::tag_named`]).
    pub fn tag_named(&self, name: &str) -> Result<Option<Tag>> {
        self.db
            .with_conn(|conn| crate::storage::tags::tag_named_in(conn, name))
    }

    /// [`Database::tags_of_tasks`], as these queries see the data.
    pub fn tags_of_tasks(&self, task_ids: &[&str]) -> Result<HashMap<String, Vec<Tag>>> {
        self.db
            .with_conn(|conn| crate::storage::tags::tags_of_tasks_in(conn, task_ids))
    }

    /// [`Database::checklist_progress`], as these queries see the data.
    pub fn checklist_progress(
        &self,
        task_ids: &[&str],
    ) -> Result<HashMap<String, crate::domain::ChecklistProgress>> {
        self.db
            .with_conn(|conn| Database::checklist_progress_in(conn, task_ids))
    }

    /// Queries in which only the tasks finished up to `until` (milliseconds
    /// since the Unix epoch) are in the Logbook: those finished later stay
    /// in their lists, shown done, until they are logged (#67,
    /// [`crate::Settings::logged_until`]). `None`: every finished task.
    pub fn logged_until(self, until: Option<i64>) -> Self {
        Self {
            logged_until: until,
            ..self
        }
    }

    /// The tasks Inbox, Today, Upcoming, Anytime and Someday list among
    /// those their rule places there: the open ones, and the finished ones
    /// not yet logged.
    fn listed(&self) -> String {
        match self.logged_until {
            None => OPEN.to_string(),
            Some(until) => format!("({OPEN} OR ({FINISHED} AND completed_at > {until}))"),
        }
    }

    /// The finished tasks the Logbook lists: those logged. A task finished
    /// at an unknown time counts as logged.
    fn logged(&self) -> String {
        match self.logged_until {
            None => FINISHED.to_string(),
            Some(until) => {
                format!("({FINISHED} AND (completed_at IS NULL OR completed_at <= {until}))")
            }
        }
    }

    /// Live tasks listed by one of the views whose rule places tasks
    /// (`listed`).
    fn select_placed(
        &self,
        rule: &str,
        order: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<Task>> {
        self.select_live(&format!("{} AND {rule}", self.listed()), order, params)
    }

    /// Live tasks matching a view rule.
    fn select_live(
        &self,
        rule: &str,
        order: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<Task>> {
        self.select_tasks(&format!("{LIVE} AND ({rule})"), order, params)
    }

    fn select_tasks(
        &self,
        where_clause: &str,
        order: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<Task>> {
        let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE {where_clause} ORDER BY {order}");
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params, Database::map_task_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// The tasks a view lists, in display order. Today lists daytime tasks
    /// before evening ones; Upcoming is ordered by date.
    pub fn tasks_in(&self, view: &View, reference_date: Date) -> Result<Vec<Task>> {
        Ok(match view {
            View::Inbox => self.inbox()?,
            View::Today => {
                let today = self.today(reference_date)?;
                let mut tasks = today.daytime;
                tasks.extend(today.evening);
                tasks
            }
            View::Upcoming => self
                .upcoming(reference_date)?
                .into_iter()
                .flat_map(|group| group.tasks)
                .collect(),
            View::Anytime => self.anytime(reference_date)?,
            View::Someday => self.someday_tasks()?,
            // Every finished task, so the list matches its badge count.
            View::Logbook => self.select_live(
                &format!("{} AND {LOGBOOK_WHERE}", self.logged()),
                LOGBOOK_ORDER,
                [],
            )?,
            View::Trash => self.trash()?,
            View::Project(id) => self.project_tasks(id)?,
            View::Area(id) => self.select_live(AREA_WHERE, MANUAL_ORDER, params![id])?,
        })
    }

    /// The sidebar views that list task `task_id`, by the rules the views
    /// themselves use, in [`View::sidebar`] order. Today and Anytime can
    /// both hold a task. A task in the Trash only through its project or
    /// area is in none of them. Empty for an unknown task.
    pub fn views_listing(&self, task_id: &str, reference_date: Date) -> Result<Vec<View>> {
        let listed = self.listed();
        let open = |rule: &str| format!("CASE WHEN {LIVE} AND {listed} AND ({rule}) THEN 1 END");
        let sql = format!(
            "SELECT {}, {}, {}, {}, {},
                CASE WHEN {LIVE} AND {} AND ({LOGBOOK_WHERE}) THEN 1 END,
                CASE WHEN {TRASH_WHERE} THEN 1 END
             FROM tasks WHERE id = ?2",
            open(INBOX_WHERE),
            open(TODAY_WHERE),
            open(UPCOMING_WHERE),
            open(ANYTIME_WHERE),
            open(SOMEDAY_WHERE),
            self.logged(),
        );
        let held = self.db.with_conn(|conn| {
            Ok(conn
                .query_row(&sql, params![reference_date.to_string(), task_id], |r| {
                    (0..7)
                        .map(|i| r.get::<_, Option<i64>>(i).map(|v| v.is_some()))
                        .collect::<rusqlite::Result<Vec<bool>>>()
                })
                .optional()?)
        })?;
        Ok(View::sidebar()
            .into_iter()
            .zip(held.unwrap_or_default())
            .filter_map(|(view, held)| held.then_some(view))
            .collect())
    }

    /// Badge counts for every sidebar view in one aggregate query, without
    /// loading any rows.
    pub fn counts(&self, reference_date: Date) -> Result<ViewCounts> {
        let ref_str = reference_date.to_string();
        let logged = self.logged();
        let sql = format!(
            "SELECT
                COUNT(CASE WHEN {OPEN} AND {INBOX_WHERE} THEN 1 END),
                COUNT(CASE WHEN {OPEN} AND {TODAY_WHERE} THEN 1 END),
                COUNT(CASE WHEN {OPEN} AND {UPCOMING_WHERE} THEN 1 END),
                COUNT(CASE WHEN {OPEN} AND {ANYTIME_WHERE} THEN 1 END),
                COUNT(CASE WHEN {OPEN} AND {SOMEDAY_WHERE} THEN 1 END),
                COUNT(CASE WHEN {logged} AND {LOGBOOK_WHERE} THEN 1 END),
                (SELECT COUNT(*) FROM projects
                  WHERE {live} AND status IN ('completed', 'canceled')),
                (SELECT COUNT(*) FROM projects WHERE {live} AND {PROJECT_TODAY_WHERE}),
                (SELECT COUNT(*) FROM projects WHERE {live} AND {PROJECT_UPCOMING_WHERE}),
                (SELECT COUNT(*) FROM projects WHERE {live} AND {PROJECT_SOMEDAY_WHERE})
             FROM tasks WHERE {LIVE}",
            live = trash::LIVE_PROJECT
        );
        self.db.with_conn(|conn| {
            Ok(conn.query_row(&sql, params![ref_str], |r| {
                let n = |i| r.get::<_, i64>(i).map(|v| v as usize);
                Ok(ViewCounts {
                    inbox: n(0)?,
                    today: n(1)? + n(7)?,
                    upcoming: n(2)? + n(8)?,
                    anytime: n(3)?,
                    someday: n(4)? + n(9)?,
                    logbook: n(5)? + n(6)?,
                })
            })?)
        })
    }

    pub fn inbox(&self) -> Result<Vec<Task>> {
        self.select_placed(INBOX_WHERE, MANUAL_ORDER, [])
    }

    /// Today's tasks, split into daytime and This Evening.
    pub fn today(&self, reference_date: Date) -> Result<TodayView> {
        let ref_str = reference_date.to_string();
        let (evening, daytime) = self
            .select_placed(TODAY_WHERE, TODAY_ORDER, params![ref_str])?
            .into_iter()
            .partition(Task::is_evening);
        Ok(TodayView { daytime, evening })
    }

    /// Future tasks grouped by calendar date.
    pub fn upcoming(&self, reference_date: Date) -> Result<Vec<UpcomingGroup>> {
        let ref_str = reference_date.to_string();
        let tasks = self.select_placed(
            UPCOMING_WHERE,
            &format!("start_date ASC, {MANUAL_ORDER}"),
            params![ref_str],
        )?;

        let mut date_map: BTreeMap<Date, Vec<Task>> = BTreeMap::new();
        for task in tasks {
            if let Some(date) = task.start_date {
                date_map.entry(date).or_default().push(task);
            }
        }
        Ok(date_map
            .into_iter()
            .map(|(date, tasks)| UpcomingGroup { date, tasks })
            .collect())
    }

    /// Anytime, grouped (#25): each area in sidebar order with its own tasks
    /// first and then its projects' tasks, project by project; then projects
    /// with no area. Within a group, the manual order is kept.
    pub fn anytime(&self, reference_date: Date) -> Result<Vec<Task>> {
        let ref_str = reference_date.to_string();
        let mut tasks = self.select_placed(ANYTIME_WHERE, MANUAL_ORDER, params![ref_str])?;
        let areas: HashMap<String, Area> = self
            .db
            .list_areas()?
            .into_iter()
            .map(|a| (a.id.clone(), a))
            .collect();
        let projects: HashMap<String, Project> = self
            .db
            .list_projects()?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
        // (no area?, area order, area id, in a project?, project order, project id)
        let group = |task: &Task| {
            let project = task.project_id.as_ref().and_then(|id| projects.get(id));
            let area_id = project
                .and_then(|p| p.area_id.clone())
                .or_else(|| task.area_id.clone());
            let area = area_id.as_ref().and_then(|id| areas.get(id));
            (
                area.is_none(),
                area.map_or(0.0, |a| a.sort_order),
                area.map_or(String::new(), |a| a.id.clone()),
                project.is_some(),
                project.map_or(0.0, |p| p.sort_order),
                project.map_or(String::new(), |p| p.id.clone()),
            )
        };
        // Stable: the manual order survives within each group.
        tasks.sort_by(|a, b| {
            let (ga, gb) = (group(a), group(b));
            ga.0.cmp(&gb.0)
                .then(ga.1.total_cmp(&gb.1))
                .then(ga.2.cmp(&gb.2))
                .then(ga.3.cmp(&gb.3))
                .then(ga.4.total_cmp(&gb.4))
                .then(ga.5.cmp(&gb.5))
        });
        Ok(tasks)
    }

    /// The section each listed task belongs to in `view` (#25), as a key the
    /// frontends turn into a heading; consecutive rows with the same key form
    /// one section, and an empty key has no heading.
    ///
    /// * Today: `evening` for This Evening.
    /// * Upcoming: `date:YYYY-MM-DD`, the start date.
    /// * Anytime: `project:<id>:<title>` or `area:<id>:<title>`.
    /// * Logbook: `done:YYYY-MM-DD`, the local day it was finished
    ///   (`done:` when unknown).
    /// * A project: `heading:<id>:<title>` under a heading (#22).
    ///
    /// Dates are left for the frontend to format in the user's locale.
    pub fn section_keys(&self, view: &View, tasks: &[Task]) -> Result<Vec<String>> {
        Ok(match view {
            View::Today => tasks
                .iter()
                .map(|t| {
                    if t.is_evening() {
                        "evening".into()
                    } else {
                        String::new()
                    }
                })
                .collect(),
            View::Upcoming => tasks
                .iter()
                .map(|t| t.start_date.map_or(String::new(), |d| format!("date:{d}")))
                .collect(),
            View::Anytime => {
                let areas: HashMap<String, String> = self
                    .db
                    .list_areas()?
                    .into_iter()
                    .map(|a| (a.id, a.title))
                    .collect();
                let projects: HashMap<String, String> = self
                    .db
                    .list_projects()?
                    .into_iter()
                    .map(|p| (p.id, p.title))
                    .collect();
                tasks
                    .iter()
                    .map(|t| match (&t.project_id, &t.area_id) {
                        (Some(id), _) => projects
                            .get(id)
                            .map_or(String::new(), |title| format!("project:{id}:{title}")),
                        (None, Some(id)) => areas
                            .get(id)
                            .map_or(String::new(), |title| format!("area:{id}:{title}")),
                        (None, None) => String::new(),
                    })
                    .collect()
            }
            View::Logbook => tasks
                .iter()
                .map(|t| logbook_section_key(t.completed_at))
                .collect(),
            View::Project(id) => {
                let headings: HashMap<String, String> = self
                    .db
                    .list_headings_for_project(id)?
                    .into_iter()
                    .map(|h| (h.id, h.title))
                    .collect();
                tasks
                    .iter()
                    .map(|t| {
                        t.heading_id
                            .as_ref()
                            .and_then(|h| {
                                headings.get(h).map(|title| heading_section_key(h, title))
                            })
                            .unwrap_or_default()
                    })
                    .collect()
            }
            View::Inbox | View::Someday | View::Trash | View::Area(_) => {
                vec![String::new(); tasks.len()]
            }
        })
    }

    pub fn someday_tasks(&self) -> Result<Vec<Task>> {
        self.select_placed(SOMEDAY_WHERE, MANUAL_ORDER, [])
    }

    /// The `limit` most recently finished tasks.
    pub fn logbook(&self, limit: usize) -> Result<Vec<Task>> {
        self.select_live(
            &format!("{} AND {LOGBOOK_WHERE}", self.logged()),
            &format!("{LOGBOOK_ORDER} LIMIT ?1"),
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
        )
    }

    pub fn project_tasks(&self, project_id: &str) -> Result<Vec<Task>> {
        self.select_live(PROJECT_WHERE, PROJECT_ORDER, params![project_id])
    }

    /// Every trashed task, most recently trashed first.
    pub fn trash(&self) -> Result<Vec<Task>> {
        self.select_tasks(TRASH_WHERE, TRASH_ORDER, [])
    }

    /// The rows of `view` showing `tasks` (as [`Self::tasks_in`] lists
    /// them):
    ///
    /// * In a project, each heading with no task among `tasks` gets a row of
    ///   its own where its tasks would be, so it can be seen and moved into.
    /// * In the Logbook, each finished project is a row, placed among the
    ///   tasks by when it was finished (#55).
    /// * Today lists first the open projects whose deadline is today or
    ///   past; Someday, the projects deferred to Someday; Upcoming, each
    ///   project that starts later at the head of its day (#56).
    ///
    /// Other views list only their tasks. `reference_date` is today, as for
    /// [`Self::tasks_in`].
    pub fn list_rows(
        &self,
        view: &View,
        tasks: Vec<Task>,
        reference_date: Date,
    ) -> Result<Vec<ListRow>> {
        let today = reference_date.to_string();
        // Projects listed above the tasks.
        let first = |projects: Vec<Project>, tasks: Vec<Task>| -> Vec<ListRow> {
            let projects = projects.into_iter().map(ListRow::Project);
            projects
                .chain(tasks.into_iter().map(ListRow::Task))
                .collect()
        };
        let project_id = match view {
            View::Logbook => return self.logbook_rows(tasks),
            View::Today => {
                let due = self.select_live_projects(
                    PROJECT_TODAY_WHERE,
                    PROJECT_ROW_ORDER,
                    params![today],
                )?;
                return Ok(first(due, tasks));
            }
            View::Someday => {
                let deferred =
                    self.select_live_projects(PROJECT_SOMEDAY_WHERE, PROJECT_ROW_ORDER, [])?;
                return Ok(first(deferred, tasks));
            }
            View::Upcoming => return self.upcoming_rows(tasks, &today),
            View::Project(id) => id,
            _ => return Ok(tasks.into_iter().map(ListRow::Task).collect()),
        };
        let headings = self
            .db
            .with_conn(|conn| Database::headings_of(conn, project_id))?;
        // Group 0 is above the headings; group i + 1 is heading i. A task
        // under a heading that no longer exists is above them.
        let mut groups: Vec<Vec<Task>> = vec![Vec::new(); headings.len() + 1];
        for task in tasks {
            let group = task
                .heading_id
                .as_ref()
                .and_then(|h| headings.iter().position(|x| &x.id == h))
                .map_or(0, |i| i + 1);
            groups[group].push(task);
        }
        let mut groups = groups.into_iter();
        let mut rows: Vec<ListRow> = groups
            .next()
            .unwrap_or_default()
            .into_iter()
            .map(ListRow::Task)
            .collect();
        for (heading, group) in headings.into_iter().zip(groups) {
            if group.is_empty() {
                rows.push(ListRow::EmptyHeading(heading));
            } else {
                rows.extend(group.into_iter().map(ListRow::Task));
            }
        }
        Ok(rows)
    }

    /// Upcoming's tasks with the projects that start later merged in: a
    /// project heads the tasks of the day it starts.
    fn upcoming_rows(&self, tasks: Vec<Task>, today: &str) -> Result<Vec<ListRow>> {
        let mut projects = self
            .select_live_projects(
                PROJECT_UPCOMING_WHERE,
                &format!("start_date ASC, {PROJECT_ROW_ORDER}"),
                params![today],
            )?
            .into_iter()
            .peekable();
        let mut rows = Vec::new();
        for task in tasks {
            while let Some(project) = projects.next_if(|p| p.start_date <= task.start_date) {
                rows.push(ListRow::Project(project));
            }
            rows.push(ListRow::Task(task));
        }
        rows.extend(projects.map(ListRow::Project));
        Ok(rows)
    }

    /// Live projects matching `rule`, the projects' counterpart of
    /// `select_live`.
    fn select_live_projects(
        &self,
        rule: &str,
        order: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<Project>> {
        let sql = format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE {} AND ({rule}) ORDER BY {order}",
            trash::LIVE_PROJECT
        );
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params, Database::map_project_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// The Logbook's tasks with the finished projects merged in, most
    /// recently finished first; a task finished at the same moment as a
    /// project comes first. A task without a finish time (reopened during
    /// this visit, `crate::Visit`) keeps its place after the projects
    /// finished before the task above it.
    fn logbook_rows(&self, tasks: Vec<Task>) -> Result<Vec<ListRow>> {
        let mut projects = self
            .db
            .with_conn(Database::finished_projects_in)?
            .into_iter()
            .peekable();
        let mut rows = Vec::new();
        for task in tasks {
            while let Some(project) = projects.next_if(|p| p.completed_at > task.completed_at) {
                rows.push(ListRow::Project(project));
            }
            rows.push(ListRow::Task(task));
        }
        rows.extend(projects.map(ListRow::Project));
        Ok(rows)
    }

    /// A view's rows narrowed to tag `tag_id` (#58): the tasks that have it
    /// (`has_tag!`), and the project rows whose project has it; empty
    /// headings and events, which have no tags, are left out. The rows keep their order: filtering never
    /// reorders, it only hides.
    pub fn filter_rows(&self, rows: Vec<ListRow>, tag_id: &str) -> Result<Vec<ListRow>> {
        let tasks = self.ids_with_tag("tasks", has_tag!(), tag_id)?;
        let projects = self.ids_with_tag("projects", project_has_tag!(), tag_id)?;
        Ok(rows
            .into_iter()
            .filter(|row| match row {
                ListRow::Task(t) => tasks.contains(&t.id),
                ListRow::Project(p) => projects.contains(&p.id),
                ListRow::EmptyHeading(_) | ListRow::Event(_) | ListRow::Preview(_) => false,
            })
            .collect())
    }

    /// The ids in `table` matching `rule`, with `?2` the tag: the rules
    /// keep the tag at `?2`, as the view rules have the date at `?1`, so
    /// `?1` is bound here to NULL.
    fn ids_with_tag(
        &self,
        table: &str,
        rule: &str,
        tag_id: &str,
    ) -> Result<std::collections::HashSet<String>> {
        let sql = format!("SELECT id FROM {table} WHERE ?1 IS NULL AND {rule}");
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![Option::<String>::None, tag_id], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The tags a list of `tasks` can be narrowed to (#58): the tags each
    /// task has, its own and those of its project and area, with the tags
    /// they are nested under, so a parent can be chosen too. In tag-list
    /// order (`Database::list_tags`).
    pub fn tags_present(&self, tasks: &[Task]) -> Result<Vec<Tag>> {
        let all = self.db.with_conn(crate::storage::tags::tags_in)?;
        let mut present: std::collections::HashSet<String> = std::collections::HashSet::new();
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT tag_id FROM task_tags WHERE task_id = ?1
                 UNION SELECT tag_id FROM project_tags WHERE project_id = ?2
                 UNION SELECT tag_id FROM area_tags WHERE area_id = ?3
                 UNION SELECT tag_id FROM area_tags WHERE area_id =
                     (SELECT area_id FROM projects WHERE id = ?2)",
            )?;
            for task in tasks {
                let rows = stmt
                    .query_map(params![task.id, task.project_id, task.area_id], |r| {
                        r.get::<_, String>(0)
                    })?;
                for id in rows {
                    present.insert(id?);
                }
            }
            Ok(())
        })?;
        // And everything above them.
        let parent: HashMap<&str, Option<&str>> = all
            .iter()
            .map(|t| (t.id.as_str(), t.parent_id.as_deref()))
            .collect();
        let mut wanted = present.clone();
        for id in &present {
            let mut up = parent.get(id.as_str()).copied().flatten();
            while let Some(p) = up {
                if !wanted.insert(p.to_string()) {
                    break;
                }
                up = parent.get(p).copied().flatten();
            }
        }
        Ok(all.into_iter().filter(|t| wanted.contains(&t.id)).collect())
    }

    /// Whether project `id` exists and is not in the Trash, itself or
    /// through its area.
    pub fn project_is_live(&self, id: &str) -> Result<bool> {
        let sql = format!(
            "SELECT 1 FROM projects WHERE id = ?1 AND {}",
            trash::LIVE_PROJECT
        );
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row(&sql, params![id], |_| Ok(()))
                .optional()?
                .is_some())
        })
    }

    /// Whether task `task_id` has tag `tag_id`, by its own tags or those of
    /// its project and area, the tag's descendants included (`has_tag!`).
    pub fn task_has_tag(&self, task_id: &str, tag_id: &str) -> Result<bool> {
        let sql = format!("SELECT {} FROM tasks WHERE id = ?1", has_tag!());
        self.db.with_conn(|conn| {
            Ok(conn
                .query_row(&sql, params![task_id, tag_id], |r| r.get::<_, bool>(0))
                .optional()?
                .unwrap_or(false))
        })
    }

    /// PROJECT PROGRESS:
    /// The project's finished tasks (completed or canceled) out of all its
    /// live tasks, for its progress ring.
    pub fn project_progress(&self, project_id: &str) -> Result<ProjectProgress> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT
                    COUNT(CASE WHEN status IN ('completed', 'canceled') THEN 1 END) as completed,
                    COUNT(*) as total
                 FROM tasks
                 WHERE project_id = ?1 AND trashed_at IS NULL",
            )?;

            let row = stmt.query_row(params![project_id], |r| {
                let completed: i64 = r.get(0)?;
                let total: i64 = r.get(1)?;
                Ok(ProjectProgress {
                    completed_tasks: completed as usize,
                    total_tasks: total as usize,
                })
            })?;

            Ok(row)
        })
    }

    /// QUICK FIND:
    /// Instant search matching titles or notes across open tasks, projects,
    /// and areas. The query is matched as typed, anywhere in the text, with
    /// ASCII letters matched in either case; `%` and `_` are plain characters.
    pub fn quick_find(&self, query: &str) -> Result<QuickFindResult> {
        let pattern = contains_pattern(query);

        self.db.with_conn(|conn| {
            // 1. Search Tasks
            let mut task_stmt = conn.prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks
                 WHERE {LIVE} AND status = 'open' AND (title LIKE ?1 ESCAPE '\\' OR notes LIKE ?1 ESCAPE '\\')
                 ORDER BY sort_order ASC LIMIT 20"
            ))?;
            let task_rows = task_stmt.query_map(params![pattern], Database::map_task_row)?;
            let mut tasks = Vec::new();
            for r in task_rows {
                tasks.push(r?);
            }

            // 2. Search Projects
            let mut proj_stmt = conn.prepare(&format!(
                "SELECT {PROJECT_COLUMNS} FROM projects
                 WHERE {} AND status = 'open' AND (title LIKE ?1 ESCAPE '\\' OR notes LIKE ?1 ESCAPE '\\')
                 ORDER BY sort_order ASC LIMIT 10",
                trash::LIVE_PROJECT
            ))?;
            let projects = proj_stmt
                .query_map(params![pattern], Database::map_project_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            // 3. Search Areas
            let mut area_stmt = conn.prepare(&format!(
                "SELECT {AREA_COLUMNS} FROM areas
                 WHERE {} AND title LIKE ?1 ESCAPE '\\'
                 ORDER BY sort_order ASC LIMIT 10",
                trash::LIVE_AREA
            ))?;
            let areas = area_stmt
                .query_map(params![pattern], Database::map_area_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            Ok(QuickFindResult {
                tasks,
                projects,
                areas,
            })
        })
    }
}

/// A `LIKE` pattern matching `query` literally anywhere in the text: `%`,
/// `_` and the escape character `\` are escaped, for `ESCAPE '\'`.
fn contains_pattern(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len() + 2);
    pattern.push('%');
    for c in query.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}
