# Protocol 3

The public `emlattachmentremover` CLI emits LF-delimited UTF-8 start/item/summary
events with `--format json`. `--request` supplies the same public CLI contract.
The desktop independently calls core in process; Save Report encodes those typed
events with the same `JsonSink`, without invoking or parsing the CLI.

## Requests

`--request FILE|-` accepts one complete EOF-terminated JSON document, at most 8 MiB.
It cannot be combined with positional paths, `--output-dir` or `--dry-run`.
All four top-level fields are required. The request must use protocol 3.
Unknown or duplicate fields are rejected. Protocol 2 requests fail before native
path admission or stream start. Read protocol 2 exports with matching tooling.

```json
{"protocol":3,"paths":[{"encoding":"unix-bytes","base64":"bWVzc2FnZS5lbWw="}],"output_directory":null,"dry_run":true}
```

This checks `message.eml` relative to the CLI's captured working directory.
`output_directory:null` selects beside-source output. Otherwise supply a native
path object like those in `paths`. Path objects contain exactly `encoding` and
`base64`. Base64 must be canonical and padded. Unix uses `unix-bytes`; Windows
uses `windows-utf16le` over the original little-endian UTF-16 units. Foreign-host
encodings are refused. Display strings never supply operational paths.

Core validates native path bounds before I/O; the CLI also checks prerequisites
before starting a stream. The [collection limit](architecture.md) of 32,768 work items also
applies to explicit paths. At most 4 MiB of native input path bytes are admitted. Each expression is bounded by 32,768 native units and
256 components. A request requires at least one path, and path expressions must
be nonempty. See [architecture](architecture.md) for collection limits.

## Events

| Type | Required fields after `type` |
|---|---|
| `start` | `protocol`, `program`, `version`, `dry_run`, `total`, `collection_complete`, `skipped` |
| `item` | `index`, `source`, `status`, `destination`, `source_bytes`, `copy_bytes`, `retention`, `net_reduction_bytes`, `removed`, `stripped_fields`, `plan`, `publication`, `existing_observation`, `error` |
| `summary` | `counts`, `interrupted`, `collection_complete`, `run_error`, `result` |

`program` is `emlattachmentremover`. `version` is the workspace release version;
human headers and CLI/GUI `--version` also include the full source revision when supplied.
Counts contain `created`, `up_to_date`, `planned`, `no_change`, `failed`, and
`not_processed`. `start.skipped` contains `hidden`, `link`, `reserved_name`, and
`other_extension`. Only observed ordinary files with a reserved suffix are
counted under `reserved_name`, and only on automatic scans. Explicit ordinary
files are accepted and directories with either suffix are traversed.

A `no_change` item is successful, including in an all-no-change request. Its
`source_bytes` and `retention` are present. Its `destination`, `copy_bytes`,
`net_reduction_bytes`, `plan`, `existing_observation`, and `error` are null.
It has empty `removed` and `stripped_fields` arrays, with unattempted
publication, synchronization and cleanup. It contributes once to `counts.no_change`.

`retention` is null until classification is available. It then contains the
counts `possible_resources`, `unknown_dispositions`, `filename_only` and
`opaque_compounds`, plus the boolean `opaque_root`. Only direct children are
counted. Opaque interiors are preserved without inspection. `removed[].bytes`
counts the original entity bytes alone. `net_reduction_bytes` is original size
minus verified copy size and includes removed framing and stale root fields.

Check reports filesystem capability and creation-access refusals in phase
`admission`. Create reports probe refusals in `admission`. A per-item refusal
while acquiring a destination or staging a copy can use `stage`. An item publication probe failure includes its cleanup receipt. If a probe or item leaves residual or unknown
cleanup, Create stops further writes in the affected bound directory for the
run. The original item retains its result and cleanup receipt. Later items
that need to write or synchronize there receive `CLEANUP_FAILED` in
`admission` with `not_needed` cleanup. Other run-level errors use
`cleanup: null` when no cleanup was observed. If the admitted save folder
disappears or is replaced mid-run, the summary carries `BIND_FAILED` in phase
`existing` with `cleanup: null`. At item completion, a Check plan for the lost
folder counts as `not_processed`, and an already qualified copy retains its
settled result and receipts. A failed item with an existing-copy observation
or a publication receipt retains its diagnostic and observations and counts as
`failed`, as does an item with cleanup other than `not_needed`. This includes a
read-only observation from a failed comparison in Check or Create. If
qualification of a competing copy fails, the item retains its own candidate
cleanup alongside any observations of the competing copy. If a selected source
directory disappears or is replaced mid-run, the summary carries `BIND_FAILED`
in phase `read` with `cleanup: null`. The source directory is checked again
before publication and at item completion. If a copy has already qualified at
its requested destination, its settled item and receipts remain in the stream
alongside the source-folder error in the summary. Losing a subfolder or
individually selected file remains an item failure. Remaining work contributes
to `not_processed`.
Unobserved nullable fields are present as explicit null. Nested records and enums
are defined in [records.rs](../crates/eml-protocol/src/records.rs), with independent
[contract fixtures](../tests/contract/protocol). Consumers can ignore additive
object fields, but must reject unknown event types, invalid shapes, missing fields
and inconsistent state, counts, receipts or results.

Item indices identify positions in the known work list, rather than argument or
emission ordinals. They increase strictly within `start.total`; gaps are valid
when admission prevents known inputs from starting. A collection-limit refusal
or collection stop can have no item events. Destination preflight charges source
and hypothetical destination paths to a shared budget before MIME preparation.
An `INPUT_LIMIT_EXCEEDED` admission failure can leave all known items
`not_processed`, including sources that would otherwise settle as `no_change`.
Unknown folder contents are never
invented as work items. `collection_complete` separately records discovery state.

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

In a complete stream, `failed` counts item records with status `failed`, including
those with an `INTERRUPTED` error. The `not_processed` count covers known work
positions without an item record, such as pending work at a stop or a plan
discarded when a folder disappears. Human summaries and desktop rows
show explicitly interrupted failures as **Not processed** while preserving
their publication and cleanup receipts. Without a valid summary, a missing item
record leaves its result unknown.

Each JSON line includes one LF and is bounded by 64 MiB; total framed run storage
stays below 256 MiB. A run admits 20,000 removal entries and 6 MiB of variable
removal metadata before reporting and publishing an eligible candidate.
`LIMIT_EXCEEDED` distinguishes an email that exceeds this limit on its own from
an email that would exceed the accumulated run budget. Splitting a selection
can recover the accumulated case. Only byte
0x0A delimits records. U+0085/U+2028/U+2029 can occur
inside JSON strings. Native output paths carry both lossy display text and
lossless native encoding. Retain the native value for operations. Human output
escapes Unicode Cc, Cf, Zl and Zp scalars as `<U+XXXX>`. Shared human path rendering exposes
invalid Unix bytes as `<0xFF>` and unpaired UTF-16 units as `<U+D800>`; literal
`<` is doubled. This supplies readable native-unit distinctions rather than
shell quoting. The JSON path display field remains lossy; its native encoding is
lossless. A removal’s `filename` is the decoded name and may contain any Unicode
scalar value, including controls. Undecodable bytes, including bytes rejected by a declared filename charset,
use Unicode replacement in JSON and retain their byte values in human output.

A missing summary, partial final line or malformed record leaves an incomplete
stream. Retain accepted earlier records and publication observations. A failure
can accompany a published copy. Existing-byte comparison, requested address,
publication, file sync, namespace sync and cleanup are independent facts. Null
comparison means unknown; unattempted synchronization means no attempt occurred.
Native numeric codes retain their `errno` or Win32 domain, without parsing OS prose.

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
Writes and flushes are checked. Delivery failure stops further events and
reports the processed item count on stderr when possible.

The first interrupt requests cooperative stop; a second forces process exit 130.
OS calls may outlast cooperative stop, and signals can coalesce. Forced exit can
leave a truncated stream and staging residue. Windows console close/logoff/shutdown
can end the process under the OS deadline before graceful completion.

Desktop Stop uses the run's cooperative control directly. Its report export saves
the exact bytes from a complete capture of the selected run. Capture failure
makes Save Report unavailable for that run while typed results continue to arrive.

## Error vocabulary

The following table is checked against the core code/phase pairs. It defines
allowed values; individual records carry the observed result and phase.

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
| OUTPUT_OVERLAP | admission |
| DESTINATION_COLLISION | admission/existing/publish |
| DESTINATION_EXISTS | admission/existing/publish |
| SOURCE_DESTINATION_ALIAS | admission/existing/publish |
| DESTINATION_UNSUPPORTED | admission/stage/publish |
| BIND_FAILED | admission/read/existing/stage/address |
| STAGE_FAILED | admission/stage |
| WRITE_FAILED | write/publish |
| FILE_SYNC_FAILED | sync |
| NAMESPACE_SYNC_FAILED | sync |
| ADDRESS_CHANGED | address |
| ADDRESS_UNVERIFIED | address |
| CLEANUP_FAILED | admission/cleanup |
| EXISTING_SYNC_FAILED | existing |
| INTERRUPTED | admission/read/prepare/existing/stage/write/sync/address/publish |
| OUTPUT_FAILED | delivery |
<!-- error-vocabulary:end -->

`MAILBOX_FILE` refuses an mbox envelope containing several messages before writing.
A single message with a From envelope remains supported. `NO_SAFE_COPY` refuses
an edit with no direct absent- or inline-disposition survivor.
`TRAILING_CONTENT` refuses an otherwise eligible edit when non-whitespace
follows the outer closing MIME delimiter. The only removal reason is
`attachment`. See the [MIME policy](mime.md).
