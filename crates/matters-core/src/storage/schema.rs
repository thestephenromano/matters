pub const SCHEMA_V1: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS areas (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY NOT NULL,
    area_id TEXT REFERENCES areas(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    start_date TEXT,
    time_of_day TEXT,
    is_someday INTEGER NOT NULL DEFAULT 0,
    deadline TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    completed_at INTEGER,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS headings (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY NOT NULL,
    area_id TEXT REFERENCES areas(id) ON DELETE SET NULL,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    heading_id TEXT REFERENCES headings(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    start_date TEXT,
    time_of_day TEXT,
    is_someday INTEGER NOT NULL DEFAULT 0,
    deadline TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    completed_at INTEGER,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS checklist_items (
    id TEXT PRIMARY KEY NOT NULL,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    is_completed INTEGER NOT NULL DEFAULT 0,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tags (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS task_tags (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, tag_id)
);

CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
CREATE INDEX IF NOT EXISTS idx_tasks_start_date ON tasks(start_date);
CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id);
CREATE INDEX IF NOT EXISTS idx_tasks_area ON tasks(area_id);
CREATE INDEX IF NOT EXISTS idx_tasks_heading ON tasks(heading_id);
CREATE INDEX IF NOT EXISTS idx_projects_status ON projects(status);
CREATE INDEX IF NOT EXISTS idx_projects_area ON projects(area_id);
"#;

/// v2: Trash is a timestamp beside `status` rather than a status value, so a
/// trashed task keeps its completion state. Rows using the old
/// `status = 'trashed'` are converted; their earlier status was not recorded,
/// so it is inferred from `completed_at`.
pub const MIGRATION_V2: &str = r#"
ALTER TABLE tasks ADD COLUMN trashed_at INTEGER;
UPDATE tasks
   SET trashed_at = updated_at,
       status = CASE WHEN completed_at IS NOT NULL THEN 'completed' ELSE 'open' END
 WHERE status = 'trashed';
CREATE INDEX IF NOT EXISTS idx_tasks_trashed ON tasks(trashed_at);
"#;

/// v3: projects can be trashed the same way as tasks (see v2).
pub const MIGRATION_V3: &str = r#"
ALTER TABLE projects ADD COLUMN trashed_at INTEGER;
UPDATE projects
   SET trashed_at = updated_at,
       status = CASE WHEN completed_at IS NOT NULL THEN 'completed' ELSE 'open' END
 WHERE status = 'trashed';
CREATE INDEX IF NOT EXISTS idx_projects_trashed ON projects(trashed_at);
"#;

/// v4: areas can be trashed, taking their projects and tasks with them.
pub const MIGRATION_V4: &str = r#"
ALTER TABLE areas ADD COLUMN trashed_at INTEGER;
CREATE INDEX IF NOT EXISTS idx_areas_trashed ON areas(trashed_at);
"#;

/// v5: Today keeps its own manual order, separate from a task's order in its
/// Inbox, area or project (`sort_order`).
pub const MIGRATION_V5: &str = r#"
ALTER TABLE tasks ADD COLUMN today_order REAL NOT NULL DEFAULT 0;
"#;

/// v6: a task's checklist is read by task, in order, on every list reload
/// (progress) and when a task opens.
pub const MIGRATION_V6: &str = r#"
CREATE INDEX IF NOT EXISTS idx_checklist_items_task ON checklist_items(task_id, sort_order);
"#;

/// v7: tasks that finishing their project closed are marked, so reopening
/// the project reopens exactly those (#55). Only a closed task is marked.
pub const MIGRATION_V7: &str = r#"
ALTER TABLE tasks ADD COLUMN closed_by_project INTEGER NOT NULL DEFAULT 0;
"#;

/// v8: tags (#57). A tag can be nested under another (`parent_id`; deleting
/// the parent lifts its children, as `Database::delete_tag` does), names
/// are unique ignoring case, and projects and areas take tags too. Added
/// columns rather than a rebuild: rebuilding `tags` would cascade into
/// `task_tags`.
pub const MIGRATION_V8: &str = r#"
ALTER TABLE tags ADD COLUMN parent_id TEXT REFERENCES tags(id) ON DELETE SET NULL;
ALTER TABLE tags ADD COLUMN sort_order REAL NOT NULL DEFAULT 0;
ALTER TABLE tags ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tags ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX IF NOT EXISTS idx_tags_name_nocase ON tags(name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_tags_parent ON tags(parent_id);
CREATE INDEX IF NOT EXISTS idx_task_tags_tag ON task_tags(tag_id);
CREATE TABLE IF NOT EXISTS project_tags (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (project_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_project_tags_tag ON project_tags(tag_id);
CREATE TABLE IF NOT EXISTS area_tags (
    area_id TEXT NOT NULL REFERENCES areas(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (area_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_area_tags_tag ON area_tags(tag_id);
"#;

/// v11: repeating tasks (#61). The newest occurrence of a series carries the
/// rule (`repeat_rule`, JSON); every occurrence names its series (its first
/// occurrence's id) and the date it was for.
pub const MIGRATION_V11: &str = r#"
ALTER TABLE tasks ADD COLUMN repeat_rule TEXT;
ALTER TABLE tasks ADD COLUMN repeat_series TEXT;
ALTER TABLE tasks ADD COLUMN repeat_date TEXT;
CREATE INDEX IF NOT EXISTS idx_tasks_repeat_series ON tasks(repeat_series);
"#;

/// v10: reminders (#60). A task's reminder is a local time of day on its
/// start date. `reminder_deliveries` is this device's record of the
/// reminders it has shown, by task and local date and time, so each is shown
/// once; it is never synced.
pub const MIGRATION_V10: &str = r#"
ALTER TABLE tasks ADD COLUMN reminder_time TEXT;
CREATE TABLE IF NOT EXISTS reminder_deliveries (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    due TEXT NOT NULL,
    delivered_at INTEGER NOT NULL,
    PRIMARY KEY (task_id, due)
);
"#;

/// v9: the sync engine's journal (#35). Every engine update, local or
/// received, in commit order; `outgoing` marks local ones. `sync_state`
/// exists once sync is enabled. Both stay empty while sync is off.
pub const MIGRATION_V9: &str = r#"
CREATE TABLE IF NOT EXISTS sync_journal (
    seq INTEGER PRIMARY KEY,
    bytes BLOB NOT NULL,
    outgoing INTEGER NOT NULL CHECK (outgoing IN (0, 1))
);
CREATE TABLE IF NOT EXISTS sync_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    enabled_at INTEGER NOT NULL
);
"#;

/// v12: sealed records (#36). Each recorded local update is sealed in its
/// own write transaction; `sync_writers` holds each open's writer
/// incarnation and record-chain head.
pub const MIGRATION_V12: &str = r#"
CREATE TABLE IF NOT EXISTS sync_writers (
    incarnation BLOB PRIMARY KEY CHECK (length(incarnation) = 32),
    opened_at INTEGER NOT NULL,
    head BLOB CHECK (head IS NULL OR length(head) = 48)
);
CREATE TABLE IF NOT EXISTS sync_records (
    seq INTEGER PRIMARY KEY REFERENCES sync_journal(seq),
    record_id BLOB NOT NULL UNIQUE CHECK (length(record_id) = 32),
    incarnation BLOB NOT NULL REFERENCES sync_writers(incarnation),
    bytes BLOB NOT NULL,
    acked INTEGER NOT NULL DEFAULT 0 CHECK (acked IN (0, 1))
);
"#;

/// v13: this device's membership of a sync collection (#37). The device's
/// private keys live in the platform keyring under `key_name`; SQLite holds
/// only public, signed or encrypted material. The authority is rebuilt on
/// each open by replaying `sync_controls` in order.
pub const MIGRATION_V13: &str = r#"
CREATE TABLE IF NOT EXISTS sync_device (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    application BLOB NOT NULL CHECK (length(application) = 16),
    tenant BLOB NOT NULL CHECK (length(tenant) = 16),
    collection BLOB NOT NULL CHECK (length(collection) = 16),
    document BLOB NOT NULL CHECK (length(document) = 16),
    root BLOB NOT NULL CHECK (length(root) = 48),
    device BLOB NOT NULL CHECK (length(device) = 48),
    key_name TEXT NOT NULL,
    -- active: writes seal. revoked or frozen: writes are kept locally,
    -- unsent, for explicit recovery.
    state TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'revoked', 'frozen'))
);
-- Signed control records in the order this device accepted them, with
-- the competing record of a fork as evidence.
CREATE TABLE IF NOT EXISTS sync_controls (
    seq INTEGER PRIMARY KEY,
    bytes BLOB NOT NULL UNIQUE
);
-- Key envelopes addressed to this device, one per epoch manifest.
CREATE TABLE IF NOT EXISTS sync_envelopes (
    manifest BLOB PRIMARY KEY CHECK (length(manifest) = 48),
    bytes BLOB NOT NULL
);
"#;

/// v15: goal references (#212, ADR 0004). A project, or the newest
/// occurrence of a repeating series, can name the goal in the Goals app it
/// serves. Only the ID is stored; the goal itself lives in the Goals app.
pub const MIGRATION_V15: &str = r#"
ALTER TABLE projects ADD COLUMN goal_id TEXT;
ALTER TABLE tasks ADD COLUMN goal_id TEXT;
"#;

/// v14: joining a collection and publishing what an admin signs (#37). A
/// joining device keeps its request until the admin's transition arrives;
/// an admin keeps every control and envelope it signed for others, to
/// resend byte for byte until acknowledged (signing again would fork).
pub const MIGRATION_V14: &str = r#"
CREATE TABLE IF NOT EXISTS sync_enrolling (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    application BLOB NOT NULL CHECK (length(application) = 16),
    tenant BLOB NOT NULL CHECK (length(tenant) = 16),
    collection BLOB NOT NULL CHECK (length(collection) = 16),
    root BLOB NOT NULL CHECK (length(root) = 48),
    device BLOB NOT NULL CHECK (length(device) = 48),
    key_name TEXT NOT NULL,
    request BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS sync_publish (
    seq INTEGER PRIMARY KEY,
    bytes BLOB NOT NULL UNIQUE,
    acked INTEGER NOT NULL DEFAULT 0 CHECK (acked IN (0, 1))
);
"#;

/// v16: receiving other devices' sealed records (#39). Each writer's
/// records apply in its signed chain order, once each; a record that waits
/// for its key, its writer's admission or its predecessor is kept pending,
/// and one that can never apply (after its writer's closing head, or under
/// a frozen lineage) is kept too, never applied and never discarded.
pub const MIGRATION_V16: &str = r#"
CREATE TABLE IF NOT EXISTS sync_received (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48)
);
CREATE TABLE IF NOT EXISTS sync_receive_heads (
    incarnation BLOB PRIMARY KEY CHECK (length(incarnation) = 32),
    head BLOB NOT NULL CHECK (length(head) = 48)
);
CREATE TABLE IF NOT EXISTS sync_pending (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    bytes BLOB NOT NULL,
    reason TEXT NOT NULL,
    seq INTEGER NOT NULL
);
"#;

/// v17: where this device's sync client has read each relay log up to
/// (#39). A cursor is saved only after its page is durably applied, and
/// forgotten when the relay's storage generation changes.
pub const MIGRATION_V17: &str = r#"
CREATE TABLE IF NOT EXISTS sync_cursors (
    log TEXT PRIMARY KEY CHECK (log IN ('authority', 'records')),
    cursor BLOB NOT NULL
);
"#;

/// v18: checkpoints (#40, docs/SYNC_CHECKPOINTS.md). Parts this device
/// made wait in `sync_checkpoint_out` until the relay acknowledges them;
/// parts received wait in `sync_checkpoint_parts` until their checkpoint
/// is complete. `sync_checkpoints` keeps every complete checkpoint's
/// coverage with what became of it, refused ones as evidence. A device
/// that started from a checkpoint knows each covered chain only by its
/// length and head (`sync_receive_base`). `reach` is the earliest covered
/// record met again since, walking back from the head by hash, and each one
/// met again is kept in `sync_covered`. New tables only, so the migration
/// can run again over a database that already has them.
pub const MIGRATION_V18: &str = r#"
CREATE TABLE IF NOT EXISTS sync_checkpoint_out (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    checkpoint BLOB NOT NULL CHECK (length(checkpoint) = 48),
    part INTEGER NOT NULL,
    bytes BLOB NOT NULL,
    acked INTEGER NOT NULL DEFAULT 0 CHECK (acked IN (0, 1))
);
CREATE TABLE IF NOT EXISTS sync_checkpoint_parts (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    checkpoint BLOB NOT NULL CHECK (length(checkpoint) = 48),
    author BLOB NOT NULL CHECK (length(author) = 48),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    epoch INTEGER NOT NULL,
    plaintext BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS sync_checkpoints (
    seq INTEGER PRIMARY KEY,
    id BLOB NOT NULL UNIQUE CHECK (length(id) = 48),
    coverage BLOB NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('accepted', 'superseded', 'refused')),
    reason TEXT,
    -- How many engine updates this device had journalled when it accepted
    -- the checkpoint, to space its own checkpoints.
    journal INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS sync_receive_base (
    incarnation BLOB PRIMARY KEY CHECK (length(incarnation) = 32),
    base INTEGER NOT NULL CHECK (base > 0),
    base_head BLOB NOT NULL CHECK (length(base_head) = 48),
    reach BLOB CHECK (reach IS NULL OR length(reach) = 48)
);
CREATE TABLE IF NOT EXISTS sync_covered (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48)
);
"#;

/// v19: receiving hardened after the internal review (#45,
/// docs/SYNC_DURABLE_RECEIVE.md).
///
/// - `sync_received` and `sync_covered` keep each record's predecessor and
///   chain position, so a second signed successor of one record is seen as
///   a fork, and a checkpoint's head is compared with the record at its
///   position. Rows from before have neither, and take no part in either.
/// - `sync_pending` is keyed by record ID and digest, so bytes under a
///   genuine record's ID never displace it, and indexed by what each row
///   waits for, so a newly applied record or key retries only the rows it
///   unblocks. `authenticated` is 0 for a row whose signature this device
///   could not check yet (its manifest is unknown): such rows are kept
///   within a small budget, never applied or carried without
///   authentication. The v16 rows move to `sync_pending_v16` and are
///   received again, once, at the next receive.
/// - `sync_quarantine` keeps each refused record's ID, digest and reason,
///   with its bytes when a member signed it (evidence), within a budget.
/// - `sync_frozen` is a writer lineage this device froze on evidence it
///   holds: a second signed successor, or a record past a closing head.
/// - `sync_checkpoint_parts` are grouped by checkpoint and author, so one
///   member's parts never spoil another's checkpoint; `digest` compares a
///   part met again by its bytes, and `part` and `total` let a checkpoint
///   be assembled once, when its last part arrives;
///   `sync_checkpoint_waits` records a complete checkpoint that waits for a
///   writer's admission, so it is judged again only once that arrives;
///   `sync_checkpoints.verified` is 0 for one accepted on claims this device
///   could not check, which never decides another.
pub const MIGRATION_V19: &str = r#"
ALTER TABLE sync_received ADD COLUMN previous BLOB
    CHECK (previous IS NULL OR length(previous) = 48);
ALTER TABLE sync_received ADD COLUMN position INTEGER;
CREATE INDEX IF NOT EXISTS idx_sync_received_link ON sync_received(incarnation, previous);
CREATE INDEX IF NOT EXISTS idx_sync_received_position ON sync_received(incarnation, position);
CREATE INDEX IF NOT EXISTS idx_sync_received_digest ON sync_received(incarnation, digest);
ALTER TABLE sync_covered ADD COLUMN previous BLOB
    CHECK (previous IS NULL OR length(previous) = 48);
ALTER TABLE sync_covered ADD COLUMN position INTEGER;
CREATE INDEX IF NOT EXISTS idx_sync_covered_link ON sync_covered(incarnation, previous);
CREATE INDEX IF NOT EXISTS idx_sync_covered_position ON sync_covered(incarnation, position);
ALTER TABLE sync_pending RENAME TO sync_pending_v16;
CREATE TABLE sync_pending (
    seq INTEGER PRIMARY KEY,
    record_id BLOB NOT NULL CHECK (length(record_id) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48),
    bytes BLOB NOT NULL,
    reason TEXT NOT NULL,
    awaits BLOB,
    authenticated INTEGER NOT NULL CHECK (authenticated IN (0, 1)),
    UNIQUE (record_id, digest)
);
CREATE INDEX idx_sync_pending_awaits ON sync_pending(reason, awaits);
CREATE INDEX idx_sync_pending_digest ON sync_pending(digest);
CREATE TABLE sync_quarantine (
    seq INTEGER PRIMARY KEY,
    record_id BLOB NOT NULL CHECK (length(record_id) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48),
    reason TEXT NOT NULL,
    bytes BLOB,
    UNIQUE (record_id, digest)
);
CREATE TABLE sync_frozen (
    author BLOB PRIMARY KEY CHECK (length(author) = 48),
    reason TEXT NOT NULL,
    -- The digest of the record already held at the contested place, if any.
    held BLOB CHECK (held IS NULL OR length(held) = 48),
    -- The signed record that contradicted it.
    bytes BLOB NOT NULL
);
ALTER TABLE sync_checkpoint_parts ADD COLUMN digest BLOB
    CHECK (digest IS NULL OR length(digest) = 48);
-- The part's index, and on part 0 the checkpoint's part count, so a
-- checkpoint is assembled only once all its parts are here.
ALTER TABLE sync_checkpoint_parts ADD COLUMN part INTEGER;
ALTER TABLE sync_checkpoint_parts ADD COLUMN total INTEGER;
CREATE INDEX IF NOT EXISTS idx_sync_checkpoint_parts_group
    ON sync_checkpoint_parts(checkpoint, author);
CREATE INDEX IF NOT EXISTS idx_sync_checkpoint_parts_author
    ON sync_checkpoint_parts(author);
CREATE TABLE sync_checkpoint_waits (
    checkpoint BLOB NOT NULL CHECK (length(checkpoint) = 48),
    author BLOB NOT NULL CHECK (length(author) = 48),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    PRIMARY KEY (checkpoint, author)
);
ALTER TABLE sync_checkpoints ADD COLUMN verified INTEGER NOT NULL DEFAULT 1
    CHECK (verified IN (0, 1));
"#;

/// v20: request IDs of batches (#203, `Database::batch_once`). A caller
/// that retries a batch whose answer it never got names the request, and
/// the retry returns the stored result instead of changing anything again.
/// Rows belong to this device, are never synced, and are dropped after a
/// day.
pub const MIGRATION_V20: &str = r#"
CREATE TABLE IF NOT EXISTS batch_requests (
    id TEXT PRIMARY KEY,
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    result BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_batch_requests_created ON batch_requests(created_at);
"#;

/// v21: limits of durable receive closed (#45, docs/SYNC_DURABLE_RECEIVE.md).
/// `sync_pending.origin` is where in the relay's record log a kept record
/// was read, in the storage generation the records cursor reads.
/// `sync_rewind` is the earliest such place of a record let go of while it
/// could not be authenticated, with the manifest that was current then: once
/// the manifest changes, the records cursor moves back to read it again.
pub const MIGRATION_V21: &str = r#"
ALTER TABLE sync_pending ADD COLUMN origin INTEGER;
CREATE TABLE IF NOT EXISTS sync_rewind (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation BLOB NOT NULL CHECK (length(generation) = 16),
    sequence INTEGER NOT NULL,
    manifest BLOB NOT NULL CHECK (length(manifest) = 48)
);
"#;

/// v22: a relay restore's republishing survives a restart (#45). The relay's
/// storage generation changed, so every control this device knows goes back
/// to it, whoever signed it. The row stays until a round has published them
/// all; while it is here, the next round publishes them again.
pub const MIGRATION_V22: &str = r#"
CREATE TABLE IF NOT EXISTS sync_republish (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1)
);
"#;

/// v23: automation clients (#200, #203). Each agent or tool allowed to use
/// the automation interface, with its permissions (bits the interface
/// defines) and the SHA-256 verifier of its token, never the token itself.
/// A client with no verifier has no token: it acts only inside the app
/// (Links), or has not been allowed yet. The rows belong to this device:
/// they are never synced, and leaving a collection keeps them.
pub const MIGRATION_V23: &str = r#"
CREATE TABLE IF NOT EXISTS automation_clients (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    permissions INTEGER NOT NULL CHECK (permissions BETWEEN 0 AND 255),
    verifier BLOB UNIQUE CHECK (verifier IS NULL OR length(verifier) = 32),
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
    created_at INTEGER NOT NULL
);
"#;

/// The schema a new database is created with: every table, index and
/// constraint Matters uses, in one transaction, with the fingerprint of
/// this text (`super::db::baseline_fingerprint`).
///
/// Before the first release this is edited in place, and a database made
/// from another baseline is refused (`MattersError::PreReleaseSchema`).
/// From the first release on it is frozen, and every change is a numbered
/// migration after it (docs/SPEC.md, "Schema changes").
pub const BASELINE: &str = r#"
-- Schema bookkeeping ------------------------------------------------------

-- The baseline is version 1; each later migration adds its version, in
-- the transaction that applies it.
CREATE TABLE schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at INTEGER NOT NULL
);

-- The fingerprint of the baseline this database was made from, written
-- with it. Opening refuses a database whose fingerprint is not this
-- build's.
CREATE TABLE schema_baseline (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    fingerprint BLOB NOT NULL CHECK (length(fingerprint) = 32),
    created_at INTEGER NOT NULL
);

-- Areas, projects, headings, tasks and checklists -------------------------
--
-- `sort_order` is a list key, a rank among siblings. Trash is a timestamp
-- beside `status` (`trashed_at`), so a trashed item keeps its completion
-- state; trashing an area takes its projects and tasks with it.

CREATE TABLE areas (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    trashed_at INTEGER
);
CREATE INDEX idx_areas_trashed ON areas(trashed_at);

CREATE TABLE projects (
    id TEXT PRIMARY KEY NOT NULL,
    area_id TEXT REFERENCES areas(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    start_date TEXT,
    time_of_day TEXT,
    is_someday INTEGER NOT NULL DEFAULT 0,
    deadline TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    completed_at INTEGER,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    trashed_at INTEGER,
    -- The goal in the Goals app this project serves (#212, ADR 0004).
    -- Only the ID is stored; the goal itself lives in the Goals app.
    goal_id TEXT
);
CREATE INDEX idx_projects_status ON projects(status);
CREATE INDEX idx_projects_area ON projects(area_id);
CREATE INDEX idx_projects_trashed ON projects(trashed_at);

CREATE TABLE headings (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE tasks (
    id TEXT PRIMARY KEY NOT NULL,
    area_id TEXT REFERENCES areas(id) ON DELETE SET NULL,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    heading_id TEXT REFERENCES headings(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    start_date TEXT,
    time_of_day TEXT,
    is_someday INTEGER NOT NULL DEFAULT 0,
    deadline TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    completed_at INTEGER,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    trashed_at INTEGER,
    -- Today keeps its own manual order, separate from the task's order in
    -- its Inbox, area or project (`sort_order`).
    today_order REAL NOT NULL DEFAULT 0,
    -- 1 on a task that finishing its project closed, so reopening the
    -- project reopens exactly those (#55). Only a closed task is marked.
    closed_by_project INTEGER NOT NULL DEFAULT 0,
    -- A local time of day on the start date (#60).
    reminder_time TEXT,
    -- Repeating tasks (#61): the newest occurrence of a series carries the
    -- rule (JSON); every occurrence names its series (its first
    -- occurrence's id) and the date it was for.
    repeat_rule TEXT,
    repeat_series TEXT,
    repeat_date TEXT,
    -- On the newest occurrence of a series: the goal it serves (#212).
    goal_id TEXT
);
CREATE INDEX idx_tasks_status ON tasks(status);
CREATE INDEX idx_tasks_start_date ON tasks(start_date);
CREATE INDEX idx_tasks_project ON tasks(project_id);
CREATE INDEX idx_tasks_area ON tasks(area_id);
CREATE INDEX idx_tasks_heading ON tasks(heading_id);
CREATE INDEX idx_tasks_trashed ON tasks(trashed_at);
CREATE INDEX idx_tasks_repeat_series ON tasks(repeat_series);

CREATE TABLE checklist_items (
    id TEXT PRIMARY KEY NOT NULL,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    is_completed INTEGER NOT NULL DEFAULT 0,
    sort_order REAL NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
-- A task's checklist is read by task, in order, on every list reload
-- (progress) and when a task opens.
CREATE INDEX idx_checklist_items_task ON checklist_items(task_id, sort_order);

-- Tags (#57) ---------------------------------------------------------------
--
-- A tag can be nested under another (`parent_id`; deleting the parent lifts
-- its children, as `Database::delete_tag` does), names are unique ignoring
-- case, and tasks, projects and areas take tags.

CREATE TABLE tags (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    parent_id TEXT REFERENCES tags(id) ON DELETE SET NULL,
    sort_order REAL NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX idx_tags_name_nocase ON tags(name COLLATE NOCASE);
CREATE INDEX idx_tags_parent ON tags(parent_id);

CREATE TABLE task_tags (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, tag_id)
);
CREATE INDEX idx_task_tags_tag ON task_tags(tag_id);

CREATE TABLE project_tags (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (project_id, tag_id)
);
CREATE INDEX idx_project_tags_tag ON project_tags(tag_id);

CREATE TABLE area_tags (
    area_id TEXT NOT NULL REFERENCES areas(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (area_id, tag_id)
);
CREATE INDEX idx_area_tags_tag ON area_tags(tag_id);

-- This device's own records, never synced ----------------------------------

-- The reminders this device has shown (#60), by task and local date and
-- time, so each is shown once.
CREATE TABLE reminder_deliveries (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    due TEXT NOT NULL,
    delivered_at INTEGER NOT NULL,
    PRIMARY KEY (task_id, due)
);

-- Request IDs of batches (#203, `Database::batch_once`). A caller that
-- retries a batch whose answer it never got names the request, and the
-- retry returns the stored result instead of changing anything again. Rows
-- are dropped after a day.
CREATE TABLE batch_requests (
    id TEXT PRIMARY KEY,
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    result BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_batch_requests_created ON batch_requests(created_at);

-- Automation clients (#200, #203): each agent or tool allowed to use the
-- automation interface, with its permissions (bits the interface defines)
-- and the SHA-256 verifier of its token, never the token itself. A client
-- with no verifier has no token: it acts only inside the app (Links), or
-- has not been allowed yet. Leaving a collection keeps them.
CREATE TABLE automation_clients (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    permissions INTEGER NOT NULL CHECK (permissions BETWEEN 0 AND 255),
    verifier BLOB UNIQUE CHECK (verifier IS NULL OR length(verifier) = 32),
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
    created_at INTEGER NOT NULL
);

-- Sync: the engine's journal (#35) -----------------------------------------
--
-- Every engine update, local or received, in commit order; `outgoing` marks
-- local ones. `sync_state` exists once sync is enabled. Both stay empty
-- while sync is off.

CREATE TABLE sync_journal (
    seq INTEGER PRIMARY KEY,
    bytes BLOB NOT NULL,
    outgoing INTEGER NOT NULL CHECK (outgoing IN (0, 1))
);

CREATE TABLE sync_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    enabled_at INTEGER NOT NULL
);

-- Sync: sealed records (#36) -----------------------------------------------
--
-- Each recorded local update is sealed in its own write transaction;
-- `sync_writers` holds each writer incarnation and its record-chain head.

CREATE TABLE sync_writers (
    incarnation BLOB PRIMARY KEY CHECK (length(incarnation) = 32),
    opened_at INTEGER NOT NULL,
    head BLOB CHECK (head IS NULL OR length(head) = 48)
);

CREATE TABLE sync_records (
    seq INTEGER PRIMARY KEY REFERENCES sync_journal(seq),
    record_id BLOB NOT NULL UNIQUE CHECK (length(record_id) = 32),
    incarnation BLOB NOT NULL REFERENCES sync_writers(incarnation),
    bytes BLOB NOT NULL,
    acked INTEGER NOT NULL DEFAULT 0 CHECK (acked IN (0, 1))
);

-- Sync: this device's membership of a collection (#37) ---------------------
--
-- The device's private keys live in the platform keyring under `key_name`;
-- SQLite holds only public, signed or encrypted material. The authority is
-- rebuilt on each open by replaying `sync_controls` in order.

CREATE TABLE sync_device (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    application BLOB NOT NULL CHECK (length(application) = 16),
    tenant BLOB NOT NULL CHECK (length(tenant) = 16),
    collection BLOB NOT NULL CHECK (length(collection) = 16),
    document BLOB NOT NULL CHECK (length(document) = 16),
    root BLOB NOT NULL CHECK (length(root) = 48),
    device BLOB NOT NULL CHECK (length(device) = 48),
    key_name TEXT NOT NULL,
    -- active: writes seal. revoked or frozen: writes are kept locally,
    -- unsent, for explicit recovery.
    state TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'revoked', 'frozen'))
);

-- Signed control records in the order this device accepted them, with the
-- competing record of a fork as evidence.
CREATE TABLE sync_controls (
    seq INTEGER PRIMARY KEY,
    bytes BLOB NOT NULL UNIQUE
);

-- Key envelopes addressed to this device, one per epoch manifest.
CREATE TABLE sync_envelopes (
    manifest BLOB PRIMARY KEY CHECK (length(manifest) = 48),
    bytes BLOB NOT NULL
);

-- A joining device keeps its request until the admin's transition arrives.
CREATE TABLE sync_enrolling (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    application BLOB NOT NULL CHECK (length(application) = 16),
    tenant BLOB NOT NULL CHECK (length(tenant) = 16),
    collection BLOB NOT NULL CHECK (length(collection) = 16),
    root BLOB NOT NULL CHECK (length(root) = 48),
    device BLOB NOT NULL CHECK (length(device) = 48),
    key_name TEXT NOT NULL,
    request BLOB NOT NULL
);

-- An admin keeps every control and envelope it signed for others, to resend
-- byte for byte until acknowledged (signing again would fork).
CREATE TABLE sync_publish (
    seq INTEGER PRIMARY KEY,
    bytes BLOB NOT NULL UNIQUE,
    acked INTEGER NOT NULL DEFAULT 0 CHECK (acked IN (0, 1))
);

-- A relay restore's republishing (#45): the relay's storage generation
-- changed, so every control this device knows goes back to it, whoever
-- signed it. The row stays until a round has published them all; while it
-- is here, the next round publishes them again.
CREATE TABLE sync_republish (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1)
);

-- Sync: receiving other devices' sealed records (#39, #45) -----------------
--
-- docs/SYNC_DURABLE_RECEIVE.md. Each writer's records apply in its signed
-- chain order, once each. `sync_received` keeps each applied record's
-- predecessor and chain position, so a second signed successor of one
-- record is seen as a fork, and a checkpoint's head is compared with the
-- record at its position.

CREATE TABLE sync_received (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48),
    previous BLOB CHECK (previous IS NULL OR length(previous) = 48),
    position INTEGER
);
CREATE INDEX idx_sync_received_link ON sync_received(incarnation, previous);
CREATE INDEX idx_sync_received_position ON sync_received(incarnation, position);
CREATE INDEX idx_sync_received_digest ON sync_received(incarnation, digest);

CREATE TABLE sync_receive_heads (
    incarnation BLOB PRIMARY KEY CHECK (length(incarnation) = 32),
    head BLOB NOT NULL CHECK (length(head) = 48)
);

-- A record that waits for its key, its writer's admission or its
-- predecessor is kept pending, and one that can never apply (after its
-- writer's closing head, or under a frozen lineage) is kept too, never
-- applied and never discarded. Keyed by record ID and digest, so bytes
-- under a genuine record's ID never displace it, and indexed by what each
-- row waits for, so a newly applied record or key retries only the rows it
-- unblocks. `authenticated` is 0 for a row whose signature this device
-- could not check yet (its manifest is unknown): such rows are kept within
-- a small budget, never applied or carried without authentication.
-- `origin` is where in the relay's record log the row was read, in the
-- storage generation the records cursor reads.
CREATE TABLE sync_pending (
    seq INTEGER PRIMARY KEY,
    record_id BLOB NOT NULL CHECK (length(record_id) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48),
    bytes BLOB NOT NULL,
    reason TEXT NOT NULL,
    awaits BLOB,
    authenticated INTEGER NOT NULL CHECK (authenticated IN (0, 1)),
    origin INTEGER,
    UNIQUE (record_id, digest)
);
CREATE INDEX idx_sync_pending_awaits ON sync_pending(reason, awaits);
CREATE INDEX idx_sync_pending_digest ON sync_pending(digest);

CREATE TABLE sync_pending_v16 (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    bytes BLOB NOT NULL,
    reason TEXT NOT NULL,
    seq INTEGER NOT NULL
);

-- Each refused record's ID, digest and reason, with its bytes when a member
-- signed it (evidence), within a budget.
CREATE TABLE sync_quarantine (
    seq INTEGER PRIMARY KEY,
    record_id BLOB NOT NULL CHECK (length(record_id) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48),
    reason TEXT NOT NULL,
    bytes BLOB,
    UNIQUE (record_id, digest)
);

-- A writer lineage this device froze on evidence it holds: a second signed
-- successor, or a record past a closing head.
CREATE TABLE sync_frozen (
    author BLOB PRIMARY KEY CHECK (length(author) = 48),
    reason TEXT NOT NULL,
    -- The digest of the record already held at the contested place, if any.
    held BLOB CHECK (held IS NULL OR length(held) = 48),
    -- The signed record that contradicted it.
    bytes BLOB NOT NULL
);

-- Where this device's sync client has read each relay log up to. A cursor
-- is saved only after its page is durably applied, and forgotten when the
-- relay's storage generation changes.
CREATE TABLE sync_cursors (
    log TEXT PRIMARY KEY CHECK (log IN ('authority', 'records')),
    cursor BLOB NOT NULL
);

-- The earliest place in the record log of a record let go of while it
-- could not be authenticated, with the manifest that was current then: once
-- the manifest changes, the records cursor moves back to read it again.
CREATE TABLE sync_rewind (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation BLOB NOT NULL CHECK (length(generation) = 16),
    sequence INTEGER NOT NULL,
    manifest BLOB NOT NULL CHECK (length(manifest) = 48)
);

-- Sync: checkpoints (#40, docs/SYNC_CHECKPOINTS.md) ------------------------

-- Parts this device made, until the relay acknowledges them.
CREATE TABLE sync_checkpoint_out (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    checkpoint BLOB NOT NULL CHECK (length(checkpoint) = 48),
    part INTEGER NOT NULL,
    bytes BLOB NOT NULL,
    acked INTEGER NOT NULL DEFAULT 0 CHECK (acked IN (0, 1))
);

-- Parts received, until their checkpoint is complete. Grouped by checkpoint
-- and author, so one member's parts never spoil another's checkpoint;
-- `digest` compares a part met again by its bytes.
CREATE TABLE sync_checkpoint_parts (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    checkpoint BLOB NOT NULL CHECK (length(checkpoint) = 48),
    author BLOB NOT NULL CHECK (length(author) = 48),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    epoch INTEGER NOT NULL,
    plaintext BLOB NOT NULL,
    digest BLOB CHECK (digest IS NULL OR length(digest) = 48),
    -- The part's index, and on part 0 the checkpoint's part count, so a
    -- checkpoint is assembled only once all its parts are here.
    part INTEGER,
    total INTEGER
);
CREATE INDEX idx_sync_checkpoint_parts_group
    ON sync_checkpoint_parts(checkpoint, author);
CREATE INDEX idx_sync_checkpoint_parts_author
    ON sync_checkpoint_parts(author);

-- A complete checkpoint that waits for a writer's admission, so it is judged
-- again only once that arrives.
CREATE TABLE sync_checkpoint_waits (
    checkpoint BLOB NOT NULL CHECK (length(checkpoint) = 48),
    author BLOB NOT NULL CHECK (length(author) = 48),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    PRIMARY KEY (checkpoint, author)
);

-- Every complete checkpoint's coverage with what became of it, refused ones
-- as evidence.
CREATE TABLE sync_checkpoints (
    seq INTEGER PRIMARY KEY,
    id BLOB NOT NULL UNIQUE CHECK (length(id) = 48),
    coverage BLOB NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('accepted', 'superseded', 'refused')),
    reason TEXT,
    -- How many engine updates this device had journalled when it accepted
    -- the checkpoint, to space its own checkpoints.
    journal INTEGER NOT NULL DEFAULT 0,
    -- 0 for one accepted on claims this device could not check, which never
    -- decides another.
    verified INTEGER NOT NULL DEFAULT 1 CHECK (verified IN (0, 1))
);

-- A device that started from a checkpoint knows each covered chain only by
-- its length and head. `reach` is the earliest covered record met again
-- since, walking back from the head by hash.
CREATE TABLE sync_receive_base (
    incarnation BLOB PRIMARY KEY CHECK (length(incarnation) = 32),
    base INTEGER NOT NULL CHECK (base > 0),
    base_head BLOB NOT NULL CHECK (length(base_head) = 48),
    reach BLOB CHECK (reach IS NULL OR length(reach) = 48)
);

-- Each covered record met again, with its predecessor and position, as
-- `sync_received` keeps them.
CREATE TABLE sync_covered (
    record_id BLOB PRIMARY KEY CHECK (length(record_id) = 32),
    incarnation BLOB NOT NULL CHECK (length(incarnation) = 32),
    digest BLOB NOT NULL CHECK (length(digest) = 48),
    previous BLOB CHECK (previous IS NULL OR length(previous) = 48),
    position INTEGER
);
CREATE INDEX idx_sync_covered_link ON sync_covered(incarnation, previous);
CREATE INDEX idx_sync_covered_position ON sync_covered(incarnation, position);
"#;
