# EML Attachment Remover

Remove identifiable attachments from EML messages while preserving message content
and originals. Verified copies retain surviving MIME entities byte for byte,
including embedded resources and forwarded messages. HTML and resource bytes
are kept as supplied. See the [MIME policy](docs/mime.md).

This documentation describes the source in this checkout. For downloads, use the
documentation at the matching release tag.

## Install

### CLI installer

User-local installers support all six CLI platform and CPU targets. They select
the native executable and keep installation separate from the Mac desktop app.

On macOS or Linux:

```sh
sh -c '
    installer=$(curl --proto "=https" --proto-redir "=https" -fsSL "$1") &&
        printf "%s\n" "$installer" | sh
' sh https://github.com/resoltico/EMLAttachmentRemover/releases/latest/download/install.sh
```

On Windows, use PowerShell:

```powershell
& {
    $ErrorActionPreference = 'Stop'
    $tempDir = Join-Path ([IO.Path]::GetTempPath()) ('emlattachmentremover-install-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tempDir | Out-Null
    $installer = Join-Path $tempDir 'install-emlattachmentremover.ps1'
    $keepInstaller = $false
    try {
        Invoke-WebRequest -UseBasicParsing -Uri https://github.com/resoltico/EMLAttachmentRemover/releases/latest/download/install.ps1 -OutFile $installer
        $keepInstaller = $true
        powershell -NoProfile -ExecutionPolicy ByPass -File $installer
        if ($LASTEXITCODE -ne 0) { throw "Installer failed ($LASTEXITCODE)." }
        $keepInstaller = $false
    } finally {
        if ($keepInstaller) {
            Write-Warning "Installer retained for recovery at '$installer'."
        } else {
            Remove-Item -LiteralPath $tempDir -Recurse -Force
        }
    }
}
```

The commands run the release installer after the download succeeds. A successful
install leaves no installer script behind. On Windows, a failed installer run
reports the temporary copy kept for recovery. To inspect the script before
running it or keep a copy for offline uninstall, see the
[installation guide](docs/INSTALL.md#install).

The installers verify the selected release, test the binary and record ownership
before updating or removing it. They retain the CLI's license material in a
private directory beside the executable, and edit only their own PATH entries.
An existing unowned target is refused unless you explicitly request a backed-up
replacement. See [replace or keep instructions](docs/INSTALL.md#existing-executable-without-an-installer-receipt).
Changed managed files are refused. Read
[install, update and uninstall](docs/INSTALL.md) for paths, options, mirrors, trust
and recovery. They do not install the Mac desktop app.

### Manual downloads

Download from [Releases](https://github.com/resoltico/EMLAttachmentRemover/releases).
Choose the archive matching your platform and CPU:

| Product | Archive | Platforms |
|---|---|---|
| CLI, macOS Apple Silicon | `emlattachmentremover-VERSION-macos-aarch64.tar.gz` | macOS 15 |
| CLI, macOS Intel | `emlattachmentremover-VERSION-macos-x86_64.tar.gz` | macOS 15 |
| Desktop app, macOS Apple Silicon | `emlattachmentremover-gui-VERSION-macos-aarch64.zip` | macOS 15 |
| Desktop app, macOS Intel | `emlattachmentremover-gui-VERSION-macos-x86_64.zip` | macOS 15 |
| CLI, Linux x86-64 | `emlattachmentremover-VERSION-linux-x86_64.tar.gz` | Ubuntu 26.04 and Alpine 3.24.4 |
| CLI, Linux ARM64 | `emlattachmentremover-VERSION-linux-aarch64.tar.gz` | Ubuntu 26.04 and Alpine 3.24.4 |
| CLI, Windows x64 | `emlattachmentremover-VERSION-windows-x86_64.zip` | Windows 10 |
| CLI, Windows ARM64 | `emlattachmentremover-VERSION-windows-aarch64.zip` | Windows 10 |

The Linux CLI is statically linked with musl and runs without a system C library
or loader. Release checks exercise both listed Linux distributions.

On a Mac, open Apple menu → About This Mac: a **Chip** entry identifies Apple
Silicon (`aarch64`); an Intel **Processor** entry uses `x86_64`. Each Mac archive
contains only its named architecture. Choose the native build for your Mac.

Extract into a new folder. On macOS and Linux, run `./emlattachmentremover --help`;
on Windows, run `.\emlattachmentremover.exe --help` in PowerShell. Add the extracted
executable to PATH if desired. Archives include project licensing/source notices
and third-party notices; the app carries them under `Contents/Resources`.
Release assets include matching vendored source and `SHA256SUMS`. GitHub
artifact attestations cover the released files. See [release verification](docs/release.md).

The Mac app uses ad hoc signing and ships without notarization. After verifying
the archive, move the app to Applications and try opening it. If Gatekeeper
blocks it, open System Settings → Privacy & Security and select **Open Anyway**
for that app. See [Apple’s opening instructions](https://support.apple.com/en-us/102445).

## CLI

```sh
emlattachmentremover -- message.eml
emlattachmentremover --dry-run -- mail-folder
mkdir -p copies
emlattachmentremover --output-dir copies -- mail-folder
emlattachmentremover --format json -- message.eml
```

A dry run shows the proposed copy, its size and the attachments marked for removal.

```text
Ready                    message.eml → message.attachments-removed.eml · 1 attachment · 1.0 kB → 513 B
                         report.pdf · 507 B
1 email · 1 ready · 1 attachment. Exit 0
```

Copies use `<stem>.attachments-removed.eml`. Explicit files go directly into the chosen
existing output folder; selected folders mirror their root names and relative
layout. A named output folder may be a symbolic link to a folder. The tool binds
the resolved directory at admission and refuses links beneath it. Both check and
create refuse an unbindable output folder before reporting any items. Without
`--output-dir`, copies stay beside their sources. Names that exceed
native component limits are shortened. Conflicts are refused without retry names.
Identical existing copies are verified and synchronized; differing files stay intact.
Directory walks visit names ignoring letter case, with digit runs in numeric order,
and report counts for skipped hidden entries, links, reserved filenames and non-EML
files. See [discovery order](docs/architecture.md#execution). Explicit selections
are checked, including ordinary files named with either reserved suffix. Scans skip
ordinary files ending in `.attachments-removed.eml` or `.no-attachments.eml` and
walk ordinary directories of either suffix. Overlapping input/output trees and source/destination aliases are refused.

Folder scans skip dot-prefixed entries and, on Windows, files and folders with
the Hidden attribute. Select a hidden file or folder directly to include it.
On Windows, select the containing folder or use an absolute `\\?\` DOS or UNC
path for literal device names such as `CON.eml`. Ordinary device names are
refused. Copies and mirrored folders escape reserved names with `_`, for example
`_CON.attachments-removed.eml` and `_AUX`. Check refuses conflicting names, including
case variants on case-insensitive Windows destinations. Each distinct selected
source reserves its name, even if it has no removable attachments. A changed
item with the same reservation is refused.

`--dry-run` checks sources and destinations without writes. A later copy run repeats
admission and verification. `--request FILE|-` accepts an EOF-terminated protocol-3
JSON request instead of positional paths, output and dry-run options. See the
[protocol](docs/protocol.md) for the request, JSONL events and native path encoding.

Exit codes: 0 completed successfully, 1 run/delivery failure, 2 invalid invocation
or pre-stream admission failure, 130 interrupted. Ctrl-C requests cooperative stop;
a second interrupt forces exit. Completed copies remain. Inspect partial results
and reported cleanup failures before retrying. Recognizable staging files use
`.emlattachmentremover-<random>.tmp`; abandoned files are never swept automatically.

## Desktop app

The Mac app runs core in process and needs no CLI installation. Install the
separate macOS CLI for Terminal use.

Add `.eml` files or folders with **Add Files…**, **Add Folder…**, a window drop,
launch arguments, Finder **Open With**, or a drop on the Dock icon. Folder contents
are discovered immediately by a read-only check. Select **Remove Attachments**
to write email copies. Changing the inputs or save folder refreshes the preview.
You can start copying while the check is still running.

Emails stay in discovery order as the list changes from preview to results.
Rows show attachment names and source and copy sizes. **Show problems only**
filters the list to emails needing attention. Select a row for its explanation
and attachment details. **Show Copy** requires a verified copy receipt. **Show
Original** reveals the source. **Copy Details** copies native paths and
diagnostic facts. File-manager actions
are advisory and do not reverify a file's current identity.

Copies go **Next to originals** or to a chosen folder. They use the
`.attachments-removed.eml` suffix and never overwrite existing entries. An
email with **No removable attachments** completes successfully without a copy.
If a batch has no actionable items after Check, you can still save its report.
Regenerate copies from your originals when upgrading from v12. Earlier copies
may already lack embedded resources or other content. See the
[MIME policy](docs/mime.md) for what v13 can remove.

**Stop** cooperatively interrupts copying. **Continue** repeats the same batch,
verifying and skipping identical copies already saved. Adding more while copying
is refused. After Done or Stopped, adding files starts a new batch immediately;
**Start Over** clears the list. There is no batch history or waiting queue.

**Save Report…** in File saves the exact JSONL bytes of the latest settled run,
using the create run when available and the check run otherwise. Saving requires
a complete capture. A complete stream can record an interrupted run or
incomplete collection, so a stopped run can be saved when its capture is complete.
The native panel owns Replace approval; failed writes preserve prior targets.
A save covers the specific check, stopped, or completed report it captured.
After Create or Continue produces a new report, opening another batch asks
before discarding that report if it has not been saved.
The brief success notice offers **Show**. Reports stay in memory until the batch
changes or the app exits; an outstanding save keeps its captured bytes until it
settles. Save a report before starting another batch if you need it later.

Quit while copying offers **Cancel** or **Stop and Quit**. After five seconds of
waiting, **Quit Now** exits the app without waiting for the create thread;
report exports already in progress still settle first. Read-only checks receive
cooperative stop automatically, without a dialog.
The app remembers three recent save folders, the last destination and the last
report folder. Invalid or unreadable settings use defaults with a note beside
the destination; a successful save replaces them. Folder settings preserve native
path encoding. About and Licenses are in the menus.
Finder Services remain unsupported. Open With uses rank Alternate, keeping the
existing default mail application.

## Limits and filesystem behavior

A source may contain at most 256 MiB. The limit of 32,768 applies to explicit
paths and collected work items. Other bounds are 4 MiB of native input path bytes,
100,000 visited entries, 64 directory levels and 8 MiB of charged source and
planned destination paths. The combined path limit applies before any email is
checked for attachments, including batches that would have no changes. Shorten
the save-folder path or select fewer files if preflight exceeds this limit.
Reports admit up to 20,000 removal entries and 6 MiB of variable removal metadata
per run. Split the selection if it exceeds the combined removal metadata limit.
An email that exceeds this limit on its own cannot be processed by splitting the
selection. Shorten selection paths if they exceed the path limits. These bounds govern inputs and reports;
peak memory also includes prepared copies and retained reports.

Sources are read-only. Copies are written to a fresh staging file, verified,
synchronized, then published without replacing an existing destination. Filesystem
synchronization and requested-address observations are reported separately from
publication. Create probes each destination filesystem when it first has an eligible edit, including
filesystems mounted inside a save folder. No-change items never inspect or
synchronize their hypothetical copy or cause a write probe. Check predicts publication support and
access from the facts available without writing. For FAT32, exFAT or another
drive that refuses no-overwrite publication, save copies to a supported drive
and transfer them afterward.

If a selected source folder or an admitted save folder disappears or is
replaced during processing, the run stops. Verified copies and observed
receipts stay with their emails. Reconnect an unavailable source folder before
running again. For an unavailable save folder, reconnect it or choose
another. See [event accounting](docs/protocol.md#events).

On Unix, a new copy inherits the source file’s read and write permission bits.
Mirrored directories are created with mode 0777 subject to the process umask.
An existing identical copy keeps its permissions. Ordinary owned folders are the supported environment; see the
[threat model](docs/threat-model.md) for guarantees and excluded actors.

## Develop and redistribute

The native desktop GUI and its archives target macOS only, using Slint's Winit
backend. Linux supports core, the CLI and headless GUI development
through Slint's testing backend; Windows supports core and the CLI.

See [CONTRIBUTING](CONTRIBUTING.md) for the shortest build and check commands,
[architecture](docs/architecture.md) for crate boundaries, and the
[release guide](docs/release.md) for packaging and release checks. Original software, documentation and artwork use `AGPL-3.0-only`; see
[LICENSE](LICENSE) and [PROJECT-NOTICE.md](PROJECT-NOTICE.md) for licensing, source
availability and contribution terms. Separate commercial terms are not currently
offered; see [commercial licensing status](LICENSE-COMMERCIAL.md). Slint uses its GPL-3.0-only option; third-party terms remain applicable;
see [legal materials](legal/README.md). Editable artwork, construction references
and platform exports are documented in the [artwork guide](artwork/README.md).
