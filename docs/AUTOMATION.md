# The automation interface

Everything outside the app reaches Matters through one versioned D-Bus interface on the session bus. That includes the command line, `matters://` links, global capture and the MCP server (#197). The design and how it was chosen are recorded on [#203](https://github.com/thestephenromano/matters/issues/203). The code is the `matters-automation` crate, which either front end serves over its own database. The MCP server, `matters mcp`, is described in [MCP.md](MCP.md).

This document describes what is built so far: names, client tokens, the read methods, and how the Qt app serves them. Writes and batches follow, as the order of work on #203 sets out.

## Names

| | |
|---|---|
| Bus name | `io.github.thestephenromano.Matters` (the app's ID, as `DBusActivatable` and Flatpak require) |
| Object path | `/io/github/thestephenromano/Matters/Automation` |
| Interface | `io.github.thestephenromano.Matters.Automation1` |
| Errors | `io.github.thestephenromano.Matters.Automation1.Error.<Name>` |

The version is part of the interface's name. A change that breaks callers gets a new interface (`Automation2`), and the old one keeps working for at least one release. Adding a method, or a key to an item, does not break callers and stays within `Automation1`.

## Starting and stopping

The Qt app owns the bus name, so only one instance runs (`crates/matters-ui/src/service.rs`). It also serves the standard `org.freedesktop.Application` interface at `/io/github/thestephenromano/Matters`:

| Method | Does |
|---|---|
| `Activate` | Shows and raises the window |
| `Open` | The same, until `matters://` links arrive (#69) |
| `ActivateAction` | Refused with `NotSupported`: Matters has no actions |

**Starting Matters while it runs.** The new process asks the running one to `Activate`, then exits.

**A call while Matters is closed.** D-Bus activation starts Matters with `--gapplication-service` and no window. The desktop entry sets `DBusActivatable=true`, and the Flatpak installs the service file `packaging/linux/io.github.thestephenromano.Matters.service`.

**Stopping.** An instance started with no window quits once nothing has called either interface for five minutes. It keeps running while a window is open or sync is on. The five minutes means a burst of calls, such as an agent planning the day, starts Qt only once, while Matters doesn't hold a Qt process all day. Closing a window that is showing quits Matters as before.

**Without a session bus.** Matters runs as before, alone, and other programs can't reach it.

**Access on a new install.** Agent access is off: no client is allowed until the preferences page for clients exists (#200). Until then, every call is refused with `UnknownToken`.

**Calendar events after a start.** Today's events come from the window's own calendar reader, with the user's calendar choices, never a second reader (decided on [#205](https://github.com/thestephenromano/matters/issues/205)). A call can arrive before the reader's first read, as when the call started Matters. For the first 3 s after the interface starts serving, a call that needs the events waits for that read. Later calls never wait. Without a read, Today is listed without events, and `CalendarState` says why.

## Clients and tokens

Every call carries the caller's client token as its first argument. Each client (the command line, links, an agent) has its own token and its own permissions:

| Permission | Allows |
|---|---|
| Read | Views, find and get |
| Create | Adding tasks, projects and headings |
| Organise | Changing, scheduling, completing, moving and ordering items other than areas, filing projects in areas, and adding to a task's checklist |
| Areas | Creating, renaming, tagging and ordering areas (#208) |
| Trash | Moving items to the Trash and putting them back (an area needs Areas too) |

The rules for tokens:
- **Format:** a token is `matters1_` followed by 64 lower-case hex digits, which encode 32 bytes from the operating system's random generator.
- **Storage:** the app keeps only each token's SHA-256, never the token itself. A fast hash is enough because a token has nothing to guess.
- **Scope:** clients belong to this device and are not synced. They are kept in the app's database (`automation_clients`, decided on #200), and leaving a collection keeps them. Being in the database file, they travel with a copy of it: a copied or restored `matters.db` accepts the tokens this device gave out.
- **Changed whatever sync is doing:** allowing, changing and revoking clients never waits for sync's keys, so revoking works on a device whose keyring is locked.
- **Checked on every call:** each call looks its client up afresh, so a permission removed, or a token reset or revoked in preferences, is refused on the client's next call. A reset token is unknown from then on; a revoked one is refused as `RevokedToken` until it is reset.
- **Fixed limits:** whatever a client is allowed, no method empties the Trash or permanently deletes anything, and the Links client never trashes or changes areas.

Two clients are built in, and a new install has them only, so no agent can call until the user allows one:

| Client | ID | Starts with | Token |
|---|---|---|---|
| Links | `links` | Create, so a `matters://` link can add a task straight after install | None: the app acts as Links for the links it is given (#69). It is never given Trash or Areas; it is turned off by taking its permissions away. |
| Command line | `command-line` | Read, not allowed | Allowing it writes its token to `matters/cli-token` in the app's configuration directory, readable by the user only (0600), for `matters` (#69). Allowing it again writes a new one, and revoking it removes the file. |

A client the user allows starts with Read only, and its token is shown once.

**Where the command line's token is.** The app writes it to its own configuration directory, which depends on the install:

| Install | The token file |
|---|---|
| On the host | `$XDG_CONFIG_HOME/matters/cli-token`, usually `~/.config/matters/cli-token` |
| Flatpak | The sandbox's: `~/.var/app/io.github.thestephenromano.Matters/config/matters/cli-token` |

The command line looks in its own configuration directory first, then in the Flatpak install's (`matters_automation::cli_token::find`). So a `matters` run on the host finds a token a Flatpak install wrote, and one run inside the sandbox (`flatpak run --command=matters …`) finds it in its own.

**In preferences** (Preferences → Manage Agents and Tools…) the user:
- allows a new client by name, and copies its token, which is shown once;
- ticks what each client may do (Links is never offered Trash or Areas);
- resets a client's token, revokes it, and removes a revoked client;
- opens a client's History…: its actions the record keeps, newest first, each with its time, its items and Undo (below).

The page says that any program with shell access, agents included, can use whatever the command line is allowed.

## Items

Every item is a D-Bus dictionary (`a{sv}`) with a `kind` key: `task`, `project`, `area` or `event`. A key is present only when it has a value. Callers must ignore keys they don't know, because new keys can be added within `Automation1`.

The value formats are:
- **Dates:** ISO 8601, for example `2026-11-22`.
- **Times:** `HH:MM`.
- **Event times:** local `YYYY-MM-DDTHH:MM`.
- **Timestamps:** milliseconds since the Unix epoch.

| Key | Type | On |
|---|---|---|
| `kind`, `id`, `title` | s | all |
| `section` | s | `evening` (This Evening, in Today); the day, in Upcoming; `events` (Today's calendar events) |
| `notes` | s | tasks, projects |
| `status` | s | `open`, `completed` or `canceled` |
| `start_date`, `deadline` | s | tasks, projects |
| `evening`, `someday` | b | tasks, projects |
| `reminder` | s | tasks |
| `repeats` | b | tasks |
| `area_id`, `project_id`, `heading_id` | s | where the item is filed |
| `completed_at` | x | finished tasks and projects |
| `trashed` | b | tasks, projects, areas |
| `tags` | as | tasks with tags, in the tag list's order |
| `checklist_done`, `checklist_total` | u | tasks with a checklist |
| `start`, `end`, `all_day`, `calendar_id` | s, s, b, s | events |
| `lists` | as | `Get` on a task: the sidebar views that list it, which can be none (a task in a trashed project) or two (Today and Anytime) |
| `project_title`, `area_title`, `heading_title` | s | `Get`: the titles of what `project_id`, `area_id` and `heading_id` name |
| `checklist` | a(ssb) | `Get` on a task with a checklist: each item's ID, title and whether it is done, in order |
| `headings` | a(ss) | `Get` on a project with headings: each one's ID and title, in order, empty ones too |
| `repeat`, `repeat_paused` | s, b | `Get` on a repeating task: its rule as JSON, in the form `repeat` takes (below), and whether it is paused |

## Methods

### `GetView(token s, view s) → (revision s, items aa{sv})`

**Needs:** Read.

Returns a view's items in the order the window shows them, with the view's revision. The revision changes whenever anything the view returns changes, and only then. Projects are listed where the window lists them beside tasks. A heading has no item of its own: each task names its heading.

| `view` | Returns |
|---|---|
| `inbox` | Tasks not yet filed |
| `today` | Today's calendar events (the calendars the user shows), then the open projects due today or earlier, then today's tasks, then This Evening's |
| `upcoming` | Scheduled tasks and the projects that start later, each with its day as `section`. A project comes first on its day. |
| `anytime` | Placed tasks (in an area or project) that can be done now |
| `someday` | The projects deferred to Someday, then the tasks |
| `logbook` | Finished tasks, newest first, at most 500, with the finished projects among them |
| `trash` | Trashed tasks |
| `project:<id>` | A project's tasks: those under no heading first, then each heading's |
| `area:<id>` | The tasks filed directly in an area, not in its projects |

### `GetViewWithTag(token s, view s, tag s) → (revision s, items aa{sv})`

**Needs:** Read.

`GetView` narrowed as the window's tag filter narrows it, to the tag named `tag` (ignoring case). The view keeps the tasks with the tag or a tag nested under it, by their own tags or their project's or area's, and the projects with it. Calendar events have no tags, so none are listed. The revision is the whole view's, the same one `GetView` gives, so it can be passed to `Apply`. An unknown tag is refused with `NotFound`.

### `CalendarState(token s) → (read b, why s)`

**Needs:** Read.

Whether Today's calendar events were read: `(true, "")`, or `(false, why)`. Without a read, Today lists no events. The reasons are: the user turned events off, the calendar service can't be read, or no read has happened yet (above).

### `Find(token s, query s) → aa{sv}`

**Needs:** Read.

Returns the tasks, projects and areas whose titles match, as Quick Find shows them.

### `Get(token s, id s) → a{sv}`

**Needs:** Read.

Returns one task, project or area by its ID, with its place. For a task, that is the sidebar views that list it (`lists`), the titles of its project, area and heading, its checklist and its repeat rule. For a project, it is its area's title and its headings, which no view lists when they are empty. Projects and areas come with their tags.

### `ListProjects(token s) → aa{sv}` and `ListAreas(token s) → aa{sv}`

**Needs:** Read.

Return the open projects and the areas that aren't trashed, in sidebar order.

### `Apply(token s, changes aa{sv}, options a{sv}) → aa{sv}`

**Needs:** each change's own permission (below), and Read when `options` names a revision.

Makes `changes` in order, as one batch: all of them or none. Every change is parsed and its permission checked before anything changes. If any change is refused, or the batch is too large, nothing changes: the batch runs in one transaction and, with sync on, is recorded as one sealed record. Returns one dictionary per change, in order, with the `id` of what it created (empty for a change that creates nothing). After a batch, the window reloads its lists.

**Options**, all optional:

| Key | Type | Meaning |
|---|---|---|
| `view`, `revision` | s, s | The view and the revision `GetView` gave when the changes were built. If the view has changed since, the batch is refused with `StaleRevision`. The check runs inside the batch's transaction, so nothing can change in between. Both or neither. |
| `request` | s | A request ID, 1 to 128 bytes. A retry with the same ID and the same changes returns the first answer and changes nothing; the same ID with other changes is refused. IDs are this client's own, kept on this device for a day. A retry is matched within one version of Matters: after an update, a retry of an earlier request may be refused as different. |

**Limits.** A batch has 1 to 200 changes (`MAX_CHANGES`). A batch whose sync record would be larger than 1 MiB is refused with `BatchTooLarge`; it is never split, so send smaller batches. No operation empties the Trash or permanently deletes anything.

**Changes.** Each change is a dictionary with `op`, the operation, and its arguments, all strings unless shown. A key the operation doesn't take is refused, so a misspelt argument is never ignored.

| `op` | Needs | Arguments |
|---|---|---|
| `create_task` | Create | `title`; optional `notes`, `when`, `deadline`, `reminder`, `repeat`, `tags` (as), `checklist` (as, item titles in order), and `area_id` or `project_id` (with `heading_id`). Without a home it goes to the Inbox. |
| `create_project` | Create | `title`; optional `notes`, `when`, `deadline`, `tags` (as), `area_id` |
| `create_heading` | Create | `project_id`, `title` |
| `add_checklist_item` | Organise | `task_id`, `title`. It goes last in the checklist. |
| `create_area` | Areas | `title`; optional `tags` (as). It goes last in the sidebar. |
| `rename_area` | Areas | `id`, `title` |
| `update` | Organise | `id` of a task or project, with any of `title`, `notes`, `when` and `deadline`; for a task also `reminder`, `repeat` and `paused` (b). `id` of a heading or checklist item, with `title`. |
| `complete`, `cancel` | Organise | `id`. A project needs `open_tasks`: `complete` or `cancel`, for its open tasks. |
| `reopen` | Organise | `id` of a finished task or project |
| `move` | Organise | `id`, `to`: a task goes to `inbox`, `area:<id>` or `project:<id>` (with `heading_id`); a project to `area:<id>` or `none`; a heading, with the tasks under it, to `project:<id>`, last among its headings |
| `place` | Organise; Areas for an area | `id`, optional `after`: the item it follows. Without `after` it goes first. A task needs `view`, the list it is ordered in: `inbox`, `today`, `project:<id>` or `area:<id>`. A heading is ordered in its project, a project among its area's projects (or those in no area), an area among the sidebar's areas, and a checklist item in its task's checklist. |
| `tag`, `untag` | Organise; Areas for an area | `id` of a task, project or area; `tag`, an existing tag's name |
| `check` | Organise | `id` of a checklist item; optional `done` (b, default true) |
| `trash`, `restore` | Trash | `id` of a task, project or area. An area needs Areas too. A project goes to the Trash with its headings and tasks, an area with its projects and tasks, as in the window; `restore` puts it back exactly where it was, with them, and leaves in the Trash what was trashed on its own before. Trashing what is in the Trash changes nothing. |
| `delete` | Trash | `id` of a heading or checklist item, which have no Trash (#209). A heading's tasks stay in its project, above the headings, as in the window. A task, project or area is refused: it goes to the Trash. |

**Refs.** A change that creates something may give it a `ref`. A later change in the same batch can then name it as `ref:<name>`, wherever it takes an ID. That makes "a project with its tasks" one batch.

**Places.** A new task's area, project or heading, a new project's area and a new heading's project must exist and not be in the Trash, and a heading must be in the project named with it, as for `move`. Otherwise the change is refused with `NotFound`, or `InvalidChange` for a heading of another project.

**Tags.** A new task or project is given the tags named, matched to existing tags whatever their case. A name no tag has yet makes a new tag (#206). `tag` takes only existing tags. A tag made by a batch stays when the batch is undone.

**Dates and times.** `when` takes what the When field takes: `today`, `evening` or `this evening`, `someday`, `anytime` (no date), a date such as `2026-12-01`, or a phrase such as `tomorrow` or `fri`. `deadline` takes the same days, or `none` to clear it. Text the window would refuse is refused with the window's words: `When "fri 9am": Not a date`. A numeric date that reads as different days month first and day first (`3/4`) is also refused, because a program has no locale to settle it; use `YYYY-MM-DD`. `reminder` takes what the reminder field takes, such as `9:30`, `9pm` or `noon` (`reminder "25:00": Not a time`), and dates an undated task today, as in the window. In `update`, `reminder` also takes `none`, to clear it.

**Repeats.** `repeat` is a rule as JSON: `every` (1 to 999, default 1), `frequency`, and optionally `after_completion` (default false), `until` (a day, as `deadline` takes it) and `count` (how many times in all, at least 1). `frequency` is one of `{"kind": "daily"}`, `{"kind": "weekly", "days": [1, 4]}` (1 is Monday), `{"kind": "monthly_on_day", "day": 15}` (-1 for the last), `{"kind": "monthly_on_weekday", "nth": 2, "weekday": 2}` (`nth` -1 for the last) or `{"kind": "yearly", "month": 3, "day": 1}`. The rule starts on the task's date, or today for a task with none, as the window's repeat editor does, and is checked as the editor checks it: `repeat: a weekly repeat needs at least one day`. Other keys are refused. In `update` (#207), `repeat` replaces a task's rule or, as `none`, ends it, and `paused` pauses or resumes it. A new rule keeps the old one's pause unless `paused` is given, as in the window's editor. `paused` on a task that doesn't repeat is refused. Giving a task a rule takes it from the other tasks of its series, as the window does.

**Order.** `place` orders an item as dragging it in the window does. Today's tasks and This Evening's are each ordered within their own section, so `after` must be in the same one; `when` moves a task between them. A task placed past a heading in a project is filed under it, as in the window. Each item an operation doesn't apply to is refused: a heading has no `when`, a checklist item can't be tagged, and so on.

**Areas and Organise.** A change to an area (making, renaming, tagging, ordering or trashing one) needs Areas; `tag`, `untag` and `place` on any other item need Organise (#208). Which one an item needs is settled when the batch finds the item, so before the batch a client needs at least one of the two, and is refused otherwise, without the batch looking for the item. Filing a project in an area, or taking it out (`move`), changes the project, so it needs Organise, as moving a task into an area does.

**Nothing is destroyed.** No method and no operation empties the Trash or deletes a task, project or area for good (#209). That is the one action that can't be undone, and with sync on it removes the items on every device, so it stays with the user, in the window. `delete` removes only headings and checklist items, which the window deletes too, and undoing the batch makes them again.

**The Links client** (`matters://` links, #69) never trashes, restores or deletes anything and never changes areas, whatever it was allowed.

### `ApplyAndView(token s, changes aa{sv}, options a{sv}, view s) → (results aa{sv}, revision s, items aa{sv})`

**Needs:** Read, and each change's own permission.

Makes `changes` as `Apply` does, and returns `Apply`'s answer with `view` as the batch leaves it, as `GetView` gives it. The view is read inside the batch's transaction, so nothing can come between the batch and the view (#210). `view` takes what `GetView` takes. A retried `request` doesn't run the batch again, so it returns the view as it is now.

It takes `Apply`'s options, and one more:

| Key | Type | Meaning |
|---|---|---|
| `preview` | b | Check and run the batch exactly as it would be made, return the view it would give, then keep nothing. Nothing changes, nothing is recorded, the window isn't reloaded and, with sync on, there is no record to send. The IDs returned are those of items made only in the preview. Made on the same revision, the same changes give exactly the view previewed. A preview takes no `request`. |

A preview is refused for the same reasons the batch would be, with the same errors: a stale revision, a change Matters can't make, a missing permission. The one exception is `BatchTooLarge`, which is measured on the sync record a batch makes as it is committed, so only a batch actually made can meet it. `Apply` refuses `preview`: the view is what a preview is for.

## The record and undo

Each batch `Apply` makes is recorded on this device, in the same transaction, so a batch that is applied is always recorded and a refused one never is (#204, `matters_core::history`). The record holds the client's ID and name, the time, and every item the batch changed, with an image of each before and after. A retried `request` adds nothing, and nor does a batch that left every item as it was. The record is never synced. It keeps the actions of the last 14 days, up to the newest 100; whichever limit is reached first applies.

An action is undone as one step, from the window. Every item it changed goes back as it was, through the same operations the window uses, to its place in its lists too. A batch that only reorders is an action like any other (#207): placing an item records the list it is placed in, since placing can renumber its neighbours. Items it made go to the Trash; checklist items, which have no Trash, are deleted. A heading or checklist item it deleted is made again, with its ID, as the window's own Undo makes it, and the tasks that were under a heading go back under it (#209). The following are left as they are and listed to the user:

- an item changed since the action (in the window, by another client or by sync). Order positions don't count, since moving other items can renumber them;
- an item gone since (the Trash was emptied), and a deleted heading or checklist item whose project or task has gone since, which can't be made again;
- an item the action made that now holds items it did not make, and a project the action reopened that now has other open tasks;
- a heading the action moved to another project that now holds tasks it did not move, and the tasks that moved with it, which can only go back under it.

A repeating task the action completed is reopened as the window reopens one, and the next occurrence it made stays. A task or project finished again takes the time of the undo as its finish time. An action can be undone once.

There is no method to undo over the interface: undoing an agent's action is the user's choice in the window.

**In the window.** A batch shows at once, through the same reload as a change made in the window: no file watching, no polling. The task list is reconciled by task ID, so an open task keeps its editors, and the text typed in them, while an agent changes it or others. A notice then names the client and how many items it changed ("Planner changed 3 items"), with Undo. It stays for 10 seconds, twice as long as the window's own Undo notices, since it comes unasked, and it is announced to screen readers. It doesn't move, so it needs nothing for reduced motion. After an undo, the items left as they are are listed with the reason for each. Once the notice has gone, the action can still be undone from the client's History… in preferences, as long as the record keeps it.

## Errors

| Name | When |
|---|---|
| `UnknownToken` | No token was given, or no client of this device has it |
| `RevokedToken` | The client was revoked and needs setting up again in preferences |
| `PermissionDenied` | The client lacks the permission the method needs; the message names it |
| `InvalidArgument` | An argument the method doesn't accept, such as an unknown view, an unknown option or a reused request ID |
| `NotFound` | No item has that ID; in a batch, the message names the change (`change 2: …`, counting from 0) |
| `InvalidChange` | A change in a batch isn't one Matters can make: an unknown operation or key, a missing argument, a blank title, an unreadable date. The message names the change. |
| `StaleRevision` | The view a batch was built from has changed; read it again |
| `BatchTooLarge` | The batch is too large to record at once; send smaller batches |
| `Failed` | Matters couldn't complete the call, for example because its database failed |

## Tests

`matters-ui`'s `service` tests start a private `dbus-daemon`. They check that:
- a second start hands over and the running instance is asked to activate;
- a background start hands over without showing a window;
- the automation interface answers on the bus name and refuses a client a new install doesn't know;
- calls count as activity;
- an idle instance quits only after the idle period, and never while sync is on;
- the interface gets the events the window shows today, of the calendars shown, or why there are none.

`crates/matters-cli/tests/one_writer.rs` checks that the app is the only writer to the database: `matters` (the command line and the MCP server) is built without matters-core, `rusqlite` or SQLite, so it reaches Matters only over D-Bus, and the interface's own crate never opens a database, being handed the app's. With the `service` test above, in which a second start hands over to the running instance, this is how the interface keeps one writer.

`matters-ui`'s `calendar` tests check that a wait for the first read ends with the read, or at its deadline.

`crates/matters-automation/tests/reads.rs` serves the interface to a client over a socket pair, so no bus daemon is needed. The tests cover:
- every view, with the projects listed beside its tasks;
- a view narrowed to a tag, as the window's tag filter narrows it;
- items' keys, and the place and checklist `Get` gives;
- `CalendarState`, with events read, not read and not served;
- revisions;
- unknown views and IDs;
- for every method, refusal of a missing, unknown or revoked token and of a missing permission.

`crates/matters-automation/tests/writes.rs` serves the interface the same way. The tests cover:
- every operation, and refs across a batch;
- a batch with one refused change, or refused while parsing, leaves every view as it was, and doesn't reload the window;
- a stale revision refuses the batch;
- each change's own permission, an area's trash needing Areas, and Read for a revision check;
- areas made with tags, renamed, tagged and ordered by a client with Areas alone; tagging or ordering an area refused without Areas, and any other item without Organise; a client with neither refused before its item is looked for;
- the Links client's limits, every change to an area included;
- refusal of a missing, unknown or revoked token;
- retried requests, and request IDs being each client's own;
- the limits on changes and options;
- each field of a new task and project, a new tag made once, and dates, times and repeats the window refuses, refused in its words;
- reminders set and cleared on existing tasks, and repeats set, paused, resumed and ended, a new rule keeping the old one's pause;
- headings and checklist items renamed and ordered, headings moved with their tasks, projects ordered within their area, This Evening ordered within Today, and what an item doesn't have refused;
- an unknown or trashed place;
- dates that read differently by locale;
- with sync on, a batch is one journal row and the engine agrees with the rows.

`crates/matters-automation/tests/trash.rs` covers the Trash (#209):
- trashing and putting back an area, a project and a task restores every row exactly, the contents of an area and a project included, and leaves in the Trash a task trashed on its own before its project; trashing again changes nothing; a batch trashing an area and a task is undone in one step;
- deleting a heading leaves its tasks in the project, above the headings; deleting a ticked checklist item removes it; undo makes both again, with the heading's tasks under it;
- with sync on, a deletion and its undo are records the engine agrees with;
- a deleted heading whose project was emptied from the Trash since is left and reported, and the rest of the action is undone;
- `delete` is refused for a task, project or area, and without Trash, and always for the Links client;
- the interface's methods are exactly the known ones, none empties the Trash; no operation does, even on items in the Trash; and no code of the interface or of `matters` calls `empty_trash`.

`crates/matters-automation/tests/preview.rs` covers `ApplyAndView`:
- a preview gives the view the batch gives once made on the same revision, and changes, records and reloads nothing; the batch made is one action, undone in one step, order included;
- with sync on, a preview leaves no journal row and the engine agrees with the rows, before and after the batch is made;
- a stale revision, or one refused change, refuses the batch, previewed or not, and changes nothing;
- it needs Read and each change's permission;
- `preview` is refused by `Apply`, with a `request` and when it isn't a boolean, and an unknown view is refused;
- a retried request gives the view as it is and records nothing more.

`crates/matters-automation/tests/history.rs` checks the record against the tables themselves, and that undoing a batch puts each kind of change back as one step. That includes everything a batch made (a project, its headings, and tasks with their checklists, tags, reminders and repeats), the reminders, repeats, headings and checklist items it changed, a heading it moved, and a batch that only reorders. `crates/matters-core/tests/history_tests.rs` checks the same in the core: a repeat rule set, changed, paused or ended goes back, a completed repeating task's rule stays with its next occurrence, a rule taken from a series goes back to it, and a moved heading goes back with its tasks unless it now holds others.

In `matters-core`, `tests/views_listing_tests.rs` checks the views `Get` says a task is in against each view's own listing. `tests/batch_tests.rs` covers the batches themselves: one record, all or nothing, the size cap and request IDs.
