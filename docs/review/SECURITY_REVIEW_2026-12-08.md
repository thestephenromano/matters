# Encrypted-sync security and reliability review — 2026-12-08

> **Maintainer addendum, 2026-12-08.** Published by the maintainer's decision: no release has been cut, no hosted relay serves real users, and the supplied stack keeps the relay listener private. The reviewed revision is tagged `review/45`. The findings are tracked as [#298](https://github.com/thestephenromano/matters/issues/298) (SR45-01), [#299](https://github.com/thestephenromano/matters/issues/299) (SR45-03), [#300](https://github.com/thestephenromano/matters/issues/300) (G45-02), [#301](https://github.com/thestephenromano/matters/issues/301) (G45-03) and [#302](https://github.com/thestephenromano/matters/issues/302) (G45-04); SR45-02 stays with [#282](https://github.com/thestephenromano/matters/issues/282). SR45-01's repair is [#304](https://github.com/thestephenromano/matters/pull/304) (`837f6ba`): the relay reads a connection's opening bytes under its header deadline, and `server::tests::a_peer_that_does_not_say_which_protocol_in_time_is_dropped` now holds the reproducer's invariant for every incomplete HTTP/2 preface. The review's reproducer passes against it, and #298 stays open for the reviewer to re-check the changed boundary. The report below and its evidence are kept as the reviewer wrote them; the evidence manifest's hashes still match.

**Disposition: do not approve a real-user hosted rollout from this evidence.**

This is a source review and verification record for [Issue #45](https://github.com/thestephenromano/matters/issues/45), following [the review packet](SYNC_REVIEW_PACKET.md). It identifies a reproduced relay timeout bypass, carries forward the unresolved fork-reconciliation limit, and identifies the evidence still needed for release. No production behavior was changed. This report does not establish independent cryptographic review, certification, or maintainer release approval.

## Revision and scope

Production source: `437567aad22977e8257e0e8c4e6b2d852317e0ca` (`main` when inspected). The working tree was clean before review. No release tag was created. The reproducer was temporarily added as an integration test, run against this source, then removed from the test directory; its source is retained [separately](repros/issue45_preface.rs).

Packet amendment: [PR #297](https://github.com/thestephenromano/matters/pull/297), head `0fd0504d1b4127851481e48a3aa5243d93d89eba`, was inspected while open. Its base is the exact production revision above and it changes only `SYNC_REVIEW_PACKET.md` and `REVIEW_REQUEST.md`. This report incorporates its corrected module list, expanded question 7 and received-chain-only divergence limit. It does not treat the packet's updated status as independent-review completion. The proposed `review/45` tag was absent from the GitHub refs API when checked, and #45's comments did not yet record this revision. The SHA here is the review anchor; external tagging/issue updates remain a maintainer step under the requested private handling.

The [evidence manifest](../evidence/security-review-2026-12-08/manifest.json) records source and lockfile identities, dependency versions/checksums and resolved features, toolchain, host, commands, results, CI links and retained artifact hashes. Local execution used `betelgeuse`, Intel Core i9-10920X, Linux x86_64, Rust 1.100.0, PostgreSQL 18.7, and Cargo's default debug test profile. No performance or capacity claim is inferred from these tests.

The review traced these enforcement boundaries:

| Boundary | Source inspected | Assessment |
| --- | --- | --- |
| Record encoding and authentication | `matters-sync/src/{wire,record,control_signature}.rs` | Canonical, bounded parsing; signature over original bytes; route/header binding; verification before decryption. No bypass found in inspected paths. |
| Key distribution and membership | `matters-sync/src/authority.rs`, `authority/{message,identity,envelope,enrollment,recovery,session}.rs` | Pinned root, device IDs binding both keys, context-separated transcripts, admin-authorized transitions, signed key commitments, root-only recovery. Remaining assurance gates below. |
| Local key lifecycle and enrollment | `matters-core/src/storage/{membership,enrollment,sealing}.rs`, `matters-keyring/src/lib.rs` | Keyring-backed device seeds, random per-seal IDs, transactional outbox, writer fencing, invitation binding and history-key recovery. |
| Durable receive and checkpoints | `matters-core/src/storage/{receive,checkpoint,sync_store,db}.rs`, relevant CRDT decode/isolation functions | Signature/epoch/actor/chain checks precede application; transactional rollback reloads the engine; child-process decoding budgets. Fork reconciliation remains limited. |
| Relay authorization and storage | `matters-relay/src/{api,store,sessions,server,metrics}.rs` | Route/session checks, transactional current-roster upload checks, scoped root sessions, public-transition signature authority, bounded bodies and redacted metric labels. Connection admission has SR45-01. |
| Network client and app boundary | `matters-sync-client/src/lib.rs`, sync daemon initialization, existing app/client integration tests | HTTPS except loopback, no redirects, bounded response/page handling, recovery/reenrollment paths; app behavior also supported by tests. Not an exhaustive UI review. |
| Deployment and software trust | `packaging/relay/`, `docs/{SELF_HOSTING,RELEASING}.md`, CI/release/weekly workflows, `deny.toml` | Secret-file DB password, private relay/metrics ports in Compose, TLS proxy, pinned actions, separate build/publish permissions, manual provenance verification. Actual hosted configuration and repository rules were not audited. |

This is selective manual inspection plus the tests listed below, not a line-by-line audit of every dependency, a side-channel review, a proof of composition, or a penetration test of a running deployment. Loro internals and cryptographic primitive implementations were not independently audited. Source-level observations below are scoped accordingly.

## Findings and remediation register

New findings are retained locally under the private-reporting instruction in [REVIEW_REQUEST.md](REVIEW_REQUEST.md#reporting), confirmed by the maintainer during this review. [Ready-to-file issue drafts](SECURITY_REMEDIATION_DRAFTS_2026-12-08.md) link back to this report. No public vulnerability issue or comment has been sent. Owners below are proposed responsibility, not a recorded acceptance or GitHub assignment. Turning drafts into linked remediation issues remains required before #45 can close.

| ID | Severity / type | Status and release effect | Proposed owner / tracking |
| --- | --- | --- | --- |
| SR45-01 | Medium, availability defect | Confirmed. Repair the connection deadline before treating the relay listener's documented slow-peer bound as satisfied. For a pilot, verify network reachability and proxy behavior as well. | Relay maintainer; [draft](SECURITY_REMEDIATION_DRAFTS_2026-12-08.md#sr45-01-relay-protocol-detection-bypasses-the-header-deadline) |
| SR45-02 | Medium, known reliability limit | Existing divergence is surfaced, not reconciled. Blocks claims of convergence after recovery from conflicting writer histories. | Sync maintainer; [#282](https://github.com/thestephenromano/matters/issues/282) |
| SR45-03 | Low, dependency maintenance | `pin-project-lite 0.2.17` is reported yanked. Triage the reason before accepting this lockfile for release; no vulnerability is inferred from yanking alone. | Dependency maintainer; [draft](SECURITY_REMEDIATION_DRAFTS_2026-12-08.md#sr45-03-triage-the-yanked-pin-project-lite-pin) |

### SR45-01: protocol detection has no deadline

**Location:** `crates/matters-relay/src/server.rs:121–149`, with the pinned `hyper-util 0.1.21` implementation of `ReadVersion::poll` in `src/server/conn/auto/mod.rs:339–378`.

The server times out a `TcpStream::peek` for its first byte. Once any byte arrives, it hands the socket to `serve_connection_with_upgrades`. Hyper-util first identifies the protocol by comparing bytes with the HTTP/2 preface. A matching incomplete prefix such as the single byte `P` leaves `ReadVersion` waiting. The HTTP/1 header timer and HTTP/2 keepalive configuration have not started at that stage. The request timeout and semaphore operate on parsed requests, so neither covers this socket.

**Reproduction:** [source](repros/issue45_preface.rs), [instructions](repros/README.md), [captured output](../evidence/security-review-2026-12-08/partial-preface.log). With a 100 ms header deadline and a 700 ms observation window:

| Bytes sent | Closed within the observation window |
| --- | --- |
| None | Yes |
| Incomplete HTTP/1 `GET` headers | Yes |
| `P` | No |
| `PRI * HTTP/2.0\r\n` | No |

The test fails its desired invariant with `[true, true, false, false]`. This establishes that the configured deadline is bypassed; the observation window alone does not measure indefinite retention. Source inspection explains why there is no subsequent application timer in this state.

**Impact and prerequisites:** an unauthenticated peer that can reach the relay's TCP listener can retain a socket and connection task without consuming a request permit. Repetition can pressure file descriptors and memory. No exhaustion campaign was run, and no data disclosure or authentication bypass was demonstrated. The supplied Compose stack exposes Caddy, not the relay port; a remote exploit through that stack is **not** established. The internal listener remains affected, and the direct-listener bound explicitly promised in `SELF_HOSTING.md` is false for this input.

**Root cause and remedy:** the deadline is attached to first-byte arrival and HTTP processing, leaving the protocol-detection state between them unbounded. Enforce a deadline covering initial protocol detection/handshake at the accepted-connection boundary. Evaluate the existing hyper/hyper-util APIs or a bounded I/O adapter; do not add a new transport protocol. Avoid an unconditional timeout around an entire healthy connection, which would break long-lived hint sockets. Decide whether accepted connections also need a global cap, independently of request concurrency.

**Closure evidence:** retain the reproducer as a passing regression test after remediation; exercise silent, partial HTTP/1, every incomplete HTTP/2 preface prefix, a complete successful HTTP/2 handshake, and healthy long-lived HTTP/WebSocket connections. Verify cancellation releases connections. Re-run existing server/operations tests and test the chosen deployment's public and internal listener exposure.

### SR45-02: recovery does not reconcile previously applied losing branches

This is already tracked in #282. A receiver can apply a member's signed branch before seeing a contradictory handoff or fork. A later administrative closing frontier may select another branch. The receiver retains its already committed operations; another device that saw the frontier first never applies them.

At this revision, `Database::diverged_members` and the app's status path surface the condition. Therefore the older issue description's assertion that both devices report healthy sync is not the current complete behavior. The remaining problem is convergence, not absence of a warning.

**Evidence:** `matters-core/tests/receive_limits_tests.rs::a_closed_prefix_that_does_not_lead_on_from_what_was_applied_applies_nothing`, `revocation_tests.rs`, `receive.rs::outside_prefix`/`diverged_members`, and the existing #282 report. The focused core suite exercises this case. The ordinary convergence schedules do not establish reconciliation of this scenario.

**PR #297's expanded question 7:** `outside_prefix` walks authenticated retained predecessor records back from the signed closing head. It reports exclusion on an empty close or a provable earlier/different applied position, and does not call an absent link divergence. `diverged_members` enumerates durable received heads, including removed devices; it does not enumerate this device's own sealed chains and returns no result before membership is resumed. The core tests cover an excluded branch, an empty close, restart after removal, and a missing link that later fills without divergence. `matters-sync-app::tests::received_edits_outside_a_closing_prefix_cannot_look_synced` passes and shows `Health::Diverged` overriding UpToDate, Syncing and Retrying states; the bridge and QML map it to the conflicting-copy warning. No additional bypass was found in this inspected path. An empty result still does not prove agreement across devices, and this is test/source evidence, not an exhaustive proof of every possible durable state.

**Closure evidence:** choose an explicit reconciliation policy (rebuild from admitted history or compensating operations, with an applicability review before implementation), preserve/export excluded and unsent edits, and test two receivers with opposite delivery orders through restart and checkpoint bootstrap. Assert the chosen common state and preservation of recoverable edits. Until then, state the freeze/divergence limit explicitly; do not count a visible warning as successful reconciliation.

### SR45-03: a yanked dependency passes the current policy

`ci/deny.sh` completed successfully with `warning[yanked]` for `pin-project-lite 0.2.17`, alongside duplicate-version warnings. The lockfile is reproducible, but a green gate does not mean no dependency warning exists. The existing unmaintained-crate exceptions remain [#174](https://github.com/thestephenromano/matters/issues/174) and [#192](https://github.com/thestephenromano/matters/issues/192).

Record the upstream reason for the yank and either update with compatibility evidence or document a bounded exception. A yank is not evidence of a security exploit. The review did not establish its reason. Decide deliberately whether yanked versions should refuse the gate; preserve the separate treatment of justified unmaintained-package exceptions.

## Release-blocking assurance work

These are incomplete required evidence, not newly demonstrated cryptographic attacks.

| ID | Missing evidence | Why present evidence does not close it | Closure / proposed owner |
| --- | --- | --- | --- |
| G45-01 | Independent review and maintainer readiness | This report and passing tests do not establish an independent cryptographic assessment. #45 still requires a selected reviewer and an explicit readiness record. | Reviewer assesses the pinned implementation and material remediations; maintainer records pilot constraints and release decision. |
| G45-02 | Exact-suite interoperability and standards/errata mapping | The published prototype vector uses MLKEM768-P256/HKDF-SHA256/**AES-128-GCM**. Production uses **AES-256-GCM**; its same-provider round trip cannot detect shared implementation mistakes. ADR 0002 explicitly leaves exact-suite independent interoperability open. | Crypto owner provides independently generated complete selected-suite vectors, positive/negative cases, specification revision and provider provenance, and records disposition of applicable FIPS errata. [Draft](SECURITY_REMEDIATION_DRAFTS_2026-12-08.md#g45-02-complete-exact-suite-interoperability-and-errata-evidence). |
| G45-03 | Quantitative crypto usage limits and enforcement | The provisional `2^32` records per CEK epoch is only an honest random-ID collision calculation. `SYNC_RECORD_CONTRACT.md` explicitly says it is not a multi-user GCM/KDF/forgery bound or globally enforceable allocation. No per-device cryptographic exhaustion counter was found in the seal path. Relay storage quotas and request rate limits do not supply this proof. | Crypto owner/reviewer derives the bound; protocol owner defines enforceable allocation, rotation/exhaustion and failure handling, including offline/clone/restore cases. [Draft](SECURITY_REMEDIATION_DRAFTS_2026-12-08.md#g45-03-establish-and-enforce-crypto-usage-budgets). |
| G45-04 | Full release-candidate gate evidence | Per-change CI passed on this revision. The newest successful weekly run inspected is on a different revision. Flatpak smoke tests on two architectures do not execute the full crypto suite on every optimized/portable path. | Release owner assembles the complete weekly campaign and platform/provider matrix on the selected candidate, with actual job output and explicit skips. [Draft](SECURITY_REMEDIATION_DRAFTS_2026-12-08.md#g45-04-assemble-release-candidate-gates-and-platform-evidence). |

The [FIPS 203 publication page](https://csrc.nist.gov/pubs/fips/203/final) still identifies potential updates (planning note 2025-11-17); the [FIPS 204 page](https://csrc.nist.gov/pubs/fips/204/final) identifies potential updates (2026-07-31). These pages were checked on the review date. The spreadsheets were not analyzed here, so **errata conformance is not established**. [RFC 9180's security considerations](https://www.rfc-editor.org/rfc/rfc9180.html#name-security-considerations) remain a composition reference, not validation of this application's hybrid suite or lifecycle.

## Answers to the packet's review questions

1. **Transcript binding:** record header bytes enter both AEAD AAD and HKDF info; the signature covers the original signed frame. Parsing checks duplicated route/kind/author fields. Envelope info/AAD bind route, recipient fingerprint, purpose, manifest and epoch; the signed epoch commitment rejects a different CEK. Tests mutate context/author/epoch and check independent record vectors. This supports those bindings, not a proof of the entire suite.
2. **Nonces, restores and clones:** production sealing draws fresh 32-byte OS-random record IDs and uses a derived key with a zero nonce; exact ciphertext is stored transactionally and reused for retries. New opens use new incarnations; superseded handles are fenced. Local record-ID uniqueness is checked at insertion after sealing, while the earlier prototype text describes pre-seal reservations. No ciphertext leaves through the outbox before commit. This distinction belongs in the independent review; randomness/collision assumptions and usage budgets remain G45-03. No claim of mathematically impossible collision is justified.
3. **Domain separation:** distinct kind-specific ML-DSA contexts and recovery/invitation/record derivation labels were found. The suite is versioned and unknown suites fail; no classical fallback was found. Full cross-protocol assurance remains G45-01/G45-02.
4. **Authority:** membership checks the predecessor admin, sequence, epoch, roster identities and retired IDs. Competing authenticated successors freeze authority. Writer claims bind document/device/incarnation/actor and detect conflicting lineage steps. The relay's sessionless transition path still verifies authority; a session alone cannot authorize membership.
5. **Enrollment:** invitation HMACs bind the root, manifest, device and both public keys; the candidate self-signs. The relay receives the lookup and binding, not the secret. One accepted enrollment advances the manifest, making the old invitation stale. This is not the original ADR's three-message KEM-possession challenge; the current `SYNC_KEY_DISTRIBUTION.md`/implementation is the review target. Possessing an invitation is an enrollment authority, so its display/exchange is part of the trusted endpoint boundary.
6. **Recovery:** 24 words encode a random 256-bit secret; separate labeled, route-bound derivations yield root and recovery-KEM keys. Recovery uses the pinned root and a new generation; conflicting root recoveries freeze. Root relay sessions cannot upload content or act as an ordinary member. Withholding and stale-history limits remain.
7. **Stale/revoked/frozen writers and divergence visibility:** receivers enforce epoch membership, signatures, actor ownership, chain position and closing prefixes before application. Still-current members can contribute appropriately authorized historical records; possession of an old CEK alone is insufficient. SR45-02 records both the reconciliation limit and the expanded PR #297 visibility checks: excluded received branches remain reported across removal/restart, missing links do not falsely prove divergence, and the warning overrides transport health. Own sealed chains are outside that detector's scope.
8. **Checkpoints:** assembly bounds parts/payload and checks coverage hashes; writer/actor and snapshot-version consistency are checked. A device with history judges coverage without importing that checkpoint into its existing document. `start_from_checkpoint` is restricted to a device holding no synced history. A fresh device cannot independently establish the truth or freshness of all member-signed history; do not turn consistency checks into an honesty claim.
9. **Ciphertext-only relay:** traced upload/store/session/control paths use signed clear protocol objects and ciphertext, not CEKs or decrypted task payloads. The relay does not depend on `matters-core` in production. Metrics use fixed route templates and status codes. This is source/test evidence, not a forensic scan of a real deployment, backups or third-party proxy logs.
10. **Metadata:** route, device identities, public keys, membership/recovery/invitation activity, record kinds/sizes/IDs/chains/batches and network timing/addresses remain visible. Records are unpadded. Network observation gives arrival/connectivity timing, not proof of when an offline edit happened. Writer claims are lazy at first seal, not every idle open.
11. **Malformed input/resources:** codecs have fixed shapes and byte/count limits, client responses/pages are capped, and authenticated engine blobs are preflighted in a child. The parser/fuzz corpus and malicious-input tests support these controls. SR45-01 remains; decoding preflight also does not bound the subsequent merged live document or total history, and an authorized member can spend repeated allowed budgets.
12. **Deployment:** the supplied stack separates database secrets from Caddy, keeps relay/metrics private, and excludes operator export from public proxy routes. Remote PostgreSQL must use verified TLS as documented. Byte quotas must be explicitly set; authenticated rate limits default off. No actual hosted values, backup retention, repository rules or operator access were examined. A production pilot needs evidence of those settings and a restore rehearsal.
13. **Software/update trust:** the release workflow separates unprivileged builds from attestation/publishing and pins actions. Sigstore/GitHub provenance identifies origin, not benign source or reproducibility. Manual bundle verification is required; a signed automatic update channel and post-quantum update-authentication chain are not established. Classical tag/TLS/Sigstore or proposed GPG trust cannot support a blanket future-impersonation claim. No new update infrastructure is selected by this report.

## Verification and reproduction

The manifest and retained logs are authoritative for results and test counts. The ordinary suites and the deliberate failing reproducer must be read separately.

The core/crypto/keyring run completed with successful harness summaries reporting 637 passes and zero failures, plus 18 custom engine-isolation checks. Twelve ignored entries are retained explicitly in the manifest (crash workers and a fixture-generation helper); these totals may include subprocess harness output and are not a unique-test count. The PostgreSQL relay/client/app run completed all three suites with summaries reporting 74 passes, zero failures and zero ignored tests, including the default eight convergence schedules. The reproducer separately failed the intended deadline invariant, as reported in SR45-01.

```sh
cargo test --locked -p matters-sync -p matters-core -p matters-keyring
ci/deny.sh
docker compose -f crates/matters-relay/compose.yaml -p matters-review-45 up -d --wait
MATTERS_RELAY_TEST_DATABASE_URL=postgres://postgres:relay@localhost:55432/postgres \
  MATTERS_RELAY_REQUIRE_DB=1 ci/relay-tests.sh
docker compose -f crates/matters-relay/compose.yaml -p matters-review-45 down -v
```

The first relay attempt ran under the original filesystem/network sandbox and failed to connect to PostgreSQL with `Operation not permitted`; that is environmental, not a product finding. It was rerun after permission changed. The dependency gate likewise needed access to its advisory-cache lock and network before it could run successfully. These attempts are distinguished in the manifest.

Remote evidence observed:

- [Per-change CI](https://github.com/thestephenromano/matters/actions/runs/48160399768) and [prototype CI](https://github.com/thestephenromano/matters/actions/runs/48160399782) report success at the reviewed SHA. This includes x86_64/aarch64 Flatpak build/install/start/update jobs and the relay deployment smoke job. This review inspected workflow definitions and job status; it did not independently reproduce every remote job or archive every CI artifact.
- [Latest successful weekly run inspected](https://github.com/thestephenromano/matters/actions/runs/47756112096) used `cc5feda90b4abd42383ffdcbebd9d346030dcc19`, not the reviewed revision. It cannot close the candidate-specific weekly gate.
- `ci/fuzz.sh` and mutation gates are change-sensitive. A green job name alone does not prove all targets/mutations ran. Corpus replay in the local suites is not a fresh 600-second-per-target campaign.

The keyring tests exercise oo7's encrypted file backend and persistence with synthetic seeds. They do not exercise a live desktop Secret Service daemon, portal interaction, or locked/unavailable desktop-keyring behavior; those need separate environment-specific evidence.

No full local `ci/check.sh`, weekly fuzz campaign, portable/optimized cross-target crypto comparison, deployed service penetration test, or release-provenance verification was performed. These omissions constrain release readiness, not the validity of the reproduced defect.

## Release acceptance and rollback

- [ ] Record the independent reviewer's identity, scope and exact candidate SHA; reassess material changes since that SHA.
- [ ] Resolve SR45-01 with regression evidence and validate deployment exposure; triage SR45-03.
- [ ] Resolve G45-02 and G45-03 with checked artifacts, not a dependency/library assurance claim.
- [ ] Make a maintainer decision on SR45-02 consistent with the promised contract; a residual risk cannot waive a core convergence requirement.
- [ ] Complete the relevant candidate-specific weekly, target, tenant-isolation, recovery, crypto, packaging and deployment gates, recording skips explicitly.
- [ ] Record actual pilot configuration: image digests, verified DB TLS if remote, route quotas, rate/concurrency limits, private metrics/export, backup retention, credential custody, tag/workflow protection and update-verification procedure.
- [ ] Rehearse rollback with synthetic data and retain its evidence. Check schema compatibility first: an older relay refuses a database migrated by a newer build. Keep a compatible image plus a consistent backup of ciphertext, authority and envelopes; stop writers during restore, restore the whole backup, then create a fresh relay storage generation before reopening traffic. Do not edit CEKs or resume an old RNG/counter to recover service. Retain client databases/outboxes and check republishing and convergence. Missing records that no device still holds cannot be recovered from an older backup.
- [ ] Check previous-client compatibility against the chosen server/schema. A versioned URL alone does not prove rollback compatibility.
- [ ] Record the maintainer's release decision, pilot constraints, accepted risks and named operational owner. Keep #45 open until its actual acceptance criteria are satisfied.

## Residual risks and bounded claims

Retain the packet's limits: compromised endpoints and update channels expose keys/plaintext; a relay can withhold or destroy; fresh clients cannot prove global freshness; authorized members can author dishonest content/history; removed devices retain historical keys and plaintext; metadata and unpadded sizes remain observable; local SQLite/WAL/exports are plaintext; key zeroization is best effort, including provider stack-copy limits; engine preflight does not bound merged state; authority/history grow and quotas can stop progress; and SR45-02 can leave devices visibly divergent.

Present current engineering evidence as follows: canonical record and authority bindings are checked by the named vectors and rejection tests at this revision; durable retry/restore and tenant isolation are exercised by the recorded test scenarios; relay storage paths handle ciphertext and signed public material. Any convergence statement must name the actual schedules and exclude unsupported recovery cases. NIST-standardized algorithms, draft hybrid composition, provider implementation assurance, application tests and independent review are separate claims. Do not claim independent audit completion, certification, universal convergence, zero loss after an older backup restore, or blanket quantum safety/future-impersonation resistance.
