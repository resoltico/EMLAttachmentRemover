//! Numeric bounds shared by initial inspection and candidate verification.

/// Which MIME resource an inspected message exceeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MimeBound {
    /// Bytes in one message.
    MessageBytes,
    /// Entities in one message, including the root.
    Parts,
    /// MIME entity levels, including the root.
    Nesting,
    /// Header bytes per entity.
    HeaderBytes,
    /// Header bytes per message.
    TotalHeaderBytes,
    /// Header fields per entity.
    HeaderFields,
    /// Header fields per message.
    TotalHeaderFields,
    /// Levels in a comment in a MIME control field.
    CommentNesting,
    /// Bytes in either token of a media type.
    MediaTokenBytes,
    /// Parameters per MIME control field.
    Parameters,
    /// Parameters per message.
    TotalParameters,
    /// Zero-based index of a MIME parameter continuation.
    ContinuationIndex,
}

impl MimeBound {
    /// Inclusive upper bound in the units of this resource.
    pub const fn max(self) -> usize {
        match self {
            Self::MessageBytes => 256 * 1024 * 1024,
            Self::Parts => 10_000,
            Self::Nesting => 64,
            Self::HeaderBytes => 1024 * 1024,
            Self::TotalHeaderBytes => 8 * 1024 * 1024,
            Self::HeaderFields => 4096,
            Self::TotalHeaderFields => 65_536,
            Self::CommentNesting => 32,
            Self::MediaTokenBytes => 127,
            Self::Parameters => 256,
            Self::TotalParameters => 32_768,
            Self::ContinuationIndex => 127,
        }
    }

    pub(crate) fn refused(self) -> crate::PreparationError {
        crate::error(
            crate::Refusal::LimitExceeded(AdmissionLimit::Source(self)),
            "Source exceeds a MIME preparation bound",
        )
    }
}

/// The message or candidate copy exceeded a MIME preparation bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionLimit {
    /// The original exceeds an inspection bound.
    Source(MimeBound),
    /// The copy would exceed the same inspection bound.
    CopyGrowth(MimeBound),
}
