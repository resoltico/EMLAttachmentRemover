//! Pure bounded MIME parsing, removal planning and exact-byte verification.
#![forbid(unsafe_code)]
mod grammar;
mod message;
mod plan;
mod verify;
#[cfg(test)]
mod work_bounds;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Largest admitted source message, in bytes. Equality is permitted.
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024 * 1024;
// Payload scanning, copying and equality comparisons share this work-unit bound.
pub(crate) const PREPARATION_CHUNK_BYTES: usize = 64 * 1024;
/// Maximum parsed MIME entities in one message, including containers/root.
pub const MAX_MESSAGE_PARTS: usize = 10_000;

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

/// Why immutable source bytes cannot be prepared as a body-only copy.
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
    /// The raw input exceeds the byte bound.
    MessageTooLarge,
    /// An explicit resource admission bound was exceeded.
    LimitExceeded,
    /// Protected MIME occurred in a retained body context.
    Protected,
    /// A retained semantic container is outside the supported MIME profile.
    UnsupportedMime,
    /// No supported text entity would remain.
    NoBody,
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
        /// Section of the enclosing forwarded message, when present.
        forwarded: Option<String>,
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
        forwarded: None,
        detail,
    }
}

/// One independently authorized reason for removing an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalReason {
    /// Present non-inline disposition on an ordinary entity, including extensions.
    Attachment,
    /// Non-root direct child of a retained related compound.
    RelatedResource,
    /// A leaf that is neither plain nor HTML body content.
    NonBodyPart,
    /// Non-whitespace bytes following a multipart closing delimiter.
    AfterMessageEnd,
}
impl RemovalReason {
    /// Exhaustive domain vocabulary; wire adapters consume the canonical names.
    pub const ALL: &'static [Self] = &[
        Self::Attachment,
        Self::RelatedResource,
        Self::NonBodyPart,
        Self::AfterMessageEnd,
    ];

    /// Canonical protocol-2 name; rendering does not duplicate MIME decisions.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Attachment => "attachment",
            Self::RelatedResource => "related_resource",
            Self::NonBodyPart => "non_body_part",
            Self::AfterMessageEnd => "after_message_end",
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
    /// Exactly one policy reason.
    pub reason: RemovalReason,
}
/// Complete independently verified bytes. Callers cannot forge this value.
#[derive(Debug)]
pub struct PreparedMessage {
    bytes: Vec<u8>,
    removed: Vec<RemovedPart>,
    stripped_fields: Vec<String>,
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
    /// Sorted unique stale field names removed from retained ancestors.
    pub fn stripped_fields(&self) -> &[String] {
        &self.stripped_fields
    }
}

/// Prepare an immutable message without filesystem access or frontend policy.
///
/// A successful value has passed independent source authorization, exact-byte
/// reconstruction, output reparsing, retained-structure comparison and policy checks.
pub fn prepare_message(
    input: &[u8],
    control: &RunControl,
) -> Result<PreparedMessage, PreparationError> {
    control.checkpoint()?;
    if input.len() > MAX_MESSAGE_BYTES {
        return Err(error(
            Refusal::MessageTooLarge,
            "Raw message exceeds the admitted byte limit",
        ));
    }
    #[cfg(test)]
    work_bounds::stage(work_bounds::Stage::SourceParse);
    let source = message::parse(input, control)?;
    #[cfg(test)]
    work_bounds::stage(work_bounds::Stage::Planning);
    let plan = plan::build(&source, control)?;
    #[cfg(test)]
    work_bounds::stage(work_bounds::Stage::Authorization);
    let authorization = verify::authorize_deletions(&source, &plan.claims, control)?;
    if authorization.stripped != plan.stripped {
        return Err(error(
            Refusal::Internal,
            "Stripped-field metadata disagrees with independent authorization",
        ));
    }
    #[cfg(test)]
    work_bounds::stage(work_bounds::Stage::CandidateCopy);
    let bytes = plan::apply(input, &plan.edits, control)?;
    verify::verify_candidate(&source, &authorization, &bytes, control)?;
    let removed = plan
        .claims
        .iter()
        .map(|claim| {
            let node = &source.nodes[claim.id];
            RemovedPart {
                section: node.section.clone().unwrap_or_default(),
                content_type: if claim.reason == RemovalReason::AfterMessageEnd {
                    "application/octet-stream".into()
                } else {
                    node.media.clone()
                },
                filename: if claim.reason == RemovalReason::AfterMessageEnd {
                    None
                } else {
                    node.filename.clone()
                },
                bytes: if claim.reason == RemovalReason::AfterMessageEnd {
                    match &node.kind {
                        message::Kind::Multipart { epilogue, .. } => epilogue.len() as u64,
                        _ => unreachable!(),
                    }
                } else {
                    node.span.len() as u64
                },
                reason: claim.reason,
            }
        })
        .collect();
    Ok(PreparedMessage {
        bytes,
        removed,
        stripped_fields: plan.stripped.into_iter().collect(),
    })
}
