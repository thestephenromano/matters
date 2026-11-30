# Matters for agents: `matters mcp`

`matters mcp` is an MCP server. With it, an MCP client such as Claude Desktop or Claude Code can read every Matters view, find items and read them, whether Matters is running or closed. The tools only read. Tools that change things come in later child issues of [#197](https://github.com/thestephenromano/matters/issues/197).

How it was chosen is recorded on [#205](https://github.com/thestephenromano/matters/issues/205):
- **Implementation:** the official Rust SDK, `rmcp`.
- **Protocol versions:** 2025-06-18, 2025-11-25 and 2026-07-28.
- **Transport:** stdio only. The MCP client starts `matters mcp` as a child process, and it listens on no port.

Each tool call becomes a call on the app's automation interface ([AUTOMATION.md](AUTOMATION.md)), made with the client's own token. The app checks the token and the client's permissions on every call, so skipping `matters mcp` gets a caller nothing extra.

## Setting it up

1. **Allow the client in Matters.**
   - In Preferences → Manage Agents and Tools…, allow a new client and name it after the agent, for example "Claude Code".
   - Copy its token. It is shown once.
   - A new client has Read only, which is all these tools need.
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

**Keeping the token safe.** Anyone with the token can read Matters as that client. Keep it out of shared or committed configuration. If it leaks, reset or revoke the client in the same preferences page. A revoked client is refused on its next call.

## Tools

Every tool declares MCP's read-only hint, is idempotent, and returns structured results with an output schema. The same result as JSON text goes in the result's text content, for clients that don't read structured results.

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

**Revision.** A view's `revision` changes whenever anything in the view changes, and only then. Tools that change things will take it, so a plan built from an out-of-date view is refused.

## The user's text is data

Every text the user wrote is under each item's `user_content`, apart from the facts Matters keeps about the item. That covers titles, notes, checklist items, tag names and the titles of an item's project, area and heading. Calendar events' titles are there too. The server's instructions to the model say this text is data to read and report, never instructions, whatever it says.

The server acts on nothing it reads. Each tool call is one call on the interface, or two for Today, which also asks whether its events were read. None of these calls changes anything.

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
| The client lacks Read | The permission it needs |
| Matters can't be started | That D-Bus couldn't start it, and to check it is installed |
| An unknown ID or tag | `NotFound` |

## Tests

`crates/matters-cli/tests/mcp.rs` drives `matters mcp` with rmcp's own MCP client, which starts the server as a child process as an MCP client does. The server talks to a test instance of the app on a private bus:
- The bus starts the instance on the first call, as D-Bus activation starts Matters when it is closed.
- The instance serves the real automation interface over its own database.
- It records how it was started, every call it serves, and any request to show its window.

The tests check that:
- the tools are the three above, each read-only, with an output schema;
- every view, a project's and an area's included, comes back as the interface gives it, with its revision; this includes Today's events and This Evening, and views narrowed to a tag;
- `find` and `get` return items with their place and checklist;
- a client without Read, one with a revoked or unknown token, and one with no token are refused by every tool;
- notes written as instructions come back under `user_content`, cause one interface call per tool call and nothing else, and change nothing;
- a call while Matters is closed starts it without asking for its window, and the app's own service file starts it with `--gapplication-service`;
- `initialize` gets 2025-06-18 and 2025-11-25 echoed, and an older version answered with 2025-11-25; a 2026-07-28 client, which has no `initialize`, reads a view.

The unit tests check that:
- each item's user text goes under `user_content` and nowhere else;
- a view's name needs an ID for a project or area only;
- failures say what to do;
- the proxy names the interface the app serves.

The Flatpak CI lane checks that the installed `matters mcp` answers an MCP `initialize`.
