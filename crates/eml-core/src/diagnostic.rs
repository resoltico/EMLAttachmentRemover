//! Stable semantic diagnostics; no JSON, native error parsing or process state.

/// Operation responsible for a core failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ErrorPhase {
    /// Whole-request/source/output admission.
    Admission,
    /// Ordered source discovery.
    Collection,
    /// Stable bounded reading or binding of a required file.
    Read,
    /// Pure MIME preparation and independent verification.
    Prepare,
    /// Existing-copy comparison and resynchronization.
    Existing,
    /// Private candidate resource creation.
    Stage,
    /// Candidate storage write and readback.
    Write,
    /// Required file or namespace synchronization.
    Sync,
    /// Atomic no-replace edge and source stability checks around it.
    Publish,
    /// Requested destination address qualification.
    Address,
    /// Owned resource cleanup.
    Cleanup,
    /// Event delivery to the frontend.
    Delivery,
}
impl ErrorPhase {
    /// Exhaustive phase vocabulary; independent of frontend serialization.
    pub const ALL: &'static [Self] = &[
        Self::Admission,
        Self::Collection,
        Self::Read,
        Self::Prepare,
        Self::Existing,
        Self::Stage,
        Self::Write,
        Self::Sync,
        Self::Publish,
        Self::Address,
        Self::Cleanup,
        Self::Delivery,
    ];

    /// Stable protocol-4 spelling, without a JSON dependency.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admission => "admission",
            Self::Collection => "collection",
            Self::Read => "read",
            Self::Prepare => "prepare",
            Self::Existing => "existing",
            Self::Stage => "stage",
            Self::Write => "write",
            Self::Sync => "sync",
            Self::Publish => "publish",
            Self::Address => "address",
            Self::Cleanup => "cleanup",
            Self::Delivery => "delivery",
        }
    }
}
impl std::fmt::Display for ErrorPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

// One entry owns each variant's documentation, wire name and permitted phases.
// Frontends consume these values rather than maintaining another code registry.
macro_rules! error_codes {
    ($($name:ident => $wire:literal, [$($phase:ident),+], $doc:literal;)+) => {
        /// Exhaustive protocol-4 semantic code, distinct from native OS errors.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum ErrorCode {
            $(#[doc = $doc] $name,)+
        }
        impl ErrorCode {
            /// Exhaustive code vocabulary, in contract order.
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];
            /// Stable protocol-4 spelling, without a JSON dependency.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$name => $wire,)+ }
            }
            /// Phases allowed by this semantic code's contract.
            pub const fn allowed_phases(self) -> &'static [ErrorPhase] {
                match self { $(Self::$name => &[$(ErrorPhase::$phase,)+],)+ }
            }
            /// Whether a phase/code pair is meaningful. This does not establish
            /// filesystem effects or whether an atomic edge has happened.
            pub fn allows_phase(self, phase: ErrorPhase) -> bool {
                self.allowed_phases().contains(&phase)
            }
        }
    };
}
error_codes! {
    ReadFailed => "READ_FAILED", [Admission, Collection, Read, Existing], "A required file could not be read.";
    SourceNotRegular => "SOURCE_NOT_REGULAR", [Admission, Collection, Read], "The selected object is not a regular disk file.";
    SourceChanged => "SOURCE_CHANGED", [Admission, Collection, Read, Publish], "An observable source identity, binding or signature changed.";
    MailboxFile => "MAILBOX_FILE", [Prepare], "The input contains several mailbox messages.";
    Malformed => "MALFORMED", [Prepare], "MIME syntax or structure is ambiguous or damaged.";
    LimitExceeded => "LIMIT_EXCEEDED", [Prepare], "Message or retained metadata exceeds a preparation bound.";
    NoSafeCopy => "NO_SAFE_COPY", [Prepare], "No direct child with absent or inline disposition would survive.";
    TrailingContent => "TRAILING_CONTENT", [Prepare], "Non-whitespace content follows the outer closing delimiter.";
    Internal => "INTERNAL", [Prepare], "Independent preparation verification detected a defect.";
    InputAdmissionFailed => "INPUT_ADMISSION_FAILED", [Admission, Collection], "At least one explicit source root could not bind.";
    InputLimitExceeded => "INPUT_LIMIT_EXCEEDED", [Admission, Collection], "Whole-run collection exceeded a resource bound.";
    NoInputs => "NO_INPUTS", [Admission, Collection], "Discovery found no work items.";
    OutputSeparationUnverified => "OUTPUT_SEPARATION_UNVERIFIED", [Admission], "Output separation could not be established within the admission bounds.";
    OutputOverlap => "OUTPUT_OVERLAP", [Admission], "The output root is a selected directory or a directory reached beneath one.";
    DestinationCollision => "DESTINATION_COLLISION", [Admission, Existing, Publish], "Distinct inputs contend for one output.";
    DestinationNameUnverified => "DESTINATION_NAME_UNVERIFIED", [Admission], "Competing output spellings could not be compared on the destination.";
    DestinationExists => "DESTINATION_EXISTS", [Admission, Existing, Publish], "An existing entry cannot qualify as the requested copy.";
    SourceDestinationAlias => "SOURCE_DESTINATION_ALIAS", [Admission, Existing, Publish], "An output aliases a collected source.";
    DestinationUnsupported => "DESTINATION_UNSUPPORTED", [Admission, Stage, Publish], "The required destination primitive is unsupported.";
    BindFailed => "BIND_FAILED", [Admission, Read, Existing, Stage, Address], "A required native object or address binding failed.";
    StageFailed => "STAGE_FAILED", [Admission, Stage], "Owned private candidate resources could not be established.";
    WriteFailed => "WRITE_FAILED", [Write, Publish], "Candidate storage or publication failed.";
    FileSyncFailed => "FILE_SYNC_FAILED", [Sync], "Required candidate file synchronization failed.";
    NamespaceSyncFailed => "NAMESPACE_SYNC_FAILED", [Sync], "A required namespace synchronization failed.";
    AddressChanged => "ADDRESS_CHANGED", [Address], "The requested address now resolves differently.";
    AddressUnverified => "ADDRESS_UNVERIFIED", [Address], "The requested address could not be qualified.";
    CleanupFailed => "CLEANUP_FAILED", [Admission, Cleanup], "Owned resource cleanup did not complete.";
    ExistingSyncFailed => "EXISTING_SYNC_FAILED", [Existing], "Existing-copy resynchronization failed.";
    Interrupted => "INTERRUPTED", [Admission, Read, Prepare, Existing, Stage, Write, Sync, Address, Publish], "A started item stopped before its atomic publication edge.";
    OutputFailed => "OUTPUT_FAILED", [Delivery], "Frontend delivery failed and further work must stop.";
}
impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ErrorCode {
    /// Translate a pure MIME refusal into an orchestration diagnostic.
    pub const fn from_preparation(error: &crate::PreparationError) -> Self {
        use crate::{PreparationError, Refusal};
        match error {
            PreparationError::Interrupted => Self::Interrupted,
            PreparationError::Refused { kind, .. } => match kind {
                Refusal::Malformed | Refusal::HeaderSyntax { .. } | Refusal::NotEmail => {
                    Self::Malformed
                }
                Refusal::MailboxFile => Self::MailboxFile,
                Refusal::MessageTooLarge => Self::LimitExceeded,
                Refusal::LimitExceeded => Self::LimitExceeded,
                Refusal::NoSafeCopy => Self::NoSafeCopy,
                Refusal::TrailingContent => Self::TrailingContent,
                Refusal::Internal => Self::Internal,
            },
        }
    }
}
