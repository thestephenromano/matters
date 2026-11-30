//! `QueryEngine::views_listing`: the sidebar views a task is in. Its
//! oracle is the views themselves: a task is in a view exactly when that
//! view's own listing holds it.

use jiff::civil::{date, Date};
use matters_core::{Area, Database, Outcome, Project, QueryEngine, Schedule, Task, View};

const TODAY: Date = date(2026, 11, 30);

fn task(db: &Database, id: &str, order: f64) {
    db.create_task(&Task::new(id, id, order)).unwrap();
}

fn in_project(db: &Database, id: &str, project: &str, order: f64) {
    let mut t = Task::new(id, id, order);
    t.project_id = Some(project.into());
    db.create_task(&t).unwrap();
}

fn project(db: &Database, id: &str, order: f64) {
    db.create_project(&Project::new(id, id, order)).unwrap();
}

/// Tasks in every place a view's rule tells apart.
fn world() -> Database {
    let db = Database::open_in_memory().unwrap();
    let mut n = 0.0;
    let mut next = || {
        n += 1.0;
        n
    };
    task(&db, "inbox", next());
    task(&db, "today", next());
    db.set_task_schedule("today", &Schedule::Today { evening: false }, TODAY)
        .unwrap();
    task(&db, "evening", next());
    db.set_task_schedule("evening", &Schedule::Today { evening: true }, TODAY)
        .unwrap();
    task(&db, "overdue", next());
    db.set_task_schedule(
        "overdue",
        &Schedule::Date(date(2026, 11, 2)),
        date(2026, 11, 1),
    )
    .unwrap();
    task(&db, "due today", next());
    db.set_task_deadline("due today", Some(TODAY)).unwrap();
    task(&db, "later", next());
    db.set_task_schedule("later", &Schedule::Date(date(2026, 12, 3)), TODAY)
        .unwrap();
    task(&db, "someday", next());
    db.set_task_schedule("someday", &Schedule::Someday, TODAY)
        .unwrap();
    task(&db, "done", next());
    db.complete_task("done").unwrap();
    task(&db, "canceled", next());
    db.cancel_task("canceled").unwrap();
    task(&db, "trashed", next());
    db.trash_task("trashed").unwrap();

    db.create_area(&Area::new("area", "area", next())).unwrap();
    let mut filed = Task::new("in area", "in area", next());
    filed.area_id = Some("area".into());
    db.create_task(&filed).unwrap();

    project(&db, "open project", next());
    in_project(&db, "in project", "open project", next());
    in_project(&db, "in project today", "open project", next());
    db.set_task_schedule(
        "in project today",
        &Schedule::Today { evening: false },
        TODAY,
    )
    .unwrap();
    in_project(&db, "done in project", "open project", next());
    db.complete_task("done in project").unwrap();

    project(&db, "someday project", next());
    db.set_project_schedule("someday project", &Schedule::Someday, TODAY)
        .unwrap();
    in_project(&db, "in someday project", "someday project", next());

    project(&db, "later project", next());
    db.set_project_schedule("later project", &Schedule::Date(date(2026, 12, 9)), TODAY)
        .unwrap();
    in_project(&db, "in later project", "later project", next());

    project(&db, "finished project", next());
    in_project(&db, "in finished project", "finished project", next());
    db.finish_project("finished project", Outcome::Completed, Outcome::Completed)
        .unwrap();

    project(&db, "trashed project", next());
    in_project(&db, "in trashed project", "trashed project", next());
    db.trash_project("trashed project").unwrap();
    db
}

const TASKS: &[&str] = &[
    "inbox",
    "today",
    "evening",
    "overdue",
    "due today",
    "later",
    "someday",
    "done",
    "canceled",
    "trashed",
    "in area",
    "in project",
    "in project today",
    "done in project",
    "in someday project",
    "in later project",
    "in finished project",
    "in trashed project",
];

#[test]
fn a_task_is_in_exactly_the_views_that_list_it() {
    let db = world();
    let q = QueryEngine::new(&db);
    let lists: Vec<(View, Vec<String>)> = View::sidebar()
        .into_iter()
        .map(|view| {
            let ids = q
                .tasks_in(&view, TODAY)
                .unwrap()
                .into_iter()
                .map(|t| t.id)
                .collect();
            (view, ids)
        })
        .collect();
    for id in TASKS {
        let expected: Vec<View> = lists
            .iter()
            .filter(|(_, ids)| ids.iter().any(|i| i == id))
            .map(|(view, _)| view.clone())
            .collect();
        assert_eq!(q.views_listing(id, TODAY).unwrap(), expected, "{id}");
    }
    // The world covers every view, and a task in two of them.
    for (view, ids) in &lists {
        assert!(!ids.is_empty(), "{view:?} lists something");
    }
    assert_eq!(
        q.views_listing("in project today", TODAY).unwrap(),
        [View::Today, View::Anytime]
    );
    // In the Trash only through its project: the Trash lists the project.
    assert!(q
        .views_listing("in trashed project", TODAY)
        .unwrap()
        .is_empty());
}

#[test]
fn the_views_follow_the_reference_date_and_the_logged_cutoff() {
    let db = world();
    let q = QueryEngine::new(&db);
    assert_eq!(q.views_listing("later", TODAY).unwrap(), [View::Upcoming]);
    assert_eq!(
        q.views_listing("later", date(2026, 12, 3)).unwrap(),
        [View::Today]
    );
    // Finished but not yet logged: still in its list, shown done.
    let unlogged = QueryEngine::new(&db).logged_until(Some(0));
    assert_eq!(
        unlogged.views_listing("done", TODAY).unwrap(),
        [View::Inbox]
    );
    assert_eq!(q.views_listing("done", TODAY).unwrap(), [View::Logbook]);
}

#[test]
fn an_unknown_task_is_in_no_view() {
    let db = world();
    let q = QueryEngine::new(&db);
    assert!(q.views_listing("nothing", TODAY).unwrap().is_empty());
}
