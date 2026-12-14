# Cryptographic review of encrypted sync — #45

Review date: 2026-12-09 (local). Private working report; not submitted to GitHub.

> **Maintainer addendum, 2026-12-09.** Published by the maintainer's decision, as the December 8 record was. The report and its evidence are kept as the reviewer wrote them; the evidence manifest's hashes still match. Since the reviewed revision `d1de0db`, this stack adds:
> - **CR45-01:** the reviewer's corrected usage-budget text is in `docs/SYNC_RECORD_CONTRACT.md` with this record.
> - **CR45-02:** reported upstream as [celabshq/libcrux#1706](https://github.com/celabshq/libcrux/issues/1706), and dispositioned in `docs/evidence/fips-203-204-errata-2026-12-09.md` (#313): accepted, at about 2^-347 per ML-DSA-87 signature, until a libcrux release raises the limit.
> - **Independent ML-DSA-87 is a permanent CI gate (#311):** NIST's ACVP key generation, signing and verification vectors (70 cases), and Go's `crypto/mldsa` in both directions under every context Matters signs with. The OpenSSL probe here stays a review-only third reference.
> - **Every target and backend path (#312):** CI runs every matters-sync test on x86_64 and aarch64, with libcrux's SIMD backend and portable-only, and compares AVX2 and NEON with portable byte for byte.
> - **#299's policy:** in #314.
>
> One correction to "Executed evidence". libcrux-ml-dsa and libcrux-ml-kem 0.0.11 compile their SIMD backend into every x86_64 (AVX2) and aarch64 (NEON) build through their build scripts, outside Cargo's feature graph, and pick it at run time. So the standalone build was not limited to the portable path. #312's equivalence test shows AVX2 and portable agree byte for byte on such a host.

**Disposition:** retain the present construction, subject to the qualifications below. No high- or critical-severity cryptographic defect was confirmed in the examined paths. This completes a source and protocol-composition review of the revision identified below; it does not approve a release. There are two low-severity findings, one addressed by local documentation changes and one requiring a provider/errata disposition. The remaining release evidence is listed in [the candidate matrix](RELEASE_CANDIDATE_EVIDENCE_2026-12-09.md).

## Revision, scope and method

Reviewed production source: `d1de0dbed469f3daea8a73bcd6ec5d115cb25237`. The historical `review/45` tag and [December 8 report](SECURITY_REVIEW_2026-12-08.md) describe an earlier revision; neither is silently retargeted. PR #297's expanded fork/divergence question is included. This review also covers the subsequent suite change, seal allocation and HPKE interoperability work (#306, #309, #310).

The selected suite is HPKE Base / MLKEM1024-P384 (`0x0051`) / HKDF-SHA384 (`0x0002`) / AES-256-GCM (`0x0002`), pinned to draft-ietf-hpke-pq-05; pure ML-DSA-87 signatures; SHA-384 identities and chain hashes; and HKDF-SHA384 record keys. Providers are hpke-rs/hpke-rs-libcrux 0.8.0 and libcrux-ml-dsa/libcrux-ml-kem 0.0.11. Exact lockfile and examined provider-source hashes are in [the evidence manifest](../evidence/crypto-review-2026-12-09/manifest.json).

Method: trace production transcripts and key/authority boundaries; compare the KDF and volume argument with its cited papers; inspect current NIST errata against selected provider code; run the core/sync regression suites; cross-check production signatures with OpenSSL; rerun Go HPKE interoperability; and revisit the relay timeout finding. Tests target substitution, wrong context, replay, restore, revoked writers and malformed input. No timing/side-channel experiment, primitive proof revalidation, full engine audit, ARM execution or deployment assessment was performed. A successful vector is evidence of that case, not universal implementation correctness.

This report is not a third-party organizational audit or certification. The maintainer can use it as the requested cryptographic review, but #45's separate wording about *external independence* must be explicitly retained or amended by the maintainer; this report does not silently satisfy that distinct requirement.

## Findings and acceptance conditions

### CR45-01 — Low: the documented volume guarantee exceeds the enforcement boundary

Locations: `docs/SYNC_RECORD_CONTRACT.md`, “Usage budget”; `crates/matters-core/src/storage/sealing.rs::sealed_under/count_seal`; `sync_seal_counts`.

The transaction enforces a per-database allocation of `2^28` seals for a collection/epoch. Restoring an older counter or copying the database permits additional seals under the same CEK. Fork detection does not undo ciphertext already exposed to the relay, and cannot be substituted for accounting for that exposure. This limitation was already acknowledged, but the opening claim of an epoch budget, and the statement that the bound degrades linearly, were too broad. Random-ID collision probability is quadratic in the total number of seals. There is also no relay-wide lifetime volume gate.

The calculation's approximate `S / 2^113` expression is not a strict upper bound at the claimed `2^63`-block endpoint. The GCM statistical term must also be distinguished from the AES/KDF computational advantages; it is not a complete numerical security guarantee or a concrete quantum-security proof.

**Disposition:** local contract changes now state the counter's boundary, the exact conditional inequality, all-copy accounting, and the distinct collision growth. No cryptographic primitive or wire format changes are recommended. Acceptance requires carrying these qualifications into release claims. If an unconditional global cap is required, rollback-resistant allocation is a separate design decision; it is not supplied by these SQLite counters.

### CR45-02 — Low: ML-DSA signing-loop limit differs from the current errata

Locations in pinned `libcrux-ml-dsa 0.0.11`: `src/constants.rs:29` sets `REJECTION_SAMPLE_BOUND_SIGN = 814`; `src/ml_dsa_generic.rs:222` attributes the limit to FIPS 204 Appendix C and states a failure bound. The loop returns `SigningError::RejectionSamplingError` when exhausted. Matters maps signing failure to an error; transactional sealing does not publish a partial result.

NIST's July 31, 2026 potential-updates sheet revises the general signing-loop minimum to 821, including another rejection condition in its calculation. The pinned source still reflects 814. This is an errata/conformance discrepancy, not a demonstrated forgery, key leak or practical denial of service. In particular, the revised minimum covers parameter sets collectively; this review does not infer a measured ML-DSA-87 failure rate from it.

**Acceptance:** #300 should record an upstream provider revision incorporating the erratum, or a reviewed, ML-DSA-87-specific applicability exception and justification. Keep current-source conformity claims qualified until then. Cross-implementation success does not dispose of an extremely rare signing-exhaustion case. No third-party source was patched and no upstream message was sent.

Sources: [FIPS 204 publication and errata](https://csrc.nist.gov/pubs/fips/204/final), preserved spreadsheet/hash in the evidence bundle.

## Composition assessment

| Boundary | Assessment and evidence | Remaining limit |
| --- | --- | --- |
| Record key/nonce | `record.rs` derives the AES key from the CEK, fresh 256-bit record ID and canonical full header; the zero nonce is used once under that derived key. Sealing commits bytes, journal, chain head and count together; retries resend bytes. Existing tests exercise crash, reopen, clone, collision refusal and allocation exhaustion. | Relies on OS entropy and no repetition of the complete key/header derivation input. Transactional rollback does not roll back an OS RNG. This is not nonce-misuse-resistant encryption. |
| Signed transcript | Exact canonical B is signed; exact H is AEAD AAD and included in KDF info. Kind-specific pure-ML-DSA contexts separate data, snapshots and controls. Expected route/document comes from local state. | Canonical parsing and signature success alone do not authorize a record. |
| HPKE composition | Base-mode encryption is authenticated externally by the admin's signature and authenticated roster. Info binds suite/route/recipient fingerprint; AAD additionally binds manifest, epoch, recipient and authority. Receiver checks the signed CEK commitment after opening. | HPKE Base itself does not authenticate the sender. Retain the signature, membership and commitment checks as one admission boundary. |
| Identity and enrollment | Device identity commits to both public keys. Enrollment combines proof of signing-key possession with an invitation-secret HMAC over route, root, manifest and both keys. Key substitution and missing-secret tests reject. | A roster binding is not proof of KEM private-key possession; an invalid recipient key can prevent delivery to that member. This is not permission to substitute a key. |
| Membership and revocation | Membership is signed by the preceding state's admin; generation/sequence/epoch must advance correctly; removed IDs cannot return. Forks freeze authority. Historical content is checked against its epoch and closing frontier. | A malicious admin already controls enrollment and knows CEKs. Removing a device cannot erase historical keys or plaintext it held. |
| Recovery | A uniformly random 256-bit secret is encoded as 24 BIP39 words; this is not a human password or BIP39's PBKDF2 wallet seed. Separate HKDF labels and route bind root signing and recovery KEM seeds. Recovery needs the pinned root and a new generation. | The words recover retained historical envelopes, so this is not forward secrecy against later recovery-secret compromise. Recovery-key rotation is unsupported. |
| Fork/restore | New opens create writer incarnations; competing handoffs and signed record branches retain evidence and freeze admission. Received divergence is surfaced across restart/removal. | #282 remains: already-applied losing-branch state is not repaired. A healthy status is not a proof that all devices hold identical state. |
| Checkpoints | Signature and digest are followed by coverage, writer-history and engine checks. Existing checkpoint/receive tests cover altered parts, competing evidence and a signer's authority. | A fresh device has no independent prior history with which to disprove a dishonest member's complete-looking snapshot; a relay can withhold newer evidence. |
| Secret lifecycle | Key wrappers redact debug output and wipe owned key buffers; recovery/envelope scratch is wiped on handled paths. | Provider stack/intermediate copies, allocator copies, crash dumps and a compromised endpoint are outside a complete-erasure claim. This review does not establish constant-time machine code. |

The invitation secret is 128 random bits, with a one-hour lifetime in the app and one-use consumption. Its captured HMAC/lookup provides an offline guess check. This is a separate, bounded enrollment credential; choosing ML-DSA-87/ML-KEM-1024 does not turn every protocol component into a category-5 primitive. Recovery-secret and endpoint compromise, metadata leakage, withholding, and classical update-channel trust remain explicit threat-model limits. The suite name is not a CNSA compliance or FIPS module-validation claim.

## KDF and quantitative review

In `HKDF-Extract(record_id, CEK)`, HMAC's original key slot contains the public record ID. Under the swapped-PRF interpretation, the feasibility restriction applies to that public input, **not to the CEK**. The record IDs form the fixed 256-bit set, below SHA-384's 1024-bit block size: Section 6.2 case 2a of Backendal et al. Therefore the fixed-length feasibility obstacle is absent. Theorem 11 still has compression-function PRF, related-key PRF and collision-resistance assumptions. It does not prove the concrete SHA-384 implementation secure or assign those advantages a numerical zero. Ordinary HMAC PRF security is additionally needed for HKDF expansion. [Full paper, March 3, 2024 version, §§6.2–6.3](https://par.nsf.gov/servlets/purl/10493803), [publication record](https://eprint.iacr.org/2023/861).

For independent one-use keys and ideal AES permutations, apply the single-key GCM bound with `q=1` and sum: `Σ(s_i+2)^2 / 2^129 <= (L+2)(S+2N)/2^129`. With conservative `L=65,568` blocks and `N=2^32`, this term is approximately `2^-64.9985`, below the stated `2^-64` target. Record-ID collision is below `2^-193`. These numbers are conditional statistical terms; include the multi-user AES/KDF advantages and key-search/collision analysis when stating overall security. The strict relay-lifetime condition for this GCM term at `2^-50` is `(L+2)(S+2N) <= 2^79`. [AEAD limits draft 13, §6.2](https://datatracker.ietf.org/doc/html/draft-irtf-cfrg-aead-limits-13#section-6.2).

Signature and authority verification precede plaintext opening. Outsiders cannot freely submit AEAD guesses without valid signatures; a current member already has the CEK. This ordering supports the stated integrity boundary but does not imply a CPU or availability guarantee against valid members, replays or stolen signing keys.

## Provider errata disposition

The NIST spreadsheets were fetched and parsed, not inferred from their landing-page notices. [FIPS 203](https://csrc.nist.gov/pubs/fips/203/final) lists two explanatory corrections (NTT array indexing and a plaintext-decoding comment); no algorithm change is prescribed by those entries. The ML-KEM/HPKE functional cross-check passes, but this is not revalidation of the provider's proof artifacts.

For [FIPS 204](https://csrc.nist.gov/pubs/fips/204/final), typography and links require no application change. The M′/domain separation and `mu || w1` corrections agree with the examined `derive_message_representative` and commitment-hash input order. The portable Montgomery routine uses signed low-word conversion/sign extension; ML-DSA-87's hint arithmetic wraps modulo 16. The cross-check exercises the resulting signatures, not every arithmetic boundary. Optimized implementations and formal proof coverage were not audited. The remaining concrete discrepancy is CR45-02. All 12 entries are retained in the extracted evidence for #300's final disposition.

## Executed evidence

Host: x86_64 Linux; Rust 1.100.0; OpenSSL 3.5.9 default provider. The standalone matters-sync feature graph enables ML-DSA-87/std without ML-DSA SIMD features; no ARM or all-provider-path result is claimed.

| Check | Result |
| --- | --- |
| `cargo test --locked -p matters-sync -p matters-core --lib --tests` | Exit 0; 61 successful harness summaries totaling 642 passes, 0 failures, 13 ignored entries. Counts include subprocess harnesses, not 642 distinct top-level tests. Ignored entries are crash-worker entry points and fixture generators; parent tests invoke crash workers where applicable. |
| Review-only OpenSSL test | Exit 0. Nine transcript cases: data, snapshot, six control fixtures and relay session. Production Rust signatures verify in OpenSSL; OpenSSL signatures verify through production Rust verification APIs. Wrong context/message/signature/key or challenge cases reject as recorded. These are signature checks, not authority-admission bypasses. |
| Go `crypto/hpke` oracle | Exit 0. Both `go-sealed.json` and `rust-sealed.json`: two recipient derivations, three cases and six tamperings per case; zero failures. Docker image digest recorded, network disabled during execution. Rust opens Go vectors in the sync tests. |
| #298 original reproducer | Exit 0; silent socket, incomplete HTTP/1 request, `P`, and longer matching HTTP/2 prefix all close within the test's bound. |
| #298 server regression tests | 4 pass: all 23 partial HTTP/2 prefixes plus trickling input, valid HTTP/1 and HTTP/2, idle upgraded WebSocket, bounded shutdown. |
| Dependency policy | `bash ci/deny.sh`, exit 0 after setting `yanked = "deny"`. Existing reviewed advisory exceptions remain. |
| Exact-source remote CI | CI run `48439015115` and prototype run `48439015181`: success at reviewed SHA. No exact-source weekly run appears in the captured list. |

Logs, tools, source hashes, errata and arithmetic are in [the evidence directory](../evidence/crypto-review-2026-12-09/). The executable signature probe is [retained here](repros/issue45_crypto_openssl.rs); its temporary integration-test copy and generated private key were removed after execution. No production cryptographic code changed.

## Disposition of the outstanding issues

- **#298:** the original timeout flaw is remediated at this SHA. One deadline now covers the initial protocol decision, rather than just the first byte; buffered bytes are replayed to Hyper. Re-review passes. Deployment exposure still belongs in #302.
- **#299:** decision is to fail CI on yanked dependencies, with only reviewed version-specific exceptions. A yank is a maintenance/triage signal, not automatically a vulnerability. The local policy change passes cargo-deny; pin-project-lite is already 0.2.19. [cargo-deny policy semantics](https://embarkstudios.github.io/cargo-deny/checks/advisories/cfg.html#yanked).
- **#300:** bidirectional HPKE and ML-DSA signature evidence is available; errata are dispositioned above, with CR45-02 outstanding and all-target coverage still unproven.
- **#301:** accept the conditional per-database allocation and corrected calculation; do not claim a global rollback-resistant volume cap.
- **#302:** use the linked matrix; candidate identity, full weekly evidence, target/provider coverage and deployment/rollback evidence remain release work.
- **#282:** open. Recommend rebuilding a diverged device from verified accepted history using existing receive/checkpoint machinery, while preserving an export of divergent and unsent work for explicit reconciliation. Do not silently discard it or automatically replay the losing branch. This is a repair-design recommendation, not an implemented repair.
- **#45:** the cryptographic review deliverable is complete. Closure still needs the maintainer's finding dispositions, release evidence and explicit treatment of the external-independence requirement. Findings and policy edits remain local for private handling.
