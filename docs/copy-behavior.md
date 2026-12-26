# Copy behavior

The CLI and desktop use the same [attachment policy](mime.md). Check reads
emails and predicts results without writing. Create repeats discovery, verifies
the edited bytes and saves copies. A message with no removable attachments
completes successfully without a copy or a destination name reservation.

## Select files and folders

An explicitly selected file is checked even if it is hidden or its name uses a
reserved copy suffix. Folder scans skip dot-prefixed entries, links, non-EML
files and ordinary files ending in `.attachments-removed.eml` or
`.no-attachments.eml`. The two suffixes do not exclude directories. Windows
scans also skip entries with the Hidden attribute. To include a hidden
directory, select it directly.

A selected path that does not exist or cannot name a file or folder fails
on its own. An inaccessible subfolder is a failed item and makes discovery
incomplete. Unrelated work can proceed when the save folder's separation
from the selected folders can be verified.

Folder walks compare names without regard to case and order digit runs
numerically. The report counts excluded entries. An explicit file selection
takes precedence over discovery, and the deepest selected folder supplies the
mirror layout for a discovered file. See [collection and ordering](architecture.md#execution)
for native path and identity rules.

For an ordinary Windows device name such as `CON.eml`, select the parent
folder or provide an absolute literal `\\?\` DOS or UNC path. Output components
that would use a reserved Windows device name receive an underscore prefix.

On Windows, command-line `*` and `?` in the last path component select
matching email files in that folder. This uses the folder’s case comparison
and scan exclusions, with no recursion. Matches go flat into a separate save
folder. A pattern with no matches fails on its own. JSON request paths stay literal.
Reported skip counts come from walking directory operands. In mixed selections
the wildcard operands still exclude hidden files, links, prior copies, non-email
files and names that do not match silently.
Parent paths that differ only by case can still be scanned separately, even
when they lead to the same folder. Use one spelling per folder to avoid
counting its entries again against the directory walk limit.

## Choose a destination

- **Next to originals** is the default when the CLI receives no `--output-dir`.
- With an explicit save folder, explicitly selected files go directly into
  that folder. Each selected directory gets a mirror named for its root,
  with the same relative structure.
- The explicit save folder must already exist for Create and for CLI Check.
  Desktop Check can show proposed names and removals while a missing save
  folder is unavailable. Reconnect and select it again, or choose another
  destination, before creating copies.
- A final link on the explicit save folder can resolve to a directory. Links
  beneath the resolved folder are refused. The save folder cannot resolve
  to a selected directory or a directory reached beneath one. Choose a
  disjoint save folder to keep copies outside the selection. Choosing an
  ancestor can mirror copies back into the selected tree.

A copy uses `<stem>.attachments-removed.eml`. When the stem exceeds the
filesystem’s filename limit, the shortened stem ends in `~` and eight
hexadecimal digits from the SHA-256 of the full stem. Identical existing
copies are verified read-only. Copies with different bytes and destinations
that alias an original are refused.

Check displays the exact planned spelling and can report possible aliases
when two names differ only by Unicode simple case folding or canonical
normalization. During Create, the filesystem decides whether those names can
coexist. For an unoccupied destination, the first contender in run order can
save its copy. A later contender that reaches that published copy is refused
with its name. Existing outputs and originals remain intact.

Two selected source folders cannot share a mirror in one run. Missing mirror
folders use their closest existing parent’s naming comparison. Existing mirror
folders and conflicting existing outputs are checked by native identity.

On macOS, FAT32 and exFAT cannot serve as Create destinations because they lack
the no-replace rename primitive. They can still hold the originals when the save
folder is on a supported filesystem. Check and Create report a save folder
once when admission can establish that it lacks this primitive. Emails whose
copies are missing there remain unprocessed. Existing copies still qualify by
the usual read-only checks, and other save folders remain eligible.

## Limits

| Scope | Limit |
|---|---|
| One source email | 256 MiB |
| Explicit input paths or collected work items | 32,768 each |
| Native input path data | 4 MiB |
| Directory walk | 100,000 entries and 64 levels |
| Combined source and planned destination path data | 8 MiB per run |
| Attachment report details | 20,000 entries and 6 MiB of variable metadata per run |

An edit’s planned destination counts toward the path budget. Hidden branches
needed to check the save folder’s separation have their own examination budget.
An incomplete separation check stops publication. The [MIME policy](mime.md)
describes the limits inside each email.

A large report may omit individual attachment details while retaining exact
counts and byte totals. Use `--format json --full-detail` to stream available
details as separate records within the same limits. Desktop Save Report
exports the observed batch, including runs before Continue, subject to a
256 MiB export limit. See the [protocol](protocol.md#events).

## Stop, retry and recover

Create writes each copy to a private staging file, verifies and synchronizes
it, and then publishes it without replacing the destination. Check predicts
access and publication support from read-only observations. If the destination
filesystem cannot publish without overwriting an existing file, choose another
save folder.

Some folders, including Windows network shares, do not offer a folder flush.
Create can still save a verified copy. The JSON report records that limitation.
A power failure may lose its new name or newly added mirror folders. The original
is only read.

On Windows, new copies keep the original’s Windows download mark
(`Zone.Identifier`). A bindable volume without named streams receives the copy without the
mark. On local FAT32 and exFAT the tool checks the held objects using the
volume GUID and native directory-entry index. It verifies the copy's final
identity after the rename. On supported volumes, a mark over 64 KiB or a read or write failure
stops that email’s copy before publication. Check can plan a new copy that
Create later refuses because it checks the mark while staging the copy.
Existing copies are only read.

Desktop Create and Continue first compare the full current actionable batch
with the completed Check. Changes to source bytes, native versions, routes or
planned work require another explicit approval before any destination effect.
The comparison covers same-length edits that leave timestamps unchanged. A creation
can become verification when the current output matches. A missing output that
was approved only for verification requires another Check. The preview
counts new copies, existing copies to verify and edits awaiting a save folder
separately. CLI runs operate on the inputs they discover at invocation.

When a run observes that a selected source folder or the save folder is
unavailable or has been replaced, it stops. Reconnect the unavailable folder or
choose a new save folder and run the selection again. The results preserve
verified copies and report publication, synchronization, address and cleanup
separately. A retry verifies and reuses identical existing copies.

A forced exit or crash can leave a `.emlattachmentremover-<random>.tmp` staging
file. The tool never sweeps these files automatically. Inspect any reported
residue after the run has fully stopped. See the [threat model](threat-model.md)
for the filesystem guarantees and limitations.
