//! Pure bounded MIME parsing, removal planning and exact-byte verification.
#![forbid(unsafe_code)]
mod admission;
mod edit;
mod grammar;
mod message;
mod note;
mod policy;
mod references;
mod transfer;
mod tree;
#[cfg(test)]
mod work_bounds;
pub use admission::{AdmissionLimit, MimeBound};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

// Payload scanning, copying and equality comparisons share this work-unit bound.
pub(crate) const PREPARATION_CHUNK_BYTES: usize = 64 * 1024;

/// Per-run cooperative cancellation; independent of process-global signals.
#[derive(Clone, Default, Debug)]
pub struct RunControl(Arc<AtomicBool>);
impl RunControl {
    /// Request cooperative stop. Completed publication is never rolled back.
    pub fn request_stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    /// Whether a stop has been requested for this run.
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub(crate) fn checkpoint(&self) -> Result<(), PreparationError> {
        if self.is_stopped() {
            Err(PreparationError::Interrupted)
        } else {
            Ok(())
        }
    }
}

/// Why immutable source bytes cannot be prepared as an attachment-removal copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Required MIME syntax or structure is ambiguous or damaged.
    Malformed,
    /// A physical line in the header block is invalid.
    HeaderSyntax {
        /// One-based line number within the header block.
        line: usize,
    },
    /// The root did not establish email header syntax.
    NotEmail,
    /// A mailbox envelope contains several messages.
    MailboxFile,
    /// An explicit resource admission bound was exceeded.
    LimitExceeded(AdmissionLimit),
    /// Independent authorization or candidate verification detected a defect.
    Internal,
}
/// A MIME refusal or an independently requested cooperative interruption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparationError {
    /// Preparation stopped without producing a publishable value.
    Interrupted,
    /// A bounded refusal diagnostic, containing no source payload.
    Refused {
        /// Stable semantic category.
        kind: Refusal,
        /// Source MIME section, absent for the outer root.
        section: Option<String>,
        /// Bounded authored explanation, never raw source header text.
        detail: &'static str,
    },
}
impl std::fmt::Display for PreparationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Interrupted => f.write_str("Preparation interrupted"),
            Self::Refused {
                kind,
                section,
                detail,
                ..
            } => write!(
                f,
                "{kind:?} at {}: {detail}",
                section.as_deref().unwrap_or("root")
            ),
        }
    }
}
impl std::error::Error for PreparationError {}
pub(crate) fn error(kind: Refusal, detail: &'static str) -> PreparationError {
    PreparationError::Refused {
        kind,
        section: None,
        detail,
    }
}

/// One independently authorized reason for removing an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalReason {
    /// MIME attachment disposition or an attachment-like named text part.
    Attachment,
    /// A file whose content is not needed to render the message.
    UnreferencedFile,
    /// A named reference points at a part that mail clients cannot display there.
    ReferencedNotShown,
}
impl RemovalReason {
    /// Canonical protocol removal reasons.
    pub const ALL: &'static [Self] = &[
        Self::Attachment,
        Self::UnreferencedFile,
        Self::ReferencedNotShown,
    ];

    /// Canonical protocol name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Attachment => "attachment",
            Self::UnreferencedFile => "unreferenced_file",
            Self::ReferencedNotShown => "referenced_not_shown",
        }
    }
}
impl std::fmt::Display for RemovalReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
/// Decoded filename bytes. Undecodable bytes stay available for human display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filename {
    bytes: Vec<u8>,
    malformed: Vec<std::ops::Range<usize>>,
}
impl Filename {
    /// Borrow the decoded UTF-8 and any undecodable bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Byte ranges rejected by a declared charset decoder.
    pub fn malformed_ranges(&self) -> &[std::ops::Range<usize>] {
        &self.malformed
    }

    /// The Unicode projection used by the protocol.
    pub fn to_string_lossy(&self) -> std::borrow::Cow<'_, str> {
        if self.malformed.is_empty() {
            return String::from_utf8_lossy(&self.bytes);
        }
        let mut output = String::new();
        let mut start = 0;
        for range in &self.malformed {
            output.push_str(&String::from_utf8_lossy(&self.bytes[start..range.start]));
            output.push('�');
            start = range.end;
        }
        output.push_str(&String::from_utf8_lossy(&self.bytes[start..]));
        output.into()
    }
}
impl From<&str> for Filename {
    fn from(value: &str) -> Self {
        value.as_bytes().to_vec().into()
    }
}
impl From<Vec<u8>> for Filename {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            malformed: Vec::new(),
        }
    }
}

/// Bounded display metadata describing one source decision, not a destination path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedPart {
    /// Original source section; surviving siblings can renumber in the copy.
    pub section: String,
    /// Lowercase MIME media type.
    pub content_type: String,
    /// Decoded filename, never used for filesystem operations.
    pub filename: Option<Filename>,
    /// Entity-content bytes, excluding multipart delimiter and framing.
    pub bytes: u64,
    /// Decoded payload length when the transfer encoding could be interpreted.
    pub decoded_bytes: Option<u64>,
    /// SHA-256 of the decoded payload when available.
    pub sha256_decoded: Option<[u8; 32]>,
    /// Exactly one policy reason.
    pub reason: RemovalReason,
}

/// Why an attachment-like MIME part stays in the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepReason {
    /// Renderable content referenced by message HTML or CSS.
    Referenced,
    /// Within a signed entity that must remain byte-identical.
    Protected,
    /// Encrypted content whose interior cannot be inspected.
    Encrypted,
    /// Encoded forwarded message preserved as an opaque entity.
    EncodedForward,
    /// Retained calendar invitation.
    Calendar,
    /// Machine-readable component of a delivery report.
    Report,
    /// Nonblank text before a multipart's first delimiter.
    Preamble,
    /// Nonblank text after a multipart's closing delimiter.
    Epilogue,
}
impl KeepReason {
    /// Canonical reason name for machine-readable reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Referenced => "referenced",
            Self::Protected => "protected",
            Self::Encrypted => "encrypted",
            Self::EncodedForward => "encoded_forward",
            Self::Calendar => "calendar",
            Self::Report => "report",
            Self::Preamble => "preamble",
            Self::Epilogue => "epilogue",
        }
    }
}

/// Attachment-like MIME content preserved during preparation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptPart {
    /// Original source section, empty for root framing or an opaque root.
    pub section: String,
    /// Lowercase MIME media type.
    pub content_type: String,
    /// Decoded filename when one was present.
    pub filename: Option<Filename>,
    /// Length of the encoded source span.
    pub encoded_bytes: u64,
    /// Why the content was preserved.
    pub reason: KeepReason,
}

/// Placement of the generated removal note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteAnchor {
    /// Append to the mixed root.
    Append,
    /// Wrap the root in a multipart mixed entity.
    Wrap,
    /// Replace a removable root leaf.
    ReplaceRoot,
}

/// Size and entry count of the rendered removal note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteFacts {
    /// Number of individual entries rendered.
    pub entries: usize,
    /// Length of the rendered note entity in bytes.
    pub bytes: usize,
}
/// Complete independently verified bytes. Callers cannot forge this value.
#[derive(Debug)]
pub struct PreparedMessage {
    bytes: Vec<u8>,
    removed: Vec<RemovedPart>,
    stripped_fields: Vec<String>,
    retention: Retention,
    kept: Vec<KeptPart>,
    attachments_kept: bool,
    note: NoteFacts,
    anchor: NoteAnchor,
}
impl PreparedMessage {
    /// Verified copy bytes; retained content is not decoded or regenerated.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Source-order authorized removal decisions.
    pub fn removed(&self) -> &[RemovedPart] {
        &self.removed
    }
    /// Sorted unique stale field names removed from the root.
    pub fn stripped_fields(&self) -> &[String] {
        &self.stripped_fields
    }
    /// Attachment-like content preserved in the candidate.
    pub fn kept(&self) -> &[KeptPart] {
        &self.kept
    }
    /// Whether a protection preserved otherwise removable content.
    pub fn attachments_kept(&self) -> bool {
        self.attachments_kept
    }
    /// Facts about the generated removal note.
    pub fn note(&self) -> NoteFacts {
        self.note
    }
    /// Where the removal note was placed.
    pub fn anchor(&self) -> NoteAnchor {
        self.anchor
    }
}

/// Fixed-size observations about entities retained within the inspected scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Retention {
    /// Explicit attachments retained because a resource field was present.
    pub possible_resources: usize,
    /// Direct children with an unrecognized disposition.
    pub unknown_dispositions: usize,
    /// Named direct children without a disposition.
    pub filename_only: usize,
    /// Retained direct multipart or message entities with uninspected interiors.
    pub opaque_compounds: usize,
    /// The root body lies outside the editable mixed envelope.
    pub opaque_root: bool,
    /// Attachments preserved inside signed content, including omitted detail.
    pub protected_attachments: usize,
}

impl PreparedMessage {
    /// Bounded observations about retained entities.
    pub fn retention(&self) -> Retention {
        self.retention
    }
}

/// Successful classification of an immutable message.
#[derive(Debug)]
pub enum Preparation {
    /// No supported removal. No copy was built.
    NoChange(UnchangedMessage),
    /// An independently verified exact-byte edit.
    Edited(PreparedMessage),
}

/// Attachment-like content observed in a message that needs no copy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnchangedMessage {
    /// Bounded observations used by the current report adapter.
    pub retention: Retention,
    /// Attachment-like entities retained in the original.
    pub kept: Vec<KeptPart>,
    /// Whether a protection preserved otherwise removable content.
    pub attachments_kept: bool,
}

/// Inspect an immutable message without filesystem access or frontend policy.
pub fn prepare_message(
    input: &[u8],
    control: &RunControl,
) -> Result<Preparation, PreparationError> {
    control.checkpoint()?;
    if input.len() > MimeBound::MessageBytes.max() {
        return Err(MimeBound::MessageBytes.refused());
    }
    let source = tree::parse(input, control)?;
    let policy = policy::classify(input, &source, control)?;
    let retention = retention_summary(
        &policy.kept,
        source.nodes[0].opaque == Some(tree::OpaqueReason::Signed),
    );
    if policy.removed.is_empty() {
        return Ok(Preparation::NoChange(UnchangedMessage {
            retention,
            kept: policy.kept,
            attachments_kept: policy.attachments_kept,
        }));
    }
    let edited = edit::prepare(input, &source, &policy, control)?;
    Ok(Preparation::Edited(PreparedMessage {
        bytes: edited.bytes,
        removed: edited.removed,
        stripped_fields: edited.stripped_fields,
        retention,
        kept: policy.kept,
        attachments_kept: policy.attachments_kept,
        note: edited.note,
        anchor: edited.anchor,
    }))
}

/// Prepare an owned, stable source snapshot.
pub fn prepare_snapshot(
    snapshot: Vec<u8>,
    control: &RunControl,
) -> Result<Preparation, PreparationError> {
    prepare_message(&snapshot, control)
}

fn retention_summary(parts: &[KeptPart], signed_root: bool) -> Retention {
    let mut retention = Retention {
        opaque_root: signed_root,
        ..Retention::default()
    };
    for part in parts {
        match part.reason {
            KeepReason::Referenced => retention.possible_resources += 1,
            KeepReason::Protected => retention.protected_attachments += 1,
            KeepReason::Encrypted | KeepReason::EncodedForward => {
                if part.section.is_empty() {
                    retention.opaque_root = true;
                } else {
                    retention.opaque_compounds += 1;
                }
            }
            KeepReason::Calendar
            | KeepReason::Report
            | KeepReason::Preamble
            | KeepReason::Epilogue => {}
        }
    }
    if retention.opaque_root {
        Retention {
            opaque_root: true,
            protected_attachments: retention.protected_attachments,
            ..Retention::default()
        }
    } else {
        retention
    }
}
