# EML Attachment Remover

Make a separate copy of an `.eml` email with supported attachments removed. The
original stays unchanged. The tool removes explicitly marked attachments from
the outer message and keeps the remaining parts byte for byte, including inline
resources and retained forwarded messages. It leaves embedded messages intact
unless the entire attached message qualifies for removal. If there are no
removable attachments, it makes no copy. See the [MIME policy](docs/mime.md).

These guides describe this checkout. For a downloaded build, use the
documentation at its [release tag](https://github.com/resoltico/EMLAttachmentRemover/releases).

## Desktop app

1. Download and extract the [Mac app ZIP](#manual-downloads) for your Mac,
   then move the app to Applications and open it.
2. Add emails or folders with **Add Files…**, **Add Folder…**,
   or drag and drop. Finder **Open With** and drops on the Dock icon also work.
3. Review the attachment list and estimated sizes. Choose **Next to originals**
   or a save folder, then select **Remove Attachments**.

Adding files or changing the save folder starts a read-only **Check**. Wait
for it to finish before removing attachments. Check shows how many new copies
are planned and how many matching copies can be verified. If the inputs or
save folder change before copying begins, the app writes no copies, updates
Check and waits for you to review it and choose **Remove Attachments** again.

If the save folder is missing, the app can still show the attachments and
estimated sizes it found. Reconnect and reselect the folder from the save menu,
or choose a different destination, then wait for the fresh Check.

Select an email for attachment details or use **Show problems only** to find
items that need attention. Removal still applies to the whole batch when the
list is filtered. **Show Copy** is available for a verified copy.
**Show Original** opens its location. **Copy Details** copies paths and
diagnostic information. These actions use the reported paths.

**Stop** requests a cooperative stop. **Continue** rechecks the approved work
and verifies any matching copies already saved. If the work has changed, the
app asks you to review the updated Check first.

**File → Save Report…** exports a complete JSON Lines report. If Create cannot
open the save folder before work begins, the prior Check or stopped report is
still available. **Start Over** and adding emails prompt before discarding a
complete unsaved report. You can save the report, discard it, or cancel and keep
the batch. Adding emails after Done or Stopped starts a new batch. Save any
report you need before quitting. **Replace** in the save dialog replaces the
report file you selected. See the [report format](docs/protocol.md).

The app remembers the last save folder, recent save folders and the last
report folder. It works independently of the CLI.

## CLI

Install the CLI with the [user-local installer](#cli-installer) or extract the
[matching archive](#manual-downloads). For a manual download, use the full
executable path in the commands below or add its folder to PATH. Preview a file
first, then make the copy:

```sh
emlattachmentremover --check -- message.eml
emlattachmentremover -- message.eml
```

The dry run shows the proposed filename, sizes and attachments when the email
qualifies for a copy. With the default destination, Create uses
`message.attachments-removed.eml` beside `message.eml`. It reuses a verified
matching copy if one already exists. To mirror a folder into a separate
directory that already exists:

```sh
emlattachmentremover --check --output-dir copies -- mail-folder
emlattachmentremover --output-dir copies -- mail-folder
```

Add `--format json` for JSON Lines and `--full-detail` for every attachment
detail in that format. `--request FILE|-` reads a JSON request from a file or
standard input. See the [protocol](docs/protocol.md) for request fields, report
records and exit statuses.

Ctrl-C requests a cooperative stop. A second interrupt forces exit. Completed
copies remain. Check the report for partial results and cleanup failures
before retrying.

## Install

### CLI installer

The installer selects the native CLI for your platform and installs it for
your account. It checks the archive against the selected release’s checksum
and test-runs the executable. The installation guide has commands for
[macOS and Linux](docs/INSTALL.md#macos-and-linux) and [Windows (PowerShell)](docs/INSTALL.md#windows-powershell),
plus instructions for reviewing a saved script, updating and uninstalling.

### Manual downloads

Choose the archive for your platform and CPU from
[Releases](https://github.com/resoltico/EMLAttachmentRemover/releases).

| Product | Archive | Minimum or tested system |
|---|---|---|
| CLI, macOS Apple Silicon | `emlattachmentremover-VERSION-macos-aarch64.tar.gz` | macOS 15 or later |
| CLI, macOS Intel | `emlattachmentremover-VERSION-macos-x86_64.tar.gz` | macOS 15 or later |
| Desktop app, macOS Apple Silicon | `emlattachmentremover-gui-VERSION-macos-aarch64.zip` | macOS 15 or later |
| Desktop app, macOS Intel | `emlattachmentremover-gui-VERSION-macos-x86_64.zip` | macOS 15 or later |
| CLI, Linux x86-64 | `emlattachmentremover-VERSION-linux-x86_64.tar.gz` | Tested on Ubuntu 26.04 and Alpine 3.24.4 |
| CLI, Linux ARM64 | `emlattachmentremover-VERSION-linux-aarch64.tar.gz` | Tested on Ubuntu 26.04 and Alpine 3.24.4 |
| CLI, Windows x64 | `emlattachmentremover-VERSION-windows-x86_64.zip` | Windows 10 or later |
| CLI, Windows ARM64 | `emlattachmentremover-VERSION-windows-aarch64.zip` | Windows 10 or later |

On a Mac, **Apple menu → About This Mac** shows a **Chip** entry for Apple
Silicon or a **Processor** entry for Intel. Verify the archive using the
release’s `SHA256SUMS`. GitHub artifact attestations are also available. See
[release verification](docs/release.md#verify-the-draft-and-test-the-mac-apps).

For the CLI, extract into a fresh folder and run `./emlattachmentremover --help`
on macOS or Linux, or `.\emlattachmentremover.exe --help` in PowerShell. The
Linux binary is statically linked and needs no system C library or loader.

The Mac app is ad hoc signed and ships without notarization. Move the verified
app to Applications and try opening it. If macOS says it cannot verify the
developer, **Open Anyway** may be available in **System Settings → Privacy &
Security**. [Apple’s opening instructions](https://support.apple.com/en-us/102445)

## Copy behavior and limits

Copies use the `.attachments-removed.eml` suffix and never overwrite an
existing file. The tool verifies an existing copy when its bytes match.
Folder selection, destination layout, file and batch limits, and recovery
after an interruption are described in [Copy behavior](docs/copy-behavior.md).
The [filesystem threat model](docs/threat-model.md) defines the guarantees for
files and folders you own.

## Develop and redistribute

See [CONTRIBUTING](CONTRIBUTING.md) to build and test, [Architecture](docs/architecture.md)
for crate boundaries, and [Distribution and release](docs/release.md) for packaging.
Linux supports core, CLI and headless GUI development. Windows supports core
and CLI development. The native desktop app targets macOS.

Project software, documentation and original artwork use `AGPL-3.0-only`.
See [LICENSE](LICENSE), [project licensing and source](PROJECT-NOTICE.md),
[commercial licensing status](LICENSE-COMMERCIAL.md), and
[third-party notices](legal/README.md). Editable artwork and platform exports
are documented in the [artwork guide](artwork/README.md).

When piping or capturing CLI text in Windows PowerShell 5.1, set the console
output encoding for that session first.

```powershell
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding
```
