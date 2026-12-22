# Protocol 4

The `emlattachmentremover` CLI emits LF-delimited ASCII JSON with `--format json`.
Non-ASCII characters use JSON Unicode escapes and decode to the original values.
A complete stream consists of a start record, item records, any requested
removal detail records, and a summary. Supply inputs as command-line paths or
with `--request`. Desktop Save Report uses the same encoder over typed core
observations.

## Requests

`--request FILE|-` accepts one complete EOF-terminated JSON document, at most 8 MiB.
It cannot be combined with positional paths, `--output-dir` or `--dry-run`.
The document must be UTF-8. One leading UTF-8 byte order mark is accepted.
UTF-16 and UTF-32 requests are refused with UTF-8 guidance when a byte order
mark or encoded JSON object identifies the encoding.
All four top-level fields are required. The request must use protocol 4.
Unknown or duplicate fields are rejected. A protocol mismatch fails before
native path admission or stream start.

```json
{"protocol":4,"paths":[{"encoding":"unix-bytes","base64":"bWVzc2FnZS5lbWw="}],"output_directory":null,"dry_run":true}
```

This checks `message.eml` relative to the CLI's captured working directory.
`output_directory:null` selects beside-source output. Otherwise supply a native
path object like those in `paths`. Path objects contain exactly `encoding` and
`base64`. Base64 must be canonical and padded. Unix uses `unix-bytes`; Windows
uses `windows-utf16le` over the original little-endian UTF-16 units. Foreign-host
encodings are refused. Display strings never supply operational paths.
Request paths are literal on every platform.

Core validates native path bounds before I/O. The CLI checks prerequisites
before starting a stream. A request requires at least one nonempty path. It
admits up to 32,768 explicit paths and 4 MiB of native input path bytes. Each
expression is bounded by 32,768 native units and 256 components. See
[collection](architecture.md#execution) for traversal limits.

## Events

| Type | Required fields after `type` |
|---|---|
| `start` | `protocol`, `program`, `version`, `dry_run`, `full_detail`, `total`, `collection_complete`, `skipped` |
| `item` | `index`, `source`, `status`, `destination`, `source_bytes`, `copy_bytes`, `retention`, `net_reduction_bytes`, `removal_count`, `removed_bytes`, `omitted_removals`, `removed`, `stripped_fields`, `plan`, `publication`, `existing_observation`, `error` |
| `removal_detail` | `index`, `offset`, `part` |
| `summary` | `counts`, `interrupted`, `collection_complete`, `run_error`, `additional_folder_loss`, `result` |

`program` is `emlattachmentremover`. `version` is the workspace release version;
human headers and CLI/GUI `--version` also include the full source revision when supplied.
Counts contain `created`, `up_to_date`, `planned`, `no_change`, `failed`,
`canceled`, `uncertain`, and `not_processed`. `start.skipped` contains
`hidden`, `link`, `reserved_name`, and `other_extension`. The counters cover
walks of directory operands. Explicit file selections and Windows wildcard
exclusions and nonmatches do not contribute, including in mixed selections.
`reserved_name` counts only observed ordinary files with a reserved suffix.
Directories with either suffix are traversed.

A `no_change` item is successful, including in an all-no-change request. Its
`source_bytes` and `retention` are present. Its `destination`, `copy_bytes`,
`net_reduction_bytes`, `plan`, `existing_observation`, and `error` are null.
It has zero removals, null `removed_bytes` and empty `removed` and
`stripped_fields` arrays, with unattempted
publication, synchronization and cleanup. It contributes once to `counts.no_change`.

`retention` is null until classification is available. It then contains the
counts `possible_resources`, `unknown_dispositions`, `filename_only` and
`opaque_compounds`, plus the boolean `opaque_root`. Only direct children are
counted. Opaque interiors are preserved without inspection. `removed[].bytes`
counts the original entity bytes alone. `net_reduction_bytes` is the source size
minus the verified candidate size, including removed framing and stale root
fields. A plan or failure can carry these measurements. Publication is recorded
separately. Windows identity receipts use `windows` for a hexadecimal
volume serial and 128-bit file ID. Local FAT32 and exFAT use `windows-fat`
for a 32-digit hexadecimal volume GUID followed by `:` and the 16-digit
hexadecimal directory-entry index. Zero is reserved for the volume-root
identity. A directory-entry index can change at rename. A
publication receipt reports the identity observed from the held object
after the attempt, or null if unavailable.

Check reports filesystem capability and creation-access refusals in phase
`admission`. Create reports probe refusals in `admission`. A per-item refusal
while acquiring a destination or staging a copy can use `stage`. An item publication probe failure includes its cleanup receipt. If a probe or item leaves residual or unknown
cleanup, Create stops further writes in the affected bound directory for the
run. The original item retains its result and cleanup receipt. Later items
that need to write or synchronize there receive `CLEANUP_FAILED` in
`admission` with `not_needed` cleanup. Other run-level errors use `cleanup: null` when no cleanup was observed.
Selected source folders and the admitted save folder are checked at use and
before successful settlement. If a folder is observed lost, a started item
whose result could not settle has status `uncertain`. A read-only comparison
remains visible even when the corresponding plan loses its authority. Already
qualified copies, independent existing-copy observations and write or cleanup
receipts are preserved. Loss of the save folder reports `BIND_FAILED` in
`existing`. Loss of a selected source folder reports `BIND_FAILED` in
`read`. If both are observed, the second is `additional_folder_loss`.
Unobserved nullable fields are present as explicit null. Nested records and enums
are defined in [records.rs](../crates/eml-protocol/src/records.rs), with independent
[contract fixtures](../tests/contract/protocol). Consumers can ignore additive
object fields, but must reject unknown event types, invalid shapes, missing fields
and inconsistent state, counts, receipts or results.

Item indices identify positions in the known work list, rather than argument or
emission ordinals. They increase strictly within `start.total`; gaps are valid
when admission prevents known inputs from starting. A collection-limit refusal
or collection stop can have no item events. The shared path budget charges
discovered sources and verified-edit destinations. An admission refusal can
leave all known items `not_processed`. Unknown folder contents are never
invented as work items. A definitely missing or invalid selected operand is an
item failure. It does not prevent other roots from being processed or make
`collection_complete` false when the other roots are known.

When discovery cannot establish a selected root or exclude an unknown subtree,
`summary.run_error.path` can identify the affected expression or entry. This
optional field uses the same `display` and `native` shape as an item source.
For example, a relative Unix selection `in` can produce
`"path":{"display":"in","native":{"encoding":"unix-bytes","base64":"aW4="}}`.
The numeric OS cause stays in `detail` where available. A refused ordinary
Windows device name, unsupported namespace, stream or known nonregular leaf is
an item failure; it does not
make the inventory incomplete. Windows `hidden` includes the Hidden attribute
and dot names, counting an entry with both once.

In a complete stream each item status contributes once to the corresponding
count. Missing known indices contribute to `not_processed`, including edits
that were classified but were still waiting for execution when the run stopped.
A stop during the active source read, parsing, or its destination planning
emits a `canceled` item when that read started. Completed no-change and refusal
observations are retained. Cancellation during execution may carry publication
or cleanup observations. Without a valid summary, a missing item record leaves
its result unknown.

Desktop preview can report `plan: "deferred_destination"` when the save folder
is missing. In that case the destination is a spelling-only prediction and
the removal evidence comes from the source. It still checks lexical conflicts.
Native name comparison and existing-destination checks require the real save
folder. The CLI requires a bindable save folder.

Each JSON line includes one LF and is bounded by 64 MiB. Default framed output
and desktop capture stay below 256 MiB. At most 20,000 detail entries and 6 MiB
of variable detail are included in source order. The bound accounts separately
for up to 32,768 item envelopes, 8 MiB of charged paths at up to eight encoded
bytes per charged byte, detail structure, and up to six encoded bytes per
variable detail byte. It reserves room for the start and terminal records.
The encoded extremes are checked in [the protocol tests](../crates/eml-protocol/src/event.rs).

`removal_count` and `removed_bytes` describe all authorized removals.
`omitted_removals` is the count missing from the inline `removed` array.
An omitted detail never affects the copy decision. With `--format json --full-detail`,
`start.full_detail` is true, the inline array is empty, and each detail follows
its item in a framed `removal_detail` record. Offsets start at zero per item and
the `part` object has the same shape as an inline removal. A valid summary
requires all advertised details in order with matching byte totals. Full mode
bounds each record and streams to the supplied writer without the capture byte
ceiling. A write or flush failure stops further work or output and can leave
an incomplete stream. Desktop capture continues to use the default mode.

Only byte 0x0A delimits records. Native output paths carry both lossy display text and
lossless native encoding. Retain the native value for operations. Human output
escapes Unicode Cc, Cf, Zl and Zp scalars as `<U+XXXX>`. Shared human path rendering exposes
invalid Unix bytes as `<0xFF>` and unpaired UTF-16 units as `<U+D800>`; literal
`<` is doubled. This supplies readable native-unit distinctions rather than
shell quoting. The JSON path display field remains lossy; its native encoding is
lossless. A removal’s `filename` is the decoded name and may contain any Unicode
scalar value, including controls. Undecodable bytes, including bytes rejected by a declared filename charset,
use Unicode replacement in JSON and retain their byte values in human output.
For readable human output in Windows PowerShell, set
`[Console]::OutputEncoding = [Text.Encoding]::UTF8` before invoking the CLI.

A missing summary, partial final line or malformed record leaves an incomplete
stream. Retain accepted earlier records and publication observations. A failure
can accompany a published copy. Existing-byte comparison, requested address,
publication, file sync, namespace sync and cleanup are independent facts. Null
comparison means unknown; unattempted synchronization means no attempt occurred.
Native numeric codes retain their `errno` or Win32 domain, without parsing OS prose.
Namespace `completed_edges` counts both successful and unsupported requests.
A published copy can report `created` with `namespace_sync.state = "unsupported"`
when the file flush succeeded and the address was verified. The namespace receipt
retains the native code and leaves `failed_edge_index` null. An actual namespace
failure records the failed edge and prevents a successful result.

## Exit and termination

Exit 0 means successful completion, 1 run/delivery failure, 2 pre-stream usage,
request or prerequisite failure, and 130 interruption. Request-reader/handler
setup failures exit 1. The summary's `result` is `success`, `failure` or
`interrupted` and describes the operation at summary emission. Interruption
takes precedence. A stdout write or flush can fail during summary delivery, so
consumers of the CLI must also check its process status.
Pre-stream failures have diagnostics on stderr and no event stream. Check and
Create both refuse an unbindable output directory before streaming. Output
overlap, empty discovery and publication probe refusals are reported in-stream.
`OUTPUT_OVERLAP` means the bound save root is a selected directory or a
directory reached beneath one.
Writes and flushes are checked. Delivery failure stops further events and
reports the processed item count and observed copy or cleanup effects on stderr
when possible.

The first interrupt requests cooperative stop; a second forces process exit 130.
OS calls may outlast cooperative stop, and signals can coalesce. Forced exit can
leave a truncated stream and staging residue. Windows console close/logoff/shutdown
can end the process under the OS deadline before graceful completion.

Desktop Stop uses the run's cooperative control directly. Its report export saves
the exact bytes from a complete capture of the selected run. Capture failure
makes Save Report unavailable for that run while typed results continue to arrive.

## Error vocabulary

Core validates code and phase together when constructing or reclassifying a
diagnostic. The table below defines the allowed pairs. The owned record
decoder checks record structure and preserves the code string. Applications
validating diagnostic pairs can use the core code and phase declarations.

<!-- error-vocabulary:start -->
| Code | Allowed phases |
|---|---|
| READ_FAILED | admission/collection/read/existing |
| SOURCE_NOT_REGULAR | admission/collection/read |
| SOURCE_CHANGED | admission/collection/read/publish |
| MAILBOX_FILE | prepare |
| MALFORMED | prepare |
| LIMIT_EXCEEDED | prepare |
| NO_SAFE_COPY | prepare |
| TRAILING_CONTENT | prepare |
| INTERNAL | prepare |
| INPUT_ADMISSION_FAILED | admission/collection |
| INPUT_LIMIT_EXCEEDED | admission/collection |
| NO_INPUTS | admission/collection |
| OUTPUT_SEPARATION_UNVERIFIED | admission |
| OUTPUT_OVERLAP | admission |
| DESTINATION_COLLISION | admission/existing/publish |
| DESTINATION_EXISTS | admission/existing/publish |
| SOURCE_DESTINATION_ALIAS | admission/existing/publish |
| DESTINATION_UNSUPPORTED | admission/stage/publish |
| BIND_FAILED | admission/read/existing/stage/address |
| STAGE_FAILED | admission/stage |
| DOWNLOAD_MARK_TOO_LARGE | stage |
| WRITE_FAILED | write/publish |
| FILE_SYNC_FAILED | sync |
| NAMESPACE_SYNC_FAILED | sync |
| ADDRESS_CHANGED | address |
| ADDRESS_UNVERIFIED | address |
| CLEANUP_FAILED | admission/cleanup |
| INTERRUPTED | admission/read/prepare/existing/stage/write/sync/address/publish |
| OUTPUT_FAILED | delivery |
<!-- error-vocabulary:end -->

`MAILBOX_FILE` refuses an mbox envelope containing several messages before writing.
A single message with a From envelope remains supported. `NO_SAFE_COPY` refuses
an edit with no direct absent- or inline-disposition survivor.
`TRAILING_CONTENT` refuses an otherwise eligible edit when non-whitespace
follows the outer closing MIME delimiter. The only removal reason is
`attachment`. See the [MIME policy](mime.md).
