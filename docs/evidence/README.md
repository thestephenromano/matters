# Sync dependency research evidence

The [2026-11-18 manifest](sync-dependencies-2026-11-18.json) records the packages inspected for [ADR 0001](../decisions/0001-crdt-adoption.md) and [ADR 0002](../decisions/0002-post-quantum-sync.md). It is a source-inspection record, not a lockfile, SBOM, benchmark, security audit or target-compatibility result.

For each crate, the downloaded `.crate` archive's SHA-256 matched the checksum returned by the version-specific crates.io API. The recorded source revision comes from the packaged `.cargo_vcs_info.json`. Selected manifest/source files were inspected and hashed. Archives and extracted sources were temporary research inputs and are not vendored into Matters.

To reproduce an individual entry:

1. Fetch its exact `api_metadata` and `source_archive` URLs. Compare the archive SHA-256 with both the saved manifest and API response.
2. List the archive before extracting into a disposable directory. Extract only regular files under the expected `<name>-<version>/` prefix; reject traversal paths and links.
3. Read `.cargo_vcs_info.json`, packaged `Cargo.toml`, `Cargo.toml.orig` and the listed `inspected_files`. Compare file hashes. Workspace-inherited values in `Cargo.toml.orig` are resolved in packaged `Cargo.toml`.
4. Follow the ADR's source/API references and verify the stated algorithms, feature gates and API limitations in these exact sources. Resolve any difference explicitly rather than substituting `latest`.
5. Remove the disposable downloads/extraction directory when finished. Before actual adoption, resolve a Cargo lockfile, inspect the complete graph and licenses, build the required targets, and produce interoperability/correctness measurements separately.

Known limits: the Automerge package reports a Git revision that returned 404 in a GitHub contents lookup; the checksummed package remains the inspected artifact. SQLite-Sync evidence is release metadata and reported license/assets, not a downloaded/built binary. Direct crypto pins do not establish the versions or assurance of every transitive implementation. Publication dates indicate releases, not security-review completion.

The [2026-11-29 manifest](sync-dependencies-2026-11-29.json) records the Loro crates that moved when `matters-core` went from Loro 1.18.0 to 1.19.1. It is a new record; the 2026-11-18 one is unchanged. Each archive's SHA-256 matched both `Cargo.lock` and the crates.io API, and Matters was built and tested against the resolved graph.

## Prototype execution

After approval, the [standalone evaluation harness](../../experiments/sync-prototype/README.md) built the chosen Loro and cryptographic candidates and exercised focused convergence, SQLite recovery and provider tests. The [original execution record](sync-prototype-2026-11-18.json) preserves its original source/lockfile provenance. The [refreshed persistence measurements](../../experiments/sync-prototype/evidence/review-2026-11-18.json) contain three same-host comparisons at revision `49e969c` against the unmodified Matters core on `betelgeuse` (1,000 tasks, i9-10920X, NVMe/Btrfs). Neither artifact measures the encrypted-record codec or later heads. Its workload and limits are explicit; it does not replace the larger ADR acceptance plan or independent security review.

## FIPS 203 and FIPS 204 errata

The [2026-12-09 errata record](fips-203-204-errata-2026-12-09.md) sets every potential update NIST lists for FIPS 203 and FIPS 204 against libcrux-ml-kem and libcrux-ml-dsa 0.0.11, with the SHA-256 of each NIST spreadsheet as retrieved (#300). All are editorial except the minimum signing-loop limit in FIPS 204 Table 3, which rose from 814 to 821. libcrux-ml-dsa caps the loop at 814. The record states that deviation, bounds it at about 2^-347 per ML-DSA-87 signature, and gives its disposition.

The [2026-12-09 review evidence](crypto-review-2026-12-09/manifest.json) includes the original NIST [FIPS 203](https://csrc.nist.gov/pubs/fips/203/final) and [FIPS 204](https://csrc.nist.gov/pubs/fips/204/final) errata workbooks and their JSON extracts. The archived workbooks match the SHA-256 hashes of the files linked from those publication pages. NIST is the source of both workbooks. Its [CSRC redistribution notice](https://csrc.nist.gov/disclaimer) permits copying this material, which carries no copyright marking.
