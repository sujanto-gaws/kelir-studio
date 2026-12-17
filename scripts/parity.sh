#!/usr/bin/env bash
# Runs the parity corpus through `kelir validate`'s rules and through a real
# Kelir built from the commit `kelir-schema` is pinned to, and fails on any
# difference (plan §6 criterion 2). It needs docker, git, curl and cargo.
#
#   scripts/parity.sh            compare
#   scripts/parity.sh --record   compare the CLI with Kelir, then rewrite the
#                                recorded answers in testdata/parity/cases.json
#
# The Kelir it starts is a throwaway (scripts/lib/kelir.sh).
set -euo pipefail
cd "$(dirname "$0")/.."

record=0
case "${1:-}" in
  "") ;;
  --record) record=1 ;;
  *) echo "usage: scripts/parity.sh [--record]" >&2; exit 1 ;;
esac

. scripts/lib/kelir.sh
kelir_start "$(kelir_pinned)"

KELIR_PARITY_URL="$kelir_url" KELIR_PARITY_USERNAME=parity KELIR_PARITY_PASSWORD="$kelir_password" \
KELIR_PARITY_FORMS="$kelir_source/parity/forms.json" KELIR_PARITY_RECORD="$record" \
  cargo test --locked -p studio-core --test parity -- --ignored --nocapture
