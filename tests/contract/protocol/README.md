# Protocol scenarios

These fixed JSON Lines are hand-authored contract examples, independent of the
Rust renderer. `@VERSION@` is substituted by each consumer's test version.
`posix/1:2` is an opaque normalized test identity, not execution evidence. The
fixed fsync/cleanup observations represent specified outcomes; actual native
receipts are tested separately. Only checked native identities and OS receipt
observations are normalized when Rust compares actual attachment events.

The created, up-to-date and planned attachment scenarios use independent MIME fixture
`01-gmail-attachment.eml`: 1,028 input bytes, 513 golden bytes and one 507-byte
entity at section 2, application/pdf, report.pdf, reason attachment. File savings
are 515. The two native-path no-change scenarios use a 34-byte plain message.
The planned-create and planned-existing fixtures cover Check before creation and
Check with an exact copy already present, respectively. Their Windows variants
use a fixed scratch root and, where applicable, a normalized Windows identity.
No message payload is part of an event.

The cases cover new and existing copies, both plans, no inputs, preparation and
existing-sync failures, observed/unknown publication, gapped root admission,
collection limits, pre/post-edge cancellation, incomplete per-item discovery
failure, raw control/non-Unicode path data and qualified limited full-sync
fallback. Partial namespace, unattempted required edges and confirmed cleanup
with an earlier native error are valid failure observations; they cannot qualify
success. The invalid request has no event stream and must exit 2.

`eml-protocol` record tests [discover all JSONL scenarios](../../../crates/eml-protocol/tests/records.rs),
preserve known wire values and reject missing required fields, including nullable
nested fields.
Its event tests compare real core output against the native-path and attachment
scenarios, including both plan actions on Windows and Unix. CLI process tests exercise real Create/UpToDate operations against the
independent MIME golden. Desktop tests drive typed core events through the
in-process runner; they do not consume a subprocess protocol stream.
See the [release guide](../../../docs/release.md) for archive smoke checks and
manual release acceptance.

`mailbox-file` pins the MAILBOX_FILE refusal. The no-change fixtures pin the absent plan and destination, known source length and unattempted receipts.
