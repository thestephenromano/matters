//! The record of outside actions (#204): every batch `Apply` makes is
//! recorded with its client, and undoing it puts each item back, except
//! those changed since, which are left and reported.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use matters_core::history::{ItemKind, Why};
use matters_core::{Area, Database, Heading, Project, Tagged, Task};
use zbus::OwnedVariant;

/// Every item's stored row and own tags, by ID, without what changes when
/// nobody touched it (order positions, last-changed time) or what undo
/// sets afresh (the time an item was finished or trashed: only whether it
/// is): the oracle the record is checked against, read from the tables
/// themselves rather than through the record's own code.
///
/// A task with no repeat rule is compared without its series and
/// occurrence date. A task keeps the series it joined when given a rule
/// after the rule ends, as the window's Never leaves it, and sync has no
/// command to take it away; without a rule they place nothing.
fn world(db: &Database) -> BTreeMap<String, String> {
    db.with_conn(|conn| {
        let mut world = BTreeMap::new();
        for table in ["areas", "projects", "headings", "tasks", "checklist_items"] {
            let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
            let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let mut id = String::new();
                let mut text = format!("{table}:");
                let mut no_rule = false;
                for (i, name) in names.iter().enumerate() {
                    let value: rusqlite::types::Value = row.get(i)?;
                    match name.as_str() {
                        "repeat_rule" => {
                            no_rule = value == rusqlite::types::Value::Null;
                            text.push_str(&format!(" {name}={value:?}"));
                        }
                        "repeat_series" | "repeat_date" if no_rule => {}
                        "id" => {
                            if let rusqlite::types::Value::Text(t) = &value {
                                id = t.clone();
                            }
                        }
                        "sort_order" | "today_order" | "updated_at" => {}
                        "completed_at" | "trashed_at" => text.push_str(&format!(
                            " {name}={}",
                            value != rusqlite::types::Value::Null
                        )),
                        _ => text.push_str(&format!(" {name}={value:?}")),
                    }
                }
                world.insert(id, text);
            }
        }
        for (table, column) in [
            ("task_tags", "task_id"),
            ("project_tags", "project_id"),
            ("area_tags", "area_id"),
        ] {
            let mut stmt = conn.prepare(&format!(
                "SELECT {column}, group_concat(tag_id) FROM
                   (SELECT {column}, tag_id FROM {table} ORDER BY tag_id) GROUP BY {column}"
            ))?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (id, tags) = row?;
                world.insert(format!("tags:{id}"), tags);
            }
        }
        Ok(world)
    })
    .unwrap()
}

/// The IDs whose entries differ between `a` and `b`, tag entries counted
/// as their item.
fn differing(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> BTreeSet<String> {
    a.keys()
        .chain(b.keys())
        .filter(|k| a.get(*k) != b.get(*k))
        .map(|k| k.strip_prefix("tags:").unwrap_or(k).to_owned())
        .collect()
}

/// Apply `changes`, check the record names at least every item they
/// changed, undo them, and check everything is as it was: items that
/// existed went back, and items the batch made are in the Trash or, for
/// headings and checklist items, deleted.
fn undoes(f: &Fixture, changes: Vec<Dict>) {
    let before = world(&f.db);
    let calls = f.changes();
    f.apply(changes).unwrap();
    assert_eq!(f.changes(), calls + 1);
    let after = world(&f.db);
    let action = f.db.outside_action(f.last_action()).unwrap().unwrap();
    assert_eq!(action.client_name, "agent");
    let recorded: BTreeSet<String> = action.items.iter().map(|i| i.id.clone()).collect();
    let changed = differing(&before, &after);
    assert!(
        changed.is_subset(&recorded),
        "changed but not recorded: {:?}",
        changed.difference(&recorded).collect::<Vec<_>>()
    );
    let created: BTreeSet<&str> = action
        .items
        .iter()
        .filter(|i| i.created)
        .map(|i| i.id.as_str())
        .collect();

    let undone = f.db.undo_outside_action(action.id, TODAY).unwrap();
    assert_eq!(undone.left, [], "nothing changed since, so nothing is left");
    assert_eq!(undone.restored, action.items.len());
    let mut now = world(&f.db);
    for id in &created {
        now.remove(&format!("tags:{id}"));
        if let Some(row) = now.remove(*id) {
            assert!(row.contains("trashed_at=true"), "made, so trashed: {row}");
        }
    }
    let mut was = before.clone();
    was.retain(|k, _| !created.contains(k.strip_prefix("tags:").unwrap_or(k)));
    assert_eq!(now, was);
    assert!(f
        .db
        .outside_action(action.id)
        .unwrap()
        .unwrap()
        .undone_at
        .is_some());
}

/// An area with a project, a heading and two tasks in it, a third task in
/// the Inbox with a checklist, made in the window.
fn setting(f: &Fixture) -> [String; 7] {
    let [area, project, heading, one, two, three, item] = [20, 21, 22, 23, 24, 25, 26].map(uuid);
    f.db.create_area(&Area::new(&area, "Home", 0.0)).unwrap();
    let mut p = Project::new(&project, "Garden", 0.0);
    p.area_id = Some(area.clone());
    f.db.create_project(&p).unwrap();
    f.db.create_heading(&Heading::new(&heading, &project, "Spring", 0.0))
        .unwrap();
    for (id, title, order) in [(&one, "Dig", 1.0), (&two, "Plant", 2.0)] {
        let mut t = Task::new(id, title, order);
        t.project_id = Some(project.clone());
        f.db.create_task(&t).unwrap();
    }
    f.db.create_task(&Task::new(&three, "Call", 3.0)).unwrap();
    f.db.create_checklist_item(&matters_core::ChecklistItem::new(
        &item, &three, "Number", 0.0,
    ))
    .unwrap();
    [area, project, heading, one, two, three, item]
}

fn done(value: bool) -> OwnedVariant {
    OwnedVariant::from(value)
}

#[test]
fn undoing_each_kind_of_change_puts_everything_back() {
    let f = fixture();
    let [area, project, heading, one, two, three, item] = setting(&f);
    undoes(
        &f,
        vec![
            dict(&[("op", "create_area"), ("title", "Work"), ("ref", "a")]),
            dict(&[
                ("op", "create_project"),
                ("title", "Launch"),
                ("area_id", "ref:a"),
                ("ref", "p"),
            ]),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:p"),
                ("title", "Week one"),
                ("ref", "h"),
            ]),
            with(
                dict(&[
                    ("op", "create_task"),
                    ("title", "Plan"),
                    ("project_id", "ref:p"),
                    ("heading_id", "ref:h"),
                    ("ref", "t"),
                ]),
                "tags",
                strings(&["errand"]),
            ),
            dict(&[
                ("op", "add_checklist_item"),
                ("task_id", "ref:t"),
                ("title", "Agenda"),
            ]),
            dict(&[
                ("op", "add_checklist_item"),
                ("task_id", &three),
                ("title", "Ask"),
            ]),
        ],
    );
    undoes(
        &f,
        vec![
            dict(&[
                ("op", "update"),
                ("id", &three),
                ("title", "Call back"),
                ("notes", "After lunch"),
                ("when", "2026-12-01"),
                ("deadline", "2026-12-24"),
            ]),
            dict(&[("op", "tag"), ("id", &three), ("tag", "errand")]),
            dict(&[("op", "tag"), ("id", &project), ("tag", "errand")]),
            dict(&[("op", "tag"), ("id", &area), ("tag", "errand")]),
            with(dict(&[("op", "check"), ("id", &item)]), "done", done(true)),
            dict(&[
                ("op", "move"),
                ("id", &three),
                ("to", &format!("project:{project}")),
                ("heading_id", &heading),
            ]),
            dict(&[("op", "rename_area"), ("id", &area), ("title", "House")]),
            dict(&[
                ("op", "update"),
                ("id", &project),
                ("title", "Allotment"),
                ("notes", "Plot 4"),
                ("when", "someday"),
                ("deadline", "2027-03-01"),
            ]),
        ],
    );
    undoes(
        &f,
        vec![
            dict(&[("op", "update"), ("id", &three), ("when", "today")]),
            dict(&[("op", "place"), ("id", &three), ("view", "today")]),
            dict(&[("op", "update"), ("id", &one), ("when", "evening")]),
            dict(&[("op", "complete"), ("id", &one)]),
            dict(&[("op", "cancel"), ("id", &three)]),
            dict(&[("op", "move"), ("id", &project), ("to", "none")]),
        ],
    );
    undoes(
        &f,
        vec![
            dict(&[
                ("op", "complete"),
                ("id", &project),
                ("open_tasks", "cancel"),
            ]),
            dict(&[("op", "trash"), ("id", &three)]),
            dict(&[("op", "trash"), ("id", &area)]),
        ],
    );
    // From a finished project, a trashed task and area, back.
    f.db.finish_project(
        &project,
        matters_core::Outcome::Completed,
        matters_core::Outcome::Completed,
    )
    .unwrap();
    f.db.trash_task(&three).unwrap();
    f.db.trash_area(&area).unwrap();
    undoes(
        &f,
        vec![
            dict(&[("op", "restore"), ("id", &area)]),
            dict(&[("op", "reopen"), ("id", &project)]),
            dict(&[("op", "restore"), ("id", &three)]),
            dict(&[("op", "reopen"), ("id", &three)]),
        ],
    );
    let _ = two;
}

#[test]
fn an_item_changed_since_is_left_and_reported() {
    let f = fixture();
    let [_, _, _, one, two, three, item] = setting(&f);
    f.apply(vec![
        dict(&[("op", "update"), ("id", &one), ("title", "Dig deep")]),
        dict(&[("op", "update"), ("id", &two), ("title", "Plant out")]),
        with(dict(&[("op", "check"), ("id", &item)]), "done", done(true)),
        dict(&[("op", "complete"), ("id", &three)]),
    ])
    .unwrap();
    let action = f.last_action();
    // In the window, afterwards: Two renamed again, the checklist item
    // unticked; Three is only moved in its list, which is no change.
    f.db.rename_task(&two, "Plant in March").unwrap();
    f.db.set_checklist_item_done(&item, false).unwrap();
    matters_core::ordering::restore_task_order(&f.db, &three, 99.0, 99.0).unwrap();

    let undone = f.db.undo_outside_action(action, TODAY).unwrap();
    assert_eq!(undone.restored, 2);
    let left: Vec<(&str, ItemKind, &str, &Why)> = undone
        .left
        .iter()
        .map(|l| (l.id.as_str(), l.kind, l.title.as_str(), &l.why))
        .collect();
    assert_eq!(
        left,
        [
            (
                two.as_str(),
                ItemKind::Task,
                "Plant out",
                &Why::ChangedSince
            ),
            (
                item.as_str(),
                ItemKind::ChecklistItem,
                "Number",
                &Why::ChangedSince
            ),
        ]
    );
    assert_eq!(f.db.get_task(&one).unwrap().unwrap().title, "Dig");
    assert_eq!(
        f.db.get_task(&two).unwrap().unwrap().title,
        "Plant in March"
    );
    assert_eq!(
        f.db.get_task(&three).unwrap().unwrap().status,
        matters_core::Status::Open
    );
    // Once only.
    assert!(f.db.undo_outside_action(action, TODAY).is_err());
}

#[test]
fn an_item_gone_since_is_left_and_reported() {
    let f = fixture();
    let [_, _, _, _, _, three, _] = setting(&f);
    f.apply(vec![dict(&[("op", "trash"), ("id", &three)])])
        .unwrap();
    f.db.empty_trash().unwrap();
    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.restored, 0);
    assert_eq!(undone.left.len(), 1);
    assert_eq!(undone.left[0].why, Why::Gone);
}

#[test]
fn a_made_item_that_now_holds_others_is_left() {
    let f = fixture();
    let made = f
        .apply(vec![
            dict(&[("op", "create_project"), ("title", "Launch"), ("ref", "p")]),
            dict(&[("op", "create_task"), ("title", "Plan"), ("ref", "t")]),
            dict(&[("op", "create_task"), ("title", "Brief")]),
        ])
        .unwrap();
    let [project, plan, brief] = [0, 1, 2].map(|i| id_of(&made, i));
    // In the window: a task of the user's own in the project, and a
    // checklist item in Plan.
    let mut mine = Task::new(uuid(40), "Mine", 0.0);
    mine.project_id = Some(project.clone());
    f.db.create_task(&mine).unwrap();
    f.db.create_checklist_item(&matters_core::ChecklistItem::new(
        uuid(41),
        &plan,
        "Step",
        0.0,
    ))
    .unwrap();

    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.restored, 1);
    let mut left: Vec<(String, Why)> = undone.left.into_iter().map(|l| (l.id, l.why)).collect();
    left.sort_by(|a, b| a.0.cmp(&b.0));
    let mut expected = vec![(project.clone(), Why::Holds), (plan.clone(), Why::Holds)];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(left, expected);
    assert!(f.db.get_task(&brief).unwrap().unwrap().trashed_at.is_some());
    assert!(f
        .db
        .get_project(&project)
        .unwrap()
        .unwrap()
        .trashed_at
        .is_none());
}

#[test]
fn a_reopened_project_with_new_open_tasks_is_left_open() {
    let f = fixture();
    let [_, project, _, one, _, _, _] = setting(&f);
    f.db.finish_project(
        &project,
        matters_core::Outcome::Completed,
        matters_core::Outcome::Completed,
    )
    .unwrap();
    f.apply(vec![dict(&[("op", "reopen"), ("id", &project)])])
        .unwrap();
    let mut later = Task::new(uuid(42), "Water", 0.0);
    later.project_id = Some(project.clone());
    f.db.create_task(&later).unwrap();

    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(
        undone
            .left
            .iter()
            .map(|l| (&l.id, &l.why))
            .collect::<Vec<_>>(),
        [(&project, &Why::Holds)]
    );
    assert_eq!(
        f.db.get_project(&project).unwrap().unwrap().status,
        matters_core::Status::Open
    );
    assert_eq!(
        f.db.get_task(&uuid(42)).unwrap().unwrap().status,
        matters_core::Status::Open,
        "the user's new task is never closed"
    );
    let _ = one;
}

#[test]
fn refused_and_retried_batches_record_nothing_more() {
    let f = fixture();
    let refused = f.apply(vec![
        dict(&[("op", "create_task"), ("title", "Fine")]),
        dict(&[("op", "trash"), ("id", "no-such-item")]),
    ]);
    assert!(refused.is_err());
    assert!(f.db.outside_actions().unwrap().is_empty());

    let request = || dict(&[("request", "plan-1")]);
    let changes = || vec![dict(&[("op", "create_task"), ("title", "Once")])];
    f.apply_as(&f.all, changes(), request()).unwrap();
    f.apply_as(&f.all, changes(), request()).unwrap();
    assert_eq!(f.db.outside_actions().unwrap().len(), 1);
    let calls = f.changed.lock().unwrap().clone();
    assert!(calls[calls.len() - 2].is_some());
    assert_eq!(calls[calls.len() - 1], None, "the retry made no new action");

    // Tagging with a tag the task has already changes nothing.
    let t = id_of(
        &f.apply(vec![with(
            dict(&[("op", "create_task"), ("title", "Tagged")]),
            "tags",
            strings(&["errand"]),
        )])
        .unwrap(),
        0,
    );
    let kept = f.db.outside_actions().unwrap().len();
    f.apply(vec![dict(&[("op", "tag"), ("id", &t), ("tag", "errand")])])
        .unwrap();
    assert_eq!(f.db.outside_actions().unwrap().len(), kept);
    assert_eq!(f.changed.lock().unwrap().last(), Some(&None));
}

#[test]
fn the_record_names_its_client_and_lists_newest_first() {
    let f = fixture();
    let other = f
        .clients
        .add(
            "planner",
            matters_automation::Permissions::of(&[matters_automation::Permission::Create]),
        )
        .unwrap()
        .as_str()
        .to_owned();
    f.apply(vec![dict(&[("op", "create_task"), ("title", "First")])])
        .unwrap();
    f.apply_as(
        &other,
        vec![dict(&[("op", "create_task"), ("title", "Second")])],
        Dict::new(),
    )
    .unwrap();
    let actions = f.db.outside_actions().unwrap();
    let names: Vec<(&str, &str)> = actions
        .iter()
        .map(|a| (a.client_name.as_str(), a.items[0].title.as_str()))
        .collect();
    assert_eq!(names, [("planner", "Second"), ("agent", "First")]);
    assert_ne!(actions[0].client_id, actions[1].client_id);
}

#[test]
fn with_sync_on_undo_is_one_record_the_engine_agrees_with() {
    let db = Database::open_in_memory().unwrap();
    db.enable_sync().unwrap();
    let f = fixture_on(db);
    let [_, project, _, _, _, three, _] = setting(&f);
    f.apply(vec![
        dict(&[("op", "update"), ("id", &three), ("title", "Call back")]),
        dict(&[("op", "tag"), ("id", &three), ("tag", "errand")]),
        dict(&[
            ("op", "complete"),
            ("id", &project),
            ("open_tasks", "complete"),
        ]),
        dict(&[("op", "create_task"), ("title", "New")]),
    ])
    .unwrap();
    let rows = || -> i64 {
        f.db.with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM sync_journal", [], |r| r.get(0))?))
            .unwrap()
    };
    let journal = rows();
    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.left, []);
    assert_eq!(rows(), journal + 1, "one undo, one record");
    f.db.verify_rows_match_engine().unwrap();
    assert!(f.db.get_task(&three).unwrap().unwrap().title == "Call");
    let _ = Tagged::Task("");
}

#[test]
fn everything_one_batch_made_is_undone_in_one_step() {
    let f = fixture();
    undoes(
        &f,
        vec![
            with(
                dict(&[("op", "create_project"), ("title", "Garden"), ("ref", "p")]),
                "tags",
                strings(&["Outdoors"]),
            ),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:p"),
                ("title", "Spring"),
                ("ref", "h"),
            ]),
            with(
                with(
                    dict(&[
                        ("op", "create_task"),
                        ("title", "Water"),
                        ("project_id", "ref:p"),
                        ("heading_id", "ref:h"),
                        ("reminder", "9am"),
                        ("repeat", r#"{"frequency": {"kind": "daily"}}"#),
                    ]),
                    "checklist",
                    strings(&["Ferns", "Cactus"]),
                ),
                "tags",
                strings(&["errand", "Weekly"]),
            ),
            dict(&[
                ("op", "create_task"),
                ("title", "Seeds"),
                ("when", "tomorrow"),
            ]),
        ],
    );
    let action = f.db.outside_action(f.last_action()).unwrap().unwrap();
    assert_eq!(
        action.items.len(),
        6,
        "project, heading, two tasks, two checklist items"
    );
}

#[test]
fn undoing_reminders_repeats_headings_and_checklists_puts_them_back() {
    let f = fixture();
    let [_, project, heading, one, two, three, item] = setting(&f);
    let other = uuid(30);
    f.db.create_project(&Project::new(&other, "Allotment", 1.0))
        .unwrap();
    let mut under = Task::new(uuid(31), "Sow", 4.0);
    under.project_id = Some(project.clone());
    under.heading_id = Some(heading.clone());
    f.db.create_task(&under).unwrap();
    f.db.create_checklist_item(&matters_core::ChecklistItem::new(
        uuid(32),
        &three,
        "Extension",
        1.0,
    ))
    .unwrap();
    let daily = matters_core::repeat::RepeatRule {
        every: 1,
        frequency: matters_core::repeat::Frequency::Daily,
        after_completion: false,
        start: TODAY,
        until: None,
        left: None,
        paused: false,
    };
    f.db.set_task_repeat(&two, Some(daily), TODAY).unwrap();
    let weekly = r#"{"frequency": {"kind": "weekly", "days": [2]}, "count": 3}"#;

    undoes(
        &f,
        vec![
            dict(&[("op", "update"), ("id", &three), ("reminder", "9am")]),
            dict(&[("op", "update"), ("id", &one), ("repeat", weekly)]),
            with(
                dict(&[("op", "update"), ("id", &two)]),
                "paused",
                done(true),
            ),
            dict(&[("op", "update"), ("id", &heading), ("title", "Autumn")]),
            dict(&[
                ("op", "move"),
                ("id", &heading),
                ("to", &format!("project:{other}")),
            ]),
            dict(&[("op", "update"), ("id", &item), ("title", "Their number")]),
            dict(&[("op", "place"), ("id", &uuid(32))]),
        ],
    );
    undoes(
        &f,
        vec![
            dict(&[("op", "update"), ("id", &two), ("repeat", "none")]),
            dict(&[("op", "update"), ("id", &two), ("when", "2026-12-01")]),
        ],
    );
    undoes(
        &f,
        vec![dict(&[("op", "update"), ("id", &two), ("repeat", weekly)])],
    );
}

#[test]
fn a_moved_heading_that_now_holds_other_tasks_is_left() {
    let f = fixture();
    let [_, project, heading, _, _, _, _] = setting(&f);
    let other = uuid(30);
    f.db.create_project(&Project::new(&other, "Allotment", 1.0))
        .unwrap();
    f.apply(vec![dict(&[
        ("op", "move"),
        ("id", &heading),
        ("to", &format!("project:{other}")),
    ])])
    .unwrap();
    // In the window: a task of the user's own under the heading.
    let mut mine = Task::new(uuid(43), "Mine", 0.0);
    mine.project_id = Some(other.clone());
    mine.heading_id = Some(heading.clone());
    f.db.create_task(&mine).unwrap();

    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(
        undone
            .left
            .iter()
            .map(|l| (&l.id, &l.why))
            .collect::<Vec<_>>(),
        [(&heading, &Why::Holds)]
    );
    let kept = f.db.get_heading(&heading).unwrap().unwrap();
    assert_eq!(
        kept.project_id, other,
        "the user's task stays where they put it"
    );
    let _ = project;
}

#[test]
fn a_reorder_alone_is_one_step_to_undo() {
    let f = fixture();
    let [area, project, heading, _, _, three, item] = setting(&f);
    let mut house = Project::new(uuid(33), "House", 1.0);
    house.area_id = Some(area.clone());
    f.db.create_project(&house).unwrap();
    f.db.create_heading(&Heading::new(uuid(34), &project, "Summer", 1.0))
        .unwrap();
    f.db.create_checklist_item(&matters_core::ChecklistItem::new(
        uuid(35),
        &three,
        "Address",
        1.0,
    ))
    .unwrap();
    f.db.create_task(&Task::new(uuid(36), "Post", 9.0)).unwrap();
    let order = |f: &Fixture| -> Vec<Vec<String>> {
        vec![
            f.db.list_projects()
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect(),
            f.db.list_headings_for_project(&project)
                .unwrap()
                .into_iter()
                .map(|h| h.id)
                .collect(),
            f.db.list_checklist_items(&three)
                .unwrap()
                .into_iter()
                .map(|c| c.id)
                .collect(),
            f.view("inbox").1.into_iter().map(|i| i.id).collect(),
        ]
    };
    let before = order(&f);
    let calls = f.changes();
    f.apply(vec![
        dict(&[("op", "place"), ("id", &uuid(33))]),
        dict(&[("op", "place"), ("id", &uuid(34))]),
        dict(&[("op", "place"), ("id", &uuid(35))]),
        dict(&[("op", "place"), ("id", &uuid(36)), ("view", "inbox")]),
    ])
    .unwrap();
    assert_eq!(f.changes(), calls + 1);
    let after = order(&f);
    for (was, now) in before.iter().zip(&after) {
        assert_ne!(was, now, "each list was reordered");
    }
    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.left, []);
    assert_eq!(order(&f), before);
    let _ = (heading, item);
}

#[test]
fn areas_made_renamed_tagged_ordered_and_filed_into_undo_in_one_step() {
    let f = fixture();
    let [area, ..] = setting(&f);
    let work = uuid(40);
    f.db.create_area(&Area::new(&work, "Work", 1.0)).unwrap();
    let loose = uuid(41);
    f.db.create_project(&Project::new(&loose, "Taxes", 2.0))
        .unwrap();
    let order = |f: &Fixture| -> Vec<String> {
        f.db.list_areas()
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect()
    };
    let before = order(&f);
    undoes(
        &f,
        vec![
            with(
                dict(&[("op", "create_area"), ("title", "Errands")]),
                "tags",
                strings(&["Weekly"]),
            ),
            dict(&[("op", "rename_area"), ("id", &area), ("title", "House")]),
            dict(&[("op", "tag"), ("id", &area), ("tag", "errand")]),
            dict(&[
                ("op", "move"),
                ("id", &loose),
                ("to", &format!("area:{work}")),
            ]),
            dict(&[("op", "place"), ("id", &work)]),
        ],
    );
    assert_eq!(order(&f), before, "the areas' order goes back too");
}
