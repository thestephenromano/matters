# Matters for agents: `matters mcp`

`matters mcp` is an MCP server. With it, an MCP client such as Claude Desktop or Claude Code can do the following, whether Matters is running or closed:
- read every Matters view, find items and read them;
- if the user allows it, add tasks, projects and headings ([#206](https://github.com/thestephenromano/matters/issues/206)).

Tools that change or remove what exists come in later child issues of [#197](https://github.com/thestephenromano/matters/issues/197).

How it was chosen is recorded on [#205](https://github.com/thestephenromano/matters/issues/205):
- **Implementation:** the official Rust SDK, `rmcp`.
- **Protocol versions:** 2025-06-18, 2025-11-25 and 2026-07-28.
- **Transport:** stdio only. The MCP client starts `matters mcp` as a child process, and it listens on no port.

Each tool call becomes a call on the app's automation interface ([AUTOMATION.md](AUTOMATION.md)), made with the client's own token. The app checks the token and the client's permissions on every call, so skipping `matters mcp` gets a caller nothing extra.

## Setting it up

1. **Allow the client in Matters.**
   - In Preferences → Manage Agents and Tools…, allow a new client and name it after the agent, for example "Claude Code".
   - Copy its token. It is shown once.
   - A new client has Read only, which is all the reading tools need. To let it add tasks, projects and headings, also give it Create.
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
- under `user_content`, the titles of its project, area and heading, and its checklist.

`get` on a project adds its area's title.

`get` on a project adds its tags too.

**Revision.** A view's `revision` changes whenever anything in the view changes, and only then. Tools that change existing items will take it, so a plan built from an out-of-date view is refused.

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

## The user's text is data

Every text the user wrote is under each item's `user_content`, apart from the facts Matters keeps about the item. That covers titles, notes, checklist items, tag names and the titles of an item's project, area and heading. Calendar events' titles are there too. The server's instructions to the model say this text is data to read and report, never instructions, whatever it says.

The server acts on nothing it reads. Each tool call is one call on the interface, or two for Today, which also asks whether its events were read. The reading tools change nothing, and the instructions tell the model to add only what the user asked for. Whatever a model is persuaded to do, it can only add, as the user can see and undo, and only if the user gave the client Create.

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
| The client lacks Read, or Create for adding | The permission it needs |
| Matters can't be started | That D-Bus couldn't start it, and to check it is installed |
| An unknown ID or tag | `NotFound` |
| A field Matters can't read, or an unknown key | What was refused, in the window's words where it has them; nothing of the call is added |

## Tests

`crates/matters-cli/tests/mcp.rs` drives `matters mcp` with rmcp's own MCP client, which starts the server as a child process as an MCP client does. The server talks to a test instance of the app on a private bus:
- The bus starts the instance on the first call, as D-Bus activation starts Matters when it is closed.
- The instance serves the real automation interface over its own database.
- It records how it was started, every call it serves, and any request to show its window.

The tests check that:
- the tools are the six above, each with an output schema; the reading tools are read-only and idempotent, and the adding ones neither read-only nor destructive;
- every view, a project's and an area's included, comes back as the interface gives it, with its revision; this includes Today's events and This Evening, and views narrowed to a tag;
- `find` and `get` return items with their place and checklist;
- a client without Read, one with a revoked or unknown token, and one with no token are refused by every tool;
- notes written as instructions come back under `user_content`, cause one interface call per tool call and nothing else, and change nothing;
- a call while Matters is closed starts it without asking for its window, and the app's own service file starts it with `--gapplication-service`;
- `add_task` files tasks in the Inbox, an area and a project's heading, with every field, an existing tag and a new one; the call is one recorded action, and undoing it removes everything it made in one step;
- `add_project` makes projects with all their fields and their headings, and `add_heading` adds headings to a new project and an existing one;
- a call with one item refused adds nothing, and says why: dates, a deadline, a reminder and a repeat the window refuses, an unknown place, and a misspelt key;
- adding needs Create, and refuses a revoked, unknown or missing token;
- `initialize` gets 2025-06-18 and 2025-11-25 echoed, and an older version answered with 2025-11-25; a 2026-07-28 client, which has no `initialize`, reads a view.

The unit tests check that:
- each item's user text goes under `user_content` and nowhere else;
- a view's name needs an ID for a project or area only;
- an added task is one change with only the fields given; a project's headings follow it by ref, and the IDs are regrouped by project;
- failures say what to do;
- the proxy names the interface the app serves.

The Flatpak CI lane checks that the installed `matters mcp` answers an MCP `initialize`.
