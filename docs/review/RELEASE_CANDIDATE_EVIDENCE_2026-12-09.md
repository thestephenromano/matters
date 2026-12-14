# #302 release-candidate evidence matrix

Private working matrix, 2026-12-09. The cryptographic review checked `d1de0dbed469f3daea8a73bcd6ec5d115cb25237`; **no release candidate or deployment is designated by this document**. A green row applies only to the named source and environment. The [review report](CRYPTOGRAPHIC_REVIEW_2026-12-09.md) and [manifest](../evidence/crypto-review-2026-12-09/manifest.json) supply the local evidence.

> **Maintainer addendum, 2026-12-09.** Published by the maintainer's decision. The matrix is kept as the reviewer wrote it. Rows that changed in this stack after the reviewed revision, each still to be shown at the designated candidate:
> - **Independent ML-DSA-87:** a permanent CI gate now (#311), with NIST ACVP and Go's `crypto/mldsa` both directions.
> - **Portable and optimized crypto:** CI's `crypto-paths` job (#312) runs every matters-sync test on x86_64 and aarch64, optimised and portable.
> - **FIPS 203/204 errata:** dispositioned in `docs/evidence/fips-203-204-errata-2026-12-09.md` (#313). CR45-02 is open upstream as [libcrux#1706](https://github.com/celabshq/libcrux/issues/1706).
> - **Yanked dependencies:** #314.
>
> The weekly campaign, artifact identity, deployment, update trust and rollback, #282 and the release decision are unchanged.

| Requirement | Evidence at reviewed revision | Status / acceptance work |
| --- | --- | --- |
| Candidate source and dependency graph | Full SHA, Cargo.lock SHA-256, rustc identity and crypto feature graph in manifest/bundle | Review identity recorded. Name the actual RC tag/commit and check it includes accepted local policy/documentation changes; re-review relevant source changes. |
| Cryptographic composition | December 9 review, explicit limitations and low-severity findings | Review delivered. Record maintainer disposition of CR45-01/02 and the separate external-independence requirement. |
| Exact HPKE suite | Go 1.27.5 oracle both directions, production Rust receiver tests, suite IDs and image digest recorded | Pass on this x86_64 review host; retain target/provider qualification. |
| Independent ML-DSA-87 signatures | OpenSSL 3.5.9 cross-check, nine production transcript cases | Pass for this tested build. The temporary probe is reproducible, but is not yet a permanent CI gate or an exhaustive standards KAT suite. |
| FIPS 203/204 errata | Both spreadsheets parsed and hashed; provider source comparison in review | FIPS 203 explanatory entries dispositioned; ML-DSA signing-loop discrepancy CR45-02 needs upstream revision or justified applicability exception. |
| Portable and optimized crypto on x86_64 and aarch64 | Host/feature graph recorded; standalone ML-DSA uses portable path | Incomplete. Execute applicable suites on both supported architectures and explicit provider paths; record features and CPU dispatch evidence. Compilation alone is insufficient. |
| Core/sync regressions | Local suite exit 0; 642 successful-harness passes, no failures, 13 ignored entry points/generators | Pass within recorded scope. Do not relabel as all workspace/UI/relay tests. |
| Relay timeout #298 | Original reproducer and four new server tests pass | Re-review complete at source SHA. Actual network exposure and proxy deadlines still need deployment evidence. |
| Yanked dependencies #299 | Local `yanked = "deny"`; pinned cargo-deny check passes | Policy decision implemented locally. Include in candidate; review exceptions by exact package/version and rationale. |
| Per-change CI | [CI run 48439015115](https://github.com/thestephenromano/matters/actions/runs/48439015115), [prototype run 48439015181](https://github.com/thestephenromano/matters/actions/runs/48439015181), both at review SHA | Pass for those runs, not for a later candidate. |
| Full weekly fuzz/convergence campaign | No weekly run in captured exact-SHA run list | Missing. Run the complete weekly campaign at the designated RC; retain all 48 schedules and fuzz job logs/results. |
| Artifact identity | No RC Flatpak/relay artifact selected | Missing. Record image manifest/platform digests, Flatpak hashes, build features/toolchains, provenance subject and workflow identity. |
| Real deployment | Repository configuration was inspected in earlier review; no pilot host was assessed here | Missing. Record listener reachability, TLS/proxy limits, quotas, session controls, runtime resources, secrets and database/backup settings from the actual host. |
| Update trust and rollback | No release install/restore rehearsal performed here | Missing. Verify provenance and distribution signatures as applicable, rehearse rollback/restore with retained client history and record expected cursor/authority behavior. |
| Diverged-device repair #282 | Warning/freeze behavior is tested; repair is absent | Open. Review repair design, preserve divergent/unsent work and demonstrate recovery before representing the device as converged. |
| Release decision and claims | Conditional review recommendation and bounded claims in packet | Maintainer decision pending; no real-user rollout approval follows from this matrix. |

For each remaining row, attach the command/workflow, source SHA, lockfile hash, target/features, artifact digest if applicable, result and durable evidence location. Do not reuse an earlier successful run as proof for changed cryptographic source or a different build configuration.
