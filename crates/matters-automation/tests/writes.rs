//! `Apply`: changes in one batch, over a real D-Bus connection between two
//! peers (a socket pair), so no bus daemon is needed.

mod common;

use common::*;
use matters_automation::{Permission, Permissions, MAX_CHANGES};
use matters_core::{Area, Database, Tagged, Task};
use zbus::OwnedVariant;

#[test]
fn a_project_and_its_tasks_are_made_in_one_batch_by_ref() {
    let f = fixture();
    let made = f
        .apply(vec![
            dict(&[
                ("op", "create_project"),
                ("title", "Move house"),
                ("ref", "p"),
            ]),
            dict(&[
                ("op", "create_task"),
                ("title", "Book the van"),
                ("project_id", "ref:p"),
            ]),
            with(
                dict(&[
                    ("op", "create_task"),
                    ("title", "Buy boxes"),
                    ("project_id", "ref:p"),
                    ("when", "tomorrow"),
                ]),
                "tags",
                strings(&["Errand"]),
            ),
        ])
        .unwrap();

    let project = id_of(&made, 0);
    let (_, tasks) = f.view(&format!("project:{project}"));
    let titles: Vec<&str> = tasks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["Book the van", "Buy boxes"]);
    assert_eq!(tasks[1].id, id_of(&made, 2));
    assert_eq!(tasks[1].start_date.as_deref(), Some("2026-11-23"));
    assert_eq!(tasks[1].tags.as_deref(), Some(&["errand".to_owned()][..]));
    assert_eq!(f.changes(), 1);
}

#[test]
fn every_operation_does_what_the_window_would() {
    let f = fixture();
    let made = f
        .apply(vec![
            dict(&[("op", "create_area"), ("title", "Home"), ("ref", "a")]),
            dict(&[
                ("op", "create_project"),
                ("title", "Garden"),
                ("area_id", "ref:a"),
                ("ref", "p"),
            ]),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:p"),
                ("title", "Spring"),
                ("ref", "h"),
            ]),
            dict(&[("op", "create_task"), ("title", "One"), ("ref", "t1")]),
            dict(&[("op", "create_task"), ("title", "Two"), ("ref", "t2")]),
            dict(&[
                ("op", "add_checklist_item"),
                ("task_id", "ref:t1"),
                ("title", "Step"),
                ("ref", "c"),
            ]),
        ])
        .unwrap();
    let [area, project, heading, one, two, item] = [0, 1, 2, 3, 4, 5].map(|i| id_of(&made, i));

    // Two comes before One in the Inbox.
    f.apply(vec![dict(&[
        ("op", "place"),
        ("id", &two),
        ("view", "inbox"),
    ])])
    .unwrap();
    let inbox: Vec<String> = f.view("inbox").1.into_iter().map(|i| i.id).collect();
    assert_eq!(inbox, [two.clone(), one.clone()]);

    f.apply(vec![
        dict(&[
            ("op", "update"),
            ("id", &one),
            ("title", "One, renamed"),
            ("notes", "Some notes"),
            ("when", "2026-12-01"),
            ("deadline", "2026-12-24"),
        ]),
        dict(&[("op", "tag"), ("id", &one), ("tag", "errand")]),
        with(
            dict(&[("op", "check"), ("id", &item)]),
            "done",
            OwnedVariant::from(true),
        ),
        dict(&[
            ("op", "move"),
            ("id", &two),
            ("to", &format!("project:{project}")),
            ("heading_id", &heading),
        ]),
        dict(&[("op", "rename_area"), ("id", &area), ("title", "House")]),
    ])
    .unwrap();
    let t = f.get(&one);
    assert_eq!(t.title, "One, renamed");
    assert_eq!(t.notes.as_deref(), Some("Some notes"));
    assert_eq!(t.start_date.as_deref(), Some("2026-12-01"));
    assert_eq!(t.deadline.as_deref(), Some("2026-12-24"));
    assert_eq!(t.tags.as_deref(), Some(&["errand".to_owned()][..]));
    assert_eq!((t.checklist_done, t.checklist_total), (Some(1), Some(1)));
    let t = f.get(&two);
    assert_eq!(t.project_id.as_deref(), Some(project.as_str()));
    assert_eq!(t.heading_id.as_deref(), Some(heading.as_str()));
    assert_eq!(f.get(&area).title, "House");

    f.apply(vec![
        dict(&[("op", "untag"), ("id", &one), ("tag", "errand")]),
        dict(&[
            ("op", "update"),
            ("id", &one),
            ("when", "anytime"),
            ("deadline", "none"),
        ]),
        dict(&[("op", "complete"), ("id", &one)]),
        dict(&[("op", "move"), ("id", &two), ("to", "inbox")]),
        dict(&[("op", "move"), ("id", &project), ("to", "none")]),
    ])
    .unwrap();
    let t = f.get(&one);
    assert_eq!((t.tags, t.start_date, t.deadline), (None, None, None));
    assert_eq!(t.status.as_deref(), Some("completed"));
    assert_eq!(f.get(&two).project_id, None);
    assert_eq!(f.get(&project).area_id, None);

    f.apply(vec![
        dict(&[("op", "reopen"), ("id", &one)]),
        dict(&[("op", "cancel"), ("id", &two)]),
        dict(&[
            ("op", "complete"),
            ("id", &project),
            ("open_tasks", "cancel"),
        ]),
        dict(&[("op", "trash"), ("id", &one)]),
        dict(&[("op", "trash"), ("id", &area)]),
    ])
    .unwrap();
    assert_eq!(f.get(&one).trashed, Some(true));
    assert_eq!(f.get(&two).status.as_deref(), Some("canceled"));
    assert_eq!(f.get(&project).status.as_deref(), Some("completed"));
    assert_eq!(f.get(&area).trashed, Some(true));

    f.apply(vec![
        dict(&[("op", "restore"), ("id", &one)]),
        dict(&[("op", "restore"), ("id", &area)]),
        dict(&[("op", "reopen"), ("id", &project)]),
        dict(&[("op", "trash"), ("id", &project)]),
        dict(&[("op", "restore"), ("id", &project)]),
    ])
    .unwrap();
    assert_eq!(f.get(&one).trashed, Some(false));
    assert_eq!(f.get(&area).trashed, Some(false));
    assert_eq!(f.get(&project).status.as_deref(), Some("open"));
}

#[test]
fn one_refused_change_leaves_everything_as_it_was() {
    let f = fixture();
    let made = f
        .apply(vec![dict(&[("op", "create_task"), ("title", "Kept")])])
        .unwrap();
    let kept = id_of(&made, 0);
    let before = f.everything();
    let calls = f.changes();

    let missing = f.apply(vec![
        dict(&[("op", "update"), ("id", &kept), ("title", "Changed")]),
        dict(&[("op", "create_task"), ("title", "New")]),
        dict(&[("op", "complete"), ("id", "no-such-task")]),
    ]);
    assert!(named(error(missing), "NotFound").starts_with("change 2: "));

    // Refused while parsing: nothing runs.
    let unknown_op = f.apply(vec![
        dict(&[("op", "create_task"), ("title", "New")]),
        dict(&[("op", "empty_trash")]),
    ]);
    assert!(named(error(unknown_op), "InvalidChange").starts_with("change 1: "));
    let misspelt = f.apply(vec![dict(&[("op", "create_task"), ("titel", "New")])]);
    named(error(misspelt), "InvalidChange");
    let blank = f.apply(vec![
        dict(&[("op", "create_task"), ("title", "New")]),
        dict(&[("op", "update"), ("id", &kept), ("title", "  ")]),
    ]);
    named(error(blank), "InvalidChange");
    let unknown_ref = f.apply(vec![dict(&[
        ("op", "create_task"),
        ("title", "New"),
        ("project_id", "ref:nope"),
    ])]);
    named(error(unknown_ref), "InvalidChange");

    assert_eq!(f.everything(), before);
    assert_eq!(f.changes(), calls);
}

#[test]
fn nothing_can_empty_the_trash_or_delete_anything() {
    let f = fixture();
    // `delete` (#209) removes only headings and checklist items, as the
    // window does; tests/trash.rs checks it never reaches anything else.
    for op in [
        "empty_trash",
        "delete_heading",
        "delete_checklist_item",
        "delete_tag",
    ] {
        let refused = f.apply(vec![dict(&[("op", op), ("id", "x")])]);
        assert!(named(error(refused), "InvalidChange").contains("is not an operation"));
    }
}

#[test]
fn a_batch_built_from_an_old_revision_is_refused() {
    let f = fixture();
    let (revision, _) = f.view("inbox");
    let options = || dict(&[("view", "inbox"), ("revision", &revision)]);
    let change = || vec![dict(&[("op", "create_task"), ("title", "Planned")])];

    // Someone else changes the Inbox in the window.
    f.db.add_task(&mut Task::new("elsewhere", "Typed in the window", 0.0))
        .unwrap();
    let before = f.everything();
    let stale = f.apply_as(&f.all, change(), options());
    named(error(stale), "StaleRevision");
    assert_eq!(f.everything(), before);

    let (fresh, _) = f.view("inbox");
    f.apply_as(
        &f.all,
        change(),
        dict(&[("view", "inbox"), ("revision", &fresh)]),
    )
    .unwrap();
    assert_eq!(f.view("inbox").1.len(), 2);
}

#[test]
fn each_change_needs_its_own_permission() {
    let f = fixture();
    let token = |name: &str, p: &[Permission]| {
        f.clients
            .add(name, Permissions::of(p))
            .unwrap()
            .as_str()
            .to_owned()
    };
    let creator = token("creator", &[Permission::Create]);
    let organiser = token("organiser", &[Permission::Organise]);
    let trasher = token("trasher", &[Permission::Trash]);
    let made = f
        .apply_as(
            &creator,
            vec![dict(&[("op", "create_task"), ("title", "Mine")])],
            Dict::new(),
        )
        .unwrap();
    let task = id_of(&made, 0);
    let area = id_of(
        &f.apply(vec![dict(&[("op", "create_area"), ("title", "Home")])])
            .unwrap(),
        0,
    );
    let before = f.everything();

    let cases: [(&str, Dict); 7] = [
        (&creator, dict(&[("op", "complete"), ("id", &task)])),
        // Adding to an existing task's checklist changes the task (#207).
        (
            &creator,
            dict(&[
                ("op", "add_checklist_item"),
                ("task_id", &task),
                ("title", "No"),
            ]),
        ),
        (&creator, dict(&[("op", "trash"), ("id", &task)])),
        (&organiser, dict(&[("op", "create_task"), ("title", "No")])),
        (&organiser, dict(&[("op", "create_area"), ("title", "No")])),
        (&trasher, dict(&[("op", "trash"), ("id", &area)])),
        (
            &trasher,
            dict(&[("op", "update"), ("id", &task), ("title", "No")]),
        ),
    ];
    for (token, change) in cases {
        let refused = f.apply_as(
            token,
            vec![dict(&[("op", "create_task"), ("title", "Fine")]), change],
            Dict::new(),
        );
        assert_eq!(
            error(refused).0,
            "io.github.thestephenromano.Matters.Automation1.Error.PermissionDenied"
        );
    }
    // A revision check reads, so it needs Read.
    let (revision, _) = f.view("inbox");
    let unread = f.apply_as(
        &creator,
        vec![dict(&[("op", "create_task"), ("title", "No")])],
        dict(&[("view", "inbox"), ("revision", &revision)]),
    );
    named(error(unread), "PermissionDenied");
    assert_eq!(f.everything(), before);

    // Trash alone does trash a task; an area needs Areas too.
    f.apply_as(
        &trasher,
        vec![dict(&[("op", "trash"), ("id", &task)])],
        Dict::new(),
    )
    .unwrap();
}

#[test]
fn the_links_client_never_trashes_or_changes_areas() {
    let f = fixture();
    let links = f.clients.add_links(every()).unwrap().as_str().to_owned();
    let made = f
        .apply_as(
            &links,
            vec![dict(&[("op", "create_task"), ("title", "From a link")])],
            Dict::new(),
        )
        .unwrap();
    let task = id_of(&made, 0);
    let area = id_of(
        &f.apply(vec![dict(&[("op", "create_area"), ("title", "Home")])])
            .unwrap(),
        0,
    );
    for change in [
        dict(&[("op", "trash"), ("id", &task)]),
        dict(&[("op", "create_area"), ("title", "No")]),
        // Every change to an area (#208).
        dict(&[("op", "rename_area"), ("id", &area), ("title", "No")]),
        dict(&[("op", "tag"), ("id", &area), ("tag", "errand")]),
        dict(&[("op", "place"), ("id", &area)]),
    ] {
        named(
            error(f.apply_as(&links, vec![change], Dict::new())),
            "PermissionDenied",
        );
    }
    // The limit follows the reserved ID, not a name: an ordinary client
    // that calls itself "links" keeps what it was allowed.
    let named_links = f.clients.add("links", every()).unwrap().as_str().to_owned();
    f.apply_as(
        &named_links,
        vec![dict(&[("op", "trash"), ("id", &task)])],
        Dict::new(),
    )
    .unwrap();
}

#[test]
fn apply_refuses_missing_unknown_and_revoked_tokens() {
    let f = fixture();
    let change = || vec![dict(&[("op", "create_task"), ("title", "No")])];
    named(error(f.apply_as("", change(), Dict::new())), "UnknownToken");
    let unknown = format!("matters1_{}", "0".repeat(64));
    named(
        error(f.apply_as(&unknown, change(), Dict::new())),
        "UnknownToken",
    );
    let gone = f.clients.add("gone", every()).unwrap().as_str().to_owned();
    f.clients.revoke("gone");
    named(
        error(f.apply_as(&gone, change(), Dict::new())),
        "RevokedToken",
    );
    assert!(f.view("inbox").1.is_empty());
}

#[test]
fn a_retried_request_returns_its_first_answer_and_changes_nothing() {
    let f = fixture();
    let request = || dict(&[("request", "plan-monday")]);
    let change = |title: &str| vec![dict(&[("op", "create_task"), ("title", title)])];

    let first = f.apply_as(&f.all, change("Once"), request()).unwrap();
    let again = f.apply_as(&f.all, change("Once"), request()).unwrap();
    assert_eq!(id_of(&first, 0), id_of(&again, 0));
    assert_eq!(f.view("inbox").1.len(), 1);

    let reused = f.apply_as(&f.all, change("Other"), request());
    named(error(reused), "InvalidArgument");

    // Another client's IDs are its own.
    let other = f.clients.add("other", every()).unwrap().as_str().to_owned();
    f.apply_as(&other, change("Theirs"), request()).unwrap();
    assert_eq!(f.view("inbox").1.len(), 2);
}

#[test]
fn batches_and_options_have_limits() {
    let f = fixture();
    named(error(f.apply(Vec::new())), "InvalidArgument");
    let too_many = (0..=MAX_CHANGES)
        .map(|_| dict(&[("op", "create_task"), ("title", "x")]))
        .collect();
    named(error(f.apply(too_many)), "InvalidArgument");
    let change = || vec![dict(&[("op", "create_task"), ("title", "x")])];
    let long = "r".repeat(matters_automation::MAX_REQUEST_ID + 1);
    for options in [
        dict(&[("request", &long)]),
        dict(&[("view", "inbox")]),
        dict(&[("colour", "red")]),
    ] {
        named(
            error(f.apply_as(&f.all, change(), options)),
            "InvalidArgument",
        );
    }
    assert!(f.view("inbox").1.is_empty());
}

#[test]
fn dates_that_read_differently_by_locale_are_refused() {
    let f = fixture();
    let made = f
        .apply(vec![dict(&[("op", "create_task"), ("title", "x")])])
        .unwrap();
    let id = id_of(&made, 0);
    let when = |text: &str| f.apply(vec![dict(&[("op", "update"), ("id", &id), ("when", text)])]);
    assert!(named(error(when("3/4")), "InvalidChange").contains("YYYY-MM-DD"));
    named(error(when("someday soon")), "InvalidChange");
    when("2026-12-03").unwrap();
    when("30/12").unwrap();
    assert_eq!(f.get(&id).start_date.as_deref(), Some("2026-12-30"));
    when("someday").unwrap();
    assert_eq!(f.get(&id).someday, Some(true));
}

#[test]
fn with_sync_on_a_batch_is_one_record_the_engine_agrees_with() {
    let db = Database::open_in_memory().unwrap();
    db.enable_sync().unwrap();
    db.create_area(&Area::new(uuid(9), "Home", 0.0)).unwrap();
    let f = fixture_on(db);
    let rows = || -> i64 {
        f.db.with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM sync_journal", [], |r| r.get(0))?))
            .unwrap()
    };
    let journal = rows();
    f.apply(vec![
        dict(&[
            ("op", "create_project"),
            ("title", "Garden"),
            ("area_id", &uuid(9)),
            ("ref", "p"),
        ]),
        dict(&[
            ("op", "create_task"),
            ("title", "Dig"),
            ("project_id", "ref:p"),
            ("ref", "t"),
        ]),
        dict(&[
            ("op", "create_task"),
            ("title", "Plant"),
            ("project_id", "ref:p"),
        ]),
        dict(&[("op", "tag"), ("id", "ref:t"), ("tag", "errand")]),
    ])
    .unwrap();
    assert_eq!(rows(), journal + 1);
    f.db.verify_rows_match_engine().unwrap();
}

#[test]
fn a_new_task_takes_every_field_and_new_tags_are_made() {
    let f = fixture();
    let rule = r#"{"every": 2, "frequency": {"kind": "weekly", "days": [1, 4]}, "count": 5}"#;
    let made = f
        .apply(vec![
            with(
                with(
                    dict(&[
                        ("op", "create_task"),
                        ("title", "Water the plants"),
                        ("notes", "The ferns first"),
                        ("when", "this evening"),
                        ("deadline", "dec 1"),
                        ("reminder", "9:30pm"),
                        ("repeat", rule),
                    ]),
                    "tags",
                    strings(&["Errand", "Garden", "garden"]),
                ),
                "checklist",
                strings(&["Ferns", "Cactus"]),
            ),
            dict(&[
                ("op", "create_task"),
                ("title", "Call Sam"),
                ("reminder", "noon"),
            ]),
        ])
        .unwrap();

    let task = f.get(&id_of(&made, 0));
    assert_eq!(task.notes.as_deref(), Some("The ferns first"));
    assert_eq!(task.start_date.as_deref(), Some("2026-11-22"));
    assert_eq!(task.evening, Some(true));
    assert_eq!(task.deadline.as_deref(), Some("2026-12-01"));
    assert_eq!(task.reminder.as_deref(), Some("21:30"));
    assert_eq!(task.repeats, Some(true));
    assert_eq!(
        task.tags.as_deref(),
        Some(&["errand".to_owned(), "Garden".to_owned()][..])
    );
    let checklist: Vec<(&str, bool)> = task
        .checklist
        .iter()
        .flatten()
        .map(|(_, title, done)| (title.as_str(), *done))
        .collect();
    assert_eq!(checklist, [("Ferns", false), ("Cactus", false)]);
    // The rule as `Get` gives it is the form `repeat` takes.
    assert_eq!(task.repeat_paused, Some(false));
    let given: serde_json::Value = serde_json::from_str(task.repeat.as_deref().unwrap()).unwrap();
    assert_eq!(given["every"], 2);
    assert_eq!(given["count"], 5);
    let rule = f.db.get_task(&task.id).unwrap().unwrap().repeat.unwrap();
    assert_eq!(rule.every, 2);
    assert_eq!(rule.start, TODAY);
    assert_eq!(rule.left, Some(4));
    let tags: Vec<String> =
        f.db.list_tags()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
    assert_eq!(tags, ["errand", "Garden"], "one new tag, made once");

    // A reminder dates an undated task today, as in the window.
    let call = f.get(&id_of(&made, 1));
    assert_eq!(call.start_date.as_deref(), Some("2026-11-22"));
    assert_eq!(call.reminder.as_deref(), Some("12:00"));
    assert_eq!(f.changes(), 1, "one batch");
}

#[test]
fn a_new_project_takes_tags_and_its_headings_by_ref() {
    let f = fixture();
    let made = f
        .apply(vec![
            with(
                dict(&[
                    ("op", "create_project"),
                    ("title", "Garden"),
                    ("when", "someday"),
                    ("ref", "p"),
                ]),
                "tags",
                strings(&["Outdoors"]),
            ),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:p"),
                ("title", "Spring"),
            ]),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:p"),
                ("title", "Autumn"),
            ]),
        ])
        .unwrap();
    let project = f.get(&id_of(&made, 0));
    assert_eq!(project.someday, Some(true));
    assert_eq!(project.tags.as_deref(), Some(&["Outdoors".to_owned()][..]));
    let headings: Vec<String> =
        f.db.list_headings_for_project(&project.id)
            .unwrap()
            .into_iter()
            .map(|h| h.title)
            .collect();
    assert_eq!(headings, ["Spring", "Autumn"]);
    assert_ne!(id_of(&made, 1), id_of(&made, 2));
}

#[test]
fn typed_fields_the_window_refuses_are_refused_in_its_words() {
    let f = fixture();
    let before = f.everything();
    let tags = f.db.list_tags().unwrap();
    let task = |key: &str, text: &str| {
        let made = f.apply(vec![
            with(
                dict(&[("op", "create_task"), ("title", "x")]),
                "tags",
                strings(&["Brand new"]),
            ),
            dict(&[("op", "create_task"), ("title", "y"), (key, text)]),
        ]);
        named(error(made), "InvalidChange")
    };
    for (key, text, says) in [
        ("when", "someday soon", "When \"someday soon\": Not a date"),
        ("when", "yesterday", "Not a date"),
        ("when", "fri 9am", "Not a date"),
        (
            "deadline",
            "this evening",
            "deadline \"this evening\": Not a date",
        ),
        ("reminder", "25:00", "reminder \"25:00\": Not a time"),
        ("reminder", "tomorrow", "Not a time"),
        (
            "repeat",
            r#"{"frequency": {"kind": "weekly", "days": []}}"#,
            "repeat: a weekly repeat needs at least one day",
        ),
        (
            "repeat",
            r#"{"every": 0, "frequency": {"kind": "daily"}}"#,
            "repeat: repeats every 1 to 999",
        ),
        (
            "repeat",
            r#"{"frequency": {"kind": "daily"}, "count": 0}"#,
            "at least 1",
        ),
        (
            "repeat",
            r#"{"frequency": {"kind": "daily"}, "until": "3/4"}"#,
            "YYYY-MM-DD",
        ),
        (
            "repeat",
            r#"{"frequency": {"kind": "hourly"}}"#,
            "is not a repeat rule",
        ),
        (
            "repeat",
            r#"{"frequency": {"kind": "daily"}, "start": "2026-12-01"}"#,
            "is not a repeat rule",
        ),
    ] {
        let message = task(key, text);
        assert!(message.contains(says), "{key} {text:?}: {message}");
        assert!(message.contains("change 1"), "{message}");
    }
    assert_eq!(f.everything(), before);
    assert_eq!(
        f.db.list_tags().unwrap(),
        tags,
        "no tag made by a refused batch"
    );
}

#[test]
fn an_unknown_or_trashed_place_is_refused_by_name() {
    let f = fixture();
    let made = f
        .apply(vec![
            dict(&[("op", "create_project"), ("title", "One"), ("ref", "p")]),
            dict(&[("op", "create_project"), ("title", "Two"), ("ref", "q")]),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:q"),
                ("title", "H"),
            ]),
            dict(&[("op", "create_area"), ("title", "Old"), ("ref", "a")]),
            dict(&[("op", "trash"), ("id", "ref:a")]),
        ])
        .unwrap();
    let (one, heading, old) = (id_of(&made, 0), id_of(&made, 2), id_of(&made, 3));
    let before = f.everything();
    let missing = uuid(99);
    let refused =
        |change: Vec<(&str, &str)>| -> (String, String) { error(f.apply(vec![dict(&change)])) };
    let task = |place: &[(&'static str, &str)]| {
        let mut change = vec![("op", "create_task"), ("title", "x")];
        change.extend(place.iter().copied());
        refused(change)
    };
    for (place, error, names) in [
        (task(&[("area_id", &missing)]), "NotFound", missing.as_str()),
        (task(&[("area_id", &old)]), "NotFound", old.as_str()),
        (
            task(&[("project_id", &missing)]),
            "NotFound",
            missing.as_str(),
        ),
        (
            task(&[("project_id", &one), ("heading_id", &missing)]),
            "NotFound",
            missing.as_str(),
        ),
        (
            task(&[("project_id", &one), ("heading_id", &heading)]),
            "InvalidChange",
            heading.as_str(),
        ),
        (
            refused(vec![
                ("op", "create_project"),
                ("title", "x"),
                ("area_id", &missing),
            ]),
            "NotFound",
            missing.as_str(),
        ),
        (
            refused(vec![
                ("op", "create_heading"),
                ("title", "x"),
                ("project_id", &missing),
            ]),
            "NotFound",
            missing.as_str(),
        ),
    ] {
        let message = named(place, error);
        assert!(message.contains(names), "{message}");
    }
    assert_eq!(f.everything(), before);
}

#[test]
fn tasks_get_reminders_and_repeats_that_pause_and_end() {
    let f = fixture();
    let made = f
        .apply(vec![dict(&[("op", "create_task"), ("title", "Water")])])
        .unwrap();
    let task = id_of(&made, 0);
    let update = |pairs: &[(&str, &str)]| {
        let mut change = dict(&[("op", "update"), ("id", &task)]);
        change.extend(dict(pairs));
        f.apply(vec![change])
    };

    // A reminder dates an undated task today, as in the window.
    update(&[("reminder", "9am")]).unwrap();
    let t = f.get(&task);
    assert_eq!(t.reminder.as_deref(), Some("09:00"));
    assert_eq!(t.start_date.as_deref(), Some("2026-11-22"));
    update(&[("reminder", "none")]).unwrap();
    assert_eq!(f.get(&task).reminder, None);

    let weekly = r#"{"frequency": {"kind": "weekly", "days": [1]}}"#;
    update(&[("repeat", weekly)]).unwrap();
    let t = f.get(&task);
    assert_eq!((t.repeats, t.repeat_paused), (Some(true), Some(false)));
    let rule = |f: &Fixture| f.db.get_task(&task).unwrap().unwrap().repeat;

    // Paused alone pauses the rule the task has; a new rule keeps the
    // pause, as the window's editor does, unless told otherwise.
    let paused = |on: bool| {
        with(
            dict(&[("op", "update"), ("id", &task)]),
            "paused",
            OwnedVariant::from(on),
        )
    };
    f.apply(vec![paused(true)]).unwrap();
    assert_eq!(f.get(&task).repeat_paused, Some(true));
    let daily = r#"{"every": 3, "frequency": {"kind": "daily"}}"#;
    update(&[("repeat", daily)]).unwrap();
    let now = rule(&f).unwrap();
    assert_eq!((now.every, now.paused), (3, true));
    let mut resumed = paused(false);
    resumed.extend(dict(&[("repeat", weekly)]));
    f.apply(vec![resumed]).unwrap();
    assert!(!rule(&f).unwrap().paused);
    // The rule `Get` gives is the form `repeat` takes.
    let given = f.get(&task).repeat.unwrap();
    update(&[("repeat", &given)]).unwrap();

    update(&[("repeat", "none")]).unwrap();
    assert_eq!(f.get(&task).repeats, Some(false));
    let refused = f.apply(vec![paused(true)]);
    assert!(named(error(refused), "InvalidChange").contains("does not repeat"));
    let refused = update(&[("repeat", r#"{"frequency": {"kind": "weekly", "days": []}}"#)]);
    assert!(named(error(refused), "InvalidChange").contains("repeat: "));
    let refused = update(&[("reminder", "25:00")]);
    assert!(named(error(refused), "InvalidChange").contains("Not a time"));
}

#[test]
fn headings_checklists_and_projects_are_renamed_moved_and_ordered() {
    let f = fixture();
    let made = f
        .apply(vec![
            dict(&[("op", "create_area"), ("title", "Home"), ("ref", "a")]),
            dict(&[
                ("op", "create_project"),
                ("title", "Garden"),
                ("area_id", "ref:a"),
                ("ref", "p"),
            ]),
            dict(&[
                ("op", "create_project"),
                ("title", "House"),
                ("area_id", "ref:a"),
                ("ref", "q"),
            ]),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:p"),
                ("title", "Spring"),
                ("ref", "h1"),
            ]),
            dict(&[
                ("op", "create_heading"),
                ("project_id", "ref:p"),
                ("title", "Summer"),
                ("ref", "h2"),
            ]),
            with(
                dict(&[
                    ("op", "create_task"),
                    ("title", "Sow"),
                    ("project_id", "ref:p"),
                    ("heading_id", "ref:h2"),
                ]),
                "checklist",
                strings(&["Beans", "Peas"]),
            ),
        ])
        .unwrap();
    let [_, garden, house, spring, summer, sow] = [0, 1, 2, 3, 4, 5].map(|i| id_of(&made, i));
    let headings = |project: &str| -> Vec<String> {
        f.get(project)
            .headings
            .unwrap_or_default()
            .into_iter()
            .map(|(_, title)| title)
            .collect()
    };
    let checklist = || -> Vec<(String, String)> {
        f.get(&sow)
            .checklist
            .unwrap()
            .into_iter()
            .map(|(id, title, _)| (id, title))
            .collect()
    };
    let [beans, peas] = [0, 1].map(|i| checklist()[i].0.clone());

    f.apply(vec![
        dict(&[("op", "update"), ("id", &summer), ("title", "High summer")]),
        dict(&[("op", "place"), ("id", &summer)]),
        dict(&[("op", "update"), ("id", &peas), ("title", "Sweet peas")]),
        dict(&[("op", "place"), ("id", &peas)]),
        // House first among Home's projects.
        dict(&[("op", "place"), ("id", &house)]),
    ])
    .unwrap();
    assert_eq!(headings(&garden), ["High summer", "Spring"]);
    let titles: Vec<String> = checklist().into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["Sweet peas", "Beans"]);
    let order: Vec<String> =
        f.db.list_projects()
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect();
    assert_eq!(order, [house.clone(), garden.clone()]);
    f.apply(vec![dict(&[
        ("op", "place"),
        ("id", &beans),
        ("after", &peas),
    ])])
    .unwrap();

    // A heading moves with its tasks, last in its new project.
    f.apply(vec![dict(&[
        ("op", "move"),
        ("id", &summer),
        ("to", &format!("project:{house}")),
    ])])
    .unwrap();
    assert_eq!(headings(&garden), ["Spring"]);
    assert_eq!(headings(&house), ["High summer"]);
    let t = f.get(&sow);
    assert_eq!(t.project_id.as_deref(), Some(house.as_str()));
    assert_eq!(t.heading_id.as_deref(), Some(summer.as_str()));

    // What a heading, checklist item or project doesn't have is refused.
    for (change, says) in [
        (
            dict(&[("op", "update"), ("id", &spring), ("notes", "No")]),
            "a heading has no \"notes\"",
        ),
        (
            dict(&[("op", "update"), ("id", &beans), ("when", "today")]),
            "a checklist item has no \"when\"",
        ),
        (
            dict(&[("op", "update"), ("id", &garden), ("reminder", "9am")]),
            "a project has no \"reminder\"",
        ),
        (
            dict(&[("op", "place"), ("id", &spring), ("view", "today")]),
            "\"view\" is for tasks",
        ),
        (dict(&[("op", "place"), ("id", &sow)]), "needs the \"view\""),
        (
            dict(&[("op", "move"), ("id", &spring), ("to", "inbox")]),
            "a heading moves to \"project:<id>\"",
        ),
        (
            dict(&[("op", "tag"), ("id", &spring), ("tag", "errand")]),
            "tag does not apply to heading",
        ),
        (
            dict(&[("op", "trash"), ("id", &beans)]),
            "trash does not apply to checklist item",
        ),
    ] {
        let refused = f.apply(vec![change]);
        let message = named(error(refused), "InvalidChange");
        assert!(message.contains(says), "{message:?} should say {says:?}");
    }
    // Into a project that is not there.
    let missing = f.apply(vec![dict(&[
        ("op", "move"),
        ("id", &spring),
        ("to", "project:no-such-project"),
    ])]);
    named(error(missing), "NotFound");
}

#[test]
fn this_evening_is_ordered_within_today() {
    let f = fixture();
    let made = f
        .apply(
            ["Cook", "Read", "Walk"]
                .iter()
                .map(|title| dict(&[("op", "create_task"), ("title", title), ("when", "evening")]))
                .collect(),
        )
        .unwrap();
    let [cook, read, walk] = [0, 1, 2].map(|i| id_of(&made, i));
    f.apply(vec![
        dict(&[("op", "place"), ("id", &walk), ("view", "today")]),
        dict(&[
            ("op", "place"),
            ("id", &cook),
            ("view", "today"),
            ("after", &read),
        ]),
    ])
    .unwrap();
    let evening: Vec<String> = f
        .view("today")
        .1
        .into_iter()
        .filter(|i| i.section.as_deref() == Some("evening"))
        .map(|i| i.id)
        .collect();
    assert_eq!(evening, [walk, read, cook]);
}

#[test]
fn areas_are_made_renamed_tagged_and_ordered_with_the_areas_permission() {
    let f = fixture();
    let token = |name: &str, permissions: &[Permission]| {
        f.clients
            .add(name, Permissions::of(permissions))
            .unwrap()
            .as_str()
            .to_owned()
    };
    // Areas alone: no Read, no Organise.
    let keeper = token("keeper", &[Permission::Areas]);
    let organiser = token("organiser", &[Permission::Organise]);
    let creator = token("creator", &[Permission::Create]);
    let made = f
        .apply_as(
            &keeper,
            vec![
                with(
                    dict(&[("op", "create_area"), ("title", "Home")]),
                    "tags",
                    strings(&["Family", "errand"]),
                ),
                dict(&[("op", "create_area"), ("title", "Work")]),
            ],
            Dict::new(),
        )
        .unwrap();
    let (home, work) = (id_of(&made, 0), id_of(&made, 1));
    let tags = |id: &str| -> Vec<String> {
        f.db.tags_of(Tagged::Area(id))
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    assert_eq!(tags(&home), ["errand", "Family"], "a new tag is made");
    f.apply_as(
        &keeper,
        vec![
            dict(&[("op", "rename_area"), ("id", &home), ("title", "House")]),
            dict(&[("op", "untag"), ("id", &home), ("tag", "Family")]),
            dict(&[("op", "tag"), ("id", &work), ("tag", "errand")]),
            dict(&[("op", "place"), ("id", &work)]),
        ],
        Dict::new(),
    )
    .unwrap();
    let areas: Vec<String> =
        f.db.list_areas()
            .unwrap()
            .into_iter()
            .map(|a| a.title)
            .collect();
    assert_eq!(areas, ["Work", "House"], "Work placed first, Home renamed");
    assert_eq!(tags(&home), ["errand"]);
    assert_eq!(tags(&work), ["errand"]);
    let order = || -> Vec<String> {
        f.db.list_areas()
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect()
    };
    let placed = f.apply_as(
        &keeper,
        vec![dict(&[("op", "place"), ("id", &work), ("after", &home)])],
        Dict::new(),
    );
    placed.unwrap();
    assert_eq!(order(), [home.clone(), work.clone()]);
    let area_view = f.apply_as(
        &keeper,
        vec![dict(&[("op", "place"), ("id", &work), ("view", "today")])],
        Dict::new(),
    );
    assert!(named(error(area_view), "InvalidChange").contains("\"view\" is for tasks"));

    // Organise changes other items, never an area; Areas only areas.
    let task = id_of(
        &f.apply(vec![dict(&[("op", "create_task"), ("title", "Call")])])
            .unwrap(),
        0,
    );
    f.apply_as(
        &organiser,
        vec![dict(&[("op", "tag"), ("id", &task), ("tag", "errand")])],
        Dict::new(),
    )
    .unwrap();
    let before = f.everything();
    let refused: [(&str, Dict, &str); 6] = [
        (
            &organiser,
            dict(&[("op", "tag"), ("id", &home), ("tag", "errand")]),
            "change 0: organiser does not have the Areas permission",
        ),
        (
            &organiser,
            dict(&[("op", "place"), ("id", &home)]),
            "change 0: organiser does not have the Areas permission",
        ),
        (
            &organiser,
            dict(&[("op", "rename_area"), ("id", &home), ("title", "No")]),
            "change 0: organiser does not have the Areas permission",
        ),
        (
            &keeper,
            dict(&[("op", "untag"), ("id", &task), ("tag", "errand")]),
            "change 0: keeper does not have the Organise permission",
        ),
        (
            &keeper,
            dict(&[("op", "place"), ("id", &task), ("view", "inbox")]),
            "change 0: keeper does not have the Organise permission",
        ),
        // Neither: refused before the batch looks for the item, so a
        // client can't learn what exists.
        (
            &creator,
            dict(&[("op", "tag"), ("id", "no-such-item"), ("tag", "errand")]),
            "change 0: creator does not have the Organise or Areas permission",
        ),
    ];
    for (token, change, says) in refused {
        let why = named(
            error(f.apply_as(token, vec![change], Dict::new())),
            "PermissionDenied",
        );
        assert_eq!(why, says);
    }
    assert_eq!(f.everything(), before);
    assert_eq!(f.db.tags_of(Tagged::Area(&home)).unwrap().len(), 1);
}
