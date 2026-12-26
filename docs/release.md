# Distribution and release

The workspace manifest owns the release version. `eml_core::product` owns the
names and source-identity formatting. Version output includes the full revision
from the build. About abbreviates a known revision. Builds without source
identity report `unknown revision`.
Distribution requires native platform linkers. On macOS, install Command Line
Tools. The repository pins the [Rust toolchain](../rust-toolchain.toml) and the
[developer tools](../xtask/tools.toml).

## Upgrade Slint

Move all `slint*` and `i-slint-*` requirements together to the same exact version.
The GUI and its tests verify the pinned Slint version's internal APIs
(`i_slint_core` and `slint::private_unstable_api`).
Re-verify native Edit → Copy and Select All routing in
[`text_commands.rs`](../crates/eml-gui/src/text_commands.rs), including its private
`i_slint_core` focus and popup access.

Review the embedded-graphics attribution and upstream `REUSE.toml` at the new
release's commit. Update the [Slint graphics notice](../legal/slint/graphics-notices.txt)
and update the reviewed blob IDs in [the notice check](../xtask/src/notices.rs)
for any changed graphics. App notice generation and `cargo xtask lint` check
the release, commit, graphic bytes and required attribution.
Keep a separate paragraph for the badges and the arrow, each led by its graphic
filenames and containing its own attribution, license links and upstream source links.

## Build and inspect locally

Use local builds to investigate packaging or smoke failures. Use the tagged
Release workflow's downloads for the public release checks.

```sh
set -eu
rustup target add aarch64-apple-darwin x86_64-apple-darwin
dist=$(mktemp -d)
for mac_arch in aarch64 x86_64; do
  cargo xtask dist --target "$mac_arch-apple-darwin" --out "$dist"
done
printf 'Archives: %s\n' "$dist"
```

The exact CLI archive smoke requires Python 3.11 or later and the MIME corpus.
Run the exact-archive checks on the matching Mac. Set `dist` to the archive
directory if you are using a different shell or Mac. The example selects Apple
Silicon. On Intel set `mac_arch=x86_64` and `mac_macho_arch=x86_64`. Each
architecture needs its own native run. The checks reject wrong-CPU or
multi-architecture binaries and a Rosetta-translated shell before execution.

```sh
set -eu
mac_arch=aarch64
mac_macho_arch=arm64
mac_target="$mac_arch-apple-darwin"
smoke=$(mktemp -d)
app="$smoke/EML Attachment Remover.app"
cli="$smoke/emlattachmentremover"
tar -xzf "$dist"/emlattachmentremover-*-macos-"$mac_arch".tar.gz -C "$smoke"
ditto -x -k "$dist"/emlattachmentremover-gui-*-macos-"$mac_arch".zip "$smoke"
test "$(uname -m)" = "$mac_macho_arch"
test "$(sysctl -in sysctl.proc_translated)" != "1"
test "$(lipo -archs "$cli")" = "$mac_macho_arch"
revision=$(git rev-parse HEAD)
app_version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
test "$("$cli" --version)" = "emlattachmentremover $app_version ($revision)"
scripts/smoke-cli.sh "$cli" tests/contract/mime

deployment_target=$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "$app/Contents/Info.plist")
EML_SOURCE_REVISION="$revision" MACOSX_DEPLOYMENT_TARGET="$deployment_target" \
  cargo build --locked --profile dist --target "$mac_target" -p eml-gui --bin eml-gui-document-probe --features desktop
cargo_artifacts=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
EML_SOURCE_REVISION="$revision" scripts/smoke-macos-app.sh "$app" \
  tests/contract/mime/inputs/01-gmail-attachment.eml \
  "$cargo_artifacts/$mac_target/dist/eml-gui-document-probe" "$mac_macho_arch"
printf 'Extracted archives: %s\n' "$smoke"
```

Distribution uses the `dist` Cargo profile: checked release arithmetic, Thin LTO,
one codegen unit and stripped symbols. Development builds use their configured
debug and incremental settings. Cargo metadata supplies the actual target
directory, including Cargo configuration overrides.
Commands resolve the invoking workspace with Cargo at runtime, including when
called from a member directory. Shared target caches do not change workspace
selection.

Use a fresh output folder. The CLI archive is flat: executable, LICENSE,
PROJECT-NOTICE.md, LICENSE-COMMERCIAL.md, SOURCE.txt and THIRD-PARTY-NOTICES.txt. The app ZIP contains `EML Attachment Remover.app`, with
GUI executable `Contents/MacOS/EMLAttachmentRemover` and the icon, notices and
project licensing/source files in Resources. It contains no CLI; Terminal users install the separate CLI archive.
The GUI Cargo target is `emlattachmentremover-gui`; the bundle identifier is
`io.github.resoltico.emlattachmentremover`. The bundle declares email and folder
document types as Viewer/Alternate, with no Services or Assets.car. The icon is the committed complete ICNS; re-exporting its editable
source is an artwork-maintenance task, described in
[artwork guide](../artwork/README.md).

Each macOS archive contains exactly one architecture: `macos-aarch64` contains
arm64 Mach-O code; `macos-x86_64` contains x86_64 code. Both have deployment minimum
15.0. On macOS, `cargo xtask dist` builds the CLI and app for the Rust host target.
Pass `--target` to select the other architecture. On Linux and Windows the default
is the CLI archive. Use `--cli` or `--app` to select one product explicitly. The
app requires a macOS build host and a Darwin target.
The app bundle is ad hoc signed, followed by deep strict signature verification.
Each distribution command resolves `HEAD` once, embeds that full revision in both
binaries for its CPU target, and uses its UTC committer time for archives.
Conflicting `EML_SOURCE_REVISION` or `SOURCE_DATE_EPOCH` values are refused when
distributing from a Git checkout. An ordinary Cargo build uses an explicit
`EML_SOURCE_REVISION` when supplied. Otherwise it reads HEAD only from the
workspace's own Git checkout, including a linked worktree. Supplied revisions
contain 40 or 64 ASCII hexadecimal characters. ZIP timestamps round down to
two-second precision.
An extracted Corresponding Source archive has no `.git` directory. For binary
packaging from that tree, set `EML_SOURCE_REVISION` and `SOURCE_DATE_EPOCH` to the
exact values printed in its `SOURCE.txt`, then run the same `cargo xtask dist`
command with installed native/tool prerequisites. This uses explicit metadata,
not an unrelated ancestor checkout. Regenerating a tracked source archive itself
requires a Git checkout. Offline source checks establish dependency resolution
and compilation, not bit-for-bit binary reproducibility.

Commit reviewed inputs before distributing: packages built from a dirty checkout
carry the base revision and are development evidence, not exact source snapshots.

`CFBundleShortVersionString` is the workspace version. `CFBundleVersion` is derived
as `major * 10000 + minor * 100 + patch` (1.2.3 becomes 10203). App packaging
requires X.Y.Z without suffixes, minor/patch at most 99,
and a result representable as a u32. These bounds keep the mapping ordered and
collision-free. Increase the release version before distributing changed builds;
changing only the source hash does not increase the native bundle version.

On a native x86-64 or ARM64 Ubuntu 26.04 host, install the matching Rust musl target
and build the CLI archive:

```sh
linux_target="$(uname -m)-unknown-linux-musl"
rustup target add "$linux_target"
cargo xtask dist --cli --target "$linux_target" --out target/dist-linux
```

Linux distribution defaults to the musl target for the host CPU and accepts only
musl Linux targets. The archives retain the `linux-x86_64` and `linux-aarch64`
suffixes. Release CI verifies the statically linked ELF and tests the exact archive
and installer on the matching Ubuntu 26.04 runner and on pinned Alpine 3.24.4.
See the [Linux qualification script](../scripts/smoke-linux-release.sh) for the
local command and image pin.

Windows x86_64/aarch64 CLI builds use native MSVC with static CRT and ZIP. On Windows
run `cargo run --locked -p xtask --target <native-triple> -- dist --cli --target <native-triple> --out <fresh-folder>`
so host procedural macros are built separately from static-CRT target flags.
The CLI and GUI are built in separate Cargo invocations so their dependency
features remain independent. Each archive includes notices for its selected normal/build dependency graph and
Rust standard-library material. App notices cover its selected architecture’s GUI
graph, with required upstream supplements. See [legal materials](../legal/README.md).

## CLI installers

Stage the source installers with
`python3 install/prepare-installers.py --revision "$GITHUB_SHA" --output-dir target/dist`
before generating checksums. Publish those generated `install.sh` and
`install.ps1` files beside the CLI archives; their Help links identify the exact
source commit. Both scripts belong in `SHA256SUMS` and the release attestation, while preserving
the independent nine-archive completeness check. Do not include a desktop app
or native document probe in CLI installer selection. The scripts download exact
CLI filenames for one CPU and retain the package's licensing/source notices under
an installer-owned sibling directory.

Latest must resolve once to a stable tag, so the archive, version and checksum
cannot accidentally come from different releases. Native installation tests must
exercise the real generated CLI archives on all six targets, using isolated user
paths. Windows tests cover both PowerShell versions when available and restore
raw registry PATH text, value kind and existence. A local EML mirror requires an
explicit stable version because filenames include the version. See the
[installer contract](INSTALL.md) and [contributor guidance](../CONTRIBUTING.md#cli-installer-verification).

PDFConcat is the canonical owner of the synchronized engines. Product settings
are the only permitted copy differences; EML records a reviewed upstream commit
for parity verification. Releases remain independent and install scripts have no
runtime dependency on the other repository.

## CI and owner release steps

The regular PR tier runs lint, native Rust checks on Intel macOS, Linux x86-64
and Windows x64, and Linux CLI archive smoke. Changes to CI, installer or build
machinery, the GUI or `Cargo.lock` also run the packaging tier. Main uses the
full tier. Release runs lint and the full native Rust test matrix, then
qualifies the archives it builds for the draft. [CI workflow](../.github/workflows/ci.yml)

1. Confirm the workspace version and review the release notes. Move the
   `Unreleased` bullets into a single dated `## [VERSION] - YYYY-MM-DD` entry
   and leave an empty `Unreleased` above it. The draft uses that entry from the
   tagged commit as its release notes.
2. Merge the reviewed release commit into `main`. Tag that exact merged commit
   as `vVERSION` and push the tag. Merge starts automatic main CI, and pushing
   the tag starts archive qualification. The runs can proceed in parallel.
   Track both by commit SHA. A branch build or a manually dispatched CI run
   adds another run and does not qualify the tagged assets.
   [CI workflow](../.github/workflows/ci.yml) · [Release workflow](../.github/workflows/release.yml)
3. Complete the manual Apple Silicon checks below using the tagged Release
   workflow's app archive. Start as soon as the build job uploads it while
   downstream jobs run. Once the draft is available, compare the archive you
   tested with the corresponding draft asset by SHA-256. Use the tagged
   GitHub Actions Intel floor job for Intel qualification.
4. Confirm successful main CI and tagged Release runs for the same commit.
   Review the draft, its notes and the complete asset set. Verify the draft's
   checksums and attestations.
5. Publish the existing draft as the stable release from GitHub Releases or
   with `gh release edit "$tag" --draft=false --latest`. Confirm the public
   release points to the intended tag and includes the qualified assets.
6. Confirm the [Public installer workflow](../.github/workflows/public-install.yml)
   passes for the published tag. On Linux and Windows it verifies the tagged
   installer against `SHA256SUMS`, installs the pinned version, runs the CLI by
   full path, and verifies offline uninstall.

Use the reviewed merged commit for `revision` and the matching version tag for
`tag`. These commands inspect only the main push and tag push runs for that
commit.

```sh
gh run list --workflow ci.yml --branch main --event push --commit "$revision"
gh run list --workflow release.yml --branch "$tag" --event push --commit "$revision"
```

The tagged Release workflow builds nine archives. Six are CLI archives for
macOS, Linux and Windows on both supported CPUs. Two are Mac app ZIPs. The
ninth is the vendored Corresponding Source archive verified by qualification.
The checksums and draft jobs download that archive by artifact ID from the
same run. Release stages both standalone installers and hashes the eleven
files into `SHA256SUMS`. All six native installer jobs qualify the published
scripts against their native archives and the release manifest. The draft
job verifies the manifest again and attests all twelve assets, including
`SHA256SUMS`, before creating the draft. The workflow uses an existing tag.
Branch dispatches produce diagnostic build and smoke artifacts.

The Release workflow uses one macOS 15 runner per architecture for both
smoke and installer qualification. Each downloads the exact archives and
installer files from the same run and verifies the artifact digests. The
smoke checks include native architecture, signature and source identity.
CLI smoke checks independently curated edited copies, successful
no-change results without output, typed refusals, and original bytes, file
identity, modification time, POSIX permission mode and the Windows read-only
attribute. It checks ordinary
single-link output files, the workspace version, the full commit ID from a
nonempty `EML_SOURCE_REVISION`, and LF-framed
current protocol results. It compares the publication identity with the output
file's native identity on POSIX and on Windows with CPython 3.12 or later.
On Windows without that interpreter support, it validates the publication
identity's shape. Each version probe and fixture invocation has
a 60-second timeout. The version probe runs in its own empty temporary
directory and fails if it leaves any entries there. Subprocess output
spools to temporary files while the subprocess runs. After exit, smoke
reads up to 1 KiB for version output or stderr and 256 KiB for fixture
output including framing, plus a one-byte lookahead to detect excess.
Diagnostic detail is limited to 2,048 characters. App smoke checks launch
with operands and idle Quit without writing copies and rejects a `Helpers`
directory.

The floor smoke also runs a [native document-event probe](../scripts/smoke-macos-document-event.sh).
It requires Python 3 and a separately built architecture-matched probe binary
with the same source revision as the app. It launches an isolated, ad hoc
signed copy with a recording runner that invokes real core in process and
refuses create requests. After startup, one `open -a` delivery must produce a
request with both native paths. The probe checks source preservation and
unregisters its temporary bundle. It is a test artifact excluded from the
release. Passing `--omit-delivery` must fail when the second request does not
arrive. Manual Finder and Dock checks are separate.

### Retry a failed release job

For a runner assignment or artifact download failure, re-run the specific job
in the original Release run. The same source SHA and successful jobs' artifacts
remain in use. The CLI packages, the paired Mac archive and document-probe
artifacts, the Corresponding Source archive and the installer files are
retained for 30 days. Re-running **Qualify macOS floor** repeats smoke and installer
qualification from those artifacts. The draft job rechecks the complete
`SHA256SUMS` before attesting. A missing, expired or digest-mismatched artifact
fails the job. If a draft already exists, inspect its tagged source and
uploaded digests before taking any publication action.

### Verify the draft and test the Mac apps

Download all twelve draft assets to a fresh directory. From that directory,
use `shasum -a 256 -c SHA256SUMS` on macOS or `sha256sum --check --strict SHA256SUMS`
on Linux. Check each asset's GitHub attestation, including the checksum manifest,
against the expected repository, workflow, tag and revision.

```sh
set -eu
for asset in ./*; do
  gh attestation verify "$asset" --repo resoltico/EMLAttachmentRemover \
    --signer-workflow resoltico/EMLAttachmentRemover/.github/workflows/release.yml \
    --source-ref "refs/tags/$tag" --source-digest "$revision"
done
```

The tagged workflow qualifies both architectures on native macOS 15 and
provides the Intel release evidence. Record the scope of the Intel floor
job alongside the Apple Silicon interactive results.

On Apple Silicon, manually check the downloaded ad hoc app's
[first launch](../README.md#desktop-app) and these interactions:

- Drop files onto the window and onto the Dock icon. Use Finder's Open With
  for an email and a folder, including launch with the app closed.
- Use the native selection dialogs, automatic preview, Remove Attachments and
  destination selection. Check keyboard navigation and appearance.
- Check About, its Slint notice and Licenses, Stop and Continue, busy Quit and
  Quit Now, and exact report export. Exercise non-Unicode and long paths and
  a realistic mailbox selection where practical.
- Review the [software-renderer screenshots](gui-screenshots/README.md) and
  upstream license material. Check the full icon at normal and high display
  scale.

Preserve corresponding AGPL source availability and notices when redistributing.
