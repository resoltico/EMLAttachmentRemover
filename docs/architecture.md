# Architecture

| Crate | Responsibility |
|---|---|
| [`eml-message`](../crates/eml-message) | Byte-based MIME parsing, removal policy, candidate editing and verification |
| [`eml-core`](../crates/eml-core) | Native selection, preparation, output admission, batch lifecycle and copy publication |
| [`eml-protocol`](../crates/eml-protocol) | Bounded JSON requests, event and report schemas, and lossless native path encoding |
| [`eml-cli`](../crates/eml-cli) | Argument parsing, signal handling, exit status, and human or JSON output |
| [`eml-gui`](../crates/eml-gui) | Slint views, input capture, worker scheduling and native Mac integration |
| [`xtask`](../xtask) | Local checks, archive assembly, notices and release qualification |

```mermaid
flowchart LR
    cli[CLI] --> session[Core session]
    gui[Desktop] --> batch[Core batch]
    batch --> session
    session --> files[Bound source and output folders]
    session --> mime[MIME preparation]
    session --> events[Typed events]
    events --> cli
    events --> batch
    events --> protocol[Protocol encoder]
    protocol --> report[JSON streams and saved reports]
    batch --> gui
```

## Execution

[Core requests](../crates/eml-core/src/request.rs) validate native paths. [Collection](../crates/eml-core/src/collection.rs) owns discovery, ordering, exclusions and inventory completeness. [Destination planning](../crates/eml-core/src/destination.rs) assigns output routes only where the workflow can act. [Naming](../crates/eml-core/src/naming.rs) owns copy and mirror components. [Copy behavior](copy-behavior.md) describes the user-visible rules.

The [session](../crates/eml-core/src/session.rs) runs one operation and emits typed observations. [Source reading](../crates/eml-core/src/source.rs) binds a native identity and reads a bounded snapshot. [Preparation](../crates/eml-message/src/lib.rs) performs no filesystem operations. [Tree parsing](../crates/eml-message/src/tree.rs), [reference scanning](../crates/eml-message/src/references.rs), and [classification](../crates/eml-message/src/policy.rs) own the MIME decisions. [Editing](../crates/eml-message/src/edit.rs) verifies authorized output spans and the [note](../crates/eml-message/src/note.rs). [MIME policy](mime.md) describes the exact attachment rules.

[Approval](../crates/eml-core/src/run/approval.rs) binds a completed Check to source and candidate digests and observed routes. A reviewed Create rechecks the approved cohort before destination effects. Each edited item is checked again against its approval when execution prepares it. No candidate bytes are stored in the approval.

[Save folder binding](../crates/eml-core/src/save_folder.rs) owns destination handles. [Existing-copy comparison](../crates/eml-core/src/existing_copy.rs) and [qualification](../crates/eml-core/src/qualification.rs) keep byte equality separate from identity, address and durability. [Publication](../crates/eml-core/src/run/publication.rs) checks those observations and calls the platform primitives in [`fs`](../crates/eml-core/src/fs). See the [filesystem guarantees](threat-model.md).

## Outcomes and interfaces

[Item outcomes](../crates/eml-core/src/outcome.rs) carry the facts observed during execution. [Item records](../crates/eml-core/src/item_record.rs) preserve them for a completed batch. [Diagnostics](../crates/eml-core/src/diagnostic.rs) own native operation codes and phases. [The message catalog](../crates/eml-core/src/catalog/mod.rs) provides domain wording; the adapters own controls and presentation.

[Batch](../crates/eml-core/src/batch.rs) sequences Check, Remove Attachments and Continue without doing I/O on the UI thread. The desktop worker executes a native session and reports typed events. The GUI enables controls and presents data from `BatchView`. Core owns approval and report availability. GUI widgets own focus, layout and selection.

[The wire schema](../crates/eml-protocol/src/schema.rs) owns request and report names, bounded detail and serialization. Core has no transport dependency. The CLI writes one run and maps results to process exit codes. The desktop saves a batch of complete runs with a batch header. [Protocol](protocol.md) describes the shapes and framing.

## Distribution

The [workspace manifest](../Cargo.toml) owns the release version. [Product identity](../crates/eml-core/src/product.rs) and [the build script](../crates/eml-core/build.rs) own source revision handling. The native app and CLI are separate archives. Distribution, notices, archived source and exact-archive checks are described in [Distribution and release](release.md).
