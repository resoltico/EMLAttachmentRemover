//! Retained native event facts and their interpretation, independent of a renderer.
use crate::{
    ItemEvent, ItemOutcome, OperationFailure, RemovedPart, RunOutcome, RunStart,
    catalog::{self, Outcome, OutcomeFacts},
};
use std::path::{Path, PathBuf};

/// One settled item without borrowed message bytes or filesystem handles.
#[derive(Clone, Debug)]
pub struct SettledItem {
    /// Position in the discovered inventory, not emission order.
    pub index: usize,
    /// Native source operand, never reconstructed from display text.
    pub source: PathBuf,
    /// Intended native destination, independent of publication.
    pub destination: Option<PathBuf>,
    /// Independent outcome and receipt observations.
    pub facts: OutcomeFacts,
    /// Fully admitted removal metadata in source order.
    pub removed: Vec<RemovedPart>,
    /// Exact count, independent of bounded detail.
    pub removal_count: usize,
    /// Exact bytes in removed entities, when established.
    pub removed_bytes: Option<u64>,
    /// Original size when metadata was established.
    pub source_bytes: Option<u64>,
    /// Candidate size when metadata was established.
    pub copy_bytes: Option<u64>,
    /// Observed bounded retention facts.
    pub retention: Option<crate::Retention>,
    /// Bounded kept-part detail, independently of total count.
    pub kept: Vec<crate::KeptPart>,
    /// Total attachment-like parts retained, including omitted detail.
    pub kept_count: usize,
    /// Attachments-kept warning for protected content.
    pub attachments_kept: bool,
    /// Information about the note in a prepared copy.
    pub note: Option<crate::NoteFacts>,
    /// Actual operation failure, including its native cause.
    pub failure: Option<OperationFailure>,
    /// MIME section named by the failure, if any.
    pub section: Option<String>,
}
impl From<&ItemEvent<'_>> for SettledItem {
    fn from(item: &ItemEvent<'_>) -> Self {
        let metadata = item.result.metadata();
        let (failure, section) = match &item.result {
            ItemOutcome::Failed(f)
            | ItemOutcome::Refused(f)
            | ItemOutcome::Stopped(f)
            | ItemOutcome::Uncertain(f) => {
                (Some(f.error().clone()), f.section().map(str::to_owned))
            }
            _ => (None, None),
        };
        Self {
            index: item.index,
            source: item.source.native.to_owned(),
            destination: item.destination.map(|p| p.native.to_owned()),
            facts: OutcomeFacts::from(&item.result),
            removed: metadata.map_or_else(Vec::new, |m| m.removed.to_vec()),
            removal_count: metadata.map_or(0, |m| m.removal_count()),
            removed_bytes: metadata.map(|m| m.removed_bytes()),
            source_bytes: item.result.source_bytes(),
            copy_bytes: metadata.map(|m| m.copy_bytes),
            retention: item.result.retention(),
            kept: item.result.kept().to_vec(),
            kept_count: item.result.kept_count(),
            attachments_kept: item.result.attachments_kept(),
            note: metadata.map(|value| value.note),
            failure,
            section,
        }
    }
}
impl SettledItem {
    /// Counts are known only for an item with admitted metadata.
    pub fn removals(&self) -> Option<catalog::Removals> {
        self.source_bytes.map(|_| catalog::Removals {
            attachments: self.removal_count,
        })
    }
    /// Canonical interpretation of this item and its removal metadata.
    pub fn outcome(&self) -> Outcome {
        Outcome::from(&self.facts)
    }
    /// Whether the item should appear under problems.
    pub fn is_problem(&self) -> bool {
        self.attachments_kept || self.outcome().severity().is_problem()
    }
    /// Candidate size minus original size, independent of publication.
    pub fn size_change_bytes(&self) -> Option<i64> {
        Some(self.copy_bytes? as i64 - self.source_bytes? as i64)
    }
    /// Candidate reduction, not space freed or proof that a copy exists.
    pub fn copy_size_reduction(&self) -> Option<u64> {
        self.source_bytes?.checked_sub(self.copy_bytes?)
    }
    /// Earlier independent receipts permit navigation, without current requalification.
    pub fn reveal_path(&self) -> Option<&Path> {
        let f = &self.facts;
        let qualified = crate::qualification::publication(
            f.publication,
            f.candidate_identity_known,
            f.address,
            f.file_sync,
            f.namespace_sync,
            &f.cleanup,
        ) || f.existing.as_ref().is_some_and(|e| {
            crate::qualification::existing(
                e.identity_known,
                e.bytes_equal,
                e.stable,
                e.address,
                e.file_sync,
                e.namespace_sync,
            )
        });
        self.destination
            .as_deref()
            .filter(|p| qualified && p.is_absolute())
    }
}
impl crate::KnownSource {
    /// An inventory placeholder with no observed message, effect or failure.
    pub fn unobserved(&self) -> SettledItem {
        SettledItem {
            index: self.index,
            source: self.native.clone(),
            destination: None,
            facts: OutcomeFacts {
                result: catalog::ResultKind::Unobserved,
                plan: None,
                publication: catalog::Publication::NotPublished,
                address: crate::AddressState::NotChecked,
                candidate_identity_known: false,
                final_readback: None,
                file_sync: None,
                namespace_sync: crate::NamespaceObservation::unattempted(),
                cleanup: crate::CleanupReceipt {
                    state: crate::CleanupState::NotNeeded,
                    residual_name: None,
                    native_code: None,
                },
                existing: None,
                error: None,
            },
            removed: Vec::new(),
            removal_count: 0,
            removed_bytes: None,
            source_bytes: None,
            copy_bytes: None,
            retention: None,
            kept: Vec::new(),
            kept_count: 0,
            attachments_kept: false,
            note: None,
            failure: None,
            section: None,
        }
    }
}

impl RunStart {
    /// Human inventory or refusal label, without claiming a partial prefix is complete.
    pub fn inventory_label(&self) -> String {
        self.run_error
            .as_ref()
            .and_then(OperationFailure::refusal_headline)
            .unwrap_or_else(|| catalog::selection_inventory(self.selected_paths, self.email_count))
    }

    /// Unreported discovered positions after an incomplete settled run.
    /// A summary owns remaining-work counts whenever one exists.
    pub fn unreported_item_count(
        &self,
        reported: usize,
        summary: Option<&RunOutcome>,
        settled: bool,
    ) -> Option<usize> {
        if !settled || summary.is_some() {
            return None;
        }
        self.total.checked_sub(reported)
    }
}
impl RunOutcome {
    /// Whether all discovered work is accounted for without delivery uncertainty.
    pub fn results_cover_inventory(&self) -> bool {
        self.delivery_failure().is_none()
            && catalog::results_cover_inventory(
                self.collection_complete(),
                self.interrupted(),
                self.counts().not_processed(),
                self.run_error().map(OperationFailure::code),
            )
    }
}

/// Observed preparation facts for offering the create capability.
pub enum CopyPreview<'a> {
    /// No preview has settled yet.
    Pending(Option<&'a RunStart>),
    /// Outcomes available from the settled preview.
    Settled(&'a [SettledItem], Option<&'a RunOutcome>),
    /// Retry a cooperatively stopped create.
    Retry,
    /// The adapter has no current preview or retry to offer.
    Inactive,
}

/// Decision for offering create. Actual execution must independently admit the
/// current request and verify the native bindings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyAvailability {
    /// Offer create with the selected inputs.
    Available,
    /// There are no selected inputs.
    NoSelection,
    /// A core observation proved that the requested save folder is unavailable.
    SaveFolderUnavailable,
    /// An explicit save folder needs its first observation.
    AwaitingSaveFolder,
    /// The preview established a blocking failure.
    BlockedPreview,
    /// The settled preview has no actionable items.
    NoActionableItems,
    /// No preview or retry is available.
    Inactive,
}

impl CopyPreview<'_> {
    /// Decide from observed facts without performing filesystem operations.
    pub fn availability(
        self,
        selected: bool,
        explicit_output: bool,
        start: Option<&RunStart>,
        failure: Option<&OperationFailure>,
    ) -> CopyAvailability {
        use CopyAvailability::*;
        if !selected {
            return NoSelection;
        }
        // Continue makes a fresh admission attempt. A folder observed lost
        // during the earlier run may already be available again.
        let historical_loss = matches!(self, Self::Retry)
            && failure.is_some_and(OperationFailure::is_lost_save_folder);
        if save_folder_unavailable(start, failure.filter(|_| !historical_loss)) {
            return SaveFolderUnavailable;
        }
        match self {
            Self::Retry => Available,
            Self::Pending(None) if explicit_output => AwaitingSaveFolder,
            Self::Pending(start) => {
                if catalog::blocks_copy(
                    start
                        .and_then(|s| s.run_error.as_ref())
                        .map(OperationFailure::code),
                ) {
                    BlockedPreview
                } else {
                    Available
                }
            }
            Self::Settled(items, summary) => {
                let error = summary
                    .and_then(RunOutcome::run_error)
                    .map(OperationFailure::code);
                if catalog::blocks_copy(error) {
                    BlockedPreview
                } else if catalog::can_offer_copy(items.iter().map(SettledItem::outcome), error) {
                    Available
                } else {
                    NoActionableItems
                }
            }
            Self::Inactive => Inactive,
        }
    }
}

/// Save-folder availability reported by core, independent of screen state.
pub fn save_folder_unavailable(
    start: Option<&RunStart>,
    failure: Option<&OperationFailure>,
) -> bool {
    start.is_some_and(|start| start.output_unavailable)
        || failure.is_some_and(OperationFailure::is_save_folder_unavailable)
}
