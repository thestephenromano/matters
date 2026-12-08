# Issue #45 remediation drafts — not published

> **Maintainer addendum, 2026-12-08.** Published by the maintainer's decision: no release has been cut, no hosted relay serves real users, and the supplied stack keeps the relay listener private. The reviewed revision is tagged `review/45`. The findings are tracked as [#298](https://github.com/thestephenromano/matters/issues/298) (SR45-01), [#299](https://github.com/thestephenromano/matters/issues/299) (SR45-03), [#300](https://github.com/thestephenromano/matters/issues/300) (G45-02), [#301](https://github.com/thestephenromano/matters/issues/301) (G45-03) and [#302](https://github.com/thestephenromano/matters/issues/302) (G45-04); SR45-02 stays with [#282](https://github.com/thestephenromano/matters/issues/282). SR45-01's repair is [#304](https://github.com/thestephenromano/matters/pull/304) (`837f6ba`): the relay reads a connection's opening bytes under its header deadline, and `server::tests::a_peer_that_does_not_say_which_protocol_in_time_is_dropped` now holds the reproducer's invariant for every incomplete HTTP/2 preface. The review's reproducer passes against it, and #298 stays open for the reviewer to re-check the changed boundary. The report below and its evidence are kept as the reviewer wrote them; the evidence manifest's hashes still match.

These drafts accompany the [review report](SECURITY_REVIEW_2026-12-08.md). Each applies to `437567aad22977e8257e0e8c4e6b2d852317e0ca`. Proposed owner: `thestephenromano`, to assign or delegate; no assignment has been made. Publish only after the maintainer's disclosure decision, consistent with [the private reporting instructions](REVIEW_REQUEST.md#reporting). Existing issue [#282](https://github.com/thestephenromano/matters/issues/282) owns the fork-reconciliation work and should not be duplicated.

## SR45-01: relay protocol detection bypasses the header deadline

Suggested title: `Security: bound the relay's protocol-detection handshake`

Parent: #45. Severity: medium, availability. Proposed owner: relay maintainer. Release-blocking for the documented direct-listener timeout guarantee.

The server's first-byte `peek` deadline ends as soon as a peer sends `P`. Hyper-util 0.1.21 then waits for the rest of a matching HTTP/2 preface before creating the HTTP connection. HTTP/1 header timers, HTTP/2 keepalives and request concurrency limits do not cover this state. Unauthenticated peers able to reach the relay listener can retain sockets/tasks beyond the configured deadline. The supplied Compose stack keeps that listener private; remote reachability through Caddy has not been established.

Report: [SR45-01](SECURITY_REVIEW_2026-12-08.md#sr45-01-protocol-detection-has-no-deadline). [Bounded localhost reproducer](repros/README.md) and [observed output](../evidence/security-review-2026-12-08/partial-preface.log). A 100 ms deadline closes silent/partial-GET controls but not `P` or a longer incomplete HTTP/2 prefix within 700 ms.

Acceptance:

- Cover protocol detection/initial handshake with a deadline at the accepted-connection boundary, using existing transport APIs where suitable.
- The retained reproducer passes; all incomplete HTTP/2 preface prefixes close within the bound.
- Valid HTTP/1, HTTP/2 and long-lived hint sockets continue working; timeout/cancellation releases resources.
- Re-run operations tests and document/test public versus internal listener exposure.
- Re-review the changed boundary and link the patch, exact candidate SHA and verification output here and in #45.

## SR45-03: triage the yanked pin-project-lite pin

Suggested title: `Dependencies: resolve the yanked pin-project-lite 0.2.17 warning`

Parent: #45. Severity: low, maintenance. Proposed owner: dependency maintainer.

The refreshed `ci/deny.sh` gate passes but warns that the locked `pin-project-lite 0.2.17` was yanked. [Review finding](SECURITY_REVIEW_2026-12-08.md#sr45-03-a-yanked-dependency-passes-the-current-policy). Yanking alone does not establish a vulnerability; the upstream reason remains to be determined.

Acceptance:

- Record upstream evidence explaining the yank.
- Update to an appropriate release and run the affected gates, or record a justified release-specific exception and removal condition.
- Decide whether yanked-version warnings should fail policy; keep that decision distinct from existing unmaintained-crate exceptions #174/#192.
- Attach the resulting lockfile identity and current advisory scan.

## G45-02: complete exact-suite interoperability and errata evidence

Suggested title: `Security: verify the exact hybrid HPKE suite independently`

Parent: #45; existing adoption references #33/#36. Type: release-blocking assurance gap, not a demonstrated exploit. Proposed owner: crypto maintainer with the independent reviewer.

The published vector in `experiments/sync-prototype/tests/crypto_probe.rs` uses AES-128-GCM. Production uses Base-mode MLKEM768-P256/HKDF-SHA256/AES-256-GCM through hpke-rs 0.8.0/libcrux. The latter is tested with a same-provider round trip. [Review evidence gap](SECURITY_REVIEW_2026-12-08.md#release-blocking-assurance-work).

Acceptance:

- Pin the exact hybrid specification revision and independent implementation/vector provenance.
- Verify the full selected suite, including key derivation, encapsulation, info/AAD, ciphertext/tag, and malformed/context/key rejection cases.
- Map applicable FIPS 203/204 errata to the selected provider versions and record the disposition.
- Run and retain results for the supported target/provider paths; distinguish portable and optimized coverage.
- Have the reviewer assess the application composition and the resulting evidence.

## G45-03: establish and enforce crypto usage budgets

Suggested title: `Security: close the record-key usage and exhaustion gate`

Parent: #45; existing contract references #33/#34/#36. Type: release-blocking assurance gap, not a demonstrated exploit. Proposed owner: protocol maintainer with the crypto reviewer.

The `2^32` records/epoch number is an honest random-ID collision budget. It does not establish a complete multi-user derived-key/AEAD security bound or verification-attempt policy, and the production seal path has no corresponding per-device exhaustion allocation. [Review evidence gap](SECURITY_REVIEW_2026-12-08.md#release-blocking-assurance-work).

Acceptance:

- Derive and review aggregate security bounds for record/envelope usage, record lengths, verification attempts and device/epoch counts.
- Specify enforceable device allocations, rotation, exhaustion and recovery behavior compatible with offline operation, crashes, copied databases and restores.
- Record why operational quotas/rate limits do or do not contribute to each bound.
- Implement the approved policy at its owning boundary with exhaustion, rollback, collision-injection and entropy-failure tests.
- Re-review any protocol change and publish only the resulting bounded claim.

## G45-04: assemble release-candidate gates and platform evidence

Suggested title: `Release: assemble the encrypted-sync candidate evidence matrix`

Parent: #45; verification map #43. Type: release-blocking verification gap. Proposed owner: release maintainer.

Per-change CI passed at the reviewed revision, but the latest successful weekly run inspected used another SHA. Native Flatpak smoke tests do not establish full cryptographic known-answer/negative-test coverage on every supported path. [Review evidence gap](SECURITY_REVIEW_2026-12-08.md#release-blocking-assurance-work).

Acceptance:

- Pin the actual release candidate and record source, lockfile, build features, compiler, image/runtime digests and supported targets.
- Run the relevant complete weekly campaign and release gates on that candidate, archiving actual output and explicit skips.
- Execute the crypto suite across supported architectures and portable/optimized implementations, with comparable vectors.
- Record the deployment settings, update-trust assumptions, rollback compatibility and restore rehearsal.
- Link independent review/remediation evidence and the maintainer's readiness decision; keep #45 open until its checklist is met.
