//! The Trash over the interface (#209): `trash` and `restore` move tasks,
//! projects and areas to the Trash and back, exactly as the window does;
//! `delete` removes headings and checklist items, which have no Trash; and
//! nothing empties the Trash or deletes anything for good.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use matters_automation::{Permission, Permissions};
use matters_core::{Area, ChecklistItem, Database, Heading, Project, Task};

/// Every row of every item table, by table and ID, without the time it
/// last changed, and with whether it is trashed rather than when: putting
/// an item back sets those afresh.
fn rows(db: &Database) -> BTreeMap<String, String> {
    db.with_conn(|conn| {
        let mut all = BTreeMap::new();
        for table in ["areas", "projects", "headings", "tasks", "checklist_items"] {
            let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
            let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
            let mut found = stmt.query([])?;
            while let Some(row) = found.next()? {
                let mut fields = Vec::new();
                let mut id = String::new();
                for (i, name) in names.iter().enumerate() {
                    let value: rusqlite::types::Value = row.get(i)?;
                    match name.as_str() {
                        "updated_at" => continue,
                        "trashed_at" => {
                            let trashed = value != rusqlite::types::Value::Null;
                            fields.push(format!("trashed={trashed}"));
                            continue;
                        }
                        "id" => id = format!("{value:?}"),
                        _ => {}
                    }
                    fields.push(format!("{name}={value:?}"));
                }
                all.insert(format!("{table} {id}"), fields.join(" "));
            }
        }
        Ok(all)
    })
    .unwrap()
}

/// An area holding a project (with a heading, a task under it, one above
/// it, and one trashed on its own before) and a task of its own, and a
/// task in the Inbox: `[area, project, heading, under, above, alone,
/// filed, inbox]`.
fn holdings(f: &Fixture) -> [String; 8] {
    let ids = [50, 51, 52, 53, 54, 55, 56, 57].map(uuid);
    let [area, project, heading, under, above, alone, filed, inbox] = ids.clone();
    f.db.create_area(&Area::new(&area, "Home", 0.0)).unwrap();
    let mut p = Project::new(&project, "Garden", 0.0);
    p.area_id = Some(area.clone());
    f.db.create_project(&p).unwrap();
    f.db.create_heading(&Heading::new(&heading, &project, "Spring", 0.0))
        .unwrap();
    for (id, title, h, order) in [
        (&under, "Dig", true, 1.0),
        (&above, "Plan", false, 2.0),
        (&alone, "Fence", false, 3.0),
    ] {
        let mut t = Task::new(id, title, order);
        t.project_id = Some(project.clone());
        t.heading_id = h.then(|| heading.clone());
        f.db.create_task(&t).unwrap();
    }
    f.db.create_checklist_item(&ChecklistItem::new(uuid(58), &under, "Spade", 0.0))
        .unwrap();
    let mut t = Task::new(&filed, "Paint", 1.0);
    t.area_id = Some(area.clone());
    f.db.create_task(&t).unwrap();
    f.db.create_task(&Task::new(&inbox, "Call", 2.0)).unwrap();
    // Trashed on its own, before anything holding it.
    f.db.trash_task(&alone).unwrap();
    ids
}

fn trashed(f: &Fixture) -> BTreeSet<String> {
    f.view("trash").1.into_iter().map(|i| i.id).collect()
}

#[test]
fn trashing_and_putting_back_restores_each_item_exactly() {
    let f = fixture();
    let [area, project, _, under, above, alone, filed, inbox] = holdings(&f);
    let before = rows(&f.db);

    for (id, hidden) in [
        (&area, vec![&project, &under, &above, &filed]),
        (&project, vec![&under, &above]),
        (&inbox, vec![&inbox]),
    ] {
        f.apply(vec![dict(&[("op", "trash"), ("id", id)])]).unwrap();
        let anytime: BTreeSet<String> = f.view("anytime").1.into_iter().map(|i| i.id).collect();
        let inbox_now: BTreeSet<String> = f.view("inbox").1.into_iter().map(|i| i.id).collect();
        for gone in &hidden {
            assert!(
                !anytime.contains(*gone) && !inbox_now.contains(*gone),
                "{gone} went with {id}"
            );
        }
        f.apply(vec![dict(&[("op", "restore"), ("id", id)])])
            .unwrap();
        assert_eq!(
            rows(&f.db),
            before,
            "{id} and its contents put back exactly"
        );
        assert_eq!(
            trashed(&f),
            BTreeSet::from([alone.clone()]),
            "what was trashed on its own before stays in the Trash"
        );
    }

    // Trashing what is in the Trash already changes nothing.
    f.apply(vec![dict(&[("op", "trash"), ("id", &alone)])])
        .unwrap();
    assert_eq!(rows(&f.db), before);

    // One batch trashing an area and a task, undone in one step.
    f.apply(vec![
        dict(&[("op", "trash"), ("id", &area)]),
        dict(&[("op", "trash"), ("id", &inbox)]),
    ])
    .unwrap();
    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.left, []);
    assert_eq!(rows(&f.db), before);
}

#[test]
fn a_deleted_heading_leaves_its_tasks_and_undo_makes_it_again() {
    let f = fixture();
    let [_, project, heading, under, ..] = holdings(&f);
    let second = uuid(59);
    let mut t = Task::new(&second, "Rake", 1.0);
    t.project_id = Some(project.clone());
    t.heading_id = Some(heading.clone());
    f.db.create_task(&t).unwrap();
    let item = uuid(60);
    f.db.create_checklist_item(&ChecklistItem::new(&item, &under, "Gloves", 1.0))
        .unwrap();
    f.db.set_checklist_item_done(&item, true).unwrap();
    let before = rows(&f.db);

    f.apply(vec![
        dict(&[("op", "delete"), ("id", &heading)]),
        dict(&[("op", "delete"), ("id", &item)]),
    ])
    .unwrap();
    assert!(f.db.get_heading(&heading).unwrap().is_none());
    assert!(f.db.get_checklist_item(&item).unwrap().is_none());
    for task in [&under, &second] {
        let t = f.db.get_task(task).unwrap().unwrap();
        assert_eq!(
            (t.project_id.as_deref(), t.heading_id.as_deref()),
            (Some(project.as_str()), None),
            "its tasks stay in the project, above the headings"
        );
    }

    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.left, []);
    assert_eq!(
        rows(&f.db),
        before,
        "the heading with its tasks under it, and the ticked item, come back"
    );
}

#[test]
fn delete_is_for_headings_and_checklist_items_and_needs_trash() {
    let f = fixture();
    let [area, project, heading, under, ..] = holdings(&f);
    let before = rows(&f.db);
    for id in [&area, &project, &under] {
        let why = named(
            error(f.apply(vec![dict(&[("op", "delete"), ("id", id)])])),
            "InvalidChange",
        );
        assert!(why.contains("goes to the Trash"), "{why}");
    }
    let organiser = f
        .clients
        .add(
            "organiser",
            Permissions::of(&[Permission::Read, Permission::Organise, Permission::Areas]),
        )
        .unwrap();
    for change in [
        dict(&[("op", "delete"), ("id", &heading)]),
        dict(&[("op", "trash"), ("id", &under)]),
        dict(&[("op", "restore"), ("id", &under)]),
    ] {
        let why = named(
            error(f.apply_as(organiser.as_str(), vec![change], Dict::new())),
            "PermissionDenied",
        );
        assert!(why.contains("the Trash permission"), "{why}");
    }
    // The Links client never does, whatever it was allowed.
    let links = f.clients.add_links(every()).unwrap();
    for change in [
        dict(&[("op", "delete"), ("id", &heading)]),
        dict(&[("op", "trash"), ("id", &under)]),
    ] {
        named(
            error(f.apply_as(links.as_str(), vec![change], Dict::new())),
            "PermissionDenied",
        );
    }
    assert_eq!(rows(&f.db), before);
}

/// The interface's methods, as it describes itself.
fn methods(f: &Fixture) -> BTreeSet<String> {
    let xml: String = zbus::block_on(f.client.call_method(
        Some("io.github.thestephenromano.Matters"),
        matters_automation::OBJECT_PATH,
        Some("org.freedesktop.DBus.Introspectable"),
        "Introspect",
        &(),
    ))
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
    let start = xml
        .find(&format!(
            "<interface name=\"{}\">",
            matters_automation::INTERFACE
        ))
        .unwrap();
    let ours = &xml[start..start + xml[start..].find("</interface>").unwrap()];
    ours.split("<method name=\"")
        .skip(1)
        .map(|m| m[..m.find('"').unwrap()].to_owned())
        .collect()
}

#[test]
fn nothing_empties_the_trash_or_deletes_an_item_for_good() {
    let f = fixture();
    let [area, project, _, under, _, alone, ..] = holdings(&f);

    // The interface has no method for it.
    let expected = [
        "Apply",
        "ApplyAndView",
        "CalendarState",
        "Find",
        "Get",
        "GetView",
        "GetViewWithTag",
        "ListAreas",
        "ListProjects",
    ];
    assert_eq!(
        methods(&f),
        expected.iter().map(|m| m.to_string()).collect(),
        "a new method must be checked against the Trash's fixed limits"
    );

    // No operation does it, even for an item already in the Trash.
    f.apply(vec![
        dict(&[("op", "trash"), ("id", &area)]),
        dict(&[("op", "trash"), ("id", &under)]),
    ])
    .unwrap();
    let before = rows(&f.db);
    for op in ["empty_trash", "empty", "purge", "destroy", "delete_forever"] {
        let why = named(
            error(f.apply(vec![dict(&[("op", op), ("id", &alone)])])),
            "InvalidChange",
        );
        assert!(why.contains("is not an operation"), "{op}: {why}");
    }
    for id in [&area, &project, &under, &alone] {
        named(
            error(f.apply(vec![dict(&[("op", "delete"), ("id", id)])])),
            "InvalidChange",
        );
    }
    assert_eq!(
        rows(&f.db),
        before,
        "everything in the Trash is still there"
    );

    // Nor does any code of the interface or of `matters` call it.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for dir in ["matters-automation/src", "matters-cli/src"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                !text.contains("empty_trash"),
                "{} calls empty_trash",
                path.display()
            );
        }
    }
}

#[test]
fn with_sync_on_a_deletion_and_its_undo_are_records_the_engine_agrees_with() {
    let db = Database::open_in_memory().unwrap();
    db.enable_sync().unwrap();
    let f = fixture_on(db);
    let [area, _, heading, under, ..] = holdings(&f);
    let item = uuid(58);
    let before = rows(&f.db);
    f.apply(vec![
        dict(&[("op", "delete"), ("id", &heading)]),
        dict(&[("op", "delete"), ("id", &item)]),
        dict(&[("op", "trash"), ("id", &area)]),
    ])
    .unwrap();
    f.db.verify_rows_match_engine().unwrap();
    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.left, []);
    assert_eq!(rows(&f.db), before);
    f.db.verify_rows_match_engine().unwrap();
    let _ = under;
}

#[test]
fn a_deleted_heading_whose_project_is_gone_for_good_is_left_and_reported() {
    let f = fixture();
    let [_, project, heading, _, _, _, _, inbox] = holdings(&f);
    f.apply(vec![
        dict(&[("op", "delete"), ("id", &heading)]),
        dict(&[("op", "update"), ("id", &inbox), ("title", "Call back")]),
    ])
    .unwrap();
    // The user empties a Trash that holds the heading's project.
    f.db.trash_project(&project).unwrap();
    f.db.empty_trash().unwrap();
    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    let left: Vec<(&str, bool)> = undone
        .left
        .iter()
        .map(|l| {
            (
                l.id.as_str(),
                matches!(l.why, matters_core::history::Why::Refused(_)),
            )
        })
        .collect();
    assert!(
        left.contains(&(heading.as_str(), true)),
        "{:?}",
        undone.left
    );
    assert_eq!(
        f.db.get_task(&inbox).unwrap().unwrap().title,
        "Call",
        "the rest of the action is undone"
    );
}
