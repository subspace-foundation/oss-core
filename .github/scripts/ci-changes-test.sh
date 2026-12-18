#!/usr/bin/env bash
# Tests ci-changes.sh --classify: which changes count as documentation only.
set -euo pipefail

script="$(dirname "$0")/ci-changes.sh"
fail=0

check() {
  local want="$1" got
  shift
  got="$(printf '%s\n' "$@" | bash "$script" --classify)"
  if [ "$got" != "$want" ]; then
    echo "FAIL: [$*] gave $got, want $want"
    fail=1
  fi
}

# Documentation only: the Rust steps can be skipped.
check false README.md
check false docs/CHANGELOG.md docs/formats/lvz.md
check false LICENSE CONTRIBUTING.md SECURITY.md

# Anything else needs them.
check true crates/oss-net/src/lib.rs
check true README.md Cargo.lock
check true docs/conformance.md .cargo/config.toml
check true .github/workflows/ci.yml
# Markdown the Rust tests or the test job read.
check true docs/protocol/packets/s2c-03-player-entering.md
check true docs/protocol/opensec.md
check true crates/oss-net/README.md
check true fuzz/README.md
# Nothing at all: run everything.
check true ""

if [ "$fail" -ne 0 ]; then exit 1; fi
echo "ci-changes.sh: all cases pass"
