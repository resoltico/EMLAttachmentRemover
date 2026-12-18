#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
set -eu

repository=${1:?usage: smoke-public.sh OWNER/REPO TAG COMMAND INSTALLER_MANIFEST}
tag=${2:?expected a release tag}
command_name=${3:?expected the installed command name}
manifest=${4:?expected the installer checksum manifest}
if ! printf '%s\n' "${tag}" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'; then
    printf 'Public install smoke applies to stable release tags; skipped %s.\n' "${tag}"
    exit 0
fi
printf '%s\n' "${repository}" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'
printf '%s\n' "${command_name}" | grep -Eq '^[A-Za-z0-9_-]+$'
printf '%s\n' "${manifest}" | grep -Eq '^[A-Za-z0-9_-][A-Za-z0-9_.-]*$'

work=$(mktemp -d)
trap 'rm -rf -- "${work}"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP
repo_url="https://github.com/${repository}"
public_get() {
    curl --proto '=https' --proto-redir '=https' --fail --silent --show-error \
        --location --retry 3 --retry-all-errors --connect-timeout 15 --max-time 60 "$@"
}
printf 'Testing public installer for %s.\n' "${tag}"
release_url="${repo_url}/releases/download/${tag}"
public_get --output "${work}/install.sh" "${release_url}/install.sh"
public_get --output "${work}/manifest" "${release_url}/${manifest}"
expected=$(awk '
    /(^|[[:space:]])\*?install\.sh$/ {
        count++
        if (length($1) == 64 && $1 ~ /^[[:xdigit:]]+$/ &&
            (substr($0, 65) == "  install.sh" || substr($0, 65) == " *install.sh")) {
            hash = tolower($1)
        }
    }
    END { if (count != 1 || hash == "") exit 1; print hash }
' "${work}/manifest") || { printf 'Expected exactly one valid install.sh checksum in the public manifest.\n' >&2; exit 1; }
actual=$(shasum -a 256 < "${work}/install.sh")
if [ "${actual%% *}" != "${expected}" ]; then
    printf 'Published installer does not match the manifest for %s.\n' "${tag}" >&2
    exit 1
fi

export HOME="${work}/home"
base_path=/usr/bin:/bin:/usr/sbin:/sbin
install_dir="${work}/test tools"
mkdir "${HOME}" "${work}/offline"
env -i HOME="${HOME}" PATH="${base_path}" SHELL=/bin/sh TMPDIR="${work}" \
    sh "${work}/install.sh" --install-dir "${install_dir}" --no-modify-path --version "${tag#v}"
program_version=$("${install_dir}/${command_name}" --version)
case "${program_version}" in "${command_name} ${tag#v}" | "${command_name} ${tag#v} "*) ;; *)
    printf 'Unexpected installed version: %s\n' "${program_version}" >&2; exit 1 ;;
esac
cat > "${work}/offline/curl" <<'SH'
#!/bin/sh
: > "${HOME}/unexpected-download"
exit 1
SH
cp "${work}/offline/curl" "${work}/offline/wget"
chmod +x "${work}/offline/curl" "${work}/offline/wget"
env -i HOME="${HOME}" PATH="${work}/offline:${base_path}" SHELL=/bin/sh TMPDIR="${work}" \
    sh "${work}/install.sh" --install-dir "${install_dir}" --no-modify-path --uninstall
if [ -e "${HOME}/unexpected-download" ] || [ -e "${install_dir}" ]; then
    printf 'Offline uninstall attempted a download or left the install directory behind.\n' >&2
    exit 1
fi
printf 'Public install and offline uninstall passed for %s.\n' "${tag}"
