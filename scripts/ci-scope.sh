#!/usr/bin/env bash
# Classify changed paths and check the exact expectations of the selected CI tier.
set -euo pipefail

case "${1:-}" in
  tier)
    [[ $# -eq 3 ]] || exit 2
    if git diff --no-renames --quiet "$2...$3" -- \
      install/ xtask/ .github/ .cargo/ crates/eml-gui/ artwork/ legal/ \
      Cargo.lock Cargo.toml rust-toolchain.toml LICENSE LICENSE-COMMERCIAL.md PROJECT-NOTICE.md \
      scripts/smoke-cli.sh scripts/smoke-linux-release.sh scripts/smoke-macos-app.sh tests/contract/mime/; then
      echo false
    else
      status=$?
      [[ ${status} -eq 1 ]] || exit "${status}"
      echo true
    fi
    ;;
  require)
    [[ $# -eq 10 ]] || exit 2
    case "$2:$3" in
      false:false) source_result=skipped; smoke_result=success; packaging_result=skipped ;;
      true:false) source_result=success; smoke_result=skipped; packaging_result=success ;;
      true:true) source_result=success; smoke_result=skipped; packaging_result=skipped ;;
      *) echo "CI tier selection is missing or invalid: $2:$3" >&2; exit 1 ;;
    esac
    require_result() {
      if [[ $2 != "$3" ]]; then
        printf 'CI job %s ended with %s (expected %s).\n' "$1" "${2:-no result}" "$3" >&2
        exit 1
      fi
    }
    require_result tier "$4" success
    require_result lint "$5" success
    require_result test "$6" success
    require_result linux-smoke "$7" "${smoke_result}"
    require_result app "$8" "${packaging_result}"
    require_result install "$9" "${packaging_result}"
    require_result source "${10}" "${source_result}"
    ;;
  *) printf 'Usage: %s tier BASE HEAD | require FULL RELEASE TIER LINT TEST SMOKE APP INSTALL SOURCE\n' "$0" >&2; exit 2 ;;
esac
