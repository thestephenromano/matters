# Encrypted sync: independent review packet

Status: a review of `main` is under way for [#45](https://github.com/thestephenromano/matters/issues/45); the commit it covers is recorded there. The request to the reviewer is in [REVIEW_REQUEST.md](REVIEW_REQUEST.md). This packet describes `main` as of #291. Nothing in it records a finding or a release decision.

This packet gives an independent reviewer what to review, where it is, and what we need answered. The review must assess the **pinned** protocol and implementation at one source revision, which the maintainer fixes when the review starts.

## 1. What the reviewer gets

| Item | Where |
| --- | --- |
| Source revision under review | the `main` commit the review checks out, recorded on #45 and tagged `review/45` |
| Design and threat model | `docs/SYNC_DESIGN.md` |
| Post-quantum suite decision | `docs/decisions/0002-post-quantum-sync.md` |
| CRDT engine and merge semantics | `docs/decisions/0001-crdt-adoption.md` |
| Relay storage and transport | `docs/decisions/0003-relay-components.md` |
| Content-record contract | `docs/SYNC_RECORD_CONTRACT.md`, `docs/protocol/sync-record-v0.cddl` |
| Key distribution, enrollment, removal, recovery | `docs/SYNC_KEY_DISTRIBUTION.md`, `docs/protocol/sync-key-distribution-v0.cddl` |
| Writer lifecycle and durable receive | `docs/SYNC_WRITER_LIFECYCLE.md`, `docs/SYNC_DURABLE_RECEIVE.md` |
| Checkpoints | `docs/SYNC_CHECKPOINTS.md`, `docs/protocol/sync-checkpoint-v0.cddl` |
| Relay service contract | `docs/SYNC_SERVICE_CONTRACT.md`, `docs/protocol/sync-relay-v0.cddl`, `docs/protocol/sync-relay-v0-conformance.json` |
| Self-hosting and operations | `docs/SELF_HOSTING.md`, `packaging/relay/` |
| User-facing guidance | `docs/SYNCING.md` |
| Verification map | `docs/SYNC_VERIFICATION.md` |
| Evidence records | `docs/evidence/`, `experiments/sync-prototype/evidence/` |
| Implementation | `crates/matters-sync` (codecs, crypto, authority), `crates/matters-core/src/storage` (`sealing`, `receive`, `enrollment`, `membership`, `checkpoint`, `sync`, and `schema`, the one baseline schema, refused if it differs), `crates/matters-sync-client`, `crates/matters-relay`, `crates/matters-sync-app` |
| Dependency pins and licence policy | `Cargo.lock`, `deny.toml`, the `Cargo.toml` comments naming each decision |

To reproduce every gate, run `ci/check.sh`. The PostgreSQL-backed parts are in `docs/SYNC_VERIFICATION.md`.

## 2. Questions for the reviewer

**Protocol composition**
1. Does the record transcript bind everything a receiver relies on? Header fields, kind, epoch, manifest, author, incarnation and predecessor are each signed with ML-DSA-87 and authenticated by AES-256-GCM, under a per-record HKDF key.
2. Does the derivation of a fresh record ID and key per seal rule out key and nonce reuse? Consider crashes, copied databases, restores from backup and concurrent handles.
3. Are the signature contexts (`matters-sync/v0/<kind>`) and HKDF labels separated enough across every object type?

**Membership and authority**

4. Can a transition, writer claim, envelope or root recovery ever be admitted by a party without the authority the contract states? Include replays, stale manifests and forks.
5. Is the enrollment binding (HMAC under the invitation secret) sound against a relay that substitutes keys, replays requests or withholds the mailbox?
6. Root recovery makes a new generation, signed with the root key derived from the words and the route. Are its freeze-clearing rules and the root session's narrow scope at the relay safe?

**Writers and receive**

7. Can a revoked or stale writer's records, or a frozen lineage's, ever become applied state? And can a device that applied a branch a signed closing prefix later excludes fail to say so? `Database::diverged_members` (`SYNC_DURABLE_RECEIVE.md`, "An excluded branch stays visible") is meant to find every such case from durable records, and never to report one that a missing link leaves unproven.
8. Can a malicious member's checkpoint make an honest device with history apply, or lose, anything? A fresh device's limit is stated in SYNC_CHECKPOINTS.md.

**Service boundary and metadata**

9. Does the relay ever need, receive or log content keys or plaintext? Check what it parses: route, kind, record ID, signer, sizes, and the public parts of authority objects.
10. Is the metadata it observes (SYNCING.md) complete and accurately stated?

**Inputs, deployment and updates**

11. Parsers, fuzz targets and limits: what remains unbounded?
12. Self-hosted deployment: secret handling, TLS at the proxy, the metrics' redaction, and backup and restore semantics.
13. Software and update trust: what must change before any claim about resisting future impersonation? Consider package signing and the provenance of updates.

## 3. How findings are recorded

Each finding becomes a GitHub issue that links the report section. It names its severity, an owner, and the evidence that will show it fixed (a test, a gate or a document change).

A release-blocking finding stays open until it is fixed and that evidence passes. A change to the protocol after the review goes back to the reviewer for the changed part.

## 4. Release checklist (draft)

Before real users' data reaches a hosted pilot:
- [ ] The review report covers the pinned revision, and its scope is recorded.
- [ ] No open finding contradicts the security or durability contract.
- [ ] Every accepted residual risk is listed in §5. None waives a core requirement.
- [ ] Every gate in SYNC_VERIFICATION.md passes on the release candidate, the weekly suite included.
- [ ] Dependency versions, supported platforms, build configuration and update-trust assumptions are recorded with the evidence.
- [ ] A rollback plan exists: the previous client release keeps working against the relay (versioned API), and the relay is restored from backup with a new generation (SELF_HOSTING.md).
- [ ] Public claims match §6.
- [ ] The maintainer records release readiness and the pilot's constraints.

## 5. Residual risks to state

- **Compromised endpoints.** A device's malware has its keys and its tasks.
- **A withholding relay.** It can delay or drop. Devices keep their changes, but cannot prove they have everything.
- **Fresh-device freshness.** A device starting from a checkpoint trusts the relay to offer the newest.
- **Honest members.** A member can author dishonest content. Devices with history detect contradictions with what they hold.
- **Historical keys.** A removed device keeps the keys of epochs it was in, and anything it already held.
- **Metadata.** The relay sees each record's clear header and size: who wrote it, when, its writer's chain, its batch and its kind. It also sees membership history, invitation use and the joining device's address and public keys, when each device is connected, device counts and network addresses, and keeps all of it as long as it keeps the collection. `docs/SYNCING.md` lists it in full. Records are not padded.
- **Hostile engine payloads.** A member's signed update or checkpoint is decoded by Loro, which bounds neither memory nor CPU time: an update under 100 bytes can decode to gigabytes, since Loro's op columns are run-length encoded. Each is decoded first in a child process, the app's own binary in check mode, under an address-space and CPU limit with a wall-clock deadline: 256 MiB and 10 s for an update; 512 MiB plus 96 MiB per MiB, and 10 s plus 2 s per MiB, for a snapshot; never more than half the machine's memory (`SYNC_DURABLE_RECEIVE.md`, "Engine resources", and `SYNC_CHECKPOINTS.md`, "Limits", give the measured honest peaks the budgets were chosen from). What exceeds its budget is refused for good, with its reason; decoding failures and panics are contained to the record. What remains: a hostile payload can spend its budget in the child once; one that passed is decoded again in the app; the state built by merging an update's operations is not bounded, only their decoding; an honest checkpoint larger than its budget is refused like a dishonest one; a device short of memory, whose child the system kills, retries the page rather than refusing it. Linux only.
- **Log growth.** The authority log is not compacted: it grows by one writer claim per writing open (an open's first seal; an open that writes nothing adds nothing) and with every membership change. A joining or recovering device holds it in memory within the client's caps (`docs/SYNC_KEY_DISTRIBUTION.md` gives the arithmetic), and the relay bounds it with the route's byte quota. The planned compaction is an admin-signed authority summary that replaces retired writers' claims and old epochs' envelopes; it is not implemented.
- **Waiting records.** A device keeps a bounded number of records it cannot authenticate yet. A flood of forgeries can push out a genuine one. The device reads the log again from it once the membership next changes, and once for each later change. A flood that outlasts every change keeps it out: in effect, that is the relay withholding it.
- **Frozen lineages.** A lineage frozen on fork evidence stays frozen until the admin removes the device; its closing frontier then decides which chain applies. A device that applied another branch before the fork became visible keeps what it applied. It finds this from its durable records (`Database::diverged_members`, #291), and its Sync dialog then says its tasks may differ from the other devices, instead of a healthy status, after the forked device is removed and across restarts. Nothing repairs it yet (#282): the user compares the devices' tasks, or stops syncing on this device, which keeps its copy. Only received chains are checked, so finding nothing is not proof that every device holds the same tasks. A replacement writer whose closed prefix holds a refused or frozen record never applies its content.
- **Update trust.** A compromised update channel is a compromised endpoint. Releases are cut by a workflow that attests SLSA build provenance, signed through Sigstore with the workflow's GitHub identity, for both Flatpak bundles and the relay image, and publishes a `SHA256SUMS` file (`docs/RELEASING.md` gives the checks). No release has been cut yet. Provenance binds a file to the commit and workflow run that built it; it does not show the source was benign, and rests on who can push a tag or change the workflow. There is no signed update channel yet: no GPG-signed Flatpak repository or bundle, and no Flathub listing. Each needs a key the maintainer holds (Flathub signs with its own), and is a maintainer step. Until then a user checks each release by hand before installing it, nothing checks an update automatically, and no claim about resisting future impersonation through updates can be made.

## 6. Claims, bounded by evidence (draft)

Claims that may be made once the checklist passes, each with its evidence:
- **Encryption.** Tasks are encrypted and signed on the device with ML-KEM-1024/P-384 hybrid key distribution, ML-DSA-87 signatures and AES-256-GCM (ADR 0002; the record contract's independent vectors).
- **What the relay holds.** It stores only ciphertext and signed public material (the service contract; the relay's parsing code).
- **Convergence.** Devices converge on recorded adversarial schedules with no lost acknowledged edits (convergence tests, 8 schedules per change and 48 weekly).
- **Review.** "Independently reviewed by <reviewer> at <revision>", once that is true.

Not to be claimed: blanket "quantum-safe" or "unbreakable"; "audited" or "certified" beyond the actual review; zero data loss after a relay restored from an older backup; availability guarantees.
