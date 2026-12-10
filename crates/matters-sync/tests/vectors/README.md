# Independent vectors for matters-sync

The protocol's known answers come from oracles that share no code with `matters-sync`. The tests here embed or read their output.

| Oracle | Checks | Run |
| --- | --- | --- |
| `record-contract/generate.py` | Record encoding, the record-key derivation and AES-GCM, rejection splices (`golden.json`, read by `tests/record_tests.rs`) | pinned `cbor2` and `cryptography` (`record-contract/requirements.txt`); CI's "independent sync vector oracles" job runs `--check` |
| `key-distribution/generate.py` | Genesis, membership, writer and envelope transcripts, frontiers, rejection splices (`golden.json`, read by `tests/authority_tests.rs`) | pinned `cbor2` and standard-library SHA-384; same CI job |
| `hpke/oracle.go` | The envelope suite's HPKE against Go's `crypto/hpke`, both directions (`go-sealed.json`, `rust-sealed.json`, read by `authority::identity::interop`) | Go 1.27.5; CI's "independent HPKE interop (Go)" job runs `check` |
| `mldsa/` | ML-DSA-87 with Matters' contexts: NIST ACVP key generation, signing and verification (`acvp-mldsa87.json`), and Go's `crypto/mldsa` both directions (`go-signed.json`, `rust-signed.json`), read by `src/mldsa_conformance.rs` | ACVP extract pinned by commit and hash; Go 1.27.5 in the same CI job as `hpke/` |
| `invitation_kat.py` | Invitation codes, lookups, offers and recovery-word seeds | Python standard library; output embedded in `tests/authority_tests.rs` |
| `checkpoint_kat.py` | Checkpoint statements and parts | Python standard library; output embedded in `tests/checkpoint_tests.rs` |

Without `--check`, `generate.py` rewrites its `golden.json`: regeneration is explicit, and the CI job refuses any drift between a generator and its output.

The record-contract and key-distribution oracles began in the sync prototype (`experiments/sync-prototype/tests/vectors/`). The prototype keeps its own copies, frozen at the suite it evaluated, and production's evolve here (#307).

**On every path.** CI's `crypto-paths` job runs all of these, through `cargo test -p matters-sync`, on x86_64 and aarch64, each built with libcrux's SIMD backend (AVX2 or NEON, chosen at run time) and portable-only (`LIBCRUX_DISABLE_SIMD256` or `LIBCRUX_DISABLE_SIMD128`, in its own target directory). `src/backend_equivalence.rs` also compares each optimised ML-KEM-1024 and ML-DSA-87 backend with the portable one byte for byte, and fails if the backend the job requires (`MATTERS_REQUIRE_BACKEND`) was not compared.
