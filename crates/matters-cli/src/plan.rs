//! `plan_today` (#210): a plan for the day as one batch. The plan sets what
//! is on Today and This Evening and in what order, what moves to another
//! day, to Someday or to no date, and the reminders. It becomes `Apply`
//! changes the organising tools already make (#207), so the app parses
//! the dates, applies the window's rules, and refuses the whole plan if
//! one part of it is refused.
//!
//! Calendar events are context the plan is read with, never part of it,
//! and the plan only schedules and orders: completing, editing, filing
//! and trashing stay with their own tools.

use std::collections::BTreeSet;

use matters_automation::Item;
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

use crate::create::{change, nothing};
use crate::organise::Batch;
use crate::output::ItemOut;

/// A task leaving Today.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Move {
    /// The task's ID.
    pub id: String,
    /// Where it goes, as typed in the When field: a later day such as
    /// `tomorrow`, `fri`, `in 3 days` or `2026-12-01`; `someday`; or
    /// `anytime`, for no date.
    pub to: String,
}

/// A reminder to set or clear.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reminder {
    /// The task's ID.
    pub id: String,
    /// A time such as `9:30`, `9pm` or `noon`, or `none` to clear it. A
    /// task with no date is scheduled for today, as in the window.
    pub at: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanToday {
    /// Today's `revision`, as `show_view` gave it. If Today has changed
    /// since, nothing changes: read it again and plan afresh.
    pub revision: String,
    /// Today's tasks, outside This Evening, in the order to do them. The
    /// tasks listed come first, in this order; Today's tasks left out stay
    /// on Today, after them, in their own order. A task not on Today yet,
    /// or in This Evening, is brought in.
    #[serde(default)]
    pub today: Vec<String>,
    /// This Evening's tasks, in order, as `today` is ordered. A task not
    /// in This Evening yet is brought in.
    #[serde(default)]
    pub evening: Vec<String>,
    /// Tasks leaving Today, each to another day, to Someday or to no date.
    #[serde(default)]
    pub moves: Vec<Move>,
    /// Reminders to set or clear.
    #[serde(default)]
    pub reminders: Vec<Reminder>,
    /// `false` to preview: the Today the plan would give, with nothing
    /// changed. `true` to make the plan, as one step the user can undo.
    pub apply: bool,
}

/// What `plan_today` gives back.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct PlannedOut {
    /// Whether the plan was made (`apply: true`) or only previewed.
    pub applied: bool,
    /// The revision Today has once the plan is made. After a preview,
    /// make the plan with the revision it was built from, not this one.
    pub revision: String,
    /// Today as the plan leaves it, in the order the window lists it, as
    /// `show_view` gives it.
    pub items: Vec<ItemOut>,
}

/// Today's tasks by section, as the interface lists them.
#[derive(Debug, Default, PartialEq)]
pub struct Sections {
    pub day: Vec<String>,
    pub evening: Vec<String>,
}

impl Sections {
    pub fn of(items: &[Item]) -> Sections {
        let mut sections = Sections::default();
        for item in items.iter().filter(|i| i.kind == "task") {
            match item.section.as_deref() {
                Some("evening") => sections.evening.push(item.id.clone()),
                _ => sections.day.push(item.id.clone()),
            }
        }
        sections
    }

    fn holds(&self, id: &str) -> bool {
        self.day.iter().chain(&self.evening).any(|i| i == id)
    }
}

/// The plan's changes, given Today's sections as they are: first the
/// moves out, then each task brought into its section, then the
/// reminders, and last the order, so each section is ordered as the plan
/// leaves it. A task already in its section keeps its date, so an overdue
/// one stays overdue.
pub fn plan_changes(plan: &PlanToday, now: &Sections) -> Result<Batch, String> {
    if plan.today.is_empty()
        && plan.evening.is_empty()
        && plan.moves.is_empty()
        && plan.reminders.is_empty()
    {
        nothing("change to Today")?;
    }
    let mut placed: Vec<(String, &str)> = Vec::new();
    let mut once = |id: &str, part: &'static str| match placed.iter().find(|(i, _)| i == id) {
        Some((_, first)) => Err(format!("{id} is in both `{first}` and `{part}`")),
        None => {
            placed.push((id.to_owned(), part));
            Ok(())
        }
    };
    for id in &plan.today {
        once(id, "today")?;
    }
    for id in &plan.evening {
        once(id, "evening")?;
    }
    for m in &plan.moves {
        once(&m.id, "moves")?;
    }
    let mut reminded = BTreeSet::new();
    for r in &plan.reminders {
        if !reminded.insert(&r.id) {
            return Err(format!("{} is in `reminders` twice", r.id));
        }
    }

    let mut batch = Batch::default();
    for (i, m) in plan.moves.iter().enumerate() {
        batch.push(
            &format!("moves[{i}] ({})", m.id),
            change("update", &[("id", Some(&m.id)), ("when", Some(&m.to))]),
        );
    }
    let sections = [
        ("today", &plan.today, &now.day, "today"),
        ("evening", &plan.evening, &now.evening, "this evening"),
    ];
    for (part, ids, there, when) in sections {
        let when = when.to_owned();
        for (i, id) in ids.iter().enumerate() {
            if !there.contains(id) {
                batch.push(
                    &format!("{part}[{i}] ({id})"),
                    change("update", &[("id", Some(id)), ("when", Some(&when))]),
                );
            }
        }
    }
    for (i, r) in plan.reminders.iter().enumerate() {
        batch.push(
            &format!("reminders[{i}] ({})", r.id),
            change("update", &[("id", Some(&r.id)), ("reminder", Some(&r.at))]),
        );
    }
    let today = "today".to_owned();
    for (part, ids, _, _) in sections {
        let mut after: Option<&String> = None;
        for (i, id) in ids.iter().enumerate() {
            batch.push(
                &format!("{part}[{i}] ({id})"),
                change(
                    "place",
                    &[("id", Some(id)), ("view", Some(&today)), ("after", after)],
                ),
            );
            after = Some(id);
        }
    }
    Ok(batch)
}

/// Whether Today, as the plan would leave it, is what the plan asks for:
/// every task moved has left it, and each section starts with the tasks
/// listed for it, in order. A move to a day that is today (`2026-12-08`
/// typed on that day) is a plan to keep the task, which `today` says.
pub fn check(plan: &PlanToday, after: &Sections) -> Result<(), String> {
    for (i, m) in plan.moves.iter().enumerate() {
        if after.holds(&m.id) {
            return Err(format!(
                "moves[{i}] ({}): {:?} keeps it on Today; to keep it there, list it in \
                 `today` or `evening`. Nothing was changed.",
                m.id, m.to
            ));
        }
    }
    for (part, ids, section) in [
        ("today", &plan.today, &after.day),
        ("evening", &plan.evening, &after.evening),
    ] {
        if !section.starts_with(ids) {
            return Err(format!(
                "Matters would not list `{part}` in the order given; it would list {section:?}. \
                 Nothing was changed."
            ));
        }
    }
    Ok(())
}

/// The plan's answer, from what `ApplyAndView` gave.
pub fn planned(applied: bool, revision: String, items: Vec<Item>) -> PlannedOut {
    PlannedOut {
        applied,
        revision,
        items: items.into_iter().map(ItemOut::from).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::Variant;

    fn plan(today: &[&str], evening: &[&str], moves: &[(&str, &str)]) -> PlanToday {
        PlanToday {
            revision: "r".into(),
            today: today.iter().map(|s| s.to_string()).collect(),
            evening: evening.iter().map(|s| s.to_string()).collect(),
            moves: moves
                .iter()
                .map(|(id, to)| Move {
                    id: id.to_string(),
                    to: to.to_string(),
                })
                .collect(),
            reminders: Vec::new(),
            apply: false,
        }
    }

    fn sections(day: &[&str], evening: &[&str]) -> Sections {
        Sections {
            day: day.iter().map(|s| s.to_string()).collect(),
            evening: evening.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn text(batch: &Batch, i: usize, key: &str) -> Option<String> {
        batch.changes[i].get(key).map(|v| match v {
            Variant::Str(s) => s.to_string(),
            other => format!("{other:?}"),
        })
    }

    #[test]
    fn moves_come_first_then_what_comes_in_then_reminders_then_the_order() {
        let mut p = plan(&["a", "b"], &["c"], &[("d", "tomorrow")]);
        p.reminders.push(Reminder {
            id: "a".into(),
            at: "9:30".into(),
        });
        // `a` is on Today already; `b` is in This Evening; `c` isn't on it.
        let batch = plan_changes(&p, &sections(&["a", "d"], &["b"])).unwrap();
        let summary: Vec<String> = (0..batch.changes.len())
            .map(|i| {
                format!(
                    "{} {} {}",
                    text(&batch, i, "op").unwrap(),
                    batch.items[i],
                    text(&batch, i, "when")
                        .or(text(&batch, i, "reminder"))
                        .or(text(&batch, i, "after"))
                        .unwrap_or_default()
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                "update moves[0] (d) tomorrow",
                "update today[1] (b) today",
                "update evening[0] (c) this evening",
                "update reminders[0] (a) 9:30",
                "place today[0] (a) ",
                "place today[1] (b) a",
                "place evening[0] (c) ",
            ]
        );
        assert!((4..7).all(|i| text(&batch, i, "view").as_deref() == Some("today")));
    }

    #[test]
    fn a_task_in_two_parts_of_a_plan_or_an_empty_plan_is_refused() {
        let now = Sections::default();
        let both = plan_changes(&plan(&["a"], &["a"], &[]), &now).unwrap_err();
        assert_eq!(both, "a is in both `today` and `evening`");
        let moved = plan_changes(&plan(&["a"], &[], &[("a", "fri")]), &now).unwrap_err();
        assert_eq!(moved, "a is in both `today` and `moves`");
        let mut twice = plan(&[], &[], &[]);
        for at in ["9am", "none"] {
            twice.reminders.push(Reminder {
                id: "a".into(),
                at: at.into(),
            });
        }
        assert!(plan_changes(&twice, &now).unwrap_err().contains("twice"));
        assert!(plan_changes(&plan(&[], &[], &[]), &now).is_err());
    }

    #[test]
    fn a_plan_whose_result_differs_from_what_it_asks_is_refused() {
        let p = plan(&["a", "b"], &["c"], &[("d", "2026-12-08")]);
        assert!(check(&p, &sections(&["a", "b", "x"], &["c"])).is_ok());
        let kept = check(&p, &sections(&["a", "b", "d"], &["c"])).unwrap_err();
        assert!(kept.starts_with("moves[0] (d): \"2026-12-08\" keeps it on Today"));
        let order = check(&p, &sections(&["b", "a"], &["c"])).unwrap_err();
        assert!(order.contains("`today` in the order given"), "{order}");
        assert!(check(&p, &sections(&["a", "b"], &[])).is_err());
    }
}
