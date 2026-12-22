# Architecture

The business libraries own MIME policy, collection, destinations, execution facts
and human outcome vocabulary. Frontends adapt inputs and render those facts.

| Crate | Responsibility |
|---|---|
| `eml-message` | Pure byte-based MIME parsing, body classification, plans, independent retained-span authorization and verification |
| `eml-core` | Native request admission, collection, destination preflight, filesystem execution, receipt qualification, settled-item facts, human display, diagnostics, product identity and vocabulary |
| `eml-protocol` | Wire-only protocol-4 request decoding, native path encoding, records and bounded JSON output |
| `emlattachmentremover` | Public CLI arguments, request transport, signals and human/JSON sinks |
| `eml-gui` | Pure batch transitions, Slint views and GUI wording, exact report export, native ingress/preferences and macOS adapters |
| `xtask` | Distribution archives, notices and the local merge gate |

`eml-message` accepts bytes without filesystem or platform dependencies. Its
[policy](mime.md), independent model and verifier establish which bytes an edit
may remove. `eml-core` owns native selection, execution and
[receipt qualification](../crates/eml-core/src/qualification.rs). The
[vocabulary](../crates/eml-core/src/vocabulary.rs) projects typed outcomes into
shared labels, explanations, counts and sizes. The interfaces own controls and
transport diagnostics.

`eml-protocol` serializes core observations and decodes wire records. The
[protocol](protocol.md) owns JSON shapes and native path encoding. Core has no
JSON dependency. The CLI and desktop use native paths from core for operations.

The workspace manifest owns the release version.
[`product.rs`](../crates/eml-core/src/product.rs) owns product names and source
identity formatting. When supplied, `EML_SOURCE_REVISION` appears in the CLI
and desktop version output. About shows its first 12 characters.

## Execution

The caller captures an absolute working directory once. Validation checks native
resource limits before I/O. Collection observes selected files and directory roots,
coalesces proven identities, sorts native names and retains failures as known work.
Explicit ordinary leaf names use a canonical spelling only when canonical parent
identity and complete file signature prove the same captured entry. Unproven or
long-path canonicalization retains conservative spelling without a new admission
error; final symlink entries and distinct hard-link names are not merged by inode.
POSIX `realpath` is not a portable stored-leaf spelling oracle: on Linux it resolves
traversal and symbolic links without proving stored case or Unicode normalization.
Differing unproven leaf spellings therefore remain separate even when filesystem
lookup reaches the same file. Identical repeated operands still coalesce; native
canonical-spelling proofs on macOS and Windows can coalesce leaf aliases.
Explicit files take precedence; the deepest selected root owns a walked file.
The reported total stays paired with collection completeness; incomplete checking
does not by itself establish a read failure or an empty selection.
Explicitly selected source and output directories can resolve their own final
links. Links encountered during a walk or below an output root are refused or
skipped under the applicable discovery or destination rule. Discovery orders
names by Unicode lowercase with numeric ASCII digit runs and a native ordinal
tie-break. Automatic scans skip observed ordinary files with either reserved
copy suffix. Explicit ordinary files are accepted and directories remain walkable.

The same 32,768 limit bounds explicit input paths and collected files/failures.
Requests admit 4 MiB of native input path bytes. Collection also bounds work at
100,000 visited entries, 64 directory levels and 8 MiB of charged reported paths.
A source is bounded by 256 MiB. MIME limits also bound inspected entity count, headers, parameters and metadata. See
[the source constants](../crates/eml-message/src/lib.rs) and [MIME policy](mime.md).

The overlap check compares the bound save root with the selected directories
and their reachable ordinary descendants. A save root above a selected directory
can bind, and its mirror can lead back into the selected tree.

An unknown directory edge stops explicit-output processing. The collector can
prove overlap immediately through an ordinary bound route. Otherwise it checks
ordinary entries and defers hidden directory routes that are relevant only to
separation. Hidden-route work has separate entry and path bounds. An unverified
hidden route can block output after the visible inventory is complete. A handle
or stat result proving a non-directory before a signature failure permits an
item refusal. On Windows, Hidden is read from the observed handle.

A selected descendant reached through the same native route and directory
identity shares the walk. Relative and absolute spellings share that route
when the captured working-directory address still identifies the same mounted
view. On local APFS, a held directory's kernel-reported path may also prove the
same route across case and normalization spellings. The path is reopened to
check its ordinary entry, directory identity and mount before using it as a key.
A different or unverified view keeps its own traversal. Source display paths
and mirror labels still use the selected spelling.

Check and Create classify one source at a time before any destination effects.
Compact classification observations tie each item to its collected file
signature. Only verified edits reserve destinations and charge planned path
bytes. Sources that are clean, refused, or deduplicated still contribute source
identity evidence. Edits are verified again for execution against the same
source version. Clean and refused observations are used only after rebinding.
Explicit files are flat beneath an existing output root and walked files retain
their selected-root and relative layout. Without an output root, copies stay
beside sources. Names use `.attachments-removed.eml` and shorten stems to
fit native component limits. Changed items recheck actual destination identities
against selected sources and previously qualified outputs.

Windows validates ordinary operands before normalization and keeps structurally
validated extended DOS/UNC addresses literal. Copy and mirror components escape
device stems with `_`, including after truncation. The plan freezes the route
for display and execution. Reservations index existing objects by native
identity and missing edges under their closest proved parent. Each mirror edge
represents one observed source-directory identity. On a bound APFS volume
the planner uses its case-sensitivity flag and Unicode normalization.
Canonical equivalents can alias even on a case-sensitive APFS volume. On an
insensitive volume, a compatibility and full-fold key identifies possible
aliases. Canonical and ASCII case equivalence establish conflicts. Other
matches of the conservative key can leave the affected group unverified.
Distinct groups can proceed. Linux uses known filesystem semantics and inode
case-folding flags where available. Windows uses observed per-directory case
flags for ASCII comparisons. Case variants below an unbound Windows directory
remain unverified even when the nearest bound directory is case-sensitive.
Providers without a usable comparison may require refusing several competing
missing names under one parent. Existing name observations and atomic
no-replace remain authoritative at use.

Sources are opened read-only. Positional reads through EOF use bounded blocks,
with identity, size and modification time checks before and after. A stable
size above the cap is refused before a data read. Preparation compacts one owned
snapshot and independently compares retained spans and reparses the candidate.
One raw-sized allocation remains. An edit selected for execution incurs a
second source read and preparation. A no-change result has no candidate or
destination.
Create probes the configured save folder and each destination filesystem only
for eligible edits. Check predicts those probes. When inspection
finds a copy is missing, Check looks for the right to create a file or the
next missing mirror in the deepest existing parent. Core rechecks selected root
identities during execution and before accepting item results. If a selected
source root or admitted save root is lost, the run stops and preserves qualified
results and observed receipts. A Check plan for a lost root is discarded. Create
repeats the read-only preparation and destination checks before publication.
The [protocol](protocol.md#events) defines how these outcomes are counted.

Filesystem code lives in `eml-core/src/fs`, with common held-directory/file types,
identities, signatures and receipts. Unix operations use rustix descriptor-relative
opens, exclusive creation, synchronization and no-replace publication. Linux's
`EINVAL` rename fallback uses link/unlink. Windows uses Win32 reparse-aware opens,
CREATE_NEW, file IDs, FlushFileBuffers and MoveFileExW without replacement or
copy fallback. Held Windows directory handles are checked against their requested
address before path-based child operations.

A fresh `.emlattachmentremover-<random>.tmp` file is written and verified in the
destination directory, synchronized, then published without replacement. Mirror
directories are created only during Create. Cleanup removes owned staging entries
on handled failures and reports uncertainty or residue when it cannot finish.
No startup sweep deletes abandoned staging files. Identical existing destinations
are compared and synchronized; different bytes are refused. Publication, address,
file sync, namespace sync and cleanup remain separate reported observations.
See the [threat model](threat-model.md) for the supported environment.

## Desktop boundary

### Batch and worker lifecycle

[`state.rs`](../crates/eml-gui/src/state.rs) owns the current selection, destination,
worker slots, generation, state revision and presentation selection. The
desktop runs `eml_core::check_review` for Check and `eml_core::run_reviewed`
for Create and Continue. A completed Check returns an in-process approval
with the actionable sources, native versions, destination routes and planned
actions. It includes a SHA-256 fingerprint of each actionable source's full
read snapshot, computed before MIME preparation compacts the buffer. This
approval never enters the request or report protocol.

Create compares the whole current actionable cohort with that approval using
read-only inspection. Core hashes the same buffers it already reads for
preparation and keeps a 32-byte fingerprint per actionable source. It retains
the admitted structural plan and compares each prepared snapshot again at
use. No write probe, mirror, staged file or synchronization can occur before
admission. A matching existing copy can
narrow approved creation to verification. A fresh Check is needed when
verification would instead create a copy or when the cohort or routes change.
Continue retains the approved scope and can reuse matching copies and mirror
identities observed during the same approved execution.

Input and destination changes coalesce into one pending Check. Create is
disabled until the applicable Check completes. [`worker.rs`](../crates/eml-gui/src/worker.rs)
owns the worker thread and sends typed observations to the controller.
Worker generations fence late results and approvals. New input is blocked
during Create. After Done or Stopped, accepted input begins a new batch.

Stop requests cooperative cancellation. Stop and Quit waits for Create and
report exports in progress. After five seconds, Quit Now can exit without
waiting for Create. Read-only checks do not delay quit. A forced exit can leave
a staging file, as described in the [filesystem threat model](threat-model.md).

### Outcome projection

[`present.rs`](../crates/eml-gui/src/present.rs) matches rows by native source
path and orders current rows by the worker’s item indices. A current Create
row uses the current inventory and observations. During Continue, an earlier
qualified receipt can be shown with its provenance until the current result
arrives. Rows that only occur in an earlier inventory follow the current
inventory in deterministic order.

A started, canceled item is **Stopped while processing**. Known work that did
not produce a terminal item contributes to **Not processed** when the run
establishes that accounting. **No longer found** requires a complete current
inventory and settled result. A worker or discovery failure alone cannot
establish disappearance. Core owns shared meaning and settled batch totals.

The controller applies row updates by native key. Selection and navigation
use the visible model and cached indices to update at most two rows.
Inventory changes, filter membership and settlement can require a full projection. Idle ticks update
progress and quit timing separately from the rows. [`actions.rs`](../crates/eml-gui/src/actions.rs)
provides shared predicates for commands, menus and buttons.

If the save folder is missing, desktop Check can prepare sources and report
`deferred_destination` plans. A predicted path uses a 255-unit filename limit
and lexical collision checks without a native root binding. Core reports the
unavailable folder. The controller disables Create until the destination can be checked.
An existing but unbindable folder is refused before item observations.
[The protocol](protocol.md#events) defines the deferred plan and cancellation
counts.

### Reports and persistence

The report sink encodes the same observations through `JsonSink` while the
controller consumes typed values. A capture failure discards the incomplete
stream and leaves typed delivery running. A worker panic retains observations
already delivered. Save Report exports an exact complete capture. Create owns
the report once its execution settles. A pre-inventory save-folder rejection
keeps the previous observations identified as Check. A destination change
invalidates Check approval and retains the latest complete Check capture
until a new complete Check supersedes it. The stopped report remains
available across save-folder choices until a new Create reaches inventory
or the user confirms a batch change.

Reset and ingress protect the same unsaved capture offered by Save Report.
The decision names its run. If a replacement Check finishes first, the
dialog asks for a decision on the newer report. A save already in progress
keeps its original bytes. Only a successful write for the current decision
can accept it automatically.
The controller rejects stale native panel callbacks and waits for exports
already writing before quitting. [`report_export.rs`](../crates/eml-gui/src/report_export.rs)
stages and synchronizes the selected report before atomically saving it.
Replacement requires approval in the save panel.

[`preferences.rs`](../crates/eml-gui/src/preferences.rs) stores native save-folder
paths using its own encoding and validates them with core. Unreadable or invalid
settings use defaults and surface a note. The next successful settings save
replaces that state.

### Views and platform adapters

The [Slint views](../crates/eml-gui/ui) own geometry, appearance and responsive
layout. Core supplies labels and outcome meaning while
[`wording.rs`](../crates/eml-gui/src/wording.rs) supplies desktop controls and
interaction wording. Production macOS builds use Winit and Cupertino. Linux
uses the testing backend with Fluent. The software renderer is the default.
Skia is available for measurement.

The [macOS adapter](../crates/eml-gui/src/platform/macos.rs) adds Quit admission
and document opening to the Winit delegate and routes About through Slint’s
menu role. File URLs enter the same input queue as other native selections.
The bundle registers email messages and folders as Viewer/Alternate. Open and
reveal actions use reported paths and run off the UI thread.

Headless tests drive the production controller with core results and isolate
lifecycle timing through the worker seam. Use the
[capture guide](gui-screenshots/README.md) for software-rendered views and the
[release checklist](release.md#verify-the-draft-and-test-the-mac-apps) for native
menus, file panels and Finder or Dock delivery.
