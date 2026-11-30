#!/usr/bin/env bash
# Fuzz the sync and relay parsers (#36, #45) with cargo-fuzz (libFuzzer).
# Usage:
#   ci/fuzz.sh [--all] [seconds-per-target]
#
# By default this runs only when matters-sync, the sync client's sources
# (whose relay response parsers are fuzzed), matters-relay or fuzz/ changed
# relative to origin/main, for 60 seconds per target, starting from the
# committed corpus (fuzz/corpus, seeded from the golden vectors). A failing
# input refuses the change: libFuzzer leaves it in fuzz/artifacts/<target>/,
# and it belongs in fuzz/regressions/<target>/ with the fix, where the
# stable replay tests (tests/fuzz_replay.rs in matters-sync,
# matters-sync-client and matters-relay) keep checking it.
#
# MATTERS_FUZZ_SHARD=k/n fuzzes only every n-th target, in `cargo fuzz
# list`'s order, from the k-th (counting from 0), so that CI can split a
# long campaign across n jobs, each with its own budget.
set -euo pipefail
cd "$(dirname "$0")/.."
. ci/lib.sh

all=0
if [ "${1:-}" = "--all" ]; then all=1; shift; fi
seconds="${1:-60}"
base="${MATTERS_FUZZ_BASE:-origin/main}"
shard="${MATTERS_FUZZ_SHARD:-0/1}"
if ! [[ "$shard" =~ ^([0-9]+)/([1-9][0-9]*)$ ]] \
    || [ "${BASH_REMATCH[1]}" -ge "${BASH_REMATCH[2]}" ]; then
    cannot_run "MATTERS_FUZZ_SHARD is $shard, not k/n with k < n"
fi
shard_index="${BASH_REMATCH[1]}"
shard_count="${BASH_REMATCH[2]}"

require_tool git
require_tool rustup
require_pinned_cargo_tool cargo-fuzz
toolchain="$(pinned_version fuzz-nightly)"

if [ "$all" -eq 0 ]; then
    merge_base="$(git merge-base "$base" HEAD)" \
        || cannot_run "no merge base with $base (fetch it, or set MATTERS_FUZZ_BASE)"
    if git diff --quiet "$merge_base" -- crates/matters-sync crates/matters-sync-client/src \
        crates/matters-relay crates/matters-core/src/storage crates/matters-core/src/crdt \
        crates/matters-core/src/fuzzing.rs fuzz; then
        echo "No changes to matters-sync, the sync client, matters-relay, receiving or fuzz/ since $base: nothing to fuzz."
        exit 0
    fi
fi

group "install $toolchain"
rustup toolchain install "$toolchain" --profile minimal \
    || cannot_run "could not install $toolchain"
endgroup

# cargo-fuzz defaults to the triple it was itself built for, and the
# prebuilt release is a musl build, which has no sanitizer runtime: build
# for the toolchain's own host instead.
host="$(rustc +"$toolchain" -vV | sed -n 's/^host: //p')"
[ -n "$host" ] || cannot_run "could not read $toolchain's host triple"

targets=()
i=0
for target in $(cargo +"$toolchain" fuzz list --fuzz-dir fuzz); do
    if [ $((i % shard_count)) -eq "$shard_index" ]; then targets+=("$target"); fi
    i=$((i + 1))
done
[ "$i" -gt 0 ] || cannot_run "cargo fuzz lists no targets"
if [ "${#targets[@]}" -eq 0 ]; then
    echo "Shard $shard of the $i fuzz targets has none."
    exit 0
fi

group "build the fuzz targets for $host"
cargo +"$toolchain" fuzz build --fuzz-dir fuzz --target "$host" \
    || cannot_run "the fuzz targets did not build"
endgroup

# A scratch copy of the corpus: the fuzzer adds to it, the commit does not.
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
for target in "${targets[@]}"; do
    group "fuzz $target for ${seconds}s"
    mkdir -p "$work/$target"
    cp -r "fuzz/corpus/$target/." "$work/$target/"
    if [ -d "fuzz/regressions/$target" ]; then
        cp -r "fuzz/regressions/$target/." "$work/$target/"
    fi
    cargo +"$toolchain" fuzz run --fuzz-dir fuzz --target "$host" "$target" "$work/$target" -- \
        -max_total_time="$seconds" -rss_limit_mb=2048 -max_len=131072 \
        || refuse "fuzz target $target found a failing input; see fuzz/artifacts/$target/"
    endgroup
done
