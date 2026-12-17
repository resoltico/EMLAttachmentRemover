#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
set -eu

repository=${1:?usage: smoke-public.sh OWNER/REPO TAG COMMAND}
tag=${2:?expected a release tag}
command_name=${3:?expected the installed command name}
if ! printf '%s\n' "${tag}" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'; then
    printf 'Public install smoke applies to stable release tags; skipped %s.\n' "${tag}"
    exit 0
fi
printf '%s\n' "${repository}" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'
printf '%s\n' "${command_name}" | grep -Eq '^[A-Za-z0-9_-]+$'

work=$(mktemp -d)
trap 'rm -rf -- "${work}"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP
repo_url="https://github.com/${repository}"
public_get() {
    curl --proto '=https' --proto-redir '=https' --fail --silent --show-error \
        --location --retry 3 --retry-all-errors --connect-timeout 15 --max-time 60 "$@"
}
latest=$(public_get --output /dev/null --write-out '%{url_effective}' "${repo_url}/releases/latest")
if [ "${latest}" = "${repo_url}/releases/tag/${tag}" ]; then
    release_path=latest/download
    set --
else
    release_path="download/${tag}"
    set -- --version "${tag#v}"
fi
printf 'Testing public installer for %s using %s.\n' "${tag}" "${release_path}"
public_get --output "${work}/install.sh" "${repo_url}/releases/${release_path}/install.sh"
public_get --output "${work}/SHA256SUMS" "${repo_url}/releases/download/${tag}/SHA256SUMS"
expected=$(awk '$2 == "install.sh" || $2 == "*install.sh" { count++; hash = $1 } END { if (count != 1) exit 1; print hash }' "${work}/SHA256SUMS")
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
    sh "${work}/install.sh" --install-dir "${install_dir}" --no-modify-path "$@"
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
