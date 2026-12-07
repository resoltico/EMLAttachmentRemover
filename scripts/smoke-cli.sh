#!/usr/bin/env bash
# Release smoke checks golden copies, unchanged copies and expected refusals.
# Usage: smoke-cli.sh CLI_EXECUTABLE CONTRACT_DIR
set -euo pipefail
cli="$1"
contract="$2"
outcomes="${contract}/outcomes.txt"

contract_error() {
  echo "invalid MIME contract: $*" >&2
  exit 1
}

shopt -s nullglob
[[ -f "${outcomes}" ]] || contract_error "missing outcomes.txt"
while read -r outcome filename extra || [[ -n "${outcome}" ]]; do
  [[ "${outcome}" == unchanged || "${outcome}" == refused ]] ||
    contract_error "unknown outcome '${outcome}'"
  [[ "${filename}" == *.eml && "${filename}" != */* && -z "${extra}" &&
    -f "${contract}/inputs/${filename}" ]] || contract_error "invalid input '${filename}' in outcomes.txt"
done < "${outcomes}"
for golden in "${contract}"/golden/*.eml; do
  [[ -f "${contract}/inputs/${golden##*/}" ]] ||
    contract_error "golden '${golden##*/}' has no input"
done

"${cli}" --version
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0
inputs=0
for input in "${contract}"/inputs/*.eml; do
  inputs=$((inputs + 1))
  name=$(basename "${input}" .eml)
  golden="${contract}/golden/${name}.eml"
  outcome=$(awk -v name="${name}.eml" '$2 == name { print $1 }' "${outcomes}")
  if [[ -f "${golden}" ]]; then
    [[ -z "${outcome}" ]] || contract_error "${name} has a golden and a declared outcome"
    expected="${golden}"
  else
    case "${outcome}" in
      unchanged) expected="${input}" ;;
      refused) expected= ;;
      *) contract_error "${name} needs exactly one outcome" ;;
    esac
  fi

  cp "${input}" "${work}/${name}.eml"
  status=0
  "${cli}" -- "${work}/${name}.eml" >"${work}/${name}.log" 2>&1 || status=$?
  copy="${work}/${name}.no-attachments.eml"
  if [[ -n "${expected}" ]]; then
    if [[ "${status}" -ne 0 ]] || ! cmp -s "${expected}" "${copy}"; then
      echo "FAIL ${name}: exit ${status} or copy differs from ${expected}" >&2; failures=$((failures + 1))
    fi
  elif [[ "${status}" -ne 1 || -e "${copy}" || -L "${copy}" ]]; then
    echo "FAIL ${name}: expected refusal without a copy (exit ${status})" >&2; failures=$((failures + 1))
  fi
  cmp -s "${input}" "${work}/${name}.eml" || { echo "FAIL ${name}: original changed" >&2; failures=$((failures + 1)); }
done
[[ "${failures}" -eq 0 ]] || { echo "${failures} CLI smoke failure(s)" >&2; exit 1; }
[[ "${inputs}" -gt 0 ]] || { echo "no contract inputs" >&2; exit 1; }
echo "cli smoke ok: ${inputs} inputs"
