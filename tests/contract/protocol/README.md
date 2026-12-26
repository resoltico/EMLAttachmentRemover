# Protocol scenarios

The hand-authored JSON Lines fixtures describe [protocol 3](../../../docs/protocol.md)
independently of the Rust encoder. The harness substitutes the workspace
version for `@VERSION@`. Fixture identities such as `posix/1:2` and fixed
synchronization and cleanup receipts describe the expected record shape.
Native filesystem tests provide evidence for real receipts.

The planned, created and up-to-date attachment fixtures use
[01-gmail-attachment.eml](../mime/inputs/01-gmail-attachment.eml) and its byte-exact
[golden](../mime/golden/01-gmail-attachment.eml). Their 507-byte entity is an
`application/pdf` named `report.pdf` in section 2. Net copy size reduction is
515 bytes. Report records carry attachment metadata without the message payload.

The data covers native paths, planned creation and matching-copy verification,
no-change outcomes, separate failed and refused totals, full-detail framing,
grouped save-folder refusals, interrupted or incomplete work, and independent
publication, synchronization and cleanup observations. A partial
namespace receipt or an unattempted required edge cannot qualify success.
A malformed request has no event stream and exits 2.

- [Record tests](../../../crates/eml-protocol/src/schema_tests.rs) discover the JSONL
  scenarios and check required fields, including nullable ones.
- [Event tests](../../../crates/eml-protocol/tests/events.rs) compare actual core
  events to native-path and attachment fixtures. They also check
  `deferred_destination` when desktop preview lacks a save folder.
- [CLI process tests](../../../crates/eml-cli/tests/cli_process.rs) exercise
  create and retry with golden bytes. [Desktop report tests](../../../crates/eml-gui/tests/desktop/report.rs)
  exercise report capture and export through typed core observations.
- The [release guide](../../../docs/release.md) describes exact archive smoke
  and native acceptance.
