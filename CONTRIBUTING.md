# Contributing

Before submitting, read the [contribution terms](PROJECT-NOTICE.md#contribution-terms).
Confirm your agreement using the checkbox in the pull request template.
You retain copyright while granting the public AGPL license and the additional
relicensing rights described there. The owner reviews and merges changes;
passing checks do not authorize merging, tagging or publishing.

Read [AGENTS.md](AGENTS.md), [AGENTS_EXTRA.md](AGENTS_EXTRA.md) and
[project rules](docs/project-rules.md). Source behavior, public contracts and tests
must agree. Keep product code separate from transport and platform presentation.

## Build from a clean checkout

Install Rust with rustup and a native C/C++ linker. The compiler and components
come from [rust-toolchain.toml](rust-toolchain.toml). Rustup selects them when
Cargo runs here. An ordinary build displays its Git revision when built inside
the workspace checkout. CI can supply the full commit ID with `EML_SOURCE_REVISION`.
Without explicit identity or a workspace checkout, version output says
`unknown revision`. Distribution uses the optimized `dist` profile.
[Release identity](docs/release.md)

On macOS, install Command Line Tools with `xcode-select --install`. Linux
development uses Ubuntu 26.04.
Headless GUI development needs `pkg-config`, `libfontconfig1-dev` and
`libwayland-dev`.
Under WSL, clone into the Linux ext4 filesystem (for example `~/src`).
Windows-mounted DrvFS paths such as `/mnt/c` can lack the retained directory
descriptor and FIFO semantics exercised by the Linux tests.
Windows CLI development uses Visual Studio C++ Build Tools with the native x64
or ARM64 MSVC tools. CI builds a static CRT.

On macOS and Linux:

```sh
cargo build --locked -p emlattachmentremover
cargo test --locked --workspace
```

On Windows, select your native MSVC target explicitly and exclude the unsupported
GUI package from workspace commands:

```powershell
$target = 'x86_64-pc-windows-msvc' # use aarch64-pc-windows-msvc on ARM64
cargo build --locked -p emlattachmentremover --target $target
cargo test --locked --workspace --exclude eml-gui --target $target
```

Install the tools listed under Checks first. For a native GUI on macOS, build
and open the actual app bundle for native identity and resources:

```sh
cargo xtask dist --out target/desktop
mkdir -p target/desktop/app
ditto -x -k target/desktop/emlattachmentremover-gui-*-macos-*.zip target/desktop/app
open "target/desktop/app/EML Attachment Remover.app"
```

On macOS the default builds the CLI and desktop archives for the Rust host
architecture. Use `--app` to build only the app. For the other Mac CPU, select
`--target aarch64-apple-darwin` or `--target x86_64-apple-darwin` and install that
Rust target first. Use a fresh output directory on subsequent distributions.
The app calls core in process and the bundle supplies native identity and
resources.
The GUI library and testing backend support macOS and Linux. Windows supports
core and the CLI only. The native GUI uses Slint's Winit backend on macOS only.
Slint compilation selects language edition 1.19 explicitly; the exact toolkit
version is declared in [the GUI manifest](crates/eml-gui/Cargo.toml).
Follow the [Slint upgrade steps](docs/release.md#upgrade-slint) when changing it.
The published toolkit requires its `compat-1-18` Cargo feature marker to compile;
that empty marker does not select the language edition.
On Windows, exclude `eml-gui` from workspace commands and use `--target` with your native MSVC triple so host procedural macros
are built independently of static-CRT target flags. Windows CI copies its freshly
built xtask executable to the runner's temporary directory
before running checks: Windows cannot replace that executable while Cargo tests
rebuild it. The native MSVC step in [CI](.github/workflows/ci.yml) uses Cargo's
reported artifact path, including configured target directories.

## Checks

Developer-tool versions live in [xtask/tools.toml](xtask/tools.toml). Install those
versions of cargo-deny, cargo-about, actionlint and shellcheck on PATH. For example,
from the repository on Unix:

```sh
cargo install --locked cargo-deny --version "$(awk -F '"' '/^cargo_deny = / {print $2}' xtask/tools.toml)"
cargo install --locked cargo-about --features cli --version "$(awk -F '"' '/^cargo_about = / {print $2}' xtask/tools.toml)"
```

Archive smoke requires Python 3.11 or later. Installer source checks need PowerShell 7
(`pwsh`) on PATH. Install the pinned PSScriptAnalyzer from PowerShell in the repository:

```powershell
$toolLines = cargo xtask tool-versions
if ($LASTEXITCODE -ne 0) { throw 'Could not read the declared tool versions.' }
$toolPins = ($toolLines -join "`n") | ConvertFrom-StringData
Install-Module PSScriptAnalyzer -RequiredVersion $toolPins.psscriptanalyzer -Scope CurrentUser -Force
```

Obtain actionlint and shellcheck from their upstream releases or a package manager,
using the versions in tools.toml. On macOS the full gate builds both app targets,
so install both Rust targets:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

On Linux, install the matching musl target with
`rustup target add "$(uname -m)-unknown-linux-musl"`. The full gate needs
`readelf` (binutils) and Docker to qualify the CLI archive and installer on the
host and in the pinned Alpine image.

On macOS and Linux, once the prerequisites are installed, run:

```sh
cargo xtask ci
```

`cargo xtask ci` checks pinned tools, formatting, dependency policy, workflows,
shell scripts and installer source tests. It runs Clippy with warnings denied
and runs the workspace tests. On macOS it also builds and verifies the ad hoc
signed Apple Silicon and Intel apps. On Linux it qualifies the musl CLI archive.
Inline lint exceptions use `#[expect(..., reason = "...")]`.

`cargo xtask ci --rust-only` runs the native Clippy/test portion used by matrix
jobs. On Windows CI it runs through an explicitly targeted MSVC xtask executable.
Windows checks run on both native CPU architectures. GUI tests use Slint's testing
backend, with no OS UI automation. CLI tests cross the real subprocess boundary. GUI tests use real core and held typed-event callbacks through one runner seam;
receipt projection units retain exhaustive wording/capability coverage. The native
document probe uses a separate test binary that is never packaged or released.

The desktop uses one batch with automatic read-only previews. See the
[desktop guide](README.md#desktop-app) and [capture process](docs/gui-screenshots/README.md).
Native Finder/Dock, file panels and appearance are manual checks.

The regular PR tier runs lint, native Rust checks on Intel macOS, Linux x86-64
and Windows x64, and Linux CLI archive smoke. Changes to build inputs,
app packaging, CI, or the archive qualification harness select the full
matrix. [Tier selection](scripts/ci-scope.sh) lists the inputs. Full CI runs Linux archive smoke as part of installer qualification.
The native Apple Silicon job packages and signs the app and stages the CLI in
the same allocation it uses for installer tests. Intel app packaging runs
separately to leave time for a cold build. Mac archive uploads are scoped by
run attempt and happen before installer tests or optional cache writes, so
completed archives remain available when a subsequent step fails. A cancelled
qualification job still fails the aggregate gate.

If GitHub cancels a CI job before assigning a runner, confirm the job's check
annotation says it was not acquired by a runner. In that run, re-run the
specific job by selecting **Re-run job** or running `gh run rerun --job JOB_ID`
with the numeric ID from the job URL. GitHub reruns that job and its dependents
with the original revision. Investigate jobs that started and failed using the
logs for that attempt. [GitHub CLI reference](https://cli.github.com/manual/gh_run_rerun)

Main uses the full tier. Release keeps the full native tests and source
verification, then qualifies its own exact packages. Merge CI restores caches
and saves them only on main. Cache keys include the developer-tool pins. Mac
installer jobs reserve time for required work and bound optional cache uploads.
Only newer runs for the same pull request supersede an in-flight CI run.
Linux development tests and releases use Ubuntu 26.04 with separate GNU test
and musl archive targets.
Weekly mutation shards share locked crate archives seeded by the inventory job.
Each shard builds in its own cargo-mutants scratch tree.

Store retained mutation logs and measurements outside Cargo's build directories.
If local builds are idle, removing their generated `incremental/` directories
reclaims space while keeping compiled binaries and verification evidence.

`cargo xtask lint` owns source/configuration checks for both hosted lint and local
CI; `cargo xtask ci --rust-only` owns the native Clippy/test portion. Native
Clippy selects `desktop` on macOS and headless elsewhere.
macOS defaults to `renderer-software`; `renderer-skia` is optional. The full
`cargo xtask ci` composes them and checks macOS archives separately.

Shell lint checks tracked and non-ignored untracked shell files. It fails if
listing fails or there are no shell files. `cargo xtask tool-versions` reads
pins from the invoking workspace.

## Distribution and notices

On macOS, build separate archives for both CPUs:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
for mac_arch in aarch64 x86_64; do
  cargo xtask dist --target "$mac_arch-apple-darwin" --out target/dist
done
```

Use a fresh output folder: distribution refuses existing archives. Follow the
[release guide](docs/release.md#build-and-inspect-locally) for native Linux and
Windows commands, exact-archive architecture/source checks, macOS floor smoke
and the manual acceptance checklist. Release workflows build and qualify the
published archive bytes once; a separate local rehearsal is not required.

`cargo xtask notices --target <triple> --out <new-file>` generates CLI notices.
Add `--app` for the GUI graph and select the same target as the app archive.
It requires cargo-about, the selected Rust sysroot's copyright file and the retained upstream
legal texts. See [legal materials](legal/README.md).

## CLI installer verification

Published installer Help links identify the full source commit stamped before
checksums are generated; source installers link to `main`. For local archive
qualification, `install/prepare-test-release.py DIRECTORY` stages source Help;
add `--revision FULL_COMMIT` only for archives built from that committed source.
The release workflow supplies its checked-out commit automatically. Staging
refuses existing installer/checksum files. Run the packaging and parity tests
with `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s install -p '*_test.py'`.

The user contract is [install, update and uninstall](docs/INSTALL.md). The installers
manage user-local CLI files and their own PATH entries, not the desktop app or
email data. Keep the Unix installer POSIX `sh` and the Windows installer compatible
with Windows PowerShell 5.1 and PowerShell 7. The PowerShell script stays ASCII.

The common engine bodies are owned by PDFConcat. Only literal product settings
may differ inside `BEGIN PRODUCT SETTINGS` / `END PRODUCT SETTINGS`. Changes to
behavior must be synchronized in PDFConcat, EML Attachment Remover, Auditory
Lab and HTMLCut, with all consumers' reviewed upstream pins updated. The published scripts are self-contained; neither installer fetches
code or configuration from the other repository at runtime. `install/engine-source.txt`
pins the installer engines, the shared Bash and PowerShell qualification drivers,
and the public smoke scripts. Check parity locally against that Git object or
fetch its files over HTTPS for development and CI:

```sh
python3 install/check-sync.py /absolute/path/to/PDFConcat
python3 install/check-sync.py
```

Preserve EML's installer settings and local `install_test_product.sh` and
`install_test_product.ps1` fixtures. Copy the shared files and update the pin
together. The offline check reads a committed PDFConcat revision.

Unix installer interruption tests require Python 3.8+ for isolated, owned process
groups. Python is a development-harness prerequisite, not a dependency of the
installed CLI or standalone installer.

Portable PowerShell cancellation probes use real isolated files and in-memory
PATH records at actual effect boundaries. They do not establish native Windows
registry, ACL or executable-sharing behavior. Native Windows cancellation workers
use the real registry; native registry, ACL and executable-sharing cases run under
PowerShell 5.1 and 7. Process termination that cannot run
`finally` is outside those cancellation assertions.

Use only isolated HOME/config/install paths for tests. Native Windows registry
PATH tests run only in CI and restore the original raw value, kind and existence.
The real archive checks must cover each of the six shipped CLI targets on its
native host, including PowerShell 5.1 and 7 when both exist. They exercise install,
update, uninstall, ownership refusal, changed data, lock refusal, PATH handling,
checksum/version rejection and regular-file extraction. Preserve original files
and arbitrary pre-existing directory contents. No test may adopt or remove an
unowned program just because it prints the expected name/version.

A local EML mirror contains versioned archives, so supply a stable version along
with `EMLATTACHMENTREMOVER_DOWNLOAD_BASE`. Use fresh output directories and the
actual generated `SHA256SUMS`. See [release checks](docs/release.md) for archive
production and native verification. During development, select the version in
the actual locally built archives. Installer testing does not publish releases
or modify published assets.

## Focused investigation

Pure MIME code lives in `eml-message`. Its independent model and retained-span
verification check body retention and removals. Real contract fixtures live in
[tests/contract](tests/contract); the extracted CLI smoke uses their golden bytes.
Keep oracles independent of the parser under test.

Full fuzz and mutation campaigns run only in the scheduled [Weekly workflow](.github/workflows/weekly.yml),
once a week. Manual dispatch is reserved for the owner. During development run
micro campaigns only: fuzz at most 120 seconds per run and 10 minutes total;
mutation at most 60 mutants per run. Use `--in-diff` and inspect the exact
selection before each run. The pinned cargo-mutants can ignore name filters
for struct-field deletions, and `--file` adds to the configured path globs.
Recheck the [upstream fix](https://github.com/sourcefrog/cargo-mutants/pull/634)
when the next compatible version is released. Never dispatch or re-run Weekly
to verify a PR.

Use the compiler and cargo-fuzz versions in `xtask/tools.toml`. Select the native
target explicitly (prebuilt cargo-fuzz may otherwise default to musl on GNU Linux).
Use the corpora read-only after the writable directory; do not copy the seeds:

```sh
mkdir -p fuzz/corpus/preparation
cargo +<fuzz-compiler> fuzz run --target <native-triple> preparation fuzz/corpus/preparation fuzz/seeds tests/contract/mime/inputs tests/contract/mime/golden -- -dict=fuzz/mime.dict -max_len=65536 -max_total_time=60
```

The weekly ASan campaign runs for two hours on Ubuntu 26.04 using the runner's CPUs.
Crashes, child timeouts and out-of-memory exits fail the fuzz job. Findings are
uploaded as artifacts. Use findings as regression inputs with expected outcomes
and as seeds where appropriate. The grown corpus is not persisted.
`cargo xtask lint` compiles and lints the standalone fuzz crate with the product
toolchain, without exploration.

Mutation scope, product test packages, timeout multiplier and justified equivalent
exclusions live in [.cargo/mutants.toml](.cargo/mutants.toml). All product tests run
for the baseline and each mutant; xtask is excluded because its archive test needs
a git checkout. Use the pinned cargo-mutants and list the selection first:

```sh
git diff main -- crates > /absolute/path/product.diff
cargo mutants --in-diff /absolute/path/product.diff --list
# If the list exceeds 60, narrow it with --file or -F before running.
cargo mutants --in-diff /absolute/path/product.diff
```

Weekly uses 32 round-robin shards with one worker per runner. The
two-and-a-half-hour shard limit covers setup, the baseline and mutant tests.

The discovery job records the full ordered mutation selection from the same tool
and product scope. The evidence job checks each shard's revision and attempt,
passing baseline, terminal outcomes and exact selection. It also checks that
the recorded cargo-mutants exit agrees with the outcomes. A survivor or timeout
fails the campaign even when coverage is complete. Unviable mutants are counted.
Weekly uses the normal workspace lints. A bounded diagnostic run can use
`--cap-lints=true` to see which lint-blocked mutants reach tests. The cap also
disables the compiler's long-running constant evaluation lint. See the
[cargo-mutants lint policy](https://mutants.rs/lints.html).
Missing or unusable evidence fails coverage separately. The evidence job rejects
downloaded artifacts with mismatched digests. GitHub's check annotations can
confirm runner communication loss when an artifact is absent. Every available
shard uploads `mutants.out` for investigation. The evidence job retains an
attempt-specific `weekly-mutation-diagnostics` artifact for 14 days with the
reconciliation outcome and exit code. Use the job conclusion to determine
whether reconciliation passed.
Wait for the next scheduled run on updated code. For a retry of the same
revision, the owner can re-run all jobs. A failed-jobs or individual-job retry
leaves successful jobs' evidence in the earlier attempt.
Keep oracles independent and add tests for concrete behavior rather than campaign
or evidence frameworks.

## Corresponding Source

Before redistribution, create the matching source archive alongside the binary
archives with `cargo xtask source --out target/dist`. This captures tracked working
files and vendors the locked root and fuzz dependency graphs. Untracked source is
refused; review and add intended files to Git first. Keep inputs stable throughout
packaging. The Release workflow includes this archive in its checksums and attested
artifact set; CI uploads its matching `corresponding-source` artifact in the same
workflow run as the binaries. Creating archives locally does not authorize publication.

Use `cargo xtask source --verify --out /absolute/fresh/source-output` to verify
root/fuzz resolution and a CLI build offline with an empty Cargo cache. On Linux,
install the host CPU's musl target before running this check. The same check runs
in `cargo xtask ci`; its missing-vendor control must fail. The archive's
`.cargo/config.toml` directs Cargo to `vendor/`; Rust and general-purpose build
tools still need to be installed. Keep source inputs stable: index, tracked-file
and new-untracked changes during vendoring refuse publication of the archive. See
[PROJECT-NOTICE.md](PROJECT-NOTICE.md) for redistribution and network-source terms.
