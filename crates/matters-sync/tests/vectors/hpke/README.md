# HPKE interoperability vectors (#300)

The envelope suite (HPKE Base mode, MLKEM1024-P384 `0x0051`, HKDF-SHA384 `0x0002`, AES-256-GCM `0x0002`, draft-ietf-hpke-pq-05) checked against an independent implementation: Go's standard `crypto/hpke`, which shares no code with hpke-rs or libcrux.

| File | Made by | Checked by |
| --- | --- | --- |
| `go-sealed.json` | `go run oracle.go generate` (Go 1.27.5) | `matters-sync`'s `authority::identity::interop` tests: they derive the same public keys from the same input keying material and open every case with the crate's own configuration |
| `rust-sealed.json` | `cargo test -p matters-sync --lib write_rust_sealed_vectors -- --ignored` | `go run oracle.go check`, which CI's "independent HPKE interop (Go)" job runs on every pull request |

Both checkers also refuse every case tampered with in six ways: a flipped encapsulation, ciphertext or tag byte, other info, other AAD, or another recipient.

The cases use Matters' own key-envelope info (136 bytes), AAD (352 bytes) and key plaintext (53 bytes) from the key-distribution golden vectors, plus an empty case and a kibibyte. Two recipients' keys are derived (RFC 9180 `DeriveKeyPair`) from fixed 32-byte inputs.

Encapsulation is randomised, so regenerating changes the ciphertexts; the checks, not byte equality, are what CI enforces. Without Go installed, `docker run --rm -v "$PWD/..:/v" -w /v/hpke golang:1.27.5 go run oracle.go check` runs the oracle from this directory.

CI's `crypto-paths` job runs these checks, with every other matters-sync vector test, on x86_64 and aarch64, each with libcrux's SIMD backend and portable-only (#300). What this does not cover, for #300 still: the FIPS 203 and 204 errata disposition.
