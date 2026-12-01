//! The record of outside actions (#204, `matters_core::history`): what a
//! batch changed is recorded with its client, and undoing it puts every
//! item back as it was, or leaves it and says why.

use jiff::civil::{date, time, Date};
use matters_core::history::{ItemKind, Recorder, Undone, Why};
use matters_core::{
    Area, ChecklistItem, Database, Heading, Home, MattersError, Outcome, Project, Result, Schedule,
    Status, Tag, Tagged, Task, Writer,
};

const TODAY: Date = date(2026, 11, 22);

/// Run `body` as one outside action by "agent", recording what it touches;
/// returns the action's number.
fn act(db: &Database, body: impl FnOnce(&mut Writer<'_>, &mut Recorder) -> Result<()>) -> i64 {
    db.batch(|w| {
        let mut rec = Recorder::new();
        body(w, &mut rec)?;
        rec.store(w, "agent", "Agent")
    })
    .unwrap()
    .expect("the action changed something")
}

fn undo(db: &Database, action: i64) -> Undone {
    db.undo_outside_action(action, TODAY).unwrap()
}

fn task(db: &Database, id: &str) -> Task {
    db.get_task(id).unwrap().unwrap()
}

fn project(db: &Database, id: &str) -> Project {
    db.get_project(id).unwrap().unwrap()
}

fn area(db: &Database, id: &str) -> Area {
    db.get_area(id).unwrap().unwrap()
}

fn tags(db: &Database, item: Tagged<'_>) -> Vec<String> {
    db.tags_of(item)
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect()
}

/// An area "a" holding project "p" (with heading "h" and tasks "p1",
/// "p2"), Inbox task "t" with checklist item "c", and tags "x" and "y".
fn setting() -> Database {
    let db = Database::open_in_memory().unwrap();
    db.add_tag(&mut Tag::new("x", "Errand", None)).unwrap();
    db.add_tag(&mut Tag::new("y", "Home", None)).unwrap();
    db.create_area(&Area::new("a", "Home", 0.0)).unwrap();
    let mut p = Project::new("p", "Garden", 0.0);
    p.area_id = Some("a".into());
    db.create_project(&p).unwrap();
    db.create_heading(&Heading::new("h", "p", "Spring", 0.0))
        .unwrap();
    for (id, order) in [("p1", 1.0), ("p2", 2.0)] {
        let mut t = Task::new(id, id, order);
        t.project_id = Some("p".into());
        db.create_task(&t).unwrap();
    }
    db.create_task(&Task::new("t", "Call", 3.0)).unwrap();
    db.add_tag_to(Tagged::Task("t"), "x").unwrap();
    db.create_checklist_item(&ChecklistItem::new("c", "t", "Number", 0.0))
        .unwrap();
    db
}

#[test]
fn every_part_of_a_task_goes_back() {
    let db = setting();
    let before = task(&db, "t");
    let action = act(&db, |w, rec| {
        rec.touch(w, "t")?;
        w.rename_task("t", "Call back")?;
        w.set_task_notes("t", "After lunch")?;
        w.set_task_schedule("t", &Schedule::Today { evening: true }, TODAY)?;
        w.set_task_deadline("t", Some(date(2026, 12, 24)))?;
        w.set_task_reminder("t", Some(time(9, 30, 0, 0)))?;
        w.set_task_home(
            "t",
            &Home::Project {
                project: "p".into(),
                heading: Some("h".into()),
            },
        )?;
        w.remove_tag_from(Tagged::Task("t"), "x")?;
        w.add_tag_to(Tagged::Task("t"), "y")?;
        w.cancel_task("t")
    });
    let recorded = db.outside_action(action).unwrap().unwrap();
    assert_eq!(recorded.client_id, "agent");
    assert_eq!(recorded.client_name, "Agent");
    assert_eq!(recorded.items.len(), 1);
    assert_eq!(recorded.items[0].kind, ItemKind::Task);
    assert_eq!(
        recorded.items[0].title, "Call back",
        "titled as it was left"
    );
    assert!(!recorded.items[0].created);
    assert_eq!(recorded.undone_at, None);

    assert_eq!(
        undo(&db, action),
        Undone {
            restored: 1,
            left: vec![]
        }
    );
    let now = task(&db, "t");
    assert_eq!(
        (
            now.title,
            now.notes,
            now.start_date,
            now.time_of_day,
            now.deadline,
            now.reminder
        ),
        (
            before.title,
            before.notes,
            before.start_date,
            before.time_of_day,
            before.deadline,
            before.reminder
        )
    );
    assert_eq!((now.project_id, now.heading_id), (None, None));
    assert_eq!(now.status, Status::Open);
    assert_eq!(tags(&db, Tagged::Task("t")), ["x"]);
    assert!(db
        .outside_action(action)
        .unwrap()
        .unwrap()
        .undone_at
        .is_some());
}

#[test]
fn a_task_goes_back_to_its_status_its_order_and_the_trash() {
    let db = setting();
    db.complete_task("p1").unwrap();
    db.trash_task("p2").unwrap();
    let order = task(&db, "t").sort_order;
    let action = act(&db, |w, rec| {
        for id in ["p1", "p2", "t"] {
            rec.touch(w, id)?;
        }
        w.uncomplete_task("p1")?;
        w.restore_task("p2")?;
        w.complete_task("p2")?;
        w.restore_task_order("t", 99.0, 99.0)?;
        w.set_task_schedule("t", &Schedule::Someday, TODAY)
    });
    assert_eq!(undo(&db, action).restored, 3);
    assert_eq!(task(&db, "p1").status, Status::Completed);
    let p2 = task(&db, "p2");
    assert!(p2.trashed_at.is_some());
    assert_eq!(p2.status, Status::Open);
    let t = task(&db, "t");
    assert_eq!(t.sort_order, order, "order goes back too");
    assert!(!t.is_someday);
}

#[test]
fn every_part_of_a_project_and_an_area_goes_back() {
    let db = setting();
    db.add_tag_to(Tagged::Project("p"), "x").unwrap();
    db.set_project_schedule("p", &Schedule::Today { evening: true }, TODAY)
        .unwrap();
    db.create_area(&Area::new("b", "Work", 1.0)).unwrap();
    let action = act(&db, |w, rec| {
        rec.touch(w, "p")?;
        rec.touch(w, "a")?;
        w.set_project_area("p", Some("b"))?;
        w.rename_project("p", "Allotment")?;
        w.set_project_notes("p", "Plot 4")?;
        w.set_project_schedule("p", &Schedule::Someday, TODAY)?;
        w.set_project_deadline("p", Some(date(2027, 3, 1)))?;
        w.remove_tag_from(Tagged::Project("p"), "x")?;
        w.rename_area("a", "House")?;
        w.add_tag_to(Tagged::Area("a"), "y")
    });
    assert_eq!(undo(&db, action).restored, 2);
    let p = project(&db, "p");
    assert_eq!(p.area_id.as_deref(), Some("a"));
    assert_eq!((p.title.as_str(), p.notes.as_str()), ("Garden", ""));
    assert_eq!(
        (p.start_date, p.time_of_day.as_deref(), p.is_someday),
        (Some(TODAY), Some("evening"), false)
    );
    assert_eq!(p.deadline, None);
    assert_eq!(tags(&db, Tagged::Project("p")), ["x"]);
    assert_eq!(area(&db, "a").title, "Home");
    assert!(tags(&db, Tagged::Area("a")).is_empty());
}

#[test]
fn a_project_goes_back_to_a_date_or_no_when() {
    let db = setting();
    db.set_project_schedule("p", &Schedule::Date(date(2026, 12, 5)), TODAY)
        .unwrap();
    let dated = act(&db, |w, rec| {
        rec.touch(w, "p")?;
        w.set_project_schedule("p", &Schedule::None, TODAY)
    });
    undo(&db, dated);
    assert_eq!(project(&db, "p").start_date, Some(date(2026, 12, 5)));
    db.set_project_schedule("p", &Schedule::None, TODAY)
        .unwrap();
    let undated = act(&db, |w, rec| {
        rec.touch(w, "p")?;
        w.set_project_schedule("p", &Schedule::Someday, TODAY)
    });
    undo(&db, undated);
    let p = project(&db, "p");
    assert_eq!((p.start_date, p.is_someday), (None, false));
}

#[test]
fn finishing_a_project_and_its_tasks_is_undone_together() {
    let db = setting();
    db.complete_task("p2").unwrap();
    let action = act(&db, |w, rec| {
        rec.touch(w, "p")?;
        rec.touch_project_tasks(w, "p")?;
        w.finish_project("p", Outcome::Canceled, Outcome::Canceled)
    });
    let recorded = db.outside_action(action).unwrap().unwrap();
    let ids: Vec<&str> = recorded.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["p", "p1"], "p2, finished already, is unchanged");
    assert_eq!(undo(&db, action).left, []);
    assert_eq!(project(&db, "p").status, Status::Open);
    assert_eq!(task(&db, "p1").status, Status::Open);
    assert_eq!(task(&db, "p2").status, Status::Completed);
}

#[test]
fn a_project_goes_back_finished_completed_or_canceled() {
    for (outcome, status) in [
        (Outcome::Completed, Status::Completed),
        (Outcome::Canceled, Status::Canceled),
    ] {
        let db = setting();
        db.finish_project("p", outcome, Outcome::Completed).unwrap();
        let action = act(&db, |w, rec| {
            rec.touch(w, "p")?;
            rec.touch_project_tasks(w, "p")?;
            w.reopen_project("p")
        });
        assert_eq!(undo(&db, action).left, []);
        assert_eq!(project(&db, "p").status, status);
        assert_eq!(task(&db, "p1").status, Status::Completed);
    }
    // Completed to canceled: reopened, then finished the other way.
    let db = setting();
    db.finish_project("p", Outcome::Canceled, Outcome::Completed)
        .unwrap();
    let action = act(&db, |w, rec| {
        rec.touch(w, "p")?;
        w.reopen_project("p")?;
        w.finish_project("p", Outcome::Completed, Outcome::Completed)
    });
    assert_eq!(undo(&db, action).left, []);
    assert_eq!(project(&db, "p").status, Status::Canceled);
}

#[test]
fn trashed_containers_go_back_to_the_trash_last() {
    let db = setting();
    db.finish_project("p", Outcome::Completed, Outcome::Completed)
        .unwrap();
    db.trash_area("a").unwrap();
    db.trash_project("p").unwrap();
    let action = act(&db, |w, rec| {
        rec.touch(w, "a")?;
        rec.touch(w, "p")?;
        rec.touch_project_tasks(w, "p")?;
        w.restore_area("a")?;
        w.restore_project("p")?;
        w.reopen_project("p")
    });
    // Putting the project back finished needs its area out of the Trash.
    assert_eq!(undo(&db, action).left, []);
    assert!(area(&db, "a").trashed_at.is_some());
    let p = project(&db, "p");
    assert!(p.trashed_at.is_some());
    assert_eq!(p.status, Status::Completed);
    assert_eq!(task(&db, "p1").status, Status::Completed);
}

#[test]
fn checklist_items_and_headings_go_back() {
    let db = setting();
    let action = act(&db, |w, rec| {
        rec.touch(w, "c")?;
        rec.touch(w, "h")?;
        w.rename_checklist_item("c", "Number, mobile")?;
        w.set_checklist_item_done("c", true)?;
        w.rename_heading("h", "Summer")
    });
    let kinds: Vec<ItemKind> = db
        .outside_action(action)
        .unwrap()
        .unwrap()
        .items
        .iter()
        .map(|i| i.kind)
        .collect();
    assert_eq!(kinds, [ItemKind::ChecklistItem, ItemKind::Heading]);
    assert_eq!(undo(&db, action).restored, 2);
    let c = db.get_checklist_item("c").unwrap().unwrap();
    assert_eq!((c.title.as_str(), c.is_completed), ("Number", false));
    assert_eq!(db.get_heading("h").unwrap().unwrap().title, "Spring");
}

#[test]
fn what_an_action_made_goes_to_the_trash_or_is_deleted() {
    let db = setting();
    let action = act(&db, |w, rec| {
        w.add_area(&mut Area::new("na", "Work", 0.0))?;
        rec.created("na");
        let mut p = Project::new("np", "Launch", 0.0);
        p.area_id = Some("na".into());
        w.add_project(&mut p)?;
        rec.created("np");
        w.add_heading(&mut Heading::new("nh", "np", "Week one", 0.0))?;
        rec.created("nh");
        let mut t = Task::new("nt", "Plan", 0.0);
        t.project_id = Some("np".into());
        t.heading_id = Some("nh".into());
        w.add_task(&mut t)?;
        rec.created("nt");
        w.add_checklist_item(&mut ChecklistItem::new("nc", "nt", "Agenda", 0.0))?;
        rec.created("nc");
        w.add_checklist_item(&mut ChecklistItem::new("tc", "t", "Ask", 1.0))?;
        rec.created("tc");
        // Made and trashed in the same action.
        w.add_task(&mut Task::new("gone", "Scratch", 0.0))?;
        rec.created("gone");
        w.trash_task("gone")?;
        // Named twice: recorded once.
        rec.created("nt");
        Ok(())
    });
    let recorded = db.outside_action(action).unwrap().unwrap();
    assert_eq!(recorded.items.len(), 7);
    assert!(recorded.items.iter().all(|i| i.created));
    assert_eq!(
        undo(&db, action),
        Undone {
            restored: 7,
            left: vec![]
        }
    );
    assert!(area(&db, "na").trashed_at.is_some());
    assert!(project(&db, "np").trashed_at.is_some());
    assert!(task(&db, "nt").trashed_at.is_some());
    assert!(task(&db, "gone").trashed_at.is_some());
    assert!(db.get_heading("nh").unwrap().is_none());
    assert!(db.get_checklist_item("nc").unwrap().is_none());
    assert!(db.get_checklist_item("tc").unwrap().is_none());
    assert!(db.get_checklist_item("c").unwrap().is_some());
}

/// Touched contents first, the items still go back containers first: the
/// area comes out of the Trash before the project is filed in it again.
#[test]
fn items_go_back_containers_first_whatever_order_they_were_touched_in() {
    let db = setting();
    let action = act(&db, |w, rec| {
        rec.touch(w, "p")?;
        rec.touch(w, "a")?;
        w.set_project_area("p", None)?;
        w.trash_area("a")
    });
    let ids: Vec<String> = db
        .outside_action(action)
        .unwrap()
        .unwrap()
        .items
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, ["p", "a"]);
    assert_eq!(
        undo(&db, action),
        Undone {
            restored: 2,
            left: vec![]
        }
    );
    assert!(area(&db, "a").trashed_at.is_none());
    assert_eq!(project(&db, "p").area_id.as_deref(), Some("a"));
}

/// An item made and deleted again in the same action is no change, and
/// isn't recorded.
#[test]
fn an_item_made_and_deleted_in_one_action_is_not_recorded() {
    let db = setting();
    let action = act(&db, |w, rec| {
        w.add_checklist_item(&mut ChecklistItem::new("tc", "t", "Ask", 1.0))?;
        rec.created("tc");
        w.delete_checklist_item("tc")?;
        rec.touch(w, "t")?;
        w.rename_task("t", "Call back")
    });
    let items = db.outside_action(action).unwrap().unwrap().items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "t");
}

#[test]
fn an_item_made_and_gone_again_is_nothing_to_undo() {
    let db = setting();
    let action = act(&db, |w, rec| {
        w.add_checklist_item(&mut ChecklistItem::new("tc", "t", "Ask", 1.0))?;
        rec.created("tc");
        rec.touch(w, "t")?;
        w.rename_task("t", "Call back")
    });
    db.delete_checklist_item("tc").unwrap();
    assert_eq!(
        undo(&db, action),
        Undone {
            restored: 1,
            left: vec![]
        }
    );
}

#[test]
fn items_changed_or_gone_since_are_left() {
    let db = setting();
    let action = act(&db, |w, rec| {
        for id in ["t", "p1", "p2", "c"] {
            rec.touch(w, id)?;
        }
        w.rename_task("t", "Call back")?;
        w.rename_task("p1", "Dig deep")?;
        w.rename_task("p2", "Plant out")?;
        w.set_checklist_item_done("c", true)
    });
    db.rename_task("p1", "Dig in March").unwrap();
    db.trash_task("p2").unwrap();
    db.empty_trash().unwrap();
    // Moving it in its list is no change.
    matters_core::ordering::restore_task_order(&db, "t", 50.0, 50.0).unwrap();
    let undone = undo(&db, action);
    assert_eq!(undone.restored, 2);
    let left: Vec<(&str, &str, &Why)> = undone
        .left
        .iter()
        .map(|l| (l.id.as_str(), l.title.as_str(), &l.why))
        .collect();
    assert_eq!(
        left,
        [
            ("p1", "Dig deep", &Why::ChangedSince),
            ("p2", "Plant out", &Why::Gone)
        ]
    );
    assert_eq!(task(&db, "t").title, "Call");
    assert_eq!(task(&db, "p1").title, "Dig in March");
}

#[test]
fn a_made_item_holding_others_is_left() {
    for (container, inside) in [
        ("area", "project"),
        ("area", "task"),
        ("project", "task"),
        ("project", "heading"),
        ("heading", "task"),
        ("task", "checklist item"),
    ] {
        let db = setting();
        let action = act(&db, |w, rec| {
            match container {
                "area" => w.add_area(&mut Area::new("n", "New", 5.0))?,
                "project" => w.add_project(&mut Project::new("n", "New", 5.0))?,
                "heading" => w.add_heading(&mut Heading::new("n", "p", "New", 5.0))?,
                _ => w.add_task(&mut Task::new("n", "New", 5.0))?,
            }
            rec.created("n");
            Ok(())
        });
        // The user's own item inside it, made in the window.
        match (container, inside) {
            ("area", "project") => {
                let mut p = Project::new("mine", "Mine", 6.0);
                p.area_id = Some("n".into());
                db.create_project(&p).unwrap();
            }
            (_, "heading") => db
                .create_heading(&Heading::new("mine", "n", "Mine", 6.0))
                .unwrap(),
            (_, "checklist item") => db
                .create_checklist_item(&ChecklistItem::new("mine", "n", "Mine", 6.0))
                .unwrap(),
            _ => {
                let mut t = Task::new("mine", "Mine", 6.0);
                match container {
                    "area" => t.area_id = Some("n".into()),
                    "project" => t.project_id = Some("n".into()),
                    _ => {
                        t.project_id = Some("p".into());
                        t.heading_id = Some("n".into());
                    }
                }
                db.create_task(&t).unwrap();
            }
        }
        let undone = undo(&db, action);
        assert_eq!(undone.restored, 0, "{container} holding a {inside}");
        assert_eq!(undone.left.len(), 1);
        assert_eq!(undone.left[0].why, Why::Holds);
    }
}

#[test]
fn a_reopened_project_with_new_open_tasks_stays_open() {
    let db = setting();
    db.finish_project("p", Outcome::Completed, Outcome::Completed)
        .unwrap();
    let action = act(&db, |w, rec| {
        rec.touch(w, "p")?;
        rec.touch_project_tasks(w, "p")?;
        w.reopen_project("p")
    });
    let mut later = Task::new("later", "Water", 9.0);
    later.project_id = Some("p".into());
    db.create_task(&later).unwrap();
    let undone = undo(&db, action);
    assert_eq!(undone.left.len(), 1);
    assert_eq!(
        (undone.left[0].id.as_str(), &undone.left[0].why),
        ("p", &Why::Holds)
    );
    assert_eq!(project(&db, "p").status, Status::Open);
    assert_eq!(task(&db, "later").status, Status::Open);
}

#[test]
fn an_item_that_cannot_go_back_is_refused_and_the_rest_still_go() {
    let db = setting();
    let action = act(&db, |w, rec| {
        rec.touch(w, "p1")?;
        rec.touch(w, "t")?;
        rec.touch(w, "c")?;
        w.set_task_home("p1", &Home::Inbox)?;
        w.rename_task("t", "Call back")?;
        w.set_checklist_item_done("c", true)
    });
    // Its project is in the Trash now, so the task can't go back into it.
    db.trash_project("p").unwrap();
    let undone = undo(&db, action);
    assert_eq!(undone.restored, 2, "the other two");
    assert_eq!(undone.left.len(), 1);
    assert_eq!(undone.left[0].id, "p1");
    assert!(matches!(undone.left[0].why, Why::Refused(_)));
    assert_eq!(task(&db, "t").title, "Call");
    assert!(!db.get_checklist_item("c").unwrap().unwrap().is_completed);
    assert_eq!(task(&db, "p1").project_id, None);
    assert!(db
        .outside_action(action)
        .unwrap()
        .unwrap()
        .undone_at
        .is_some());
}

#[test]
fn an_action_is_undone_once_and_only_while_kept() {
    let db = setting();
    let action = act(&db, |w, rec| {
        rec.touch(w, "t")?;
        w.rename_task("t", "Call back")
    });
    undo(&db, action);
    assert!(matches!(
        db.undo_outside_action(action, TODAY),
        Err(MattersError::Validation(_))
    ));
    assert!(matches!(
        db.undo_outside_action(action + 1, TODAY),
        Err(MattersError::NotFound { .. })
    ));
    assert!(db.outside_action(action + 1).unwrap().is_none());
}

#[test]
fn the_record_lists_actions_newest_first() {
    let db = setting();
    let first = act(&db, |w, rec| {
        rec.touch(w, "t")?;
        w.rename_task("t", "Call back")
    });
    let second = act(&db, |w, rec| {
        rec.touch(w, "p1")?;
        w.rename_task("p1", "Dig deep")
    });
    let listed: Vec<(i64, String)> = db
        .outside_actions()
        .unwrap()
        .into_iter()
        .map(|a| (a.id, a.items[0].title.clone()))
        .collect();
    assert_eq!(
        listed,
        [(second, "Dig deep".into()), (first, "Call back".into())]
    );
}

#[test]
fn touching_nothing_records_nothing() {
    let db = setting();
    let stored = db
        .batch(|w| {
            let mut rec = Recorder::new();
            rec.touch(w, "no-such-item")?;
            rec.touch(w, "t")?;
            rec.touch(w, "t")?;
            rec.store(w, "agent", "Agent")
        })
        .unwrap();
    assert_eq!(stored, None);
    assert!(db.outside_actions().unwrap().is_empty());
    assert_eq!(ItemKind::ChecklistItem.name(), "checklist_item");
}

#[test]
fn a_refused_batch_leaves_no_record() {
    let db = setting();
    let refused = db.batch(|w| {
        let mut rec = Recorder::new();
        rec.touch(w, "t")?;
        w.rename_task("t", "Call back")?;
        rec.store(w, "agent", "Agent")?;
        w.set_task_home("t", &Home::Area("no-such-area".into()))
    });
    assert!(refused.is_err());
    assert!(db.outside_actions().unwrap().is_empty());
    assert_eq!(task(&db, "t").title, "Call");
}

#[test]
fn with_sync_on_an_undo_is_one_record_the_engine_agrees_with() {
    let db = Database::open_in_memory().unwrap();
    db.enable_sync().unwrap();
    let id = |n: u128| uuid::Uuid::from_u128(n).to_string();
    let (p, t, n) = (id(1), id(2), id(3));
    db.create_project(&Project::new(&p, "Garden", 0.0)).unwrap();
    let mut task_in = Task::new(&t, "Dig", 1.0);
    task_in.project_id = Some(p.clone());
    db.create_task(&task_in).unwrap();
    let action = act(&db, |w, rec| {
        rec.touch(w, &p)?;
        rec.touch_project_tasks(w, &p)?;
        w.finish_project(&p, Outcome::Completed, Outcome::Completed)?;
        w.add_task(&mut Task::new(&n, "New", 2.0))?;
        rec.created(&n);
        Ok(())
    });
    let journal = || -> i64 {
        db.with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM sync_journal", [], |r| r.get(0))?))
            .unwrap()
    };
    let before = journal();
    assert_eq!(undo(&db, action).left, []);
    assert_eq!(journal(), before + 1);
    db.verify_rows_match_engine().unwrap();
    assert_eq!(project(&db, &p).status, Status::Open);
}

fn daily(every: u16) -> matters_core::repeat::RepeatRule {
    matters_core::repeat::RepeatRule {
        every,
        frequency: matters_core::repeat::Frequency::Daily,
        after_completion: false,
        start: TODAY,
        until: None,
        left: None,
        paused: false,
    }
}

/// A task repeating a day after each completion, with an ID a series can
/// take: completing it makes the next occurrence and hands it the rule.
fn repeating(db: &Database) -> String {
    let id = uuid::Uuid::from_u128(77).to_string();
    db.create_task(&Task::new(&id, "Water", 5.0)).unwrap();
    db.set_task_repeat(&id, Some(after_completion()), TODAY)
        .unwrap();
    id
}

fn after_completion() -> matters_core::repeat::RepeatRule {
    matters_core::repeat::RepeatRule {
        after_completion: true,
        ..daily(1)
    }
}

#[test]
fn a_repeat_rule_goes_back_set_changed_paused_or_ended() {
    let db = setting();
    db.set_task_repeat("p1", Some(daily(1)), TODAY).unwrap();
    db.set_task_repeat("p2", Some(daily(1)), TODAY).unwrap();
    let paused = matters_core::repeat::RepeatRule {
        paused: true,
        ..daily(1)
    };
    let action = act(&db, |w, rec| {
        for id in ["t", "p1", "p2"] {
            rec.touch(w, id)?;
        }
        w.set_task_repeat("t", Some(daily(2)), TODAY)?;
        w.set_task_repeat("p1", Some(paused.clone()), TODAY)?;
        w.set_task_repeat("p2", None, TODAY)
    });
    assert_eq!(undo(&db, action).restored, 3);
    assert_eq!(task(&db, "t").repeat, None);
    assert_eq!(task(&db, "t").start_date, None, "undated again");
    assert_eq!(task(&db, "p1").repeat, Some(daily(1)));
    assert_eq!(task(&db, "p2").repeat, Some(daily(1)));
}

#[test]
fn a_completed_repeating_task_reopens_and_its_next_occurrence_keeps_the_rule() {
    let db = setting();
    let t = repeating(&db);
    let action = act(&db, |w, rec| {
        rec.touch(w, &t)?;
        w.complete_task_on(&t, TODAY)
    });
    let next = |db: &Database| -> Task {
        let id: String = db
            .with_raw_conn(|c| {
                Ok(c.query_row(
                    "SELECT id FROM tasks WHERE repeat_series = ?1 AND id != ?1",
                    [&t],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        task(db, &id)
    };
    assert!(next(&db).repeat.is_some());
    undo(&db, action);
    assert_eq!(task(&db, &t).status, Status::Open);
    assert_eq!(task(&db, &t).repeat, None, "the rule was handed on");
    assert_eq!(
        next(&db).repeat.map(|r| r.after_completion),
        Some(true),
        "and stays handed on"
    );
}

#[test]
fn a_rule_taken_from_the_rest_of_its_series_goes_back_to_it() {
    let db = setting();
    let t = repeating(&db);
    db.complete_task_on(&t, TODAY).unwrap();
    // The task is done; its next occurrence holds the rule. Giving the
    // task a rule again takes it from the occurrence.
    let action = act(&db, |w, rec| {
        rec.touch(w, &t)?;
        rec.touch_series(w, &t)?;
        w.set_task_repeat(&t, Some(daily(3)), TODAY)
    });
    let holders = |db: &Database| -> Vec<(String, u16)> {
        db.with_raw_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM tasks WHERE repeat_rule IS NOT NULL AND repeat_series = ?1",
            )?;
            let rows = stmt.query_map([&t], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap()
        .into_iter()
        .map(|id| {
            let every = task(db, &id).repeat.unwrap().every;
            (id, every)
        })
        .collect()
    };
    assert_eq!(holders(&db), [(t.clone(), 3)]);
    let undone = undo(&db, action);
    assert_eq!(undone.left, []);
    let after = holders(&db);
    assert_eq!(after.len(), 1);
    assert_ne!(after[0].0, t);
    assert_eq!(after[0].1, 1);
}

#[test]
fn a_moved_heading_goes_back_with_its_tasks_unless_it_holds_others() {
    let db = setting();
    db.create_project(&Project::new("q", "House", 1.0)).unwrap();
    db.create_heading(&Heading::new("h2", "p", "Summer", 1.0))
        .unwrap();
    let headings = |db: &Database, project: &str| -> Vec<String> {
        db.list_headings_for_project(project)
            .unwrap()
            .into_iter()
            .map(|h| h.id)
            .collect()
    };
    db.set_task_home(
        "p1",
        &Home::Project {
            project: "p".into(),
            heading: Some("h".into()),
        },
    )
    .unwrap();
    let move_h = |db: &Database| {
        act(db, |w, rec| {
            rec.touch(w, "h")?;
            rec.touch_heading_tasks(w, "h")?;
            w.move_heading_to_project("h", "q")
        })
    };
    // Renamed only, it goes back whatever tasks are under it.
    let action = act(&db, |w, rec| {
        rec.touch(w, "h")?;
        w.rename_heading("h", "Summer")
    });
    assert_eq!(undo(&db, action).left, []);
    assert_eq!(db.get_heading("h").unwrap().unwrap().title, "Spring");

    let action = move_h(&db);
    assert_eq!(
        db.outside_action(action).unwrap().unwrap().items.len(),
        2,
        "the heading and the task under it"
    );
    assert_eq!(task(&db, "p1").project_id.as_deref(), Some("q"));
    assert_eq!(undo(&db, action).left, []);
    assert_eq!(
        headings(&db, "p"),
        ["h", "h2"],
        "back in its place, not last"
    );
    assert_eq!(task(&db, "p1").project_id.as_deref(), Some("p"));
    assert_eq!(task(&db, "p1").heading_id.as_deref(), Some("h"));

    // A task the user filed under it since stays where they put it, and
    // so do the heading and the task that moved with it.
    let action = move_h(&db);
    let mut mine = Task::new("mine", "Mine", 9.0);
    mine.project_id = Some("q".into());
    mine.heading_id = Some("h".into());
    db.create_task(&mine).unwrap();
    let undone = undo(&db, action);
    let left: Vec<(&str, &Why)> = undone
        .left
        .iter()
        .map(|l| (l.id.as_str(), &l.why))
        .collect();
    assert_eq!(left, [("h", &Why::Holds), ("p1", &Why::UnderHeading)]);
    assert_eq!(db.get_heading("h").unwrap().unwrap().project_id, "q");
    assert_eq!(task(&db, "p1").heading_id.as_deref(), Some("h"));
}

#[test]
fn an_item_only_moved_in_its_list_is_recorded_and_goes_back_to_its_place() {
    let db = setting();
    let mut p2 = Project::new("pp", "House", 1.0);
    p2.area_id = Some("a".into());
    db.create_project(&p2).unwrap();
    db.create_area(&Area::new("a2", "Work", 1.0)).unwrap();
    db.create_heading(&Heading::new("h2", "p", "Summer", 1.0))
        .unwrap();
    db.create_checklist_item(&ChecklistItem::new("c2", "t", "Address", 1.0))
        .unwrap();
    let order = |db: &Database| -> Vec<Vec<String>> {
        vec![
            db.list_projects()
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect(),
            db.list_areas().unwrap().into_iter().map(|a| a.id).collect(),
            db.list_headings_for_project("p")
                .unwrap()
                .into_iter()
                .map(|h| h.id)
                .collect(),
            db.list_checklist_items("t")
                .unwrap()
                .into_iter()
                .map(|c| c.id)
                .collect(),
        ]
    };
    let before = order(&db);
    // Each list whole: placing an item can renumber the others instead.
    let action = act(&db, |w, rec| {
        for id in ["p", "pp", "a", "a2", "h", "h2", "c", "c2"] {
            rec.touch(w, id)?;
        }
        w.place_project_in_area("pp", Some("a"), None)?;
        w.place_area("a2", None)?;
        w.place_heading("h2", None)?;
        w.place_checklist_item("c2", None)
    });
    assert_ne!(order(&db), before);
    assert_eq!(
        db.outside_action(action).unwrap().unwrap().items.len(),
        4,
        "a move in its list is a change: one key in each list changed"
    );
    assert_eq!(undo(&db, action).left, []);
    assert_eq!(order(&db), before);
}

#[test]
fn only_the_tasks_of_a_moved_heading_that_stays_are_left_with_it() {
    let db = setting();
    db.create_project(&Project::new("q", "House", 1.0)).unwrap();
    db.create_heading(&Heading::new("h2", "p", "Summer", 1.0))
        .unwrap();
    db.set_task_home(
        "p1",
        &Home::Project {
            project: "p".into(),
            heading: Some("h".into()),
        },
    )
    .unwrap();
    // One action renames heading "h" and the task under it, and moves
    // another heading, "h2".
    let action = act(&db, |w, rec| {
        for id in ["h", "p1", "h2"] {
            rec.touch(w, id)?;
        }
        rec.touch_heading_tasks(w, "h2")?;
        w.rename_heading("h", "Autumn")?;
        w.rename_task("p1", "Dig deep")?;
        w.move_heading_to_project("h2", "q")
    });
    // Since: the user renames "h" again, so it is left; it never moved, so
    // the task under it still goes back.
    db.rename_heading("h", "Winter").unwrap();
    let undone = undo(&db, action);
    let left: Vec<(&str, &Why)> = undone
        .left
        .iter()
        .map(|l| (l.id.as_str(), &l.why))
        .collect();
    assert_eq!(left, [("h", &Why::ChangedSince)]);
    assert_eq!(task(&db, "p1").title, "p1");
    assert_eq!(db.get_heading("h2").unwrap().unwrap().project_id, "p");
}
