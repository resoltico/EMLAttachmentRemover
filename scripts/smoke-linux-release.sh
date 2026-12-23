#!/usr/bin/env bash
# Qualify the exact packaged CLI and installer with the native Linux CPU.
set -euo pipefail

if [[ $# -lt 3 || $# -gt 4 || ( $# -eq 4 && $4 != --include-alpine && $4 != --cli-only ) ]]; then
    echo 'Usage: smoke-linux-release.sh DIST_DIR TARGET REVISION [--include-alpine|--cli-only]' >&2
    exit 2
fi

dist=$(cd "$1" && pwd -P)
target=$2
revision=$3
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
case "${target}" in
    x86_64-unknown-linux-musl) architecture=x86_64; machine='Advanced Micro Devices X86-64' ;;
    aarch64-unknown-linux-musl) architecture=aarch64; machine=AArch64 ;;
    *) echo "Unsupported Linux release target: ${target}" >&2; exit 2 ;;
esac
kernel=$(uname -s)
native_architecture=$(uname -m)
if [[ ${kernel} != Linux || ${native_architecture} != "${architecture}" ]]; then
    echo "The Linux release check needs a Linux ${architecture} environment." >&2
    exit 1
fi

archives=("${dist}"/emlattachmentremover-*-linux-"${architecture}".tar.gz)
if [[ ${#archives[@]} -ne 1 || ! -f ${archives[0]} ]]; then
    echo "Expected exactly one Linux ${architecture} release archive in ${dist}." >&2
    exit 1
fi
archive=${archives[0]}
name=${archive##*/}
version=${name#emlattachmentremover-}
version=${version%-linux-"${architecture}".tar.gz}

work=$(mktemp -d)
trap 'rm -rf "${work}"' EXIT
cli="${work}/emlattachmentremover"
tar -xOzf "${archive}" emlattachmentremover > "${cli}"
chmod 755 "${cli}"
LC_ALL=C readelf -W -h -l -d "${cli}" > "${work}/elf"
if ! awk -v expected="${machine}" '
    $1 == "Machine:" && substr($0, index($0, ":") + 1) ~ "^[[:space:]]+" expected "$" { machine++ }
    $1 == "INTERP" || $2 == "(NEEDED)" { dynamic = 1 }
    END { exit !(machine == 1 && !dynamic) }
' "${work}/elf"; then
    echo "Expected a static ${architecture} ELF without an interpreter or shared-library dependencies." >&2
    exit 1
fi

identity=$("${cli}" --version)
if [[ ${identity} != "emlattachmentremover ${version} (${revision})" ]]; then
    echo "Packaged CLI identity differs from archive version and source revision: ${identity}" >&2
    exit 1
fi
EML_SOURCE_REVISION="${revision}" bash "${repo}/scripts/smoke-cli.sh" "${cli}" "${repo}/tests/contract/mime"

if [[ ${4:-} == --cli-only ]]; then
    exit 0
fi
bash "${repo}/install/install_test.sh" "${dist}"

if [[ ${4:-} == --include-alpine ]]; then
    docker run --rm \
        --mount "type=bind,source=${repo},target=/repo,readonly" \
        --mount "type=bind,source=${dist},target=/dist,readonly" \
        alpine:3.24.4@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf \
        sh -ec '
            apk add --no-cache bash binutils curl fish python3 zsh
            exec bash /repo/scripts/smoke-linux-release.sh /dist "$@"
        ' alpine "${target}" "${revision}"
fi
