# Security review evidence — 2026-12-08

The [report](../../review/SECURITY_REVIEW_2026-12-08.md) scopes this evidence to source `437567aad22977e8257e0e8c4e6b2d852317e0ca`. [manifest.json](manifest.json) records inputs, commands, limits, cleanup and SHA-256 hashes. New findings remain local for private handling at the maintainer's request.

- `unit-tests.log`: completed core, sync and keyring suites; the custom engine-isolation runner reports separately.
- `relay-tests-unrestricted.log`: completed PostgreSQL relay, client and app suites with database tests required.
- `partial-preface.log`: the deliberate **failing** regression reproducer demonstrating SR45-01, separate from the passing suites.
- `deny-summary.txt` and `deny.log.gz`: dependency-policy results; the compressed file preserves the complete successful run, warnings included.
- `dependencies.json`: Cargo's workspace default dependency resolution, checksums and features, including development dependencies. This is not a production-binary SBOM. `Cargo.lock` remains the authoritative pin set.
- `crypto-features.txt`: the recorded Cargo feature tree, also including development resolution.
- `ci-runs.json`, `ci-jobs.json`, `weekly-runs.json`: observed remote run/job states. These are not substitutes for every underlying log or artifact.
- `pr-297.json` and `pr-297.diff`: the packet amendment inspected during review; production source did not change.

The manifest distinguishes unsuccessful sandbox-limited attempts from completed runs. No hosted deployment was tested and no performance claim is derived from this evidence. The disposable PostgreSQL service was removed, including its test storage; builds used the main checkout's `target/` directory.
