//! Typed workflow observations. Native success is never inferred from a path.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::fs::{CleanupReceipt, Identity, SyncReceipt};
use crate::{OperationFailure, RemovedPart};
use std::{io, path::Path, sync::Arc};

/// Requested-address observation, independent of object identity or publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressState {
    /// Address qualification was not attempted.
    NotChecked,
    /// Required address checks completed against the held object.
    Verified,
    /// A comparison proved a different requested address.
    Changed,
    /// Address qualification could not be completed.
    Unknown,
}
/// Bounded aggregate of required ordered namespace operations, not an edge trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamespaceObservation {
    /// Aggregate method/outcome qualified across the counted edge set, retaining
    /// a failed edge's receipt, or the first unsupported receipt when none failed.
    /// None means no synchronization was attempted.
    pub receipt: Option<SyncReceipt>,
    /// Number of required ordered operations.
    pub required_edges: u16,
    /// Operations settled by success or an unsupported result.
    pub completed_edges: u16,
    /// Failed operation's zero-based index, if one was attempted and failed.
    pub failed_edge_index: Option<u16>,
}
/// Maximum ordered operations admitted in a namespace observation.
pub const MAX_NAMESPACE_EDGES: u16 = 513;
impl NamespaceObservation {
    /// Whether all required operations consistently succeeded.
    pub fn succeeded(self) -> bool {
        self.all_edges_completed() && self.receipt.is_some_and(SyncReceipt::succeeded)
    }

    pub(crate) fn permits_publication(self) -> bool {
        self.all_edges_completed()
            && self
                .receipt
                .is_some_and(|receipt| receipt.succeeded() || receipt.namespace_unsupported())
    }

    fn all_edges_completed(self) -> bool {
        self.required_edges > 0
            && self.required_edges <= MAX_NAMESPACE_EDGES
            && self.completed_edges == self.required_edges
            && self.failed_edge_index.is_none()
    }
    /// Whether no namespace operation was required or attempted.
    pub fn is_unattempted(self) -> bool {
        self.receipt.is_none()
            && self.required_edges == 0
            && self.completed_edges == 0
            && self.failed_edge_index.is_none()
    }

    pub(super) const fn unattempted() -> Self {
        Self {
            receipt: None,
            required_edges: 0,
            completed_edges: 0,
            failed_edge_index: None,
        }
    }
}
/// Current existing-file knowledge; equality alone does not qualify UpToDate.
#[derive(Clone, Debug)]
pub struct ExistingObservation {
    /// Actual observed entry or opened-file identity, when established.
    pub identity: Option<Identity>,
    /// Complete comparison result, absent when comparison did not complete.
    pub bytes_equal: Option<bool>,
    /// Before/after existing-binding checks completed unchanged.
    pub stable: bool,
    /// Requested destination address qualification.
    pub address: AddressState,
    /// Actual file synchronization; None is explicitly unattempted.
    pub file_sync: Option<SyncReceipt>,
    /// Actual namespace synchronization.
    pub namespace_sync: NamespaceObservation,
}
/// Actual new publication evidence, permitted to contain failed qualification.
/// This is independent of CreatedCopy's complete successful qualification.
#[derive(Debug)]
pub struct PublishedCopy {
    identity: Option<Identity>,
    address: AddressState,
    file_sync: Option<SyncReceipt>,
    namespace_sync: NamespaceObservation,
    cleanup: CleanupReceipt,
}
impl PublishedCopy {
    pub(super) fn observed(
        identity: Option<Identity>,
        address: AddressState,
        file_sync: Option<SyncReceipt>,
        namespace_sync: NamespaceObservation,
        cleanup: CleanupReceipt,
    ) -> Self {
        Self {
            identity,
            address,
            file_sync,
            namespace_sync,
            cleanup,
        }
    }
    /// Held candidate identity, when observed after publication.
    pub fn identity(&self) -> Option<Identity> {
        self.identity
    }
    /// Actual requested-address observation.
    pub fn address(&self) -> AddressState {
        self.address
    }
    /// Actual file synchronization, including any failure/unattempted state.
    pub fn file_sync(&self) -> Option<SyncReceipt> {
        self.file_sync
    }
    /// Actual namespace synchronization.
    pub fn namespace_sync(&self) -> NamespaceObservation {
        self.namespace_sync
    }
    /// Actual owned staging cleanup.
    pub fn cleanup(&self) -> &CleanupReceipt {
        &self.cleanup
    }
}
/// Successful creation qualification. Construction belongs to the real publisher;
/// a failure's PublishedCopy evidence cannot manufacture this value.
#[derive(Debug)]
pub struct CreatedCopy(PublishedCopy);
impl CreatedCopy {
    pub(super) fn qualify(publication: PublishedCopy) -> Result<Self, Box<PublishedCopy>> {
        if crate::qualification::publication(
            crate::catalog::Publication::Published,
            publication.identity.is_some(),
            publication.address,
            publication.file_sync,
            publication.namespace_sync,
            &publication.cleanup,
        ) {
            Ok(Self(publication))
        } else {
            Err(Box::new(publication))
        }
    }
    /// Successfully qualified publication evidence.
    pub fn publication(&self) -> &PublishedCopy {
        &self.0
    }
}
/// Successful existing-copy qualification, privately constructed after read-only
/// comparison and address checks.
#[derive(Debug)]
pub struct ExistingCopy(ExistingObservation);
impl ExistingCopy {
    pub(super) fn qualify(observation: ExistingObservation) -> Result<Self, ExistingObservation> {
        if crate::qualification::existing(
            observation.identity.is_some(),
            observation.bytes_equal,
            observation.stable,
            observation.address,
            observation.file_sync,
            observation.namespace_sync,
        ) {
            Ok(Self(observation))
        } else {
            Err(observation)
        }
    }
    /// Complete qualified existing observation.
    pub fn observation(&self) -> &ExistingObservation {
        &self.0
    }
}
/// Ambiguous publication evidence; no final verified identity is manufactured.
#[derive(Debug)]
pub struct UnknownPublication {
    candidate_identity: Option<Identity>,
    address: AddressState,
    file_sync: Option<SyncReceipt>,
    namespace_sync: NamespaceObservation,
    cleanup: CleanupReceipt,
}
impl UnknownPublication {
    pub(super) fn observed(
        candidate_identity: Option<Identity>,
        address: AddressState,
        file_sync: Option<SyncReceipt>,
        namespace_sync: NamespaceObservation,
        cleanup: CleanupReceipt,
    ) -> Self {
        Self {
            candidate_identity,
            address,
            file_sync,
            namespace_sync,
            cleanup,
        }
    }
    /// Known candidate identity, without a claim about the final entry.
    pub fn candidate_identity(&self) -> Option<Identity> {
        self.candidate_identity
    }
    /// Actual address knowledge.
    pub fn address(&self) -> AddressState {
        self.address
    }
    /// Actual candidate synchronization.
    pub fn file_sync(&self) -> Option<SyncReceipt> {
        self.file_sync
    }
    /// Actual namespace synchronization.
    pub fn namespace_sync(&self) -> NamespaceObservation {
        self.namespace_sync
    }
    /// Actual owned cleanup knowledge.
    pub fn cleanup(&self) -> &CleanupReceipt {
        &self.cleanup
    }
}
/// Publication effect for a failed item, independent of its intended destination.
#[derive(Debug)]
pub enum FailureEffect {
    /// No edge published a new copy; retain actual pre-edge receipts.
    NotPublished {
        /// Candidate identity if one was established.
        candidate_identity: Option<Identity>,
        /// Actual pre-edge requested-address knowledge.
        address: AddressState,
        /// Actual attempted candidate file synchronization.
        file_sync: Option<SyncReceipt>,
        /// Actual attempted namespace synchronization.
        namespace_sync: NamespaceObservation,
        /// Actual owned staging cleanup.
        cleanup: CleanupReceipt,
    },
    /// The edge published, while a later requirement failed.
    Published(PublishedCopy),
    /// Publication could not be confirmed or disproved.
    Unknown(UnknownPublication),
}
/// Borrowed bounded verified metadata for the one currently processed message.
/// The event borrows no output byte buffer and RunOutcome retains no item list.
#[derive(Clone, Copy, Debug)]
pub struct MessageMetadata<'a> {
    /// Bounded observations about retained entities.
    pub retention: crate::Retention,
    /// Bounded kept-part detail for regular reports and human interfaces.
    pub kept: &'a [crate::KeptPart],
    pub(super) all_kept: &'a [crate::KeptPart],
    /// Whether a protection preserved otherwise removable content.
    pub attachments_kept: bool,
    /// Removal note written into the candidate.
    pub note: crate::NoteFacts,
    /// Original held-source length.
    pub source_bytes: u64,
    /// Verified candidate length.
    pub copy_bytes: u64,
    /// Bounded source-order detail included in the default report.
    pub removed: &'a [RemovedPart],
    pub(super) all_removed: &'a [RemovedPart],
    pub(super) removed_bytes: u64,
    /// Sorted unique stripped field names.
    pub stripped_fields: &'a [String],
}
impl<'a> MessageMetadata<'a> {
    /// Exact number of removed entities, including omitted detail.
    pub fn removal_count(&self) -> usize {
        self.all_removed.len()
    }
    /// Exact sum of removed entity lengths, independently of copy reduction.
    pub fn removed_bytes(&self) -> u64 {
        self.removed_bytes
    }
    /// Full source-order detail for a sink that explicitly streams it.
    pub fn full_removal_detail(&self) -> &'a [RemovedPart] {
        self.all_removed
    }
    /// Number of detail records omitted from the bounded representation.
    pub fn omitted_removal_count(&self) -> usize {
        self.removal_count() - self.removed.len()
    }
    /// Exact count of kept attachment-like parts.
    pub fn kept_count(&self) -> usize {
        self.all_kept.len()
    }
    /// Full kept-part detail for sinks that explicitly stream it.
    pub fn full_kept_detail(&self) -> &'a [crate::KeptPart] {
        self.all_kept
    }
    /// Candidate size minus source size in bytes.
    pub fn size_change_bytes(&self) -> i64 {
        self.copy_bytes as i64 - self.source_bytes as i64
    }
    /// Source size less verified candidate size.
    pub fn copy_size_reduction(&self) -> Option<u64> {
        self.source_bytes.checked_sub(self.copy_bytes)
    }
}
/// Read-only action, never a synchronization promise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanAction {
    /// No existing ordinary entry was observed.
    Create,
    /// Existing stable bytes matched; normal execution still needs sync/address checks.
    VerifyExisting,
    /// A spelling-only prediction until the configured save folder binds.
    DeferredDestination,
}
/// Successfully verified read-only plan, privately built by the serial workflow.
#[derive(Debug)]
pub struct PlannedCopy<'a> {
    pub(super) action: PlanAction,
    pub(super) metadata: MessageMetadata<'a>,
    pub(super) existing: Option<ExistingObservation>,
}
impl<'a> PlannedCopy<'a> {
    /// Planned action.
    pub fn action(&self) -> PlanAction {
        self.action
    }
    /// Verified bounded source metadata.
    pub fn metadata(&self) -> MessageMetadata<'a> {
        self.metadata
    }
    /// Existing-byte observation, without synchronization qualification.
    pub fn existing(&self) -> Option<&ExistingObservation> {
        self.existing.as_ref()
    }
}
/// Started terminal failure with independent effects, receipts and metadata.
#[derive(Debug)]
pub struct ItemFailure<'a> {
    pub(super) error: OperationFailure,
    pub(super) section: Option<String>,
    pub(super) uncertain: bool,
    pub(super) metadata: Option<MessageMetadata<'a>>,
    pub(super) effect: FailureEffect,
    pub(super) existing: Option<ExistingObservation>,
}
impl<'a> ItemFailure<'a> {
    /// Bounded authored diagnostic; native cause is separately available.
    pub fn error(&self) -> &OperationFailure {
        &self.error
    }
    /// MIME section, if preparation supplied it.
    pub fn section(&self) -> Option<&str> {
        self.section.as_deref()
    }
    /// Work started, but root loss prevented settling its result.
    pub fn uncertain(&self) -> bool {
        self.uncertain
    }
    /// Current message metadata, with independently bounded presentation detail.
    pub fn metadata(&self) -> Option<MessageMetadata<'a>> {
        self.metadata
    }
    /// Actual publication effect and receipts.
    pub fn effect(&self) -> &FailureEffect {
        &self.effect
    }
    /// Existing observation independent of publication by this item.
    pub fn existing(&self) -> Option<&ExistingObservation> {
        self.existing.as_ref()
    }
}
/// Observed source facts for a successful inspection without a copy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoChange {
    /// Original held-source length.
    pub source_bytes: u64,
    /// Bounded observations about retained entities.
    pub retention: crate::Retention,
    /// Bounded kept-part detail retained for this item.
    pub kept: Vec<crate::KeptPart>,
    /// Exact kept-part count, including detail omitted by the run budget.
    pub kept_count: usize,
    /// Whether a protection preserved otherwise removable content.
    pub attachments_kept: bool,
}

/// A problem surfaced to interfaces without reclassifying the item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemClass {
    /// A protection left otherwise-removable content in the message.
    AttachmentsKept,
    /// Input or destination constraints refused the operation.
    Refused,
    /// A required operation failed.
    Failed,
    /// Publication could not be established.
    Uncertain,
}
impl ProblemClass {
    /// Whether this problem is merely a warning or contributes to failure.
    pub const fn severity(self) -> crate::catalog::Severity {
        match self {
            Self::AttachmentsKept => crate::catalog::Severity::Warning,
            Self::Refused | Self::Failed | Self::Uncertain => crate::catalog::Severity::Failure,
        }
    }
}

/// Exactly one terminal item result. Successful qualification values have private
/// construction; a known destination never manufactures a publication result.
#[derive(Debug)]
pub enum ItemOutcome<'a> {
    /// No supported removal and no destination action.
    NoChange(NoChange),
    /// Qualified new publication.
    Created(CreatedCopy, MessageMetadata<'a>),
    /// Qualified byte-identical existing copy.
    Verified(ExistingCopy, MessageMetadata<'a>),
    /// Verified read-only plan.
    Planned(PlannedCopy<'a>),
    /// Input or destination constraints refused the operation.
    Refused(Box<ItemFailure<'a>>),
    /// A required operation failed, with independent effect evidence.
    Failed(Box<ItemFailure<'a>>),
    /// A complete copy may exist but its outcome could not be established.
    Uncertain(Box<ItemFailure<'a>>),
    /// The operation observed a stop, with any independent effects retained.
    Stopped(Box<ItemFailure<'a>>),
}
impl<'a> ItemOutcome<'a> {
    pub(super) fn from_failure(item: Box<ItemFailure<'a>>) -> Self {
        if item.error().code() == crate::ErrorCode::Interrupted {
            Self::Stopped(item)
        } else if item.uncertain() {
            Self::Uncertain(item)
        } else if Self::refusal(&item) {
            Self::Refused(item)
        } else {
            Self::Failed(item)
        }
    }
    /// Primary problem category; kept attachments remain available separately.
    pub fn problem(&self) -> Option<ProblemClass> {
        match self {
            Self::Refused(_) => Some(ProblemClass::Refused),
            Self::Failed(_) => Some(ProblemClass::Failed),
            Self::Uncertain(_) => Some(ProblemClass::Uncertain),
            Self::NoChange(_)
            | Self::Created(_, _)
            | Self::Verified(_, _)
            | Self::Planned(_)
            | Self::Stopped(_) => self
                .attachments_kept()
                .then_some(ProblemClass::AttachmentsKept),
        }
    }
    /// A started attempt that observed a stop, independently of effects.
    pub fn stopped(&self) -> bool {
        matches!(self, Self::Stopped(_))
    }
    /// Input or destination constraints refused the operation before publication.
    pub fn is_refused(&self) -> bool {
        matches!(self, Self::Refused(_))
    }
    /// Failure evidence, independent of the category of the item.
    pub fn failure(&self) -> Option<&ItemFailure<'a>> {
        match self {
            Self::Refused(item)
            | Self::Failed(item)
            | Self::Uncertain(item)
            | Self::Stopped(item) => Some(item),
            Self::NoChange(_) | Self::Created(_, _) | Self::Verified(_, _) | Self::Planned(_) => {
                None
            }
        }
    }
    pub(super) fn failure_mut(&mut self) -> Option<&mut ItemFailure<'a>> {
        match self {
            Self::Refused(item)
            | Self::Failed(item)
            | Self::Uncertain(item)
            | Self::Stopped(item) => Some(item),
            Self::NoChange(_) | Self::Created(_, _) | Self::Verified(_, _) | Self::Planned(_) => {
                None
            }
        }
    }
    fn refusal(item: &ItemFailure<'_>) -> bool {
        use crate::ErrorCode;
        matches!(item.effect(), FailureEffect::NotPublished { .. })
            && match item.error().code() {
                ErrorCode::SourceNotRegular
                | ErrorCode::MailboxFile
                | ErrorCode::Malformed
                | ErrorCode::LimitExceeded
                | ErrorCode::InputAdmissionFailed
                | ErrorCode::InputLimitExceeded
                | ErrorCode::NoInputs
                | ErrorCode::OutputSeparationUnverified
                | ErrorCode::OutputOverlap
                | ErrorCode::DestinationCollision
                | ErrorCode::DestinationExists
                | ErrorCode::SourceDestinationAlias
                | ErrorCode::DestinationUnsupported
                | ErrorCode::DownloadMarkTooLarge => true,
                ErrorCode::ReadFailed
                | ErrorCode::SourceChanged
                | ErrorCode::Internal
                | ErrorCode::BindFailed
                | ErrorCode::StageFailed
                | ErrorCode::WriteFailed
                | ErrorCode::FileSyncFailed
                | ErrorCode::NamespaceSyncFailed
                | ErrorCode::AddressChanged
                | ErrorCode::AddressUnverified
                | ErrorCode::CleanupFailed
                | ErrorCode::Interrupted
                | ErrorCode::OutputFailed => false,
            }
    }
    /// Observed source length, including no-change.
    pub fn source_bytes(&self) -> Option<u64> {
        match self {
            Self::NoChange(facts) => Some(facts.source_bytes),
            Self::Created(_, _)
            | Self::Verified(_, _)
            | Self::Planned(_)
            | Self::Refused(_)
            | Self::Failed(_)
            | Self::Uncertain(_)
            | Self::Stopped(_) => self.metadata().map(|data| data.source_bytes),
        }
    }
    /// Observed retained MIME facts, including no-change.
    pub fn retention(&self) -> Option<crate::Retention> {
        match self {
            Self::NoChange(facts) => Some(facts.retention),
            Self::Created(_, _)
            | Self::Verified(_, _)
            | Self::Planned(_)
            | Self::Refused(_)
            | Self::Failed(_)
            | Self::Uncertain(_)
            | Self::Stopped(_) => self.metadata().map(|data| data.retention),
        }
    }
    /// Kept-part details contained in this event.
    pub fn kept(&self) -> &[crate::KeptPart] {
        match self {
            Self::NoChange(facts) => &facts.kept,
            Self::Created(_, data) | Self::Verified(_, data) => data.kept,
            Self::Planned(plan) => plan.metadata().kept,
            Self::Refused(failure)
            | Self::Failed(failure)
            | Self::Uncertain(failure)
            | Self::Stopped(failure) => failure.metadata().map_or(&[], |data| data.kept),
        }
    }
    /// Full detail available to a streaming consumer.
    pub fn full_kept_detail(&self) -> &[crate::KeptPart] {
        match self {
            Self::NoChange(facts) => &facts.kept,
            Self::Created(_, data) | Self::Verified(_, data) => data.full_kept_detail(),
            Self::Planned(plan) => plan.metadata().full_kept_detail(),
            Self::Refused(failure)
            | Self::Failed(failure)
            | Self::Uncertain(failure)
            | Self::Stopped(failure) => failure
                .metadata()
                .map_or(&[], |data| data.full_kept_detail()),
        }
    }
    /// Exact kept-part count, independent of bounded detail.
    pub fn kept_count(&self) -> usize {
        match self {
            Self::NoChange(facts) => facts.kept_count,
            Self::Created(_, data) | Self::Verified(_, data) => data.kept_count(),
            Self::Planned(plan) => plan.metadata().kept_count(),
            Self::Refused(failure)
            | Self::Failed(failure)
            | Self::Uncertain(failure)
            | Self::Stopped(failure) => failure.metadata().map_or(0, |data| data.kept_count()),
        }
    }
    /// Whether otherwise-removable content stayed because of a protection.
    pub fn attachments_kept(&self) -> bool {
        match self {
            Self::NoChange(facts) => facts.attachments_kept,
            Self::Created(_, data) | Self::Verified(_, data) => data.attachments_kept,
            Self::Planned(plan) => plan.metadata().attachments_kept,
            Self::Refused(failure)
            | Self::Failed(failure)
            | Self::Uncertain(failure)
            | Self::Stopped(failure) => {
                failure.metadata().is_some_and(|data| data.attachments_kept)
            }
        }
    }
    /// Fully admitted immutable message metadata, when available.
    pub fn metadata(&self) -> Option<MessageMetadata<'a>> {
        match self {
            Self::Created(_, data) | Self::Verified(_, data) => Some(*data),
            Self::Planned(plan) => Some(plan.metadata()),
            Self::Refused(failure)
            | Self::Failed(failure)
            | Self::Uncertain(failure)
            | Self::Stopped(failure) => failure.metadata(),
            Self::NoChange(_) => None,
        }
    }
}
/// Aggregate terminal accounting, computed once in the reusable workflow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub(super) no_change: usize,
    pub(super) created: usize,
    pub(super) up_to_date: usize,
    pub(super) planned: usize,
    pub(super) refused: usize,
    pub(super) failed: usize,
    pub(super) canceled: usize,
    pub(super) uncertain: usize,
    pub(super) not_processed: usize,
}
impl Counts {
    /// Successful inspections with no supported removals.
    pub fn no_change(&self) -> usize {
        self.no_change
    }
    /// Successfully qualified new copies.
    pub fn created(&self) -> usize {
        self.created
    }
    /// Successfully qualified existing copies.
    pub fn up_to_date(&self) -> usize {
        self.up_to_date
    }
    /// Completed read-only plans.
    pub fn planned(&self) -> usize {
        self.planned
    }
    /// Items refused by an input or destination constraint.
    pub fn refused(&self) -> usize {
        self.refused
    }
    /// Items with a failed required operation.
    pub fn failed(&self) -> usize {
        self.failed
    }
    /// Started attempts that observed cooperative cancellation.
    pub fn canceled(&self) -> usize {
        self.canceled
    }
    /// Started attempts without a settled result after root loss.
    pub fn uncertain(&self) -> usize {
        self.uncertain
    }
    /// Known positions never started, including after delivery failure.
    pub fn not_processed(&self) -> usize {
        self.not_processed
    }
}
/// Native path and human expression are separate borrowed facts.
#[derive(Clone, Copy, Debug)]
pub struct ReportPath<'a> {
    /// Admitted native expression, never derived from display.
    pub native: &'a Path,
    /// Original request-derived expression for human display.
    pub display: &'a Path,
}
/// A known work position and its reported source.
#[derive(Clone, Debug)]
pub struct KnownSource {
    /// Zero-based index shared with terminal item events.
    pub index: usize,
    /// Source as admitted for native processing.
    pub native: std::path::PathBuf,
    /// Request-derived source spelling for human display.
    pub display: std::path::PathBuf,
}
/// An unsupported save folder and the missing destinations it prevented.
#[derive(Clone, Debug)]
pub struct FolderRefusal {
    /// Requested address of the observed directory.
    pub directory: std::path::PathBuf,
    /// Reason this directory cannot publish new copies.
    pub error: OperationFailure,
    /// Inventory positions left unprocessed by this refusal.
    pub items: Vec<KnownSource>,
}
/// Discovery complete; emitted before terminal item events.
#[derive(Clone, Debug)]
pub struct RunStart {
    /// Work list for in-process consumers.
    pub known: std::sync::Arc<[KnownSource]>,
    /// Entries excluded during discovery.
    pub skipped: crate::SkippedEntries,
    /// Whole-run admission/collection code already established before item work.
    pub run_error: Option<OperationFailure>,
    /// Core observed that the explicit save folder could not be opened.
    pub output_unavailable: bool,
    /// Whether this execution is read-only.
    pub check: bool,
    /// Bounded known work count.
    pub total: usize,
    /// Number of selected operands before directory expansion.
    pub selected_paths: usize,
    /// Number of known regular-email work items after directory expansion.
    pub email_count: usize,
    /// Actual discovery completeness, independent of later stop.
    pub collection_complete: bool,
}
/// One final current-item observation with a position in the known inventory.
#[derive(Debug)]
pub struct ItemEvent<'a> {
    /// Zero-based known work position; admission failures can leave gaps.
    pub index: usize,
    /// Source native and display facts.
    pub source: ReportPath<'a>,
    /// Known intended destination, never a publication assertion.
    pub destination: Option<ReportPath<'a>>,
    /// Actual terminal result.
    pub result: ItemOutcome<'a>,
}
/// Which frontend delivery failed; user cancellation is separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryPhase {
    /// Start could not be delivered.
    Start,
    /// A completed terminal item could not be delivered.
    Item,
    /// Final summary could not be delivered.
    Summary,
}
/// Exact sink error retained without serializing unrestricted native error text.
#[derive(Clone, Debug)]
pub struct DeliveryFailure {
    pub(super) phase: DeliveryPhase,
    pub(super) error: Arc<io::Error>,
}
impl DeliveryFailure {
    /// Core diagnostic for a frontend adapter, preserving the shared native cause.
    pub fn operation_failure(&self) -> OperationFailure {
        OperationFailure::delivery(self.error.clone())
    }

    /// Failed event kind.
    pub fn phase(&self) -> DeliveryPhase {
        self.phase
    }
    /// Actual sink cause, separate from a user stop.
    pub fn error(&self) -> &io::Error {
        &self.error
    }
}
/// Semantic run result, independent of transport spelling or process exit status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunResult {
    /// At least one terminal success and no failures.
    Success,
    /// Item, run or output delivery failure, including empty discovery.
    Failure,
    /// Cooperative user interruption takes precedence.
    Interrupted,
}
/// Final counts and actual outcome; no message bytes or per-item list is retained.
#[derive(Clone, Debug)]
pub struct RunOutcome {
    pub(super) presentation: crate::catalog::BatchTotals,
    pub(super) published: usize,
    pub(super) unknown_publication: usize,
    pub(super) unresolved_cleanup: usize,
    pub(super) selected_paths: usize,
    pub(super) email_count: usize,
    pub(super) residue: Vec<crate::Residue>,
    pub(super) mirrors_into_source_tree: bool,
    pub(super) possible_copy_aliases: bool,
    pub(super) total: usize,
    pub(super) counts: Counts,
    pub(super) collection_complete: bool,
    pub(super) interrupted: bool,
    pub(super) run_error: Option<OperationFailure>,
    pub(super) folder_refusals: Vec<FolderRefusal>,
    pub(super) additional_folder_loss: Option<OperationFailure>,
    pub(super) delivery_failure: Option<DeliveryFailure>,
}
impl RunOutcome {
    /// Regular selected email items, excluding directory and path refusals.
    pub fn email_count(&self) -> usize {
        self.email_count
    }
    /// Leftover temporary files observed in planned output directories.
    pub fn residue(&self) -> &[crate::Residue] {
        &self.residue
    }
    /// A selected directory contains at least one planned mirrored path.
    pub fn mirrors_into_source_tree(&self) -> bool {
        self.mirrors_into_source_tree
    }
    /// Whether Check found planned names that can alias on the save volume.
    pub fn possible_copy_aliases(&self) -> bool {
        self.possible_copy_aliases
    }
    /// Bounded known work count.
    pub fn total(&self) -> usize {
        self.total
    }
    /// Authoritative terminal accounting.
    pub fn counts(&self) -> Counts {
        self.counts
    }
    /// Summary of shared human outcomes, including known work never started.
    pub fn totals(&self) -> crate::catalog::BatchTotals {
        self.presentation
            .clone()
            .with_unstarted(self.counts.not_processed())
    }
    /// Observed newly published copies, including those with later failures.
    pub fn published(&self) -> usize {
        self.published
    }
    /// Attempts with an unconfirmed publication edge.
    pub fn unknown_publication(&self) -> usize {
        self.unknown_publication
    }
    /// Attempts for which private staging cleanup did not complete or is unknown.
    pub fn unresolved_cleanup(&self) -> usize {
        self.unresolved_cleanup
    }
    /// Actual discovery completeness.
    pub fn collection_complete(&self) -> bool {
        self.collection_complete
    }
    /// Whether a cooperative stop was observed.
    pub fn interrupted(&self) -> bool {
        self.interrupted
    }
    /// Whole-run failure independent of item failures and transport.
    pub fn run_error(&self) -> Option<&OperationFailure> {
        self.run_error.as_ref()
    }
    /// Unsupported save folders that blocked missing destinations at admission.
    pub fn folder_refusals(&self) -> &[FolderRefusal] {
        &self.folder_refusals
    }
    /// Additional root loss observed independently of the primary run failure.
    pub fn additional_folder_loss(&self) -> Option<&OperationFailure> {
        self.additional_folder_loss.as_ref()
    }
    pub(super) fn observe_folder_loss(&mut self, error: OperationFailure) {
        if let Some(previous) = &self.run_error {
            if previous.is_lost_source_folder() != error.is_lost_source_folder()
                || previous.is_lost_save_folder() != error.is_lost_save_folder()
            {
                self.additional_folder_loss.get_or_insert(error);
            }
        } else {
            self.run_error = Some(error);
        }
    }
    /// Earliest save-folder loss observed at item completion or settlement.
    pub fn save_folder_loss(&self) -> Option<&OperationFailure> {
        self.run_error
            .iter()
            .chain(&self.additional_folder_loss)
            .find(|error| error.is_lost_save_folder())
    }
    /// Actual delivery failure, even when no summary could be accepted.
    pub fn delivery_failure(&self) -> Option<&DeliveryFailure> {
        self.delivery_failure.as_ref()
    }
    /// Semantic result at this observation, including any known delivery failure.
    pub fn result(&self) -> RunResult {
        if self.interrupted {
            RunResult::Interrupted
        } else if self.total == 0
            || self.counts.refused > 0
            || self.counts.failed > 0
            || self.counts.uncertain > 0
            || !self.folder_refusals.is_empty()
            || self.run_error.is_some()
            || self.delivery_failure.is_some()
        {
            RunResult::Failure
        } else {
            RunResult::Success
        }
    }
}
/// Borrowed typed frontend event; serialization and process channels are adapters.
#[derive(Debug)]
pub enum Event<'a> {
    /// Discovery/admission facts.
    Start(&'a RunStart),
    /// One terminal item.
    Item(&'a ItemEvent<'a>),
    /// Final outcome before checking the summary delivery itself.
    Summary(&'a RunOutcome),
}
/// Checked frontend delivery; failure stops subsequent work and emission.
pub trait EventSink {
    /// Deliver the whole typed event or return the actual output failure.
    fn emit(&mut self, event: Event<'_>) -> io::Result<()>;

    /// Notify an in-process consumer when work begins on a known create position.
    fn copying(&mut self, _index: usize) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn success() -> SyncReceipt {
        SyncReceipt {
            method: crate::fs::SyncMethod::Fsync,
            state: crate::fs::SyncState::Succeeded,
            native_code: None,
        }
    }
    fn complete_namespace() -> NamespaceObservation {
        NamespaceObservation {
            receipt: Some(success()),
            required_edges: 1,
            completed_edges: 1,
            failed_edge_index: None,
        }
    }
    fn cleanup() -> CleanupReceipt {
        CleanupReceipt {
            state: crate::fs::CleanupState::Complete,
            residual_name: None,
            native_code: None,
        }
    }
    fn published() -> PublishedCopy {
        PublishedCopy::observed(
            Some(Identity::Posix {
                device: 1,
                inode: 2,
            }),
            AddressState::Verified,
            Some(success()),
            complete_namespace(),
            cleanup(),
        )
    }
    #[test]
    fn publication_evidence_cannot_qualify_created_with_missing_or_failed_requirements() {
        assert!(CreatedCopy::qualify(published()).is_ok());
        let mut missing_identity = published();
        missing_identity.identity = None;
        assert!(CreatedCopy::qualify(missing_identity).is_err());
        let mut zero_edges = published();
        zero_edges.namespace_sync.required_edges = 0;
        zero_edges.namespace_sync.completed_edges = 0;
        assert!(CreatedCopy::qualify(zero_edges).is_err());
        for missing in 0..6 {
            let mut publication = published();
            match missing {
                0 => publication.address = AddressState::Unknown,
                1 => publication.file_sync = None,
                2 => publication.namespace_sync.completed_edges = 0,
                3 => publication.namespace_sync.receipt = None,
                4 => publication.cleanup.state = crate::fs::CleanupState::Residual,
                _ => publication.cleanup.native_code = Some(5),
            }
            assert!(CreatedCopy::qualify(publication).is_err());
        }
        for state in [
            crate::fs::SyncState::Failed,
            crate::fs::SyncState::Unsupported,
        ] {
            let mut publication = published();
            publication.file_sync = Some(SyncReceipt { state, ..success() });
            assert!(CreatedCopy::qualify(publication).is_err());
            let mut publication = published();
            publication.namespace_sync.receipt = Some(SyncReceipt { state, ..success() });
            assert!(CreatedCopy::qualify(publication).is_err());
        }
        let mut publication = published();
        publication.namespace_sync.required_edges = 514;
        publication.namespace_sync.completed_edges = 514;
        assert!(CreatedCopy::qualify(publication).is_err());
    }

    #[test]
    fn publication_qualifies_when_namespace_flush_is_unavailable() {
        let mut publication = published();
        let unsupported = SyncReceipt {
            method: crate::SyncMethod::FlushFileBuffers,
            state: crate::SyncState::Unsupported,
            native_code: Some(1),
        };
        publication.namespace_sync.receipt = Some(unsupported);
        assert!(CreatedCopy::qualify(publication).is_ok());

        let mut publication = published();
        publication.namespace_sync.receipt = Some(SyncReceipt {
            state: crate::SyncState::Failed,
            native_code: Some(5),
            ..unsupported
        });
        assert!(CreatedCopy::qualify(publication).is_err());
    }
    #[test]
    fn existing_copy_requires_identity_stable_equal_bytes_and_a_verified_address() {
        let observed = ExistingObservation {
            identity: Some(Identity::Posix {
                device: 1,
                inode: 2,
            }),
            bytes_equal: Some(true),
            stable: true,
            address: AddressState::Verified,
            file_sync: None,
            namespace_sync: NamespaceObservation::unattempted(),
        };
        assert!(ExistingCopy::qualify(observed.clone()).is_ok());
        for missing in 0..9 {
            let mut copy = observed.clone();
            match missing {
                0 => copy.bytes_equal = None,
                1 => copy.stable = false,
                2 => copy.address = AddressState::NotChecked,
                3 => copy.file_sync = Some(success()),
                4 => copy.namespace_sync.failed_edge_index = Some(0),
                5 => copy.namespace_sync.required_edges = 1,
                6 => copy.identity = None,
                7 => copy.bytes_equal = Some(false),
                _ => {
                    copy.namespace_sync.required_edges = 514;
                    copy.namespace_sync.completed_edges = 514;
                }
            }
            assert!(ExistingCopy::qualify(copy).is_err());
        }
        for state in [
            crate::fs::SyncState::Failed,
            crate::fs::SyncState::Unsupported,
        ] {
            let mut copy = observed.clone();
            copy.file_sync = Some(SyncReceipt { state, ..success() });
            assert!(ExistingCopy::qualify(copy).is_err());
            let mut copy = observed.clone();
            copy.namespace_sync.receipt = Some(SyncReceipt { state, ..success() });
            assert!(ExistingCopy::qualify(copy).is_err());
        }
    }

    #[test]
    fn successful_state_does_not_qualify_invalid_fallback_receipts() {
        for namespace in [false, true] {
            let bad = SyncReceipt {
                method: crate::SyncMethod::FsyncFullfsyncUnsupported,
                state: crate::SyncState::Succeeded,
                native_code: Some(5),
            };
            let mut publication = published();
            if namespace {
                publication.namespace_sync.receipt = Some(bad);
            } else {
                publication.file_sync = Some(bad);
            }
            assert!(CreatedCopy::qualify(publication).is_err());
            let mut existing = ExistingObservation {
                identity: published().identity(),
                bytes_equal: Some(true),
                stable: true,
                address: AddressState::Verified,
                file_sync: Some(success()),
                namespace_sync: complete_namespace(),
            };
            if namespace {
                existing.namespace_sync.receipt = Some(bad);
            } else {
                existing.file_sync = Some(bad);
            }
            assert!(ExistingCopy::qualify(existing).is_err());
        }
    }

    #[test]
    fn complete_cleanup_with_a_residual_name_cannot_qualify_publication() {
        let mut publication = published();
        publication.cleanup.residual_name = Some("owned-stage".into());
        assert!(CreatedCopy::qualify(publication).is_err());
    }
}
