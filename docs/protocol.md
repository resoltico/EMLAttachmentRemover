# Protocol 3

`emlattachmentremover --format json` writes LF-delimited ASCII JSON. Non-ASCII
characters use lowercase Unicode escapes and supplementary characters use a
surrogate pair. Slash is transmitted literally. Use the process exit status as
well as the summary to establish completion.

## Requests

`--request FILE|-` reads one UTF-8 JSON object through EOF, up to 8 MiB. A UTF-8
BOM is accepted. Request input is exclusive with positional paths, `--output-dir`
and `--check`. Missing, unknown and duplicate object fields are refused.

```json
{"protocol":3,"paths":[{"encoding":"unix-bytes","base64":"bWVzc2FnZS5lbWw="}],"output_directory":null,"check":true}
```

This checks `message.eml` relative to the captured working directory.
`check:false` creates copies. `output_directory:null` selects beside-originals
output. Path objects use canonical padded Base64, `unix-bytes` for Unix and
`windows-utf16le` for original UTF-16 units on Windows. The request encoding
must match the host. Requests use literal paths. Display strings do not supply
operational paths. [Input and execution limits](architecture.md#execution)

## Events

The CLI streams one `start`, item records with their detail when requested,
optional residual-file observations, optional save-folder refusal groups and a
terminal `summary`. A saved desktop batch prepends `batch` and concatenates the
complete observed run streams in order. The `batch.runs` count equals the number
of complete streams. Every
`start.run` has a `kind` of `check`, `create` or `continue` and a one-based
`ordinal`. A standalone CLI run has ordinal one.

| Record | Fields after `type` |
|---|---|
| `batch` | `protocol`, `program`, `version`, `runs` |
| `start` | `protocol`, `program`, `version`, `run`, `check`, `full_detail`, `total`, `collection_complete`, `skipped` |
| `item` | `index`, `source`, `outcome`, and that outcome's fields |
| `removal_detail` | `index`, `offset`, `part` |
| `kept_detail` | `index`, `offset`, `part` |
| `residue` | `directory`, `count`, `paths` |
| `folder_refusal` | `ordinal`, `directory`, `error`, `count` |
| `folder_refused_source` | `ordinal`, `index`, `source` |
| `summary` | `counts`, `interrupted`, `collection_complete`, `run_error`, `additional_folder_loss`, `result` |

| `outcome` | Additional item fields |
|---|---|
| `planned` | `destination`, candidate facts, `plan`, `existing_observation` |
| `created` | `destination`, candidate facts, `publication` |
| `verified` | `destination`, candidate facts, `existing_observation` |
| `no_change` | `source_bytes` and kept facts |
| `refused`, `failed`, `uncertain`, `stopped` | `destination`, `edit`, `publication`, `existing_observation`, `error` |
| `not_processed` | No additional facts |

Candidate facts include `source_bytes`, `copy_bytes`, signed `size_change_bytes`
(copy minus source), `removal_count`, `removed_bytes`, `omitted_removals`,
`removed`, `stripped_fields`, `note` and kept facts. The note reports `entries`
and `bytes`. Removal reasons are `attachment`, `unreferenced_file` and
`referenced_not_shown`. The last reason identifies a removed part whose
reference remains because a mail client can't show the part there. Kept facts are `kept_count`, `omitted_kept`, `kept` and
`attachments_kept`. `removed_bytes` measures entity spans independently of the
copy size change. A copy can grow because of its removal note. Parts carry a
source section path, content type, filename, encoded length and reason. Removed
parts include decoded length and SHA-256 when decoding was available. Nullable
members explicitly encode unavailable facts as `null`. A failed attempt's `edit`
is null if candidate metadata was unavailable.

By default, the item includes the admitted prefix of each part list. With
`--full-detail`, items have empty inline lists and admitted parts follow in
source order by class as separate records. Offsets start at zero for each item
and class. Omitted values count entries the stream did not deliver, including
when bounded detail is exhausted. Aggregate counts remain exact. A residue
record gives the count observed for a planned directory and up to 64 paths with
byte lengths. Residue is reported without deleting it.

When a save directory cannot safely publish copies, one `folder_refusal`
record reports its path and `DESTINATION_UNSUPPORTED` admission diagnostic.
Each group has a one-based `ordinal` within the run and is followed by exactly
`count` `folder_refused_source` records with that ordinal. Each group has at
least one source. The record gives each source's original discovery index and
path. These positions have
no `item` record and count toward `not_processed`. Groups follow any item,
detail and residue records, so their indices can precede settled item indices.
Any folder refusal makes the summary result `failure` or `interrupted`.

`skipped` contains `hidden`, `link`, `reserved_name` and `other_extension` from
walked directories. During Continue, `reserved_name` excludes unchanged
entries the batch published at those destinations. `counts` includes
`created`, `verified`, `planned`,
`no_change`, `refused`, `failed`, `stopped`, `uncertain` and `not_processed`.
Each count matches the corresponding item outcome. `not_processed` also counts
discovered positions without an item record. An item index identifies a
discovered source and can have gaps.
`no_change` is successful and has no destination or publication fields.

Publication and existing-copy receipts retain independent identity, address,
synchronization and cleanup observations. File and directory flushes identify
`full_fsync`, `fsync`, or `flush_file_buffers` as applicable. A limited Darwin
file flush reports `fsync` and retains the native error for the unavailable
stronger request. An unsupported request retains its native code and original
method. Pre-publication failure can have a cleanup receipt. A failure after
publication retains that publication evidence.

One encoded line including LF is limited to 64 MiB. The sink bounds an entire
run below 256 MiB and stops permanently after delivery failure. Consumers can
ignore additive fields and must reject unknown kinds or inconsistent known
shapes. [Schema owner](../crates/eml-protocol/src/schema.rs)
[Independent protocol fixtures](../tests/contract/protocol)

## Exit and termination

Exit 0 means successful completion, 1 run or delivery failure, 2 pre-stream
usage, request or prerequisite failure, and 130 interruption. The summary
`result` is `success`, `failure` or `interrupted` as observed before delivery.
A failure before the stream starts goes to stderr. A stdout failure can happen
while sending the summary, so the process status is also required.

The first interrupt requests cooperative stop. A second interrupt forces exit
130 and may leave an incomplete stream or staging residue. Desktop Stop signals
the active run. Save Report requires a complete bounded capture of the batch.

## Error vocabulary

Core validates code and phase together when constructing or reclassifying a
diagnostic. The table below defines the allowed pairs. The owned record
decoder checks record structure and preserves the code string. Applications
validating diagnostic pairs can use the core code and phase declarations.

Every error object has a `limit` field. It is null for errors other than
`LIMIT_EXCEEDED`. For that code it contains `{kind, max}` with the inclusive
maximum. Source limit kinds are `message_bytes`, `parts`, `nesting`,
`header_bytes`, `total_header_bytes`, `header_fields`, `total_header_fields`,
`comment_nesting`, `media_token_bytes`, `parameters`, `total_parameters`
and `continuation_index`. The `total_` limits count across the message.
For `copy_growth`, the source fit but the copy would
exceed an inspection limit, and `max` is the maximum of the bound the copy hit.
The [MIME preparation bounds](../crates/eml-message/src/admission.rs) define
their units and values.

<!-- error-vocabulary:start -->
| Code | Allowed phases |
|---|---|
| READ_FAILED | admission/collection/read/existing |
| SOURCE_NOT_REGULAR | admission/collection/read |
| SOURCE_CHANGED | admission/collection/read/publish |
| MAILBOX_FILE | prepare |
| MALFORMED | prepare |
| LIMIT_EXCEEDED | prepare |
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
A single message with a From envelope remains supported. See the [MIME policy](mime.md).

On Unix, `SIGINT`, `SIGTERM` and `SIGHUP` request a stop. A second delivered
termination request exits immediately with status 130.
