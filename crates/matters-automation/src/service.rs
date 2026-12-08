//! The interface object: `io.github.thestephenromano.Matters.Automation1`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use jiff::civil::Date;
use matters_core::calendar::Event;
use matters_core::history::Recorder;
use matters_core::{Database, ListRow, MattersError, QueryEngine, Tagged, Task, View};
use zbus::interface;
use zbus::OwnedVariant;

use crate::changes::{Change, Run, MAX_CHANGES, MAX_REQUEST_ID};
use crate::clients::{verifier_of_presented, Client, Clients, Permission};
use crate::error::{Error, Result};
use crate::items::{self, Extras, Item};

/// How many finished tasks the Logbook view returns, newest first.
pub const LOGBOOK_LIMIT: usize = 500;

/// Today's calendar events as the window shows them (the app applies the
/// user's calendar choices), or why none were read: no calendar service,
/// events turned off, or no read yet.
pub type TodayEvents = Box<dyn Fn(Date) -> std::result::Result<Vec<Event>, String> + Send + Sync>;

/// `CalendarState`'s reason when the front end reads no calendars.
pub const NO_CALENDARS: &str = "this Matters reads no calendars";

/// The automation interface, over the app's own database.
pub struct Automation {
    db: Database,
    clients: Arc<dyn Clients>,
    today: Box<dyn Fn() -> Date + Send + Sync>,
    events: Option<TodayEvents>,
    activity: Option<Box<dyn Fn() + Send + Sync>>,
    changed: Option<Box<dyn Fn(Option<i64>) + Send + Sync>>,
}

impl Automation {
    pub fn new(db: Database, clients: Arc<dyn Clients>) -> Self {
        Automation {
            db,
            clients,
            today: Box::new(matters_core::local_today),
            events: None,
            activity: None,
            changed: None,
        }
    }

    /// Use another clock: the views depend on today's date.
    pub fn with_today(mut self, today: impl Fn() -> Date + Send + Sync + 'static) -> Self {
        self.today = Box::new(today);
        self
    }

    pub fn with_events(mut self, events: TodayEvents) -> Self {
        self.events = Some(events);
        self
    }

    /// Called at the start of every method call, refused or not: the app
    /// uses it to stay running while it is being used.
    pub fn with_activity(mut self, activity: impl Fn() + Send + Sync + 'static) -> Self {
        self.activity = Some(Box::new(activity));
        self
    }

    /// Called after `Apply` changed something: the app reloads its lists,
    /// as when sync receives changes, and offers to undo the action the
    /// record keeps (`matters_core::history`), given by its number. A
    /// retried request that changed nothing again gives `None`.
    pub fn with_changed(mut self, changed: impl Fn(Option<i64>) + Send + Sync + 'static) -> Self {
        self.changed = Some(Box::new(changed));
        self
    }

    /// The client presenting `token`, if it may do `needs`.
    fn authorise(&self, token: &str, needs: Permission) -> Result<Client> {
        let client = self.client(token)?;
        self.allows(&client, needs)?;
        Ok(client)
    }

    /// The client presenting `token`, known and not revoked.
    fn client(&self, token: &str) -> Result<Client> {
        if let Some(activity) = &self.activity {
            activity();
        }
        let unknown = || Error::UnknownToken("no client has this token".into());
        let verifier = verifier_of_presented(token).ok_or_else(unknown)?;
        let client = self.clients.by_verifier(&verifier).ok_or_else(unknown)?;
        if client.revoked {
            return Err(Error::RevokedToken(format!(
                "{} was revoked; set it up again in Matters' preferences",
                client.name
            )));
        }
        Ok(client)
    }

    fn tasks(&self, q: &QueryEngine<'_>, tasks: &[(Option<String>, &Task)]) -> Result<Vec<Item>> {
        let ids: Vec<&str> = tasks.iter().map(|(_, t)| t.id.as_str()).collect();
        let extras = Extras {
            tags: q.tags_of_tasks(&ids)?,
            checklists: q.checklist_progress(&ids)?,
        };
        Ok(tasks
            .iter()
            .map(|(section, t)| items::task(t, section.clone(), &extras))
            .collect())
    }

    /// View `name`'s items, as `q` reads the data: through the database,
    /// or inside a batch, to check its revision there. Today's calendar
    /// events come first.
    fn view(&self, q: &QueryEngine<'_>, name: &str) -> Result<Vec<Item>> {
        let today = (self.today)();
        let (view, rows) = self.rows(q, name, today)?;
        self.whole(q, &view, &rows, today)
    }

    /// `rows` of `view` as items, after the view's calendar events.
    fn whole(
        &self,
        q: &QueryEngine<'_>,
        view: &View,
        rows: &[ListRow],
        today: Date,
    ) -> Result<Vec<Item>> {
        let mut out = self.events(view, today);
        out.extend(self.listed(q, view, rows)?);
        Ok(out)
    }

    /// Today's calendar events, in Today; none elsewhere.
    fn events(&self, view: &View, today: Date) -> Vec<Item> {
        match (view, &self.events) {
            (View::Today, Some(events)) => events(today)
                .unwrap_or_default()
                .iter()
                .map(items::event)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// View `name`'s rows as the window lists them
    /// (`QueryEngine::list_rows`): its tasks, and the projects it lists
    /// beside them. Headings have no row of their own here: a task names
    /// its heading.
    fn rows(&self, q: &QueryEngine<'_>, name: &str, today: Date) -> Result<(View, Vec<ListRow>)> {
        let view = parse_view(name)?;
        let missing = match &view {
            View::Project(id) => q.project(id)?.is_none().then_some(id),
            View::Area(id) => q.area(id)?.is_none().then_some(id),
            _ => None,
        };
        if let Some(id) = missing {
            return Err(not_found(id));
        }
        let tasks = match view {
            View::Logbook => q.logbook(LOGBOOK_LIMIT)?,
            _ => q.tasks_in(&view, today)?,
        };
        let rows = q
            .list_rows(&view, tasks, today)?
            .into_iter()
            .filter(|row| matches!(row, ListRow::Task(_) | ListRow::Project(_)))
            .collect();
        Ok((view, rows))
    }

    /// `rows` of `view` as items. Where an item sits: `evening` for This
    /// Evening in Today, and the day in Upcoming.
    fn listed(&self, q: &QueryEngine<'_>, view: &View, rows: &[ListRow]) -> Result<Vec<Item>> {
        let day = |date: Option<Date>| match view {
            View::Upcoming => date.map(|d| d.to_string()),
            _ => None,
        };
        let tasks: Vec<(Option<String>, &Task)> = rows
            .iter()
            .filter_map(|row| match row {
                ListRow::Task(t) if *view == View::Today && t.is_evening() => {
                    Some((Some("evening".to_owned()), t))
                }
                ListRow::Task(t) => Some((day(t.start_date), t)),
                _ => None,
            })
            .collect();
        let mut tasks = self.tasks(q, &tasks)?.into_iter();
        Ok(rows
            .iter()
            .filter_map(|row| match row {
                ListRow::Task(_) => tasks.next(),
                ListRow::Project(p) => Some(Item {
                    section: day(p.start_date),
                    ..items::project(p)
                }),
                _ => None,
            })
            .collect())
    }

    /// A task's place, for `Get`: the sidebar views that list it, the
    /// titles of its project, area and heading, its checklist and its
    /// repeat rule.
    fn placed(&self, q: &QueryEngine<'_>, item: Item, t: &Task) -> Result<Item> {
        let today = (self.today)();
        let lists = q.views_listing(&t.id, today)?;
        let project = match &t.project_id {
            Some(id) => q.project(id)?.map(|p| p.title),
            None => None,
        };
        let heading = match &t.heading_id {
            Some(id) => self.db.get_heading(id)?.map(|h| h.title),
            None => None,
        };
        let checklist: Vec<(String, String, bool)> = self
            .db
            .list_checklist_items(&t.id)?
            .into_iter()
            .map(|c| (c.id, c.title, c.is_completed))
            .collect();
        Ok(Item {
            lists: Some(lists.iter().map(|v| v.key().to_owned()).collect()),
            project_title: project,
            area_title: self.area_title(q, t.area_id.as_deref())?,
            heading_title: heading,
            checklist: (!checklist.is_empty()).then_some(checklist),
            repeat: t.repeat.as_ref().and_then(items::repeat),
            repeat_paused: t.repeat.as_ref().map(|r| r.paused),
            ..item
        })
    }

    fn area_title(&self, q: &QueryEngine<'_>, id: Option<&str>) -> Result<Option<String>> {
        Ok(match id {
            Some(id) => q.area(id)?.map(|a| a.title),
            None => None,
        })
    }
}

/// A view's name as the interface takes it: `inbox`, `today`, `upcoming`,
/// `anytime`, `someday`, `logbook`, `trash`, `project:<id>` or
/// `area:<id>`.
fn parse_view(name: &str) -> Result<View> {
    let fixed = View::sidebar().into_iter().find(|v| v.key() == name);
    fixed
        .or_else(|| {
            let (kind, id) = name.split_once(':')?;
            matches!(kind, "project" | "area")
                .then(|| View::from_key(kind, Some(id)))
                .flatten()
        })
        .ok_or_else(|| {
            Error::InvalidArgument(format!("{name:?} is not a view; see docs/AUTOMATION.md"))
        })
}

fn not_found(id: &str) -> Error {
    Error::NotFound(format!("no item has the ID {id:?}"))
}

/// A view's revision: it changes whenever anything the view returns
/// changes, and only then.
pub(crate) fn revision(items: &[Item]) -> String {
    let digest = libcrux_sha2::sha256(format!("{items:?}").as_bytes());
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

#[interface(interface = "io.github.thestephenromano.Matters.Automation1")]
impl Automation {
    /// A view's items and its revision. `view` is `inbox`, `today`,
    /// `upcoming`, `anytime`, `someday`, `logbook`, `trash`,
    /// `project:<id>` or `area:<id>`. Needs Read.
    fn get_view(&self, token: &str, view: &str) -> Result<(String, Vec<Item>)> {
        self.authorise(token, Permission::Read)?;
        let items = self.view(&QueryEngine::new(&self.db), view)?;
        Ok((revision(&items), items))
    }

    /// View `view` narrowed to the tag named `tag` (ignoring case), as the
    /// window's tag filter narrows it: the tasks with the tag or a tag
    /// nested under it, through their own tags or their project's or
    /// area's, and the projects with it. Calendar events have no tags, so
    /// none are listed. The revision is the whole view's, as `GetView`
    /// gives it, for `Apply`. Needs Read.
    fn get_view_with_tag(&self, token: &str, view: &str, tag: &str) -> Result<(String, Vec<Item>)> {
        self.authorise(token, Permission::Read)?;
        let q = QueryEngine::new(&self.db);
        let today = (self.today)();
        let (parsed, rows) = self.rows(&q, view, today)?;
        let whole = self.whole(&q, &parsed, &rows, today)?;
        let tag = q
            .tag_named(tag)?
            .ok_or_else(|| Error::NotFound(format!("no tag is named {tag:?}")))?;
        let narrowed = q.filter_rows(rows, &tag.id)?;
        Ok((revision(&whole), self.listed(&q, &parsed, &narrowed)?))
    }

    /// Whether Today's calendar events were read, and if not, why: Today
    /// then lists none. `(true, "")` when they were. Needs Read.
    fn calendar_state(&self, token: &str) -> Result<(bool, String)> {
        self.authorise(token, Permission::Read)?;
        Ok(match &self.events {
            Some(events) => match events((self.today)()) {
                Ok(_) => (true, String::new()),
                Err(why) => (false, why),
            },
            None => (false, NO_CALENDARS.to_owned()),
        })
    }

    /// Tasks, projects and areas whose title matches `query`, as Quick
    /// Find shows them. Needs Read.
    fn find(&self, token: &str, query: &str) -> Result<Vec<Item>> {
        self.authorise(token, Permission::Read)?;
        let q = QueryEngine::new(&self.db);
        let found = q.quick_find(query)?;
        let mut out = self.tasks(
            &q,
            &found.tasks.iter().map(|t| (None, t)).collect::<Vec<_>>(),
        )?;
        out.extend(found.projects.iter().map(items::project));
        out.extend(found.areas.iter().map(items::area));
        Ok(out)
    }

    /// One task, project or area by its ID, with its place: for a task,
    /// the sidebar views that list it (`lists`), the titles of its
    /// project, area and heading, and its checklist; for a project, its
    /// area's title. Needs Read.
    fn get(&self, token: &str, id: &str) -> Result<Item> {
        self.authorise(token, Permission::Read)?;
        let q = QueryEngine::new(&self.db);
        if let Some(t) = self.db.get_task(id)? {
            let item = self.tasks(&q, &[(None, &t)])?.remove(0);
            return self.placed(&q, item, &t);
        }
        let tags = |item| -> Result<Option<Vec<String>>> {
            let names: Vec<String> = self.db.tags_of(item)?.into_iter().map(|t| t.name).collect();
            Ok((!names.is_empty()).then_some(names))
        };
        if let Some(p) = self.db.get_project(id)? {
            let headings: Vec<(String, String)> = self
                .db
                .list_headings_for_project(&p.id)?
                .into_iter()
                .map(|h| (h.id, h.title))
                .collect();
            return Ok(Item {
                area_title: self.area_title(&q, p.area_id.as_deref())?,
                tags: tags(Tagged::Project(&p.id))?,
                headings: (!headings.is_empty()).then_some(headings),
                ..items::project(&p)
            });
        }
        if let Some(a) = self.db.get_area(id)? {
            return Ok(Item {
                tags: tags(Tagged::Area(&a.id))?,
                ..items::area(&a)
            });
        }
        Err(not_found(id))
    }

    /// Every open project that is not trashed, in sidebar order. Needs Read.
    fn list_projects(&self, token: &str) -> Result<Vec<Item>> {
        self.authorise(token, Permission::Read)?;
        Ok(self
            .db
            .list_projects()?
            .iter()
            .map(items::project)
            .collect())
    }

    /// Every area that is not trashed, in sidebar order. Needs Read.
    fn list_areas(&self, token: &str) -> Result<Vec<Item>> {
        self.authorise(token, Permission::Read)?;
        Ok(self.db.list_areas()?.iter().map(items::area).collect())
    }

    /// Make `changes` as one batch: all of them, in order, or none.
    /// `options` may name a `view` and the `revision` the changes were
    /// built from, and a `request` ID that makes a retry safe. Returns one
    /// dictionary per change, with the `id` of anything it created.
    /// Each change needs its own permission (docs/AUTOMATION.md).
    fn apply(
        &self,
        token: &str,
        changes: Vec<HashMap<String, OwnedVariant>>,
        options: HashMap<String, OwnedVariant>,
    ) -> Result<Vec<HashMap<String, OwnedVariant>>> {
        let client = self.client(token)?;
        let options = Options::parse(options)?;
        if options.preview {
            return Err(Error::InvalidArgument(
                "option \"preview\" is ApplyAndView's: a preview is the view it returns".into(),
            ));
        }
        Ok(results(self.apply_as(&client, changes, options, None)?.ids))
    }

    /// [`Self::apply`], returning view `view` as the batch leaves it, read
    /// in the batch's own transaction (#210). With option `preview`, the
    /// batch is checked and run as `Apply` runs it, and the view it would
    /// give is returned, but nothing is kept: no change, no record, no
    /// reload of the window. Needs Read, and each change's permission.
    fn apply_and_view(
        &self,
        token: &str,
        changes: Vec<HashMap<String, OwnedVariant>>,
        options: HashMap<String, OwnedVariant>,
        view: &str,
    ) -> Result<(Vec<Results>, String, Vec<Item>)> {
        let client = self.authorise(token, Permission::Read)?;
        parse_view(view)?;
        let options = Options::parse(options)?;
        let ran = self.apply_as(&client, changes, options, Some(view))?;
        let (revision, items) = ran.view.ok_or_else(|| {
            Error::Failed("the batch ran without reading the view it was asked for".into())
        })?;
        Ok((results(ran.ids), revision, items))
    }
}

/// One change's answer: the `id` of anything it created.
type Results = HashMap<String, OwnedVariant>;

/// `Apply`'s answer: one dictionary per change, with the `id` of anything
/// it created.
fn results(ids: Vec<Option<String>>) -> Vec<Results> {
    ids.into_iter()
        .map(|id| {
            id.map(|id| HashMap::from([("id".to_owned(), OwnedVariant::from(zbus::Str::from(id)))]))
                .unwrap_or_default()
        })
        .collect()
}

/// What a batch gave: the IDs it made, one per change, and the view it was
/// asked to show, with its revision, as the batch left it.
struct Ran {
    ids: Vec<Option<String>>,
    view: Option<(String, Vec<Item>)>,
}

/// `Apply`'s options, checked.
#[derive(Debug)]
struct Options {
    /// The view and the revision it had when the changes were built.
    revision: Option<(String, String)>,
    request: Option<String>,
    /// Run the batch and show its view, then keep nothing (#210).
    preview: bool,
}

impl Options {
    fn parse(mut map: HashMap<String, OwnedVariant>) -> Result<Options> {
        let mut string = |key: &str| -> Result<Option<String>> {
            map.remove(key)
                .map(|v| {
                    String::try_from(v).map_err(|_| {
                        Error::InvalidArgument(format!("option {key:?} must be a string (s)"))
                    })
                })
                .transpose()
        };
        let view = string("view")?;
        let revision = string("revision")?;
        let request = string("request")?;
        let preview = match map.remove("preview") {
            None => false,
            Some(v) => bool::try_from(v).map_err(|_| {
                Error::InvalidArgument("option \"preview\" must be a boolean (b)".into())
            })?,
        };
        if let Some(key) = map.keys().min() {
            return Err(Error::InvalidArgument(format!("unknown option {key:?}")));
        }
        let revision = match (view, revision) {
            (Some(view), Some(revision)) => Some((view, revision)),
            (None, None) => None,
            _ => {
                return Err(Error::InvalidArgument(
                    "options \"view\" and \"revision\" go together".into(),
                ))
            }
        };
        if let Some(request) = &request {
            if request.is_empty() || request.len() > MAX_REQUEST_ID {
                return Err(Error::InvalidArgument(format!(
                    "a request ID is 1 to {MAX_REQUEST_ID} bytes"
                )));
            }
            if preview {
                return Err(Error::InvalidArgument(
                    "a preview changes nothing, so it takes no \"request\"".into(),
                ));
            }
        }
        Ok(Options {
            revision,
            request,
            preview,
        })
    }
}

impl Automation {
    /// [`Automation::apply`] for `client`, already known, showing view
    /// `show` as the batch leaves it.
    fn apply_as(
        &self,
        client: &Client,
        changes: Vec<HashMap<String, OwnedVariant>>,
        options: Options,
        show: Option<&str>,
    ) -> Result<Ran> {
        if options.revision.is_some() {
            // Checking a revision reads the view.
            self.allows(client, Permission::Read)?;
        }
        if changes.is_empty() || changes.len() > MAX_CHANGES {
            return Err(Error::InvalidArgument(format!(
                "a batch has 1 to {MAX_CHANGES} changes; send more as several batches"
            )));
        }
        // Everything is parsed and allowed before anything changes.
        let numbered = |i: usize| move |e: Error| e.in_change(i);
        let changes: Vec<Change> = changes
            .into_iter()
            .enumerate()
            .map(|(i, c)| Change::parse(c).map_err(numbered(i)))
            .collect::<Result<_>>()?;
        for (i, change) in changes.iter().enumerate() {
            let needs = change.needs();
            if !needs.iter().any(|p| self.allows(client, *p).is_ok()) {
                let names: Vec<&str> = needs.iter().map(|p| p.name()).collect();
                return Err(Error::PermissionDenied(format!(
                    "{} does not have the {} permission",
                    client.name,
                    names.join(" or ")
                ))
                .in_change(i));
            }
        }
        let areas = self.allows(client, Permission::Areas).is_ok();
        let organise = self.allows(client, Permission::Organise).is_ok();
        // `run` holds the database's lock for the batch: everything in it
        // reads through `w`, never `self.db`, which would deadlock (the
        // lock is not re-entrant).
        // The batch's error, kept here: `matters_core` carries only its own.
        let mut refused: Option<Error> = None;
        // The recorded action, when the batch ran (not a retry).
        let mut recorded: Option<i64> = None;
        let action = &mut recorded;
        // The view asked for, as the batch left it.
        let mut shown: Option<(String, Vec<Item>)> = None;
        let seen = &mut shown;
        // A preview's IDs, once it has run all its changes.
        let mut previewed: Option<Vec<Option<String>>> = None;
        let rehearsed = &mut previewed;
        let mut run =
            |w: &mut matters_core::Writer<'_>| -> matters_core::Result<Vec<Option<String>>> {
                let mut keep = |e: Error| {
                    refused = Some(e);
                    MattersError::Validation("refused".into())
                };
                if let Some((view, revision)) = &options.revision {
                    let now = self.view(&w.query(), view).map_err(&mut keep)?;
                    if &crate::service::revision(&now) != revision {
                        return Err(keep(Error::StaleRevision(format!(
                            "{view} has changed since revision {revision}; read it again"
                        ))));
                    }
                }
                let mut state = Run {
                    today: (self.today)(),
                    refs: BTreeMap::new(),
                    areas,
                    organise,
                    client: client.name.clone(),
                };
                // What the batch changes, for the record (#204).
                let mut record = Recorder::new();
                let mut created = Vec::with_capacity(changes.len());
                for (i, change) in changes.iter().enumerate() {
                    state
                        .touch(w, &mut record, change)
                        .map_err(|e| keep(e.in_change(i)))?;
                    let made = state.apply(w, change).map_err(|e| keep(e.in_change(i)))?;
                    for id in made.id.iter().chain(&made.inside) {
                        record.created(id);
                    }
                    created.push(made.id);
                }
                if let Some(view) = show {
                    let items = self.view(&w.query(), view).map_err(&mut keep)?;
                    *seen = Some((crate::service::revision(&items), items));
                }
                if options.preview {
                    // Refusing the batch rolls it back, the sync engine
                    // too (`Database::batch`): nothing of it is kept.
                    *rehearsed = Some(created);
                    return Err(MattersError::Validation("a preview keeps nothing".into()));
                }
                *action = record.store(w, &client.id, &client.name)?;
                Ok(created)
            };
        let done = match &options.request {
            None => self.db.batch(&mut run),
            Some(request) => {
                // Scoped by client, so two clients never share an ID.
                let key = format!("{}/{request}", client.id);
                let digest =
                    libcrux_sha2::sha256(format!("{changes:?}{:?}", options.revision).as_bytes());
                self.db
                    .batch_once(&key, &digest, |w| run(w).map(|ids| encode(&ids)))
                    .map(|bytes| decode(&bytes))
            }
        };
        if let Some(ids) = previewed {
            // Every change ran: the batch's refusal is the preview's own.
            return Ok(Ran { ids, view: shown });
        }
        match done {
            Ok(ids) => {
                if let Some(changed) = &self.changed {
                    changed(recorded);
                }
                let view = match (show, shown) {
                    // A retried request: the batch did not run again, so
                    // the view is read as it is now.
                    (Some(view), None) => {
                        let items = self.view(&QueryEngine::new(&self.db), view)?;
                        Some((revision(&items), items))
                    }
                    (_, shown) => shown,
                };
                Ok(Ran { ids, view })
            }
            Err(e) => Err(refused.take().unwrap_or_else(|| e.into())),
        }
    }

    /// [`Self::authorise`]'s permission check, for a client already known,
    /// with the fixed limits: the Links client never trashes or changes
    /// areas, whatever it was allowed.
    fn allows(&self, client: &Client, needs: Permission) -> Result<()> {
        let fixed = client.id == crate::clients::LINKS_CLIENT
            && matches!(needs, Permission::Trash | Permission::Areas);
        if fixed || !client.permissions.allows(needs) {
            return Err(Error::PermissionDenied(format!(
                "{} does not have the {} permission",
                client.name,
                needs.name()
            )));
        }
        Ok(())
    }
}

/// The created IDs, one line each (empty for none), as a request keeps
/// them for a retry.
fn encode(ids: &[Option<String>]) -> Vec<u8> {
    ids.iter()
        .map(|id| id.as_deref().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes()
}

fn decode(bytes: &[u8]) -> Vec<Option<String>> {
    String::from_utf8_lossy(bytes)
        .split('\n')
        .map(|id| (!id.is_empty()).then(|| id.to_owned()))
        .collect()
}
