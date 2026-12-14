# Issue #45 review probes

`issue45_preface.rs` checks the relay's accepted-connection deadline without a database or external service. On source `437567aad22977e8257e0e8c4e6b2d852317e0ca` it deliberately fails: incomplete HTTP/2 preface prefixes survive the configured header deadline. It is kept outside the ordinary suite so the review does not add an unresolved failing test to CI.

From the repository root, run in a subshell so cleanup happens on success or failure:

```sh
(
  set -eu
  test ! -e crates/matters-relay/tests/issue45_preface.rs
  cp docs/review/repros/issue45_preface.rs crates/matters-relay/tests/issue45_preface.rs
  trap 'rm -f crates/matters-relay/tests/issue45_preface.rs' EXIT
  cargo test --locked -p matters-relay --test issue45_preface -- --nocapture
)
```

This uses four sequential localhost sockets and closes them after a bounded observation. It does not attempt resource exhaustion. After remediation, move the invariant into the maintained server tests and expand it as the report describes.

Re-review at `d1de0dbed469f3daea8a73bcd6ec5d115cb25237`: the reproducer passes. Maintained server tests additionally cover all partial HTTP/2 prefixes, trickling, valid HTTP/1 and HTTP/2, idle WebSocket upgrades and shutdown.

## Independent ML-DSA-87 signature check

`issue45_crypto_openssl.rs` checks production record, control and relay-session signature transcripts against OpenSSL in both directions. It requires `openssl` on PATH with ML-DSA-87 support (tested: OpenSSL 3.5.9, default provider). It checks signature semantics through public APIs; it does not replace membership or writer-admission tests.

```sh
(
  set -eu
  test ! -e crates/matters-sync/tests/issue45_crypto_openssl.rs
  cp docs/review/repros/issue45_crypto_openssl.rs crates/matters-sync/tests/issue45_crypto_openssl.rs
  trap 'rm -f crates/matters-sync/tests/issue45_crypto_openssl.rs' EXIT
  cargo test --locked -p matters-sync --test issue45_crypto_openssl -- --nocapture
)
```

The probe uses public Rust fixture seeds and a disposable OpenSSL key. Its scratch directory is under the repository's `target/crypto-review-45`; its drop guard removes the key and scratch files on success or assertion failure. A process kill can bypass the guard; remove any `openssl-scratch-*` directory left by an interrupted run. Retained review logs contain no private keys. OpenSSL rejection messages are expected for the negative cases.
