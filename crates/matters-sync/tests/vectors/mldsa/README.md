# ML-DSA-87 conformance and interoperability (#300)

Matters signs every record, control and relay session with pure ML-DSA-87 and a context string (FIPS 204's external interface), through libcrux-ml-dsa 0.0.11. These vectors check it against two independent references. `src/mldsa_conformance.rs` holds the Rust side.

| File | From | Checked by |
| --- | --- | --- |
| `acvp-mldsa87.json` | NIST's ACVP-Server (`usnistgov/ACVP-Server`, pinned commit and SHA-256 of each source file inside), extracted by `acvp_extract.py`: key generation (25 cases), signing with a context, deterministic and randomised (30), verification (15, both outcomes) | Rust: key generation through the crate's `generate_signing_key` (public key) and libcrux (private key); signatures byte for byte; verification results as NIST expects |
| `go-signed.json` | `go run oracle.go generate`: Go 1.27.5 `crypto/mldsa`, two signers from fixed seeds, one deterministic signature under each of Matters' ten contexts | Rust: the same public keys from the same seeds, byte-identical deterministic signatures, verification. Go's `check`: re-signs byte for byte and verifies |
| `rust-signed.json` | `cargo test -p matters-sync --lib write_rust_signed_vectors -- --ignored`: the same cases signed with non-zero randomness | Go's `check`, run by CI's "independent HPKE and ML-DSA interop (Go)" job |

Both checkers refuse every signature tampered with in six ways: a flipped first or last byte, another message, another context, no context, or another signer.

To refresh the ACVP extract, download the three `internalProjection.json` files at the pinned commit and run `python3 -I acvp_extract.py <keyGen> <sigGen> <sigVer>`. It refuses files whose SHA-256 differs from the pinned one. Without Go installed, `docker run --rm -v "$PWD:/m" -w /m golang:1.27.5 go run oracle.go check` runs the Go oracle from this directory.
