# Issue #45 review reproducer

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
