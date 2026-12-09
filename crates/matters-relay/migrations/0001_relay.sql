-- The relay's store (#38, docs/SYNC_SERVICE_CONTRACT.md, ADR 0003).
-- Opaque signed bytes only: no content keys, no plaintext, no task fields.
--
-- The one baseline schema (#45). Before the first release a schema change
-- edits this file, and a database made from another baseline, or by the
-- numbered migrations of earlier pre-releases, is refused at start with
-- nothing in it changed: its applied migrations do not match this build's.
-- Numbered migrations resume after this one from the first release.

-- A provisioned route: (application, tenant, collection), its pinned root
-- key, its storage generation and its counters. Appends to one route
-- serialize on this row.
CREATE TABLE routes (
    id BIGSERIAL PRIMARY KEY,
    application BYTEA NOT NULL CHECK (length(application) = 16),
    tenant BYTEA NOT NULL CHECK (length(tenant) = 16),
    collection BYTEA NOT NULL CHECK (length(collection) = 16),
    root_key BYTEA NOT NULL CHECK (length(root_key) = 2592),
    generation BYTEA NOT NULL CHECK (length(generation) = 16),
    record_high_water BIGINT NOT NULL DEFAULT 0 CHECK (record_high_water >= 0),
    authority_high_water BIGINT NOT NULL DEFAULT 0 CHECK (authority_high_water >= 0),
    -- Operator quota on stored bytes, records and authority objects
    -- alike; NULL is unlimited.
    quota_bytes BIGINT CHECK (quota_bytes IS NULL OR quota_bytes >= 0),
    used_bytes BIGINT NOT NULL DEFAULT 0 CHECK (used_bytes >= 0),
    -- Operator quota on the record count (the contract's "max records per
    -- route"); NULL is unlimited.
    quota_records BIGINT CHECK (quota_records IS NULL OR quota_records >= 0),
    UNIQUE (application, tenant, collection)
);

-- Content records, gapless per route in commit order. A record ID is
-- unique per route for ever; its bytes never change. `snapshot` marks
-- checkpoint parts (`snapshot` records, #40), so a new device can find the
-- newest checkpoint without reading the whole log; the relay reads only
-- the record's clear kind, never its contents.
CREATE TABLE records (
    route BIGINT NOT NULL REFERENCES routes (id),
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    record_id BYTEA NOT NULL CHECK (length(record_id) = 32),
    digest BYTEA NOT NULL CHECK (length(digest) = 48),
    bytes BYTEA NOT NULL,
    snapshot BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (route, sequence),
    UNIQUE (route, record_id)
);
CREATE INDEX records_snapshots ON records (route, sequence DESC) WHERE snapshot;

-- Authority objects (genesis, transitions, writer claims, key envelopes),
-- addressed by the SHA-384 of their bytes, in acceptance order.
CREATE TABLE authority (
    route BIGINT NOT NULL REFERENCES routes (id),
    sequence BIGINT NOT NULL CHECK (sequence > 0),
    digest BYTEA NOT NULL CHECK (length(digest) = 48),
    kind TEXT NOT NULL,
    bytes BYTEA NOT NULL,
    PRIMARY KEY (route, sequence),
    UNIQUE (route, digest)
);

-- Device sessions (docs/SYNC_SERVICE_CONTRACT.md "Device sessions").
-- A challenge is single-use and expires after 60 s; a token is stored
-- only as its SHA-384 and lasts at most 15 minutes. Times are Unix ms.
-- Every challenge drops the route's expired challenges and sessions
-- (sessions.rs); the expiry indexes keep those deletes from scanning.
CREATE TABLE challenges (
    challenge BYTEA PRIMARY KEY CHECK (length(challenge) = 32),
    route BIGINT NOT NULL REFERENCES routes (id),
    device BYTEA NOT NULL CHECK (length(device) = 48),
    expires_at BIGINT NOT NULL
);
CREATE INDEX challenges_expiry ON challenges (route, expires_at);
CREATE TABLE sessions (
    token_hash BYTEA PRIMARY KEY CHECK (length(token_hash) = 48),
    route BIGINT NOT NULL REFERENCES routes (id),
    device BYTEA NOT NULL CHECK (length(device) = 48),
    expires_at BIGINT NOT NULL
);
CREATE INDEX sessions_expiry ON sessions (route, expires_at);

-- The enrollment mailbox (#42). A device joining through an invitation
-- leaves its signed enrollment request under the invitation's lookup ID,
-- which is derived from the invitation secret the relay never sees. The
-- admin's device collects it. Requests are short-lived and bounded per route.
CREATE TABLE enrollments (
    route BIGINT NOT NULL REFERENCES routes (id),
    lookup BYTEA NOT NULL CHECK (length(lookup) = 16),
    request BYTEA NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (route, lookup)
);

-- Invitations the route's admin registered (#45). The enrollment mailbox
-- takes a request only under a registered, unexpired invitation's lookup,
-- so nobody who merely knows the route can fill it.
CREATE TABLE invitations (
    route BIGINT NOT NULL REFERENCES routes (id),
    lookup BYTEA NOT NULL CHECK (length(lookup) = 16),
    registered_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (route, lookup)
);
