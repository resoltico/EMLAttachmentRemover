# EML Attachment Remover

Work with emails saved as `.eml` files. EML Attachment Remover makes separate copies with attachments removed while keeping message text and pictures displayed in the message. It leaves signed or encrypted content intact. Each copy includes a note listing what was removed. The originals stay unchanged, and an email with nothing to remove produces no copy.

## Desktop app

The app requires macOS 15 or later. Download the [app ZIP](#downloads) for your Mac, verify the release checksum and move the extracted app to Applications. The app is ad hoc signed and ships without notarization.

Open the app once. If macOS displays an unidentified developer warning, open **System Settings → Privacy & Security** and use **Open Anyway** for this app when offered. Confirm the prompt. [Apple’s opening instructions](https://support.apple.com/en-us/102445)

### Export from Apple Mail

Drag messages from Mail onto the desktop or into a Finder folder to save them as `.eml` files. For a single message, **File → Save As → Raw Message Source** also works. [Apple Mail export instructions](https://support.apple.com/guide/mail/mlhlp1001/mac)

### Make copies

1. Drag the exported emails or their folder into EML Attachment Remover. You can also use **Add Files…** or **Add Folder…**.
2. Choose **Next to originals** or a save folder. Wait for **Check** to finish and review the list. Select a row to see its attachments, or use **Show problems only** to find rows that need attention.
3. Choose **Remove Attachments**. Use **Show Copy** to open the saved copy’s location. The filter only changes which rows you see.

If the save folder becomes unavailable, restore it or choose another folder, then use **Check Again** before removing attachments. If the approved inputs change, review the new Check before retrying.

**Stop** pauses further work at a safe point. **Continue** resumes the batch and keeps the earlier results in its totals. **File → Save Report…** exports the completed run observations in a JSON Lines batch report. [Report format](docs/protocol.md)

## CLI

Use the [CLI installer](docs/INSTALL.md) or extract the [matching archive](#downloads). On macOS and Linux, run `./emlattachmentremover --help` from the extracted folder. On Windows, use `.\emlattachmentremover.exe --help` in PowerShell.

These examples assume the installer put the CLI on your PATH. If you extracted an archive, use the executable path shown above in place of `emlattachmentremover`.

Preview an email, then save a copy next to the original:

```sh
emlattachmentremover --check -- message.eml
emlattachmentremover -- message.eml
```

To mirror a folder into an existing save folder:

```sh
emlattachmentremover --output-dir copies -- mail-folder
```

The default copy name is `message.attachments-removed.eml`. An identical existing copy can be verified without overwriting it. Add `--format json` for machine-readable results and `--full-detail` to write available attachment details as separate records. [Request and report format](docs/protocol.md)

In Windows PowerShell 5.1, set UTF-8 before capturing human output:

```powershell
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
```

Ctrl-C requests a cooperative stop. A second interrupt forces exit. Completed copies remain. [Copy behavior and recovery](docs/copy-behavior.md)

## Downloads

Choose the archive for your platform and CPU from [Releases](https://github.com/resoltico/EMLAttachmentRemover/releases). **Apple menu → About This Mac** shows a **Chip** entry on Apple Silicon and a **Processor** entry on Intel.

| Product | Archive |
|---|---|
| Mac app, Apple Silicon | `emlattachmentremover-gui-VERSION-macos-aarch64.zip` |
| Mac app, Intel | `emlattachmentremover-gui-VERSION-macos-x86_64.zip` |
| CLI, Mac Apple Silicon | `emlattachmentremover-VERSION-macos-aarch64.tar.gz` |
| CLI, Mac Intel | `emlattachmentremover-VERSION-macos-x86_64.tar.gz` |
| CLI, Linux x86-64 | `emlattachmentremover-VERSION-linux-x86_64.tar.gz` |
| CLI, Linux ARM64 | `emlattachmentremover-VERSION-linux-aarch64.tar.gz` |
| CLI, Windows x64 | `emlattachmentremover-VERSION-windows-x86_64.zip` |
| CLI, Windows ARM64 | `emlattachmentremover-VERSION-windows-aarch64.zip` |

Both Mac products require macOS 15 or later. Linux CLI archives link statically. Windows CLI builds target Windows 10 or later. These guides describe this checkout. For a different release, use the documentation at its tag.

### Verify a download

Download `SHA256SUMS` from the same release as your archive. In a terminal opened to the download folder, replace `ARCHIVE` with the exact filename and run the command for your platform.

| Platform | Command |
|---|---|
| macOS | `shasum -a 256 "ARCHIVE"` |
| Linux | `sha256sum "ARCHIVE"` |
| Windows PowerShell | `Get-FileHash -Algorithm SHA256 -LiteralPath 'ARCHIVE'` |

Open `SHA256SUMS` in a text editor. Find the line naming your exact archive and compare its hash with the command output. Uppercase and lowercase letters in the hash are equivalent. Extract the archive after the hashes match. If they differ, download both files again from the same release.

## Develop and redistribute

See [MIME policy](docs/mime.md), [copy behavior and limits](docs/copy-behavior.md), and the [filesystem threat model](docs/threat-model.md) for precise behavior. Build and test using [CONTRIBUTING](CONTRIBUTING.md). See [architecture](docs/architecture.md) and [distribution](docs/release.md) for crate boundaries and packaging.

Project software, documentation and original artwork use `AGPL-3.0-only`. See [LICENSE](LICENSE), [project licensing and source](PROJECT-NOTICE.md), [commercial licensing status](LICENSE-COMMERCIAL.md), and [third-party notices](legal/README.md).
