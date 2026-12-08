//! `ApplyAndView` (#210): a batch, and a view as it leaves it, read in the
//! batch's own transaction. A preview runs the batch as `Apply` would and
//! returns the view it would give, then keeps nothing: no change, no
//! record, no reload of the window, and with sync on no record to send.

mod common;

use common::*;
use jiff::civil::date;
use matters_automation::{Item, Permission, Permissions};
use matters_core::{Database, Schedule, Task};
use zbus::OwnedVariant;

/// Today with two daytime tasks and one evening task, and a task in the
/// Inbox, in that order. Sync needs UUIDs.
fn planned_day(f: &Fixture) -> [String; 4] {
    let ids = [11, 12, 13, 14].map(uuid);
    for (i, (id, title)) in ids
        .iter()
        .zip(["Day", "Later", "Evening", "Inbox"])
        .enumerate()
    {
        f.db.create_task(&Task::new(id, title, i as f64)).unwrap();
    }
    for (id, evening) in [(&ids[0], false), (&ids[1], false), (&ids[2], true)] {
        f.db.set_task_schedule(id, &Schedule::Today { evening }, TODAY)
            .unwrap();
    }
    ids
}

/// A plan for that day: the Inbox task first on Today, the evening task
/// moved to tomorrow, a reminder for the second daytime task, and the
/// first daytime task after the new one.
fn plan(ids: &[String; 4]) -> Vec<Dict> {
    let [day1, day2, evening, inbox] = ids;
    vec![
        dict(&[("op", "update"), ("id", evening), ("when", "tomorrow")]),
        dict(&[("op", "update"), ("id", inbox), ("when", "today")]),
        dict(&[("op", "update"), ("id", day2), ("reminder", "9:30")]),
        dict(&[("op", "place"), ("id", inbox), ("view", "today")]),
        dict(&[
            ("op", "place"),
            ("id", day1),
            ("view", "today"),
            ("after", inbox),
        ]),
    ]
}

fn read_at(revision: &str) -> Dict {
    dict(&[("view", "today"), ("revision", revision)])
}

fn preview(mut options: Dict) -> Dict {
    options.insert("preview".into(), OwnedVariant::from(true));
    options
}

fn tasks(items: &[Item]) -> Vec<(String, Option<String>)> {
    items
        .iter()
        .filter(|i| i.kind == "task")
        .map(|i| (i.id.clone(), i.section.clone()))
        .collect()
}

#[test]
fn a_preview_gives_the_view_the_batch_gives_and_keeps_nothing() {
    let f = fixture();
    let ids = planned_day(&f);
    let (revision, _) = f.view("today");
    let before = f.everything();

    let (results, previewed_revision, previewed) = f
        .apply_and_view_as(&f.all, plan(&ids), preview(read_at(&revision)), "today")
        .unwrap();
    assert_eq!(results.len(), 5, "one answer per change");
    assert_eq!(
        tasks(&previewed),
        [
            (ids[3].clone(), None),
            (ids[0].clone(), None),
            (ids[1].clone(), None)
        ],
        "the Inbox task first, then the first daytime task; the evening one gone"
    );
    let reminded = previewed.iter().find(|i| i.id == ids[1]).unwrap();
    assert_eq!(reminded.reminder.as_deref(), Some("09:30"));
    assert_eq!(f.everything(), before, "a preview changes nothing");
    assert_eq!(f.changes(), 0, "nor reloads the window");
    assert!(
        f.db.outside_actions().unwrap().is_empty(),
        "nor is recorded"
    );

    // The same batch on the same revision gives exactly what was previewed.
    let (_, applied_revision, applied) = f
        .apply_and_view_as(&f.all, plan(&ids), read_at(&revision), "today")
        .unwrap();
    assert_eq!(
        (&applied_revision, &applied),
        (&previewed_revision, &previewed)
    );
    assert_eq!(f.view("today"), (applied_revision, applied));
    let evening = f.db.get_task(&ids[2]).unwrap().unwrap();
    assert_eq!(evening.start_date, Some(date(2026, 11, 23)));

    // The window is told at once, and the plan is one action to undo.
    assert_eq!(f.changes(), 1);
    let undone = f.db.undo_outside_action(f.last_action(), TODAY).unwrap();
    assert_eq!(undone.left, []);
    assert_eq!(f.everything(), before, "undone in one step, order included");
}

#[test]
fn with_sync_on_a_preview_leaves_nothing_to_send_and_the_engine_agrees() {
    let db = Database::open_in_memory().unwrap();
    db.enable_sync().unwrap();
    let f = fixture_on(db);
    let ids = planned_day(&f);
    let journal = || -> i64 {
        f.db.with_conn(|c| Ok(c.query_row("SELECT COUNT(*) FROM sync_journal", [], |r| r.get(0))?))
            .unwrap()
    };
    let (revision, _) = f.view("today");
    let records = journal();
    let (_, _, previewed) = f
        .apply_and_view_as(&f.all, plan(&ids), preview(read_at(&revision)), "today")
        .unwrap();
    assert_eq!(journal(), records, "a preview records nothing for sync");
    f.db.verify_rows_match_engine().unwrap();

    let (_, _, applied) = f
        .apply_and_view_as(&f.all, plan(&ids), read_at(&revision), "today")
        .unwrap();
    assert_eq!(applied, previewed);
    assert_eq!(journal(), records + 1, "one plan, one record");
    f.db.verify_rows_match_engine().unwrap();
}

#[test]
fn a_stale_or_refused_plan_changes_nothing_previewed_or_not() {
    let f = fixture();
    let ids = planned_day(&f);
    let (revision, _) = f.view("today");
    let mut refused = plan(&ids);
    refused.push(dict(&[
        ("op", "update"),
        ("id", &ids[0]),
        ("when", "fri 9am"),
    ]));
    let before = f.everything();
    for options in [read_at(&revision), preview(read_at(&revision))] {
        let why = named(
            error(f.apply_and_view_as(&f.all, refused.clone(), options, "today")),
            "InvalidChange",
        );
        assert!(why.starts_with("change 5: When \"fri 9am\""), "{why}");
    }
    // Today changes under the plan: it is refused, preview or not.
    f.db.set_task_schedule(&ids[3], &Schedule::Today { evening: false }, TODAY)
        .unwrap();
    let before = {
        assert_ne!(f.everything(), before);
        f.everything()
    };
    for options in [read_at(&revision), preview(read_at(&revision))] {
        named(
            error(f.apply_and_view_as(&f.all, plan(&ids), options, "today")),
            "StaleRevision",
        );
    }
    assert_eq!(f.everything(), before);
    assert_eq!(f.changes(), 0);
    assert!(f.db.outside_actions().unwrap().is_empty());
}

#[test]
fn apply_and_view_needs_read_and_each_change_s_permission() {
    let f = fixture();
    let ids = planned_day(&f);
    let reader = f
        .clients
        .add("reader", Permissions::of(&[Permission::Read]))
        .unwrap();
    let organiser = f
        .clients
        .add("organiser", Permissions::of(&[Permission::Organise]))
        .unwrap();
    let before = f.everything();
    for (token, needs) in [(reader.as_str(), "Organise"), (organiser.as_str(), "Read")] {
        for options in [Dict::new(), preview(Dict::new())] {
            let why = named(
                error(f.apply_and_view_as(token, plan(&ids), options, "today")),
                "PermissionDenied",
            );
            assert!(why.contains(&format!("the {needs} permission")), "{why}");
        }
    }
    assert_eq!(f.everything(), before);
}

#[test]
fn preview_is_apply_and_view_s_option_and_takes_no_request() {
    let f = fixture();
    let ids = planned_day(&f);
    let before = f.everything();
    let cases: [(Dict, &str, &str); 4] = [
        (preview(Dict::new()), "", "ApplyAndView's"),
        (
            preview(dict(&[("request", "r1")])),
            "today",
            "takes no \"request\"",
        ),
        (
            with(
                Dict::new(),
                "preview",
                OwnedVariant::from(zbus::Str::from("yes")),
            ),
            "today",
            "must be a boolean",
        ),
        (Dict::new(), "tomorrow", "is not a view"),
    ];
    for (options, view, says) in cases {
        let result = match view {
            "" => f.apply_as(&f.all, plan(&ids), options).map(|_| ()),
            view => f
                .apply_and_view_as(&f.all, plan(&ids), options, view)
                .map(|_| ()),
        };
        let why = named(error(result), "InvalidArgument");
        assert!(why.contains(says), "{why}");
    }
    assert_eq!(f.everything(), before);
}

#[test]
fn a_retried_request_gives_the_view_as_it_is_and_records_nothing_more() {
    let f = fixture();
    let ids = planned_day(&f);
    let request = || dict(&[("request", "plan-1")]);
    let (first, _, after) = f
        .apply_and_view_as(&f.all, plan(&ids), request(), "today")
        .unwrap();
    let (again, revision, view) = f
        .apply_and_view_as(&f.all, plan(&ids), request(), "today")
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(view, after);
    assert_eq!(f.view("today"), (revision, view));
    assert_eq!(f.db.outside_actions().unwrap().len(), 1);
    assert_eq!(f.changed.lock().unwrap().last(), Some(&None));
}
