//! Reusable native EML collection, preparation, execution and outcome policy.
#![deny(unsafe_code)]

/// Pure selection, batch transitions, and run observations.
#[cfg(any(unix, windows))]
pub mod batch;
#[cfg(any(unix, windows))]
mod collection;
#[cfg(any(unix, windows))]
mod destination;
#[cfg(any(unix, windows))]
mod existing_copy;
#[cfg(any(unix, windows))]
mod item_record;
#[cfg(any(unix, windows))]
mod outcome;
#[cfg(any(unix, windows))]
mod save_folder;
#[cfg(any(unix, windows))]
pub use item_record::{CopyAvailability, CopyPreview, SettledItem, save_folder_unavailable};
#[cfg(any(unix, windows))]
mod published_copies;
#[cfg(any(unix, windows))]
mod run;
#[cfg(any(unix, windows))]
mod session;
#[cfg(any(unix, windows))]
pub use existing_copy::{
    ComparedExisting, ExistingComparisonError, ExistingComparisonFailure, compare_existing,
};
#[cfg(any(unix, windows))]
pub use outcome::{
    AddressState, Counts, CreatedCopy, DeliveryFailure, DeliveryPhase, Event, EventSink,
    ExistingCopy, ExistingObservation, FailureEffect, FolderRefusal, ItemEvent, ItemFailure,
    ItemOutcome, KnownSource, MAX_NAMESPACE_EDGES, MessageMetadata, NamespaceObservation, NoChange,
    PlanAction, PlannedCopy, ProblemClass, PublishedCopy, ReportPath, RunOutcome, RunResult,
    RunStart, UnknownPublication,
};
#[cfg(any(unix, windows))]
pub use run::{
    GuardedRun, MAX_REMOVAL_ENTRIES, MAX_REMOVAL_METADATA_BYTES, ReviewedPlan, check, check_review,
    preview, run, run_reviewed,
};
#[cfg(any(unix, windows))]
pub use session::{Session, SessionRequest, SessionResult};
#[cfg(any(unix, windows))]
mod failure;
#[cfg(any(unix, windows))]
pub use crate::fs::{CleanupReceipt, CleanupState, Identity, SyncMethod, SyncReceipt, SyncState};
#[cfg(any(unix, windows))]
pub use destination::{
    DestinationInfo, DestinationObservation, DestinationPlan, DestinationPlanState,
    DestinationRecord, ResidualFile, Residue, plan_destinations,
};
#[cfg(any(unix, windows))]
pub use failure::{NativeDiagnostic, OperationFailure, report_cleanup_failure};
mod diagnostic;
#[cfg(any(unix, windows))]
mod selection;
#[cfg(any(unix, windows))]
pub use collection::{
    CollectedObservation, CollectedSource, CollectedSources, CollectionState, InvalidRequest,
    MAX_COLLECTED_ITEMS, MAX_COLLECTED_PATH_BYTES, MAX_DIRECTORY_ENTRIES, MAX_WALK_DEPTH,
    SkippedEntries, SourceOrigin, check_output_location, collect_sources,
};
#[cfg(any(unix, windows))]
mod naming;
#[cfg(any(unix, windows))]
mod request;
#[cfg(windows)]
pub use run::run_command_paths;
#[cfg(any(unix, windows))]
mod source;
pub use diagnostic::{ErrorCode, ErrorPhase};
#[cfg(any(unix, windows))]
pub use naming::{COPY_SUFFIX, NamingError, copy_basename};
#[cfg(any(unix, windows))]
pub use request::{
    MAX_INPUT_PATH_BYTES, MAX_PATH_COMPONENTS, MAX_PATH_UNITS, OutputLocation, PathViolation,
    RequestPath, RequestPathError, RunMode, RunRequest, validate_native_path,
    validate_save_folder_path,
};
#[cfg(any(unix, windows))]
pub use source::{PreparedSource, SourcePreparation, SourcePreparationError, prepare_source};

pub mod catalog;
pub mod display;
pub mod product;
/// Pure domain qualification shared by execution and report consumers.
pub mod qualification;
pub use eml_message::{
    AdmissionLimit, Filename, KeepReason, KeptPart, MimeBound, NoteFacts, Preparation,
    PreparationError, PreparedMessage, Refusal, RemovalReason, RemovedPart, Retention, RunControl,
    prepare_message,
};
pub(crate) fn error(kind: Refusal, detail: &'static str) -> PreparationError {
    PreparationError::Refused {
        kind,
        section: None,
        detail,
    }
}

/// Filesystem primitives implementing the project threat model.
pub mod fs;
