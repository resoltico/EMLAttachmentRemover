#!/usr/bin/env bash
# Classify changed paths and check the exact expectations of the selected CI tier.
set -euo pipefail

case "${1:-}" in
  tier)
    [[ $# -eq 3 ]] || exit 2
    if git diff --no-renames --quiet "$2...$3" -- install/ xtask/ .github/ crates/eml-gui/ Cargo.lock; then
      echo false
    else
      status=$?
      [[ ${status} -eq 1 ]] || exit "${status}"
      echo true
    fi
    ;;
  require)
    [[ $# -eq 9 ]] || exit 2
    case "$2" in
      true) full_result=success ;;
      false) full_result=skipped ;;
      *) echo "CI tier selection is missing or invalid: $2" >&2; exit 1 ;;
    esac
    require_result() {
      if [[ $2 != "$3" ]]; then
        printf 'CI job %s ended with %s (expected %s).\n' "$1" "${2:-no result}" "$3" >&2
        exit 1
      fi
    }
    require_result tier "$3" success
    require_result lint "$4" success
    require_result test "$5" success
    require_result linux-smoke "$6" success
    require_result app "$7" "${full_result}"
    require_result install "$8" "${full_result}"
    require_result source "$9" "${full_result}"
    ;;
  *) printf 'Usage: %s tier BASE HEAD | require FULL TIER LINT TEST SMOKE APP INSTALL SOURCE\n' "$0" >&2; exit 2 ;;
esac
