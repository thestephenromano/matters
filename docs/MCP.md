# Matters for agents: `matters mcp`

`matters mcp` is an MCP server. With it, an MCP client such as Claude Desktop or Claude Code can do the following, whether Matters is running or closed:
- read every Matters view, find items and read them;
- if the user allows it, add tasks, projects and headings ([#206](https://github.com/thestephenromano/matters/issues/206));
- if the user allows it, change, complete, reschedule, move and reorder tasks, projects, headings and checklist items ([#207](https://github.com/thestephenromano/matters/issues/207));
- if the user allows it, plan the day in one call ([#210](https://github.com/thestephenromano/matters/issues/210));
- if the user allows it, add, rename, tag and order areas ([#208](https://github.com/thestephenromano/matters/issues/208));
- if the user allows it, move tasks, projects and areas to the Trash and put them back, and delete headings and checklist items ([#209](https://github.com/thestephenromano/matters/issues/209)). No tool empties the Trash.

How it was chosen is recorded on [#205](https://github.com/thestephenromano/matters/issues/205):
- **Implementation:** the official Rust SDK, `rmcp`.
- **Protocol versions:** 2025-06-18, 2025-11-25 and 2026-07-28.
- **Transport:** stdio only. The MCP client starts `matters mcp` as a child process, and it listens on no port.

Each tool call becomes a call on the app's automation interface ([AUTOMATION.md](AUTOMATION.md)), made with the client's own token. The app checks the token and the client's permissions on every call, so skipping `matters mcp` gets a caller nothing extra.

## Setting it up

1. **Allow the client in Matters.**
   - In Preferences → Manage Agents and Tools…, allow a new client and name it after the agent, for example "Claude Code".
   - Copy its token. It is shown once.
   - A new client has Read only, which is all the reading tools need. To let it add tasks, projects and headings, also give it Create. To let it change what is there, give it Organise. To let it manage areas, give it Areas. To let it use the Trash, give it Trash.
2. **Give the MCP client the command and the token.**
   - The token goes in `MATTERS_TOKEN` in the MCP client's configuration, as in the examples below.
   - Built from source, the command is `matters mcp`, with `matters` (from `cargo build --release -p matters-cli`) on your `PATH`.
   - With the Flatpak, the command is `flatpak run --command=matters io.github.thestephenromano.Matters mcp`.

**Claude Code:**

```sh
claude mcp add matters --env MATTERS_TOKEN=matters1_… -- matters mcp
```

With the Flatpak:

```sh
claude mcp add matters --env MATTERS_TOKEN=matters1_… -- \
    flatpak run --command=matters io.github.thestephenromano.Matters mcp
```

This adds Matters for the current project. To have it in every project, add `--scope user`.

**Claude Desktop**, and other clients that use the same format. In the configuration file (in Claude Desktop, Settings → Developer → Edit Config):

```json
{
  "mcpServers": {
    "matters": {
      "command": "matters",
      "args": ["mcp"],
      "env": { "MATTERS_TOKEN": "matters1_…" }
    }
  }
}
```

With the Flatpak, use `"command": "flatpak"` and `"args": ["run", "--command=matters", "io.github.thestephenromano.Matters", "mcp"]`.

**Keeping the token safe.** Anyone with the token can use Matters as that client, with its permissions. Keep it out of shared or committed configuration. If it leaks, reset or revoke the client in the same preferences page. A revoked client is refused on its next call.

## Tools

Every tool returns structured results with an output schema. The same result as JSON text goes in the result's text content, for clients that don't read structured results.

### Reading

These need Read. Each declares MCP's read-only hint and is idempotent.

| Tool | Arguments | Returns |
|---|---|---|
| `show_view` | `view`: `inbox`, `today`, `upcoming`, `anytime`, `someday`, `logbook`, `trash`, `project` or `area`; `id` for a project or area; optional `tag` | The view's items in the window's order, and its `revision`. Today also gives `calendar`. |
| `find` | `query` | Open tasks, projects and areas whose title or notes contain the text, as Quick Find lists them |
| `get` | `id` | One task, project or area, with its place (below) |

What each view holds:
- **Today:** today's calendar events first, then the projects due, today's tasks, and This Evening's (`section: "evening"`).
- **Upcoming:** each item has its day as `section`.
- **Logbook:** the 500 most recently finished tasks, with the finished projects among them.

A `tag` narrows a view as the window's tag filter does. Tags nested under it count, and so do a task's project's and area's tags. Calendar events have no tags, so a narrowed Today has none.

**Calendar events.** Today's `calendar` is `{ "read": true }` when its events were read. Otherwise it is `{ "read": false, "why": … }`, and Today lists no events, which doesn't mean the day is free. The events are the window's own: the calendars the user shows in Matters.

**Dates** mean what they mean in the window:
- days are ISO 8601 (`2026-11-30`);
- reminders are `HH:MM`;
- event times are local `YYYY-MM-DDTHH:MM`;
- `completed_at` is milliseconds since the Unix epoch.

A task scheduled for a day is in Today from that day. One with a past `start_date` is still in Today.

**Place.** `get` on a task adds:
- `lists`: the views that list it. Today and Anytime can both. A task in a trashed project is in none.
- `repeat` and `repeat_paused`, for a repeating task: its rule, in the form `update_tasks` takes it, and whether it is paused.
- under `user_content`, the titles of its project, area and heading, and its checklist, each item with its `id`.

`get` on a project adds its area's title, its tags, and under `user_content` its `headings`, each with its `id`. Empty headings show only here: no view lists them.

**Revision.** A view's `revision` changes whenever anything in the view changes, and only then. The tools that change existing items take it (below), so a plan built from an out-of-date view is refused.

### Adding

These need Create. They declare that they are neither read-only nor destructive: they add, and change nothing that exists. Each takes a list of items, and adds all of a call's items together, as one batch:
- every item is added, or, if any is refused, none is;
- the window shows them at once, with a notice naming the client;
- the user can undo them as one step, from that notice or later from the client's History… in preferences.

| Tool | Each item | Returns |
|---|---|---|
| `add_task` (`tasks`) | `title`; optional `notes`, `when`, `deadline`, `reminder`, `repeat`, `tags`, `checklist`, and a place: `area_id`, or `project_id` with an optional `heading_id`. Without a place the task goes to the Inbox. | `ids`, one per task, in order |
| `add_project` (`projects`) | `title`; optional `notes`, `area_id`, `when`, `deadline`, `tags`, and `headings`: its first headings' titles | `projects`: each one's `id` and its `heading_ids` |
| `add_heading` (`headings`) | `project_id`, `title`. A heading goes at the end of its project. | `ids`, one per heading |

IDs come from the reading tools. A place that doesn't exist, or is in the Trash, is refused with `NotFound`, and so is a heading of another project.

**Typed fields** are read as the window reads them:
- `when`: `today`, `this evening`, `someday`, a date (`2026-12-01`) or a phrase (`tomorrow`, `fri`, `in 3 days`).
- `deadline`: the same days.
- `reminder`: a time such as `9:30`, `9pm` or `noon`. A task with no date is scheduled for today, as in the window.

What the window would refuse is refused with its words, for example `When "fri 9am": Not a date` or `reminder "teatime": Not a time`. A numeric date that reads as different days month first and day first (`3/4`) is also refused: the server has no locale to settle it, so use `YYYY-MM-DD`.

**Repeats.** `repeat` has:
- `frequency`, one of:
  - `{ "kind": "daily" }`;
  - `{ "kind": "weekly", "days": [1, 4] }`, with days 1 (Monday) to 7;
  - `{ "kind": "monthly_on_day", "day": 15 }`, with -1 for the last day;
  - `{ "kind": "monthly_on_weekday", "nth": 2, "weekday": 2 }`, with `nth` -1 for the last;
  - `{ "kind": "yearly", "month": 3, "day": 1 }`;
- optionally `every` (1 to 999, default 1), `after_completion`, `until` (a day) and `count` (how many times in all).

The rule starts on the task's date, or today. It is checked as the window's repeat editor checks it.

**Tags** are matched to existing tags whatever their case. A name no tag has yet makes a new tag. Undoing the call leaves that tag.

**Misspelt keys** are refused before Matters is called, so a misspelt field is never quietly dropped.

### Changing what is there

These need Organise. Each takes a list of items and changes them all together, as one batch, like the adding tools: all or nothing, shown at once, and undone in one step. Each follows the window's rules for the same action.

| Tool | Each item | Hints |
|---|---|---|
| `update_tasks` (`tasks`) | `id`; any of `title`, `notes`, `when`, `deadline`, `reminder`, `repeat`, `end_repeat`, `repeat_paused`, `move_to`, `add_tags`, `remove_tags`, `add_checklist`, and `status`: `completed` or `open` | not destructive |
| `cancel_tasks` (`ids`) | A task's ID | destructive, idempotent |
| `update_projects` (`projects`) | `id`; any of `title`, `notes`, `when`, `deadline`, `add_tags`, `remove_tags`, `move_to` (`{ "place": "area", "id": … }` or `{ "place": "none" }`), and `status`: `open` to reopen | not destructive |
| `finish_projects` (`projects`) | `id`, `finish` (`complete` or `cancel`) and `open_tasks` (`complete` or `cancel`), as the window asks what to do with them | destructive |
| `update_headings` (`headings`) | `id`; `title`, `project_id` to move it with its tasks to the end of that project, or both | not destructive |
| `update_checklist_items` (`items`) | `id`; `title`, `done`, or both | not destructive, idempotent |
| `reorder` | `ids` of one kind, in order; `view` for tasks (`inbox`, `today`, `project:<id>` or `area:<id>`); optional `after`, the item the first follows. Ordering areas needs Areas rather than Organise. | not destructive, idempotent |

Canceling tasks and finishing projects close work the user meant to do, so they declare MCP's destructive hint and a client asks before running them. Everything else can be seen and changed straight back in the window.

Each tool returns `items`, how many it was given. `update_tasks` also returns `checklist_added`: for each task given `add_checklist`, the new items' IDs.

**The window's rules.** In `update_tasks`:
- `reminder` dates an undated task today, and `none` clears it;
- `when` takes `anytime` for no date, and `deadline` takes `none`;
- `move_to` is `{ "place": "inbox" }`, `{ "place": "area", "id": … }` or `{ "place": "project", "id": …, "heading_id": … }`;
- `repeat` replaces the rule, keeping its pause unless `repeat_paused` is given; `end_repeat` stops it repeating;
- `add_tags` takes existing tags only, so a misspelt name never makes a tag on the user's items;
- a repeating task, completed, makes its next occurrence, which undoing leaves as the window does.

In `reorder`, Today's tasks and This Evening's are each ordered within their own section; `update_tasks` with `when` moves a task between them. A project is ordered among its area's projects, an area among the sidebar's areas, a heading in its project and a checklist item in its task.

**Planning from a view.** Each tool takes `if_unchanged`: the `view` and `revision` `show_view` gave. If the view changed since, nothing changes and the call is refused with `StaleRevision`: read the view again and plan afresh.

**A refused item** names itself in the error, as `tasks[1] (<id>): …`, and nothing of the call changes.

### Areas

These need Areas (#208). Like the other tools, each call's items change together, as one step the user can undo, and the hints are neither read-only nor destructive.

| Tool | Each item | Returns |
|---|---|---|
| `add_area` (`areas`) | `title`; optional `tags`, matched to existing tags whatever their case, a new name making a new tag. An area goes last in the sidebar. | `ids`, one per area |
| `update_areas` (`areas`) | `id`; any of `title`, `add_tags` (existing tags only) and `remove_tags`; optional `if_unchanged` | `items` |

`reorder` orders areas, with Areas. `update_projects` with `move_to` files a project in an area or takes it out of one; that changes the project, so it needs Organise, as `update_tasks` with `move_to` does for a task. The Links client never changes areas, whatever it was allowed. Areas go to the Trash with `trash_items`, below, which needs Areas too.

### The Trash

These need Trash (#209), and declare MCP's destructive hint, so the MCP client asks the user before running them. They are the window's own recoverable actions. Each call's items change together, as one step the user can undo, and each takes `if_unchanged`.

| Tool | Each item |
|---|---|
| `trash_items` (`ids`) | A task, project or area. A project goes with its headings and tasks, an area with its projects and tasks. An area needs Areas too. |
| `put_back_items` (`ids`) | A task, project or area in the Trash. It goes back exactly where it was, with what went with it; what was trashed on its own before stays in the Trash. |
| `delete_headings` (`ids`) | A heading. Its tasks stay in the project, above the headings. Undoing the call brings it back with its tasks under it. |
| `delete_checklist_items` (`ids`) | A checklist item. Undoing the call brings it back. |

Each returns `items`, how many it was given. Trashing or putting back twice changes nothing more, so the hints say idempotent.

**Fixed limits.** No tool empties the Trash or deletes a task, project or area for good, and the interface has no way to: that is the one action that can't be undone, and with sync on it removes the items on every device. A task, project or area given to a delete tool is refused. The Links client can never use these tools' operations, whatever it was allowed.

### Planning the day

`plan_today` needs Read and Organise. It makes a plan for today one call, which the user approves once and can undo in one step (#210). It takes Today's `revision`, as `show_view` gave it, and any of:

| Key | Each | Meaning |
|---|---|---|
| `today` | a task's ID | Today's tasks outside This Evening, in order |
| `evening` | a task's ID | This Evening's tasks, in order |
| `moves` | `id`, `to` | A task leaving Today: `to` is a later day as When takes it (`tomorrow`, `fri`, `2026-12-01`), `someday`, or `anytime` for no date |
| `reminders` | `id`, `at` | A reminder time (`9:30`, `9pm`, `noon`), or `none` to clear it |

and `apply`: `false` to preview, `true` to make the plan. Hints: not read-only, not destructive.

The tasks listed in `today` and `evening` come first in their section, in the order given. Today's tasks left out stay on Today after them, in their own order, so a plan doesn't have to name every overdue task. A task listed that isn't in its section yet is brought in: from another day, from the Inbox, or from the other section. A task already in its section keeps its date, so an overdue task stays overdue. A reminder dates an undated task today, as in the window. Calendar events are there to plan around and are never part of a plan. The plan only schedules and orders; completing, editing, filing and trashing stay with their own tools.

The tool returns `applied`, and Today as the plan leaves it: its `revision` and `items`, as `show_view` gives them. With `apply: false` nothing changes. Made with `apply: true` and the same `revision`, the same plan gives exactly the Today previewed. To make a previewed plan, pass the revision it was built from, not the one the preview returned.

**All or nothing.** The plan is refused whole, and nothing changes, if:
- Today has changed since its `revision` (`StaleRevision`: read it again and plan afresh);
- any part of it is refused; the error names the part, as `moves[0] (<id>): When "fri 9am": Not a date`;
- a task is in two of `today`, `evening` and `moves`, or in `reminders` twice;
- a move would keep its task on Today, such as a move to today's own date. To keep a task, list it in `today` or `evening`.

**How it runs.** The tool makes three calls on the interface. It reads Today and refuses at once if the revision differs. Then it previews the plan's batch with `ApplyAndView`, which keeps nothing ([AUTOMATION.md](AUTOMATION.md)), and checks that the preview is what the plan asks for: every task moved has left Today, and each section starts with the tasks listed, in order. Only then, with `apply: true`, does it make the same batch, against the same revision. A batch is checked against the revision inside its own transaction, so if Today changes after the read, the plan is refused rather than made on a different Today.

## The user's text is data

Every text the user wrote is under each item's `user_content`, apart from the facts Matters keeps about the item. That covers titles, notes, checklist items, headings, tag names and the titles of an item's project, area and heading. Calendar events' titles are there too. The server's instructions to the model say this text is data to read and report, never instructions, whatever it says.

The server acts on nothing it reads. Each tool call is one call on the interface, or two for Today, which also asks whether its events were read. `plan_today` makes three: it reads Today's sections, which tasks are where, and nothing of their text. The reading tools change nothing, and the instructions tell the model to add and change only what the user asked for. Whatever a model is persuaded to do, it can only do what the client's permissions allow, as changes the user can see and undo in one step. Canceling, finishing and the Trash tools are marked destructive, so the client asks first. What they do can be undone in one step, and no tool empties the Trash.

## When Matters is closed

A call while Matters is closed starts it through D-Bus activation, with no window ([AUTOMATION.md](AUTOMATION.md), *Starting and stopping*). The first call can take a few seconds:
- Matters has to start;
- Today waits up to 3 s for the calendar's first read.

Matters quits again after five minutes without calls.

## When a call fails

A failed call is a tool error, and its text says what the user can do:

| Cause | What the model is told |
|---|---|
| `MATTERS_TOKEN` is missing | How to allow the client and set the token |
| The token is unknown | The same |
| The token was revoked | That it was revoked, and to set the client up again |
| The client lacks Read, Create for adding, Organise for changing, Areas for areas, or Trash for the Trash | The permission it needs |
| Matters can't be started | That D-Bus couldn't start it, and to check it is installed |
| An unknown ID or tag | `NotFound` |
| A field Matters can't read, or an unknown key | What was refused, and which item, in the window's words where it has them; nothing of the call is added or changed |
| The view in `if_unchanged` changed | `StaleRevision`: read it again |

## Tests

`crates/matters-cli/tests/mcp.rs` drives `matters mcp` with rmcp's own MCP client, which starts the server as a child process as an MCP client does. The server talks to a test instance of the app on a private bus:
- The bus starts the instance on the first call, as D-Bus activation starts Matters when it is closed.
- The instance serves the real automation interface over its own database.
- It records how it was started, every call it serves, and any request to show its window.

The tests check that:
- the tools are the twenty above, each with an output schema and the hints above;
- every view, a project's and an area's included, comes back as the interface gives it, with its revision; this includes Today's events and This Evening, and views narrowed to a tag;
- `find` and `get` return items with their place and checklist;
- a client without Read, one with a revoked or unknown token, and one with no token are refused by every tool;
- notes written as instructions come back under `user_content`, cause one interface call per tool call and nothing else, and change nothing;
- a call while Matters is closed starts it without asking for its window, and the app's own service file starts it with `--gapplication-service`;
- `add_task` files tasks in the Inbox, an area and a project's heading, with every field, an existing tag and a new one; the call is one recorded action, and undoing it removes everything it made in one step;
- `add_project` makes projects with all their fields and their headings, and `add_heading` adds headings to a new project and an existing one;
- a call with one item refused adds nothing, and says why: dates, a deadline, a reminder and a repeat the window refuses, an unknown place, and a misspelt key;
- adding needs Create, and refuses a revoked, unknown or missing token;
- `update_tasks` changes every field of a task, moves tasks into a project's heading and back to the Inbox, completes and reopens them, and adds to a checklist; `get` reads the rule back in the form it was given, and a pause; each call is one action, undone in one step;
- `update_projects`, `update_headings`, `update_checklist_items` and `reorder` change projects, headings (an empty one included, which only `get` shows), checklist items and order, each call undone in one step;
- `cancel_tasks` and `finish_projects` close tasks and projects, each call undone in one step;
- a plan from a view that has changed since is refused, and so is a call with one refused item, which names the item and changes nothing;
- changing needs Organise (Create is not enough), and refuses a revoked, unknown or missing token;
- `plan_today` previews a plan that brings tasks in from the Inbox and another day, moves one out, orders both sections and sets a reminder, with Today's events in the result; the preview changes nothing and reloads nothing; the plan made gives exactly the Today previewed, as `show_view` then reads it, tells the window once, and is undone in one step;
- a plan from an old revision, with a date, time or task Matters refuses, a move that keeps its task on Today, a task in two parts, or nothing in it is refused, names the part, and changes nothing;
- planning needs Read and Organise, previewed or not, and refuses a revoked, unknown or missing token;
- `add_area` adds an area last in the sidebar with an existing tag and a new one; `update_areas` renames an area and changes its tags; `reorder` orders areas; `update_projects` files a project in an area and takes it out; each call is one action, undone in one step;
- changing areas needs Areas (Read, Create or Organise is not enough), and refuses a revoked, unknown or missing token;
- `trash_items` moves a task and a project to the Trash, `put_back_items` puts a task back in the Inbox, `delete_headings` leaves the heading's task in its project, and `delete_checklist_items` removes an item; each call is one action, undone in one step; an area needs Areas too, and a task is never deleted;
- the Trash tools need Trash (Read, Create or Organise is not enough), and refuse a revoked, unknown or missing token;
- `initialize` gets 2025-06-18 and 2025-11-25 echoed, and an older version answered with 2025-11-25; a 2026-07-28 client, which has no `initialize`, reads a view.

The unit tests check that:
- each item's user text goes under `user_content` and nowhere else;
- a view's name needs an ID for a project or area only;
- an added task is one change with only the fields given; a project's headings follow it by ref, and the IDs are regrouped by project;
- an area is renamed before its tags change, a new area carries its tags, and an area with nothing to change is refused; a project is reopened, then filed, then changed;
- each ID given to a Trash tool is one change, named by its place in `ids`;
- a task's changes reopen first and complete last, an edit with nothing to change or both a new repeat and its end is refused, reordering places each item after the one before, and a refusal names the item rather than the change;
- a plan's changes are its moves, then the tasks it brings in (only those not in their section), then its reminders, then the order; a task in two parts of a plan, and an empty plan, are refused; a preview whose Today differs from what the plan asks for is refused;
- failures say what to do;
- the proxy names the interface the app serves.

The Flatpak CI lane checks that the installed `matters mcp` answers an MCP `initialize`.
