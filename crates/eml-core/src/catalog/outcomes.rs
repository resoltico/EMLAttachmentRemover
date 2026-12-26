//! Human-facing explanations shared by the CLI and desktop, outside wire facts.

/// Batch promise shared by human interfaces.
pub const ORIGINALS_UNCHANGED: &str = "Your originals are not changed.";

/// Label for a qualified receipt carried over while retrying.
pub const EARLIER_COPY: &str = "Copy from earlier attempt";
/// Provenance of an earlier receipt while the current attempt is pending.
pub const EARLIER_COPY_DETAIL: &str =
    "The earlier attempt verified this copy. The current attempt has not settled.";
/// Describe details intentionally omitted from the bounded report.
pub fn omitted_removal_detail(count: usize) -> String {
    format!("Details omitted for {}.", attachment_count(count))
}

/// Explain the bounded facts established by the shallow inspection.
pub fn retention_notices(retention: crate::Retention) -> impl Iterator<Item = &'static str> {
    [
        (retention.opaque_root, "This email has no separately removable attachments. It was left as it is."),
        (retention.opaque_compounds > 0, "Some parts contain other parts, such as a forwarded email. They were kept whole without searching them for attachments."),
        (retention.possible_resources > 0, "Possible embedded resources were kept because they have a Content-ID or Content-Location field."),
        (retention.unknown_dispositions > 0, "Parts with unrecognized dispositions were kept."),
        (retention.filename_only > 0, "Named parts without an attachment disposition were kept."),
    ].into_iter().filter_map(|(present, notice)| present.then_some(notice))
}
/// A partial inventory does not establish an I/O failure or a complete email count.
pub const COLLECTION_INCOMPLETE_NOTICE: &str = "Selection checking did not complete";

/// Terminal result category supplied by the producer, not a capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    /// A known inventory entry without a terminal observation.
    Unobserved,
    /// Work started but completion could not establish a current result.
    Uncertain,
    /// Successful shallow inspection with no supported removals.
    NoChange,
    /// Producer reports complete new-copy qualification.
    Created,
    /// Producer reports complete existing-copy qualification.
    Existing,
    /// Read-only preparation.
    Planned,
    /// A requirement failed.
    Failed,
}
/// Observed publication edge, independent of requested destination spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publication {
    /// No new copy was published.
    NotPublished,
    /// A complete new copy was published.
    Published,
    /// A complete copy might exist.
    Unknown,
}
/// Complete display-safe existing-copy observations.
#[derive(Clone, Debug)]
pub struct ExistingFacts {
    /// A native file identity was established.
    pub identity_known: bool,
    /// Complete comparison result, if attempted.
    pub bytes_equal: Option<bool>,
    /// Before/after signature and binding were unchanged.
    pub stable: bool,
    /// Requested address observation.
    pub address: crate::AddressState,
    /// Actual file synchronization.
    pub file_sync: Option<crate::SyncReceipt>,
    /// Actual namespace synchronization, including edge accounting.
    pub namespace_sync: crate::NamespaceObservation,
}
/// Observed facts for interpretation and report validation; construction grants no I/O authority.
#[derive(Clone, Debug)]
pub struct OutcomeFacts {
    /// Producer's result category.
    pub result: ResultKind,
    /// Exact read-only action, absent outside planning.
    pub plan: Option<crate::PlanAction>,
    /// Independently observed edge effect.
    pub publication: Publication,
    /// Requested address observation.
    pub address: crate::AddressState,
    /// Held candidate/publication identity was established.
    pub candidate_identity_known: bool,
    /// Exact final readback when explicitly supplied by a producer.
    pub final_readback: Option<bool>,
    /// Actual candidate file synchronization.
    pub file_sync: Option<crate::SyncReceipt>,
    /// Actual namespace synchronization, including edge accounting.
    pub namespace_sync: crate::NamespaceObservation,
    /// Complete native cleanup observation; names are display data only.
    pub cleanup: crate::CleanupReceipt,
    /// Existing-copy observations independent of new publication.
    pub existing: Option<ExistingFacts>,
    /// Known diagnostic category. Unknown transport codes remain unknown.
    pub error: Option<crate::ErrorCode>,
}
/// A deliberate per-item stop, independent of run-wide interruption and side effects.
pub fn explicitly_interrupted(facts: &OutcomeFacts) -> bool {
    facts.result == ResultKind::Failed && facts.error == Some(crate::ErrorCode::Interrupted)
}
/// Conservative semantic result shared by renderers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeaningKind {
    /// Successful shallow inspection with no supported removals.
    NoChange,
    /// A new candidate is prepared only.
    Prepared,
    /// An existing candidate remains to be qualified.
    Comparison,
    /// A new copy passed all qualification requirements.
    Created,
    /// Existing matching bytes passed all qualification requirements.
    ExistingVerified,
    /// Complete publication occurred but qualification failed.
    PublishedIncomplete,
    /// Existing bytes match but qualification failed.
    ExistingMatched,
    /// A complete copy may exist.
    PublicationUncertain,
    /// Failure before new publication.
    NotPublished,
    /// Missing or contradictory facts cannot establish an outcome.
    Unestablished,
}
/// Display prominence; never influences execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// Qualified success.
    Success,
    /// No action needed.
    Neutral,
    /// Work awaits execution.
    Pending,
    /// Actionable information that does not make the run fail.
    Warning,
    /// A required operation failed.
    Failure,
    /// Qualification or certainty is incomplete.
    Attention,
}
impl Severity {
    /// Whether this prominence belongs in the shared problem count/filter.
    pub const fn is_problem(self) -> bool {
        matches!(self, Self::Attention | Self::Failure | Self::Warning)
    }
}
/// Meaning of removal metadata for these exact accepted facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalMode {
    /// Candidate decisions, not realized deletion.
    Selected,
    /// Removed from an observed published copy.
    Removed,
    /// Verified absent from existing matching bytes.
    Absent,
}
/// Simultaneous consequences; one primary failure cannot erase cleanup facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consequence {
    /// The save folder must bind before native copy names can be checked.
    DestinationQualificationDeferred,
    /// Complete publication is known, qualification is incomplete.
    Published,
    /// Missing receipt or ambiguous edge requires inspection.
    PublicationUnknown,
    /// No new copy was published.
    NoPublication,
    /// Matching bytes were observed without verifying the copy at the requested path.
    ExistingUnqualified,
    /// Requested address is not verified.
    AddressUnqualified,
    /// Required durability operations did not qualify.
    DurabilityUnqualified,
    /// An owned temporary resource remains.
    ResidualCleanup,
    /// Cleanup could not be established.
    UnknownCleanup,
    /// Cleanup completed while retaining a native failure observation.
    CleanupCompletedWithError,
}
impl Consequence {
    /// Canonical explanation and next action, without interpolated paths.
    pub const fn text(self) -> &'static str {
        match self {
            Self::DestinationQualificationDeferred => {
                "The save folder needs to be available before its copy names can be checked."
            }
            Self::Published => {
                "The copy was written, but saving it to disk couldn’t be confirmed. Check the copy before running again."
            }
            Self::PublicationUnknown => {
                "A copy may have been written. Check the destination before running again."
            }
            Self::NoPublication => "No new copy was written.",
            Self::ExistingUnqualified => {
                "The bytes matched during comparison, but the copy at the requested path couldn’t be verified."
            }
            Self::AddressUnqualified => "The destination folder couldn’t be confirmed.",
            Self::DurabilityUnqualified => "Saving to disk couldn’t be confirmed.",
            Self::ResidualCleanup => {
                "A temporary file was left behind. Its name is in the details."
            }
            Self::UnknownCleanup => {
                "Removing a temporary file couldn’t be confirmed. See the details."
            }
            Self::CleanupCompletedWithError => {
                "A temporary file was removed, but the system reported an error. See the details."
            }
        }
    }
}
/// Single shared interpretation; raw facts remain available in technical reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutcomeMeaning {
    /// Conservative semantic category.
    pub kind: MeaningKind,
    /// Removal/stale-field heading mode.
    pub removal_mode: RemovalMode,
    /// At most eight simultaneous consequences, in stable display order.
    pub consequences: Vec<Consequence>,
}
/// Classify accepted display facts without granting any filesystem capability.
pub fn classify(f: &OutcomeFacts) -> OutcomeMeaning {
    use crate::{AddressState, CleanupState, PlanAction};
    let cleanup_ok = f.cleanup.succeeded();
    let existing_matches = f
        .existing
        .as_ref()
        .is_some_and(|e| e.bytes_equal == Some(true));
    let new_qualified = crate::qualification::publication(
        f.publication,
        f.candidate_identity_known,
        f.address,
        f.file_sync,
        f.namespace_sync,
        &f.cleanup,
    ) && f.final_readback == Some(true);
    let existing_qualified = f.existing.as_ref().is_some_and(|e| {
        crate::qualification::existing(
            e.identity_known,
            e.bytes_equal,
            e.stable,
            e.address,
            e.file_sync,
            e.namespace_sync,
        )
    });
    let kind = match f.result {
        ResultKind::NoChange
            if f.plan.is_none()
                && f.publication == Publication::NotPublished
                && f.address == AddressState::NotChecked
                && !f.candidate_identity_known
                && f.final_readback.is_none()
                && f.existing.is_none()
                && f.error.is_none()
                && f.cleanup.state == CleanupState::NotNeeded
                && cleanup_ok
                && f.file_sync.is_none()
                && f.namespace_sync.is_unattempted() =>
        {
            MeaningKind::NoChange
        }
        ResultKind::Planned
            if f.publication == Publication::NotPublished
                && f.error.is_none()
                && cleanup_ok
                && f.file_sync.is_none()
                && f.namespace_sync.is_unattempted() =>
        {
            match f.plan {
                Some(PlanAction::Create | PlanAction::DeferredDestination)
                    if f.existing.is_none() =>
                {
                    MeaningKind::Prepared
                }
                Some(PlanAction::VerifyExisting)
                    if f.existing.as_ref().is_some_and(|e| {
                        e.identity_known
                            && e.bytes_equal == Some(true)
                            && e.stable
                            && e.file_sync.is_none()
                            && e.namespace_sync.is_unattempted()
                    }) =>
                {
                    MeaningKind::Comparison
                }
                _ => MeaningKind::Unestablished,
            }
        }
        ResultKind::Created
            if f.plan.is_none() && f.error.is_none() && new_qualified && f.existing.is_none() =>
        {
            MeaningKind::Created
        }
        ResultKind::Existing
            if f.plan.is_none()
                && f.publication == Publication::NotPublished
                && f.error.is_none()
                && existing_qualified
                && cleanup_ok =>
        {
            MeaningKind::ExistingVerified
        }
        ResultKind::Failed if f.plan.is_none() => match f.publication {
            Publication::Published => MeaningKind::PublishedIncomplete,
            Publication::Unknown => MeaningKind::PublicationUncertain,
            Publication::NotPublished if existing_matches => MeaningKind::ExistingMatched,
            Publication::NotPublished => MeaningKind::NotPublished,
        },
        _ => MeaningKind::Unestablished,
    };
    let removal_mode = match kind {
        MeaningKind::Created | MeaningKind::PublishedIncomplete => RemovalMode::Removed,
        MeaningKind::ExistingVerified => RemovalMode::Absent,
        _ => RemovalMode::Selected,
    };
    let mut consequences = Vec::new();
    if kind == MeaningKind::Prepared && f.plan == Some(PlanAction::DeferredDestination) {
        consequences.push(Consequence::DestinationQualificationDeferred);
    }
    match kind {
        MeaningKind::PublishedIncomplete => consequences.push(Consequence::Published),
        MeaningKind::PublicationUncertain => consequences.push(Consequence::PublicationUnknown),
        MeaningKind::ExistingMatched => {
            consequences.extend([Consequence::NoPublication, Consequence::ExistingUnqualified])
        }
        MeaningKind::Unestablished => match f.publication {
            Publication::Published => consequences.push(Consequence::Published),
            Publication::Unknown => consequences.push(Consequence::PublicationUnknown),
            Publication::NotPublished => {}
        },
        _ => {}
    }
    if matches!(
        kind,
        MeaningKind::PublishedIncomplete | MeaningKind::PublicationUncertain
    ) {
        if f.address != AddressState::Verified {
            consequences.push(Consequence::AddressUnqualified);
        }
        if !crate::qualification::synchronized(f.file_sync, f.namespace_sync) {
            consequences.push(Consequence::DurabilityUnqualified);
        }
    }
    match f.cleanup.state {
        CleanupState::Residual => consequences.push(Consequence::ResidualCleanup),
        CleanupState::Complete
            if f.cleanup.native_code.is_some() && f.cleanup.residual_name.is_none() =>
        {
            consequences.push(Consequence::CleanupCompletedWithError);
        }
        _ if !cleanup_ok => consequences.push(Consequence::UnknownCleanup),
        _ => {}
    }
    OutcomeMeaning {
        kind,
        removal_mode,
        consequences,
    }
}

impl From<&crate::ExistingObservation> for ExistingFacts {
    fn from(value: &crate::ExistingObservation) -> Self {
        Self {
            identity_known: value.identity.is_some(),
            bytes_equal: value.bytes_equal,
            stable: value.stable,
            address: value.address,
            file_sync: value.file_sync,
            namespace_sync: value.namespace_sync,
        }
    }
}
impl From<&crate::ItemOutcome<'_>> for OutcomeFacts {
    fn from(result: &crate::ItemOutcome<'_>) -> Self {
        use crate::{CleanupReceipt, CleanupState, FailureEffect, ItemOutcome};
        let mut facts = Self {
            result: ResultKind::Failed,
            plan: None,
            publication: Publication::NotPublished,
            address: crate::AddressState::NotChecked,
            candidate_identity_known: false,
            final_readback: None,
            file_sync: None,
            namespace_sync: crate::NamespaceObservation::unattempted(),
            cleanup: CleanupReceipt {
                state: CleanupState::NotNeeded,
                residual_name: None,
                native_code: None,
            },
            existing: None,
            error: None,
        };
        match result {
            ItemOutcome::NoChange(_) => facts.result = ResultKind::NoChange,
            ItemOutcome::Created(copy, _) => {
                facts.result = ResultKind::Created;
                facts.set_published(copy.publication());
                // This private success value follows the publisher's exact
                // readback; a mere failed publication never supplies this fact.
                facts.final_readback = Some(true);
            }
            ItemOutcome::Verified(copy, _) => {
                facts.result = ResultKind::Existing;
                facts.existing = Some(copy.observation().into());
            }
            ItemOutcome::Planned(plan) => {
                facts.result = ResultKind::Planned;
                facts.plan = Some(plan.action());
                facts.existing = plan.existing().map(Into::into);
            }
            ItemOutcome::Failed(failure)
            | ItemOutcome::Refused(failure)
            | ItemOutcome::Stopped(failure)
            | ItemOutcome::Uncertain(failure) => {
                if failure.uncertain() {
                    facts.result = ResultKind::Uncertain;
                }
                facts.error = Some(failure.error().code());
                facts.existing = failure.existing().map(Into::into);
                match failure.effect() {
                    FailureEffect::Published(copy) => facts.set_published(copy),
                    FailureEffect::NotPublished {
                        candidate_identity,
                        address,
                        file_sync,
                        namespace_sync,
                        cleanup,
                    } => {
                        facts.candidate_identity_known = candidate_identity.is_some();
                        facts.address = *address;
                        facts.file_sync = *file_sync;
                        facts.namespace_sync = *namespace_sync;
                        facts.cleanup = cleanup.clone();
                    }
                    FailureEffect::Unknown(copy) => {
                        facts.publication = Publication::Unknown;
                        facts.candidate_identity_known = copy.candidate_identity().is_some();
                        facts.address = copy.address();
                        facts.file_sync = copy.file_sync();
                        facts.namespace_sync = copy.namespace_sync();
                        facts.cleanup = copy.cleanup().clone();
                    }
                }
            }
        };
        facts
    }
}
impl OutcomeFacts {
    fn set_published(&mut self, copy: &crate::PublishedCopy) {
        self.publication = Publication::Published;
        self.candidate_identity_known = true;
        self.address = copy.address();
        self.file_sync = copy.file_sync();
        self.namespace_sync = copy.namespace_sync();
        self.cleanup = copy.cleanup().clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AddressState, CleanupReceipt, CleanupState, NamespaceObservation, PlanAction, SyncMethod,
        SyncReceipt, SyncState,
    };
    #[test]
    fn failure_context_controls_labels_and_run_verdicts() {
        use crate::{AdmissionLimit, ErrorCode, ErrorPhase, MimeBound, OperationFailure, Refusal};
        use std::path::PathBuf;

        let failed = |code| OperationFailure::new(code, ErrorPhase::Read, "Synthetic read failure");
        let malformed = OperationFailure::new(
            ErrorCode::Malformed,
            ErrorPhase::Prepare,
            "Synthetic MIME refusal",
        )
        .for_message(Refusal::Malformed);
        assert_eq!(malformed.label(), "Damaged email");
        assert_eq!(
            malformed.explanation(),
            "This email’s structure is damaged or incomplete. No copy was made."
        );
        let limit = OperationFailure::new(
            ErrorCode::LimitExceeded,
            ErrorPhase::Prepare,
            "Synthetic MIME refusal",
        )
        .for_message(Refusal::LimitExceeded(AdmissionLimit::Source(
            MimeBound::Parts,
        )));
        assert!(limit.explanation().contains("10,000 inspected parts"));
        assert!(
            limit
                .in_mime_section(Some("2".into()))
                .explanation()
                .starts_with("The refusal concerns MIME part 2.")
        );

        let discovery = failed(ErrorCode::BindFailed).at_discovery(PathBuf::from("folder"));
        assert_eq!(discovery.label(), "Discovery incomplete");
        assert!(discovery.explanation().contains("The total is incomplete."));
        assert!(
            !failed(ErrorCode::BindFailed)
                .explanation()
                .contains("The total is incomplete.")
        );
        assert_eq!(
            Outcome::NeedsChecking.label_for(Some(&discovery)),
            "Saved, needs checking"
        );
        let save = failed(ErrorCode::ReadFailed).for_lost_save_folder("save".into());
        assert_eq!(
            Outcome::NeedsChecking.label_for(Some(&save)),
            "Save folder unavailable"
        );
        let source = failed(ErrorCode::ReadFailed).for_lost_source_folder("source".into());
        let totals = BatchTotals::from(
            [(
                Some(Outcome::Failed(ErrorCode::ReadFailed)),
                Removals::default(),
            )],
            0,
        );
        let mode = HeadlineMode::Done {
            incomplete_create: false,
        };
        assert!(totals.headline(mode).has_problem);
        for outcome in [Outcome::Unknown, Outcome::NeedsChecking] {
            assert!(
                BatchTotals::from([(Some(outcome), Removals::default())], 0)
                    .headline(mode)
                    .has_problem
            );
        }
        for (error, expected) in [
            (source, "Source folder unavailable"),
            (save, "Save folder unavailable"),
        ] {
            assert_eq!(totals.run_headline(mode, Some(&error)).verdict, expected);
        }
    }

    #[test]
    fn inventory_refusal_uses_the_limit_instead_of_the_known_prefix() {
        let mut start = crate::RunStart {
            known: Default::default(),
            skipped: Default::default(),
            run_error: None,
            output_unavailable: false,
            check: true,
            total: 3,
            selected_paths: 3,
            email_count: 3,
            collection_complete: false,
        };
        assert_eq!(start.inventory_label(), "3 emails");
        start.run_error = Some(crate::OperationFailure::item_limit());
        assert_eq!(start.inventory_label(), "Selection too large");
        assert_eq!(too_many_emails(), "Too many emails (more than 32,768)");
    }

    #[test]
    fn unrelated_native_codes_keep_generic_save_guidance() {
        use std::io::{Error, ErrorKind};
        assert_eq!(write_cause(&Error::from(ErrorKind::NotFound)), None);
        assert_eq!(
            write_cause(&Error::from(ErrorKind::ReadOnlyFilesystem)),
            Some("The save folder is on a read-only disk.")
        );
        assert_eq!(windows_write_cause(19), (false, true, false));
        assert_eq!(windows_write_cause(5), (false, false, true));
        assert_eq!(windows_write_cause(112), (true, false, false));
        assert_eq!(windows_write_cause(2), (false, false, false));
        assert_eq!(
            write_cause(&Error::from(ErrorKind::PermissionDenied)),
            Some("You don’t have permission to save in this folder.")
        );
    }
    fn facts() -> OutcomeFacts {
        let synced = SyncReceipt {
            method: SyncMethod::Fsync,
            state: SyncState::Succeeded,
            native_code: None,
        };
        OutcomeFacts {
            result: ResultKind::Created,
            plan: None,
            publication: Publication::Published,
            address: AddressState::Verified,
            candidate_identity_known: true,
            final_readback: Some(true),
            file_sync: Some(synced),
            namespace_sync: NamespaceObservation {
                receipt: Some(synced),
                required_edges: 1,
                completed_edges: 1,
                failed_edge_index: None,
            },
            cleanup: CleanupReceipt {
                state: CleanupState::Complete,
                residual_name: None,
                native_code: None,
            },
            existing: None,
            error: None,
        }
    }
    #[test]
    fn explicit_stop_requires_both_failed_result_and_typed_interrupted_error() {
        let mut f = facts();
        for result in [
            ResultKind::Created,
            ResultKind::Existing,
            ResultKind::Planned,
            ResultKind::Failed,
        ] {
            for error in [
                None,
                Some(crate::ErrorCode::Interrupted),
                Some(crate::ErrorCode::Malformed),
                Some(crate::ErrorCode::FileSyncFailed),
            ] {
                f.result = result;
                f.error = error;
                assert_eq!(
                    explicitly_interrupted(&f),
                    result == ResultKind::Failed && error == Some(crate::ErrorCode::Interrupted)
                );
            }
        }
    }
    #[test]
    fn missing_or_contradictory_success_facts_never_become_success() {
        assert_eq!(classify(&facts()).kind, MeaningKind::Created);
        for index in 0..8 {
            let mut f = facts();
            match index {
                0 => f.final_readback = None,
                1 => f.candidate_identity_known = false,
                2 => f.address = AddressState::Unknown,
                3 => f.file_sync = None,
                4 => f.namespace_sync.completed_edges = 0,
                5 => f.cleanup.native_code = Some(5),
                6 => f.error = Some(crate::ErrorCode::FileSyncFailed),
                _ => f.plan = Some(PlanAction::Create),
            }
            let m = classify(&f);
            assert_eq!(m.kind, MeaningKind::Unestablished);
            assert!(m.consequences.contains(&Consequence::Published));
        }
    }
    #[test]
    fn contradictory_native_sync_facts_cannot_render_created_or_existing_success() {
        for existing in [false, true] {
            for namespace in [false, true] {
                for code in [Some(0), Some(5)] {
                    let mut f = facts();
                    let receipt = SyncReceipt {
                        native_code: code,
                        ..f.file_sync.unwrap()
                    };
                    if namespace {
                        f.namespace_sync.receipt = Some(receipt);
                    } else {
                        f.file_sync = Some(receipt);
                    }
                    if existing {
                        f.result = ResultKind::Existing;
                        f.publication = Publication::NotPublished;
                        f.existing = Some(ExistingFacts {
                            identity_known: true,
                            bytes_equal: Some(true),
                            stable: true,
                            address: AddressState::Verified,
                            file_sync: f.file_sync.take(),
                            namespace_sync: f.namespace_sync,
                        });
                        f.namespace_sync = NamespaceObservation::unattempted();
                    }
                    assert_eq!(classify(&f).kind, MeaningKind::Unestablished);
                }
            }
        }
        for code in [22, 45, 102] {
            let mut f = facts();
            let limited = SyncReceipt {
                method: SyncMethod::FsyncFullfsyncUnsupported,
                state: SyncState::Succeeded,
                native_code: Some(code),
            };
            f.file_sync = Some(limited);
            f.namespace_sync.receipt = Some(limited);
            assert_eq!(classify(&f).kind, MeaningKind::Created);
        }
    }
    #[test]
    fn primary_sync_failure_preserves_publication_and_residual_cleanup() {
        let mut f = facts();
        f.result = ResultKind::Failed;
        f.error = Some(crate::ErrorCode::NamespaceSyncFailed);
        f.namespace_sync.completed_edges = 0;
        f.cleanup.state = CleanupState::Residual;
        f.cleanup.residual_name = Some("owned-stage".into());
        f.cleanup.native_code = Some(5);
        let m = classify(&f);
        assert_eq!(m.kind, MeaningKind::PublishedIncomplete);
        assert_eq!(m.removal_mode, RemovalMode::Removed);
        assert_eq!(
            m.consequences,
            [
                Consequence::Published,
                Consequence::DurabilityUnqualified,
                Consequence::ResidualCleanup
            ]
        );
        f.publication = Publication::NotPublished;
        assert_eq!(classify(&f).consequences, [Consequence::ResidualCleanup]);
        f.publication = Publication::Unknown;
        f.cleanup.state = CleanupState::Unknown;
        assert_eq!(
            classify(&f).consequences,
            [
                Consequence::PublicationUnknown,
                Consequence::DurabilityUnqualified,
                Consequence::UnknownCleanup
            ]
        );
    }
    #[test]
    fn prepared_existing_and_verified_absence_have_distinct_meanings() {
        let mut f = facts();
        f.result = ResultKind::Planned;
        f.plan = Some(PlanAction::Create);
        f.publication = Publication::NotPublished;
        f.file_sync = None;
        f.namespace_sync = NamespaceObservation::unattempted();
        assert_eq!(classify(&f).kind, MeaningKind::Prepared);
        assert_eq!(classify(&f).removal_mode, RemovalMode::Selected);
        f.existing = Some(ExistingFacts {
            identity_known: true,
            bytes_equal: Some(true),
            stable: true,
            address: AddressState::Verified,
            file_sync: None,
            namespace_sync: NamespaceObservation::unattempted(),
        });
        f.plan = Some(PlanAction::VerifyExisting);
        assert_eq!(classify(&f).kind, MeaningKind::Comparison);
        f.result = ResultKind::Existing;
        f.plan = None;
        assert_eq!(classify(&f).kind, MeaningKind::ExistingVerified);
        assert_eq!(classify(&f).removal_mode, RemovalMode::Absent);

        f.result = ResultKind::Failed;
        f.error = Some(crate::ErrorCode::AddressUnverified);
        f.existing.as_mut().unwrap().address = AddressState::Unknown;
        assert_eq!(classify(&f).kind, MeaningKind::ExistingMatched);
        assert_eq!(classify(&f).removal_mode, RemovalMode::Selected);
    }
}

/// User-level result, independent of presentation and transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// A checked copy has attachments to remove.
    Ready,
    /// An inspected message has no supported removals.
    NoChange,
    /// A qualified copy was saved with removals.
    CopySaved,
    /// Matching existing bytes were qualified.
    AlreadyExists,
    /// An existing candidate awaits qualification.
    WillVerify,
    /// Saved or matching bytes need qualification.
    NeedsChecking,
    /// Matching bytes were observed at an unverified existing-copy path.
    CopyUnverified,
    /// The result cannot be established.
    Unknown,
    /// An attempt was stopped after work started.
    Stopped,
    /// A known item never started.
    NotProcessed,
    /// Failure before publication, with its semantic diagnostic.
    Failed(crate::ErrorCode),
}
impl From<&crate::ItemOutcome<'_>> for Outcome {
    fn from(item: &crate::ItemOutcome<'_>) -> Self {
        use crate::{FailureEffect, ItemOutcome, PlanAction};
        match item {
            ItemOutcome::NoChange(_) => Self::NoChange,
            ItemOutcome::Created(..) => Self::CopySaved,
            ItemOutcome::Verified(..) => Self::AlreadyExists,
            ItemOutcome::Planned(plan) => match plan.action() {
                PlanAction::VerifyExisting => Self::WillVerify,
                PlanAction::Create | PlanAction::DeferredDestination => Self::Ready,
            },
            ItemOutcome::Refused(failure) => Self::Failed(failure.error().code()),
            ItemOutcome::Stopped(_) => Self::Stopped,
            ItemOutcome::Uncertain(_) => Self::Unknown,
            ItemOutcome::Failed(failure) => match failure.effect() {
                FailureEffect::Published(_) => Self::NeedsChecking,
                FailureEffect::Unknown(_) => Self::Unknown,
                FailureEffect::NotPublished { .. }
                    if failure
                        .existing()
                        .is_some_and(|existing| existing.bytes_equal == Some(true)) =>
                {
                    Self::CopyUnverified
                }
                FailureEffect::NotPublished { .. } => Self::Failed(failure.error().code()),
            },
        }
    }
}
impl From<&OutcomeFacts> for Outcome {
    fn from(facts: &OutcomeFacts) -> Self {
        if explicitly_interrupted(facts) {
            return Self::Stopped;
        }
        match classify(facts).kind {
            MeaningKind::Prepared => Self::Ready,
            MeaningKind::NoChange => Self::NoChange,
            MeaningKind::Comparison => Self::WillVerify,
            MeaningKind::Created => Self::CopySaved,

            MeaningKind::ExistingVerified => Self::AlreadyExists,
            MeaningKind::PublishedIncomplete => Self::NeedsChecking,
            MeaningKind::ExistingMatched => Self::CopyUnverified,
            MeaningKind::PublicationUncertain | MeaningKind::Unestablished => Self::Unknown,
            MeaningKind::NotPublished => facts.error.map_or(Self::Unknown, Self::Failed),
        }
    }
}
impl Outcome {
    /// Short wording shared by every human renderer.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::NoChange => "Nothing to remove",
            Self::CopySaved => "Copy saved",
            Self::AlreadyExists => "Copy already exists",
            Self::WillVerify => "Copy exists, will verify",
            Self::NeedsChecking => "Saved, needs checking",
            Self::CopyUnverified => "Copy unverified",
            Self::Unknown => "Result unknown",
            Self::Stopped => "Stopped",
            Self::NotProcessed => "Not processed",
            Self::Failed(code) => failure(code).0,
        }
    }
    /// Contextual failure label, preserving stronger independent outcome facts.
    pub fn label_for(self, failure: Option<&crate::OperationFailure>) -> &'static str {
        match (self, failure) {
            (Self::CopyUnverified, _) => self.label(),
            (_, Some(failure)) if failure.is_lost_save_folder() => failure.label(),
            (Self::Failed(code), Some(failure)) if code == failure.code() => failure.label(),
            _ => self.label(),
        }
    }
    /// Compact status for a narrow column. Spoken status keeps the full wording.
    pub fn short_label_for(self, failure: Option<&crate::OperationFailure>) -> &'static str {
        if self == Self::NoChange
            && !failure.is_some_and(crate::OperationFailure::is_lost_save_folder)
        {
            "Nothing to remove"
        } else {
            self.label_for(failure)
        }
    }
    /// Spoken status clause for the accessible row.
    pub fn spoken_status(self, failure: Option<&crate::OperationFailure>) -> &'static str {
        if self != Self::CopyUnverified
            && failure.is_some_and(crate::OperationFailure::is_lost_save_folder)
        {
            return self.label_for(failure);
        }
        match self {
            Self::WillVerify => "Copy exists and will be verified",
            Self::NeedsChecking => "Saved and needs checking",
            Self::CopyUnverified => "Matching copy path could not be verified",
            _ => self.label_for(failure),
        }
    }
    /// Count wording shared by summaries and the desktop header.
    pub fn count_label(self, n: usize) -> String {
        let phrase = match self {
            Self::Ready => "ready",
            Self::NoChange => "with nothing to remove",
            Self::CopySaved
                if crate::catalog::Plural::of(crate::catalog::Locale::English, n)
                    == crate::catalog::Plural::One =>
            {
                "copy saved"
            }
            Self::CopySaved => "copies saved",
            Self::AlreadyExists => "already existed",
            Self::WillVerify
                if crate::catalog::Plural::of(crate::catalog::Locale::English, n)
                    == crate::catalog::Plural::One =>
            {
                "copy to verify"
            }
            Self::WillVerify => "copies to verify",
            Self::NeedsChecking
                if crate::catalog::Plural::of(crate::catalog::Locale::English, n)
                    == crate::catalog::Plural::One =>
            {
                "saved, needs checking"
            }
            Self::NeedsChecking => "saved, need checking",
            Self::CopyUnverified
                if crate::catalog::Plural::of(crate::catalog::Locale::English, n)
                    == crate::catalog::Plural::One =>
            {
                "matching copy unverified"
            }
            Self::CopyUnverified => "matching copies unverified",
            Self::Unknown
                if crate::catalog::Plural::of(crate::catalog::Locale::English, n)
                    == crate::catalog::Plural::One =>
            {
                "result unknown"
            }
            Self::Unknown => "results unknown",
            Self::Stopped => "stopped while processing",
            Self::NotProcessed => "not processed",
            Self::Failed(_) => "can’t be copied",
        };
        format!("{} {phrase}", format_count(n))
    }
    /// Domain prominence; frontends choose its appearance.
    pub fn severity(self) -> Severity {
        match self {
            Self::Ready | Self::WillVerify => Severity::Pending,
            Self::NoChange | Self::Stopped | Self::NotProcessed => Severity::Neutral,
            Self::CopySaved | Self::AlreadyExists => Severity::Success,
            Self::NeedsChecking | Self::CopyUnverified | Self::Unknown => Severity::Attention,
            Self::Failed(_) => Severity::Failure,
        }
    }
    /// Plain explanation when the item was observed during Check.
    pub fn check_explanation(self) -> &'static str {
        if self == Self::NoChange {
            "Nothing to remove. No copy will be made."
        } else {
            self.explanation()
        }
    }

    /// Plain explanation of the observed result.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Ready => "These will be removed from the copy:",
            Self::NoChange => "No removable attachments were found. No copy was made.",
            Self::WillVerify => {
                "A copy with this name already exists. It will be checked, never replaced."
            }
            Self::CopySaved => "Copy saved. Removed:",
            Self::AlreadyExists => "An identical copy already exists. Nothing was written.",
            Self::Stopped => {
                "This attempt stopped before finishing. Earlier copy and cleanup observations are shown in the details."
            }
            Self::NotProcessed => {
                "Not copied because the batch was stopped. Try again to finish it."
            }
            Self::Unknown => {
                "The result couldn’t be confirmed. Check the save folder, then try again. Existing copies are never replaced."
            }
            Self::NeedsChecking => {
                "A copy exists, but the final checks didn’t complete. Check the save folder, then try again. Existing copies are never replaced."
            }
            Self::CopyUnverified => Consequence::ExistingUnqualified.text(),
            Self::Failed(code) => failure(code).1,
        }
    }
}
fn failure(code: crate::ErrorCode) -> (&'static str, &'static str) {
    use crate::ErrorCode::*;
    match code {
        MailboxFile => (
            "Several emails in a file",
            "This file holds several emails (a mailbox export). Export the emails one at a time, then add them.",
        ),
        Malformed => (
            "Damaged email",
            "This email’s structure is damaged or incomplete. No copy was made.",
        ),
        LimitExceeded => (
            "Too large or complex",
            "An inspected MIME part or header limit was exceeded.",
        ),
        ReadFailed | BindFailed => (
            "Can’t be read",
            "The file couldn’t be read. Check that it is still accessible and try again.",
        ),
        SourceNotRegular => (
            "Not a file",
            "This isn’t a regular file. Only email files can be processed.",
        ),
        SourceChanged => (
            "Changed while reading",
            "The file changed while it was being read. Try again when nothing else is using it.",
        ),
        DestinationExists => (
            "Name already taken",
            "An existing entry already uses the copy’s name. Move or rename that entry, or use another save folder.",
        ),
        DestinationCollision => (
            "Duplicate copy name",
            "Another selected source reserves the same copy name. Change the selection or save the copies beside their originals.",
        ),
        OutputSeparationUnverified => (
            "Save folder unconfirmed",
            "The run could not confirm that the save folder is outside the selected source trees.",
        ),
        SourceDestinationAlias => (
            "Name matches original",
            "The requested copy name refers to an original. Choose a separate save folder.",
        ),
        DestinationUnsupported => (
            "Folder not supported",
            "This drive can’t save copies safely because it doesn’t support no-overwrite renames. Save the copies to another drive, then copy them across.",
        ),
        StageFailed | WriteFailed => (
            "Couldn’t save copy",
            "The copy couldn’t be written. Check the save folder and try again.",
        ),
        DownloadMarkTooLarge => (
            "Download mark too large",
            "The original’s download mark exceeds 64 KiB. Obtain a fresh copy from the original source. No copy was made.",
        ),
        Internal => (
            "Couldn’t copy",
            "An internal check failed, so no copy was made. Please report it with the code and detail shown.",
        ),
        _ => ("Couldn’t copy", "No copy was made."),
    }
}
/// Shared plain-language whole-run failure.
#[derive(Clone, Copy, Debug)]
pub struct RunFailure(pub crate::ErrorCode);
impl RunFailure {
    /// Short whole-run label.
    pub fn label(self) -> &'static str {
        Outcome::Failed(self.0).label()
    }
    /// Actionable explanation for the whole request.
    pub fn explanation(self) -> &'static str {
        use crate::ErrorCode::*;
        match self.0 {
            NoInputs => "No .eml files were found in the selected files and folders.",
            InputLimitExceeded => {
                "The selected paths are too long in total. Select fewer files or folders."
            }
            OutputOverlap => {
                "The save folder is inside a selected folder. Use a save folder outside the selected folders."
            }
            InputAdmissionFailed => {
                "Some selected files or folders can’t be opened. Check that they still exist."
            }
            OutputFailed => {
                "Results could not be reported, so processing stopped. Keep the code and detail shown and try again."
            }
            _ => Outcome::Failed(self.0).explanation(),
        }
    }
}
pub(crate) fn operation_check_explanation(
    failure: &crate::OperationFailure,
    context: &crate::failure::FailureContext,
) -> String {
    use crate::{ErrorCode, failure::FailureContext};
    match (failure.code(), context) {
            (ErrorCode::Malformed, FailureContext::Message(crate::Refusal::Malformed | crate::Refusal::HeaderSyntax { .. }, _)) => {
                "This email’s structure is damaged or incomplete. No copy will be made.".into()
            }
            (ErrorCode::Internal, _) => "An internal check failed. No copy will be made. Please report the code and detail shown.".into(),
            (ErrorCode::DownloadMarkTooLarge, _) => "The original Windows download mark exceeds the preservation limit. No copy will be made.".into(),
            _ => failure.explanation(),
        }
}

pub(crate) fn operation_explanation(
    failure: &crate::OperationFailure,
    context: &crate::failure::FailureContext,
) -> String {
    use crate::{
        ErrorCode, ErrorPhase, Refusal, display::DisplayPath, failure::FailureContext as Context,
    };
    match context {
        Context::OnlyExistingCopies(count) => {
            let count = format_count(*count);
            format!("Only existing copies were found ({count}). Select the original emails.")
        }
        Context::ReviewSource(path) => {
            let path = DisplayPath::new(path);
            format!("The Check result changed for {path}. No copies were written. Review the updated Check, then press Remove Attachments again.")
        }
        Context::ChangedReviewSources(paths) => {
            let Some(first) = paths.first() else {
                return REVIEW_NEEDED.into();
            };
            let name = DisplayPath::new(first.file_name().map_or(first.as_path(), std::path::Path::new));
            match super::Plural::of(super::Locale::English, paths.len()) {
                super::Plural::One => format!("{name} changed after Check. No copies were written. Review the updated Check, then press Remove Attachments again."),
                super::Plural::Zero | super::Plural::Two | super::Plural::Few | super::Plural::Many | super::Plural::Other => {
                    let count = format_count(paths.len());
                    format!("{count} emails changed after Check, including {name}. No copies were written. Review the updated Check, then press Remove Attachments again.")
                }
            }
        }
        Context::LostSaveFolder(path) => {
            let path = DisplayPath::new(path);
            format!(
                "The save folder is no longer available: {path}. Reconnect it or choose another folder."
            )
        }
        Context::SaveFolder(path) if failure.code() == ErrorCode::OutputOverlap => {
            let path = DisplayPath::new(path);
            format!(
                "The save folder is inside a selected folder: {path}. Use a save folder outside the selected folders."
            )
        }
        Context::SaveFolder(path) if failure.code() == ErrorCode::AddressChanged => {
            let path = DisplayPath::new(path);
            format!("The save folder {path} changed while it was being checked. Try again.")
        }
        Context::SaveFolder(path) if failure.code() == ErrorCode::OutputSeparationUnverified => {
            let path = DisplayPath::new(path);
            format!("The run couldn’t confirm that the save folder {path} is outside the selected source trees.")
        }
        Context::UnsupportedSaveFolder(path) => {
            let path = DisplayPath::new(path);
            format!("The drive for {path} can’t save copies safely because it doesn’t support no-overwrite renames. Save the copies to another drive, then copy them across.")
        }
        Context::SaveFolder(path) | Context::SaveFolderLink(path) => failure.native_error().map_or_else(
            || output_folder_unavailable(path),
            |error| output_binding_error(path, error, matches!(context, Context::SaveFolderLink(_))),
        ),
        Context::LostSourceFolder(path) => {
            let path = DisplayPath::new(path);
            format!(
                "The folder with the emails is no longer available: {path}. Reconnect it and run again."
            )
        }
        Context::WorkingFolder(path) => working_folder_unavailable(path),
        Context::Discovery(path) => {
            let path = DisplayPath::new(path);
            let cause = failure.native_error().and_then(native_cause)
                .unwrap_or("Check that the path is accessible and try again.");
            format!(
                "Discovery stopped at {path}. The total is incomplete. {cause}"
            )
        }
        Context::OccupiedCopy(path) => {
            let path = DisplayPath::new(path);
            format!("This run already saved {path}. The other email needs a different copy name or save folder.")
        }
        Context::BlockedMirror(path, link) => {
            let path = DisplayPath::new(path);
            if *link {
                format!("The mirror folder {path} is a link. Use another save folder or move the link.")
            } else {
                format!("The mirror folder {path} is occupied by a non-directory entry. Use another save folder or move the entry.")
            }
        }
        Context::SharedMirror => "Two selected folders would put copies in the same save folder. Select one of those folders or save copies beside their originals.".into(),
        #[cfg(windows)]
        Context::UnmatchedPattern => "No .eml files match this pattern.".into(),
        #[cfg(windows)]
        Context::WindowsPath(reason, Some(path)) => windows_save_folder_error(path, *reason),
        #[cfg(windows)]
        Context::WindowsPath(crate::fs::PathRefusal::DeviceName, None) =>
            "Windows reserves this name for a device. Rename the file or select its containing folder.".into(),
        #[cfg(windows)]
        Context::WindowsPath(crate::fs::PathRefusal::Namespace, None) =>
            "Choose a DOS or UNC file path without device namespaces, streams or unsupported extended components.".into(),
        Context::Message(Refusal::HeaderSyntax { line }, Some(section)) => {
            let line = format_count(*line);
            format!(
                "Line {line} of the headers in MIME part {section} isn’t a valid header. No copy was made."
            )
        }
        Context::Message(Refusal::LimitExceeded(limit), section) => {
            mime_limit_explanation(*limit, section.as_deref())
        }
        Context::Message(_, Some(section)) => {
            let remedy = Outcome::Failed(failure.code()).explanation();
            format!("The refusal concerns MIME part {section}. {remedy}")
        }
        Context::Message(Refusal::HeaderSyntax { line }, _) => {
            let line = format_count(*line);
            format!(
                "Line {line} of this email’s headers isn’t a valid header. No copy was made."
            )
        }
        Context::Message(Refusal::NotEmail, _) => {
            "This file isn’t an email. It may be empty or a different kind of file.".into()
        }
        Context::DepthLimit => {
            let limit = format_count(crate::MAX_WALK_DEPTH);
            format!("Folders are nested more than {limit} levels deep. Process a shallower folder.")
        }
        Context::SelectionLimit => selection_limit_explanation(),
        Context::Operation if failure.code() == ErrorCode::DestinationUnsupported => {
            RunFailure(failure.code()).explanation().into()
        }
        _ => {
            if (matches!(
                failure.code(),
                ErrorCode::WriteFailed | ErrorCode::StageFailed
            ) || failure.phase() == ErrorPhase::Stage)
                && let Some(sentence) = failure.native_error().and_then(write_cause)
            {
                return sentence.into();
            }
            if let Some(sentence) = failure.native_error().and_then(native_cause) {
                return sentence.into();
            }
            if matches!(
                failure.code(),
                ErrorCode::BindFailed | ErrorCode::ReadFailed
            ) {
                if matches!(context, Context::ExistingCopy) {
                    return "The existing copy couldn’t be read. Check that the copy is still accessible.".into();
                }
                if matches!(
                failure.phase(),
                    ErrorPhase::Existing | ErrorPhase::Stage | ErrorPhase::Address
                ) {
                    return "The save folder couldn’t be opened. Check that the folder is still connected and accessible.".into();
                }
            }
            if let Some(error) = failure
                .native_error()
                .and_then(|error| error.get_ref())
                .and_then(|error| error.downcast_ref::<crate::RequestPathError>())
            {
                return error.to_string();
            }
            RunFailure(failure.code()).explanation().into()
        }
    }
}

fn mime_limit_explanation(limit: crate::AdmissionLimit, section: Option<&str>) -> String {
    use crate::{AdmissionLimit, MimeBound};
    let bound = match limit {
        AdmissionLimit::Source(bound) | AdmissionLimit::CopyGrowth(bound) => bound,
    };
    let max = format_count(bound.max());
    let explanation = match bound {
        MimeBound::MessageBytes => {
            let mib = bound.max() / (1024 * 1024);
            format!("The message size limit is {mib} MiB.")
        }
        MimeBound::Parts => format!("A message can have up to {max} inspected parts."),
        MimeBound::Nesting => format!("MIME parts can be nested up to {max} levels deep."),
        MimeBound::HeaderBytes => format!("A MIME part can have up to {max} bytes of headers."),
        MimeBound::TotalHeaderBytes => {
            format!("A message can have up to {max} bytes of headers across its MIME parts.")
        }
        MimeBound::HeaderFields => format!("A MIME part can have up to {max} header fields."),
        MimeBound::TotalHeaderFields => {
            format!("A message can have up to {max} header fields across its MIME parts.")
        }
        MimeBound::CommentNesting => {
            format!("A MIME header comment can be nested up to {max} levels deep.")
        }
        MimeBound::MediaTokenBytes => {
            format!("Each token of the MIME media type can be up to {max} bytes long.")
        }
        MimeBound::Parameters => format!("A MIME header field can have up to {max} parameters."),
        MimeBound::TotalParameters => {
            format!("A message can have up to {max} parameters across its MIME header fields.")
        }
        MimeBound::ContinuationIndex => {
            format!("The highest index for a MIME parameter continuation is {max}.")
        }
    };
    match (limit, section) {
        (AdmissionLimit::CopyGrowth(_), _) => {
            format!("The removal copy would exceed a MIME preparation limit. {explanation}")
        }
        (AdmissionLimit::Source(_), Some(section)) => {
            format!("The refusal concerns MIME part {section}. {explanation}")
        }
        (AdmissionLimit::Source(_), None) => explanation,
    }
}

pub(crate) fn operation_label(
    code: crate::ErrorCode,
    phase: crate::ErrorPhase,
    context: &crate::failure::FailureContext,
) -> &'static str {
    use crate::{ErrorCode, ErrorPhase, Refusal, failure::FailureContext as Context};
    match context {
        Context::LostSaveFolder(_) => return "Save folder unavailable",
        Context::LostSourceFolder(_) => return "Source folder unavailable",
        Context::Discovery(_) => return "Discovery incomplete",
        Context::BlockedMirror(..) => return "Mirror folder blocked",
        Context::SharedMirror => return "Save folder conflict",
        Context::ExistingCopy => return "Can’t read existing copy",
        #[cfg(windows)]
        Context::UnmatchedPattern => return "No matching emails",
        #[cfg(windows)]
        Context::WindowsPath(crate::fs::PathRefusal::DeviceName, _) => {
            return "Reserved device name";
        }
        #[cfg(windows)]
        Context::WindowsPath(crate::fs::PathRefusal::Namespace, _) => return "Unsupported path",
        _ => {}
    }
    if phase == ErrorPhase::Admission
        && publication_admission_code(code)
        && code != ErrorCode::DestinationUnsupported
    {
        return "Can’t save here";
    }
    if matches!(
        phase,
        ErrorPhase::Existing | ErrorPhase::Stage | ErrorPhase::Address
    ) && matches!(
        code,
        crate::ErrorCode::BindFailed | crate::ErrorCode::ReadFailed
    ) {
        return "Save folder unavailable";
    }
    match context {
        Context::Message(Refusal::NotEmail, None) => "Not an email",
        _ => Outcome::Failed(code).label(),
    }
}

pub(crate) fn working_folder_unavailable(path: &std::path::Path) -> String {
    let path = crate::display::DisplayPath::new(path);
    format!("The working folder isn’t available: {path}. Use an existing folder and try again.")
}

pub(crate) fn limit_headline(context: &crate::failure::FailureContext) -> String {
    match context {
        crate::failure::FailureContext::DepthLimit => "Selection too deep".into(),
        _ => "Selection too large".into(),
    }
}

/// The decoded name or the shared label for an unnamed attachment.
pub fn part_name(part: &crate::RemovedPart) -> crate::display::DisplayText<'_> {
    part.filename.as_ref().map_or_else(
        || crate::display::DisplayText::new("Attachment"),
        crate::display::DisplayText::filename,
    )
}
/// Column heading for both attachments and other removed content.
pub const ATTACHMENTS: &str = "Attachments";
/// Destination hint for copies that mirror selected folders.
pub const MIRRORED_FOLDER_HINT: &str = "Copies keep the folder structure.";
/// Attachment counts, independent of copy size reduction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removals {
    /// Sections classified as attachments.
    pub attachments: usize,
}
impl Removals {
    /// Summarize in source order without changing the section evidence.
    pub fn from_parts(parts: &[crate::RemovedPart]) -> Self {
        Self {
            attachments: parts.len(),
        }
    }
    /// Shared row, spoken and aggregate counts.
    pub fn counts(self) -> String {
        attachment_count(self.attachments)
    }
    /// Fallback chip when individual names are unavailable.
    pub fn chip(counts: Option<Self>, kept: usize) -> String {
        match counts {
            None | Some(Self { attachments: 0 }) if kept > 0 => String::new(),
            None => "—".into(),
            Some(Self { attachments: 0, .. }) => "None".into(),
            Some(counts) => counts.counts(),
        }
    }
}
/// Short status for mail whose attachments stayed because of a protection.
pub const ATTACHMENTS_KEPT: &str = "Attachments kept";

/// Count label for retained parts.
pub fn kept_chip(kept: usize) -> Option<String> {
    (kept > 0).then(|| format!("{} kept", format_count(kept)))
}
/// Observed Check actions, independent of how many sources were discovered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlanCounts {
    /// New copies planned at observed destinations.
    pub create: usize,
    /// Existing matching copies planned for verification.
    pub verify: usize,
    /// Prepared edits whose save destination could not yet be checked.
    pub deferred: usize,
}
impl PlanCounts {
    /// Add one observed action. Unprocessed and refused rows have no action.
    pub fn observe(&mut self, action: crate::PlanAction) {
        match action {
            crate::PlanAction::Create => self.create += 1,
            crate::PlanAction::VerifyExisting => self.verify += 1,
            crate::PlanAction::DeferredDestination => self.deferred += 1,
        }
    }

    /// Display counts for planned copies, verifications and deferred destinations.
    pub fn labels(self) -> impl Iterator<Item = String> {
        [
            (self.create, "new copy planned", "new copies planned"),
            (
                self.verify,
                "existing copy to verify",
                "existing copies to verify",
            ),
            (
                self.deferred,
                "copy awaiting save folder",
                "copies awaiting save folder",
            ),
        ]
        .into_iter()
        .filter(|(count, _, _)| *count != 0)
        .map(|(count, singular, plural)| {
            format!(
                "{} {}",
                format_count(count),
                if crate::catalog::Plural::of(crate::catalog::Locale::English, count)
                    == crate::catalog::Plural::One
                {
                    singular
                } else {
                    plural
                }
            )
        })
    }
}
/// Aggregate of human outcomes; no report or UI dependency.
#[derive(Clone, Debug, Default)]
pub struct BatchTotals {
    /// Total emails represented, including unprocessed work.
    pub emails: usize,
    /// Counts by the single user outcome.
    pub counts: std::collections::BTreeMap<Outcome, usize>,
    /// Exact actions observed in a Check.
    pub plans: PlanCounts,
    /// Sections selected for removal or removed in qualified copies.
    pub removals: Removals,
    /// Represented positions without an outcome because their interface failed.
    unclassified_failures: usize,
}
impl BatchTotals {
    /// Aggregate accepted outcomes, metadata and remaining work without item events.
    /// Row-only projections pass zero; remaining work must not also appear as rows.
    pub fn from(
        items: impl IntoIterator<Item = (Option<Outcome>, Removals)>,
        unprocessed: usize,
    ) -> Self {
        let mut totals = Self::default();
        for (outcome, parts) in items {
            totals.observe(outcome, parts);
        }
        totals.with_unstarted(unprocessed)
    }
    pub(crate) fn observe(&mut self, outcome: Option<Outcome>, parts: Removals) {
        self.emails += 1;
        if let Some(outcome) = outcome {
            *self.counts.entry(outcome).or_default() += 1;
            if matches!(outcome, Outcome::Ready | Outcome::CopySaved) {
                self.removals.attachments += parts.attachments;
            }
        }
    }
    pub(crate) fn with_unstarted(mut self, count: usize) -> Self {
        self.emails += count;
        if count > 0 {
            *self.counts.entry(Outcome::NotProcessed).or_default() += count;
        }
        self
    }
    /// Count represented positions whose interface failed before work could start.
    /// Their positions were already included; do not manufacture core outcomes or emails.
    pub fn with_unclassified_failures(mut self, count: usize) -> Self {
        self.unclassified_failures += count;
        self
    }
    /// Number of results requiring attention or reporting failure.
    pub fn problems(&self) -> usize {
        self.failed()
            + self.count(Outcome::NeedsChecking)
            + self.count(Outcome::CopyUnverified)
            + self.count(Outcome::Unknown)
    }
    fn failed(&self) -> usize {
        self.unclassified_failures
            + self
                .counts
                .iter()
                .filter(|(outcome, _)| matches!(outcome, Outcome::Failed(_)))
                .map(|(_, count)| count)
                .sum::<usize>()
    }
    /// Number of emails with this exact outcome.
    pub fn count(&self, outcome: Outcome) -> usize {
        self.counts.get(&outcome).copied().unwrap_or(0)
    }
    /// Whether the run saved any new copy, during the run.
    pub fn any_output(&self) -> bool {
        self.count(Outcome::CopySaved) > 0
    }
    /// Whether any result has unconfirmed publication or qualification.
    pub fn has_attention(&self) -> bool {
        self.counts
            .keys()
            .any(|o| o.severity() == Severity::Attention)
    }
    /// Include whole-run collection/admission facts without presenting a partial count.
    pub fn run_headline(
        &self,
        mode: HeadlineMode,
        error: Option<&crate::OperationFailure>,
    ) -> Headline {
        if let Some(verdict) = error.and_then(crate::OperationFailure::refusal_headline) {
            return Headline {
                verdict,
                parts: Vec::new(),
                has_problem: false,
            };
        }
        let mut headline = self.headline(mode);
        if let Some(error) = error
            && (error.is_lost_source_folder()
                || error.is_lost_save_folder()
                || (error.phase() == crate::ErrorPhase::Admission
                    && publication_admission_code(error.code())))
        {
            headline.verdict = error.label().into();
        }
        headline
    }
    /// Desktop Check headline with distinct observed actions.
    pub fn check_headline(
        &self,
        total: Option<usize>,
        error: Option<&crate::OperationFailure>,
    ) -> Headline {
        let mut totals = self.clone();
        totals.counts.remove(&Outcome::Ready);
        totals.counts.remove(&Outcome::WillVerify);
        let mut headline = totals.run_headline(HeadlineMode::Check { total }, error);
        headline.parts.splice(0..0, self.plans.labels());
        headline
    }
    /// Shared verdict and nonzero supporting facts for a settled batch.
    pub fn headline(&self, mode: HeadlineMode) -> Headline {
        let mut parts = Vec::new();
        for outcome in [
            Outcome::CopySaved,
            Outcome::AlreadyExists,
            Outcome::Ready,
            Outcome::NoChange,
            Outcome::WillVerify,
        ] {
            let count = self.count(outcome);
            if count > 0 {
                parts.push(outcome.count_label(count));
            }
        }
        if self.removals.attachments > 0 {
            parts.push(self.removals.counts());
        }
        for outcome in [Outcome::Stopped, Outcome::NotProcessed] {
            let count = self.count(outcome);
            if count > 0 {
                parts.push(outcome.count_label(count));
            }
        }
        let needs_checking = self.count(Outcome::NeedsChecking);
        let unverified = self.count(Outcome::CopyUnverified);
        let unknown = self.count(Outcome::Unknown);
        let failed = self.failed();
        for (outcome, count) in [
            (Outcome::NeedsChecking, needs_checking),
            (Outcome::CopyUnverified, unverified),
            (Outcome::Unknown, unknown),
            (Outcome::Failed(crate::ErrorCode::Internal), failed),
        ] {
            if count > 0 {
                parts.push(outcome.count_label(count));
            }
        }
        let verdict = match mode {
            HeadlineMode::Check { total } => {
                total.map_or_else(|| "Emails not checked".into(), email_count)
            }
            HeadlineMode::Stopped => "Stopped".into(),
            HeadlineMode::Done {
                incomplete_create: true,
            } => "Processing incomplete".into(),
            HeadlineMode::Done { .. }
                if !self.any_output()
                    && self.count(Outcome::AlreadyExists) == 0
                    && !self.has_attention() =>
            {
                "No copies saved".into()
            }
            HeadlineMode::Done { .. } => "Finished".into(),
        };
        Headline {
            verdict,
            parts,
            has_problem: failed + unknown + needs_checking + unverified > 0,
        }
    }
}
/// Settled batch context, independent of presentation and transport.
#[derive(Clone, Copy, Debug)]
pub enum HeadlineMode {
    /// Read-only result with the admitted inventory, if established.
    Check {
        /// Number of discovered emails.
        total: Option<usize>,
    },
    /// A completed copy attempt, including incomplete worker observations.
    Done {
        /// Whether the copy worker ended without a complete result.
        incomplete_create: bool,
    },
    /// Deliberately stopped work, using settled totals.
    Stopped,
}
/// A batch verdict and its nonzero supporting facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Headline {
    /// Primary result sentence fragment.
    pub verdict: String,
    /// Supporting facts in their shared order.
    pub parts: Vec<String>,
    has_problem: bool,
}
impl Headline {
    /// Separate the refusal count (or most urgent attention count) for a
    /// bounded header. Removing it keeps the spoken summary free of repeats.
    pub fn take_problem(&mut self) -> Option<String> {
        if std::mem::take(&mut self.has_problem) {
            self.parts.pop()
        } else {
            None
        }
    }
}
/// Copy Details field labels shared with human diagnostic renderers.
pub mod fields {
    /// Original path.
    pub const SOURCE: &str = "Source";
    /// Copy path.
    pub const DESTINATION: &str = "Destination";
    /// Outcome label.
    pub const STATUS: &str = "Status";
    /// Original bytes.
    pub const SOURCE_BYTES: &str = "Source bytes";
    /// Copy bytes.
    pub const COPY_BYTES: &str = "Copy bytes";
    /// Original size less verified copy size.
    pub const NET_REDUCTION: &str = "Net size reduction";
    /// Technical diagnostic code.
    pub const CODE: &str = "Code";
    /// Technical diagnostic phase.
    pub const PHASE: &str = "Phase";
    /// Technical diagnostic explanation.
    pub const DETAIL: &str = "Detail";
    /// Cleanup observation, independent of the primary failure.
    pub const CLEANUP: &str = "Cleanup";
    /// Uninterpreted numeric native cause attached to an observation.
    pub const NATIVE_CODE: &str = "Native code";
    /// Owned staging basename retained after cleanup.
    pub const RESIDUAL_RESOURCE: &str = "Residual resource";
}

/// Human cleanup state shared by technical diagnostic renderers.
pub fn cleanup_label(state: crate::CleanupState) -> &'static str {
    match state {
        crate::CleanupState::NotNeeded => "Not needed",
        crate::CleanupState::Complete => "Complete",
        crate::CleanupState::Residual => "Residual",
        crate::CleanupState::Unknown => "Unknown",
    }
}

/// Shared email-count noun.
pub fn email_count(n: usize) -> String {
    format!(
        "{} {}",
        format_count(n),
        if crate::catalog::Plural::of(crate::catalog::Locale::English, n)
            == crate::catalog::Plural::One
        {
            "email"
        } else {
            "emails"
        }
    )
}
/// Distinguish selected roots from the regular messages found during discovery.
pub fn selection_inventory(paths: usize, emails: usize) -> String {
    if paths == emails {
        return email_count(emails);
    }
    let label = match crate::catalog::Plural::of(crate::catalog::Locale::English, paths) {
        crate::catalog::Plural::One => "path selected",
        _ => "paths selected",
    };
    format!("{} {label} · {}", format_count(paths), email_count(emails))
}

/// Guidance when planned copies would be mirrored into a selected directory.
pub const MIRRORED_SOURCE_NOTICE: &str = "Some copies will land inside a selected folder.";

/// Check found names that may resolve to the same entry on this save volume.
pub const POSSIBLE_COPY_ALIAS_NOTICE: &str = "Some planned copy names differ only by case or Unicode spelling. The save folder may treat them as one name.";

/// Format a read-only observation of leftover staging files.
pub fn residue_notice(residue: &crate::Residue) -> String {
    let label = match crate::catalog::Plural::of(crate::catalog::Locale::English, residue.count) {
        crate::catalog::Plural::One => "leftover temporary file",
        _ => "leftover temporary files",
    };
    let directory = crate::display::DisplayPath::new(&residue.directory);
    format!(
        "Found {} {label} in {directory} from an interrupted or concurrently running copy.",
        format_count(residue.count)
    )
}

/// Shared attachment-count noun.
pub fn attachment_count(n: usize) -> String {
    format!(
        "{} {}",
        format_count(n),
        if crate::catalog::Plural::of(crate::catalog::Locale::English, n)
            == crate::catalog::Plural::One
        {
            "attachment"
        } else {
            "attachments"
        }
    )
}

/// Whether settled preview observations offer a fresh copy attempt. This never
/// authorizes execution: current inputs and destinations must always be readmitted.
pub fn can_offer_copy(
    outcomes: impl IntoIterator<Item = Outcome>,
    error: Option<crate::ErrorCode>,
) -> bool {
    if blocks_copy(error) {
        return false;
    }
    outcomes.into_iter().any(|outcome| match outcome {
        Outcome::Failed(_) | Outcome::NoChange => false,
        Outcome::Ready
        | Outcome::CopySaved
        | Outcome::AlreadyExists
        | Outcome::WillVerify
        | Outcome::NeedsChecking
        | Outcome::CopyUnverified
        | Outcome::Unknown
        | Outcome::Stopped
        | Outcome::NotProcessed => true,
    })
}
/// Whether settled results cover the discovered inventory. This does not prove
/// current filesystem absence. Delivery failures remain a separate boundary fact.
pub fn results_cover_inventory(
    complete: bool,
    interrupted: bool,
    unprocessed: usize,
    error: Option<crate::ErrorCode>,
) -> bool {
    complete
        && !interrupted
        && unprocessed == 0
        && error.is_none_or(|code| code == crate::ErrorCode::NoInputs)
}

pub(crate) fn output_not_directory(path: &std::path::Path, link: bool) -> String {
    let path = crate::display::DisplayPath::new(path);
    if link {
        format!("{path} is a link to something that isn’t a folder. Use a folder for the copies.")
    } else {
        format!("{path} isn’t a folder. Use a folder for the copies.")
    }
}

pub(crate) fn output_binding_error(
    path: &std::path::Path,
    error: &std::io::Error,
    link: bool,
) -> String {
    use std::io::ErrorKind;
    if error.kind() == ErrorKind::NotADirectory {
        return output_not_directory(path, link);
    }
    let display = crate::display::DisplayPath::new(path);
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => {
            output_folder_unavailable(path)
        }
        ErrorKind::PermissionDenied => format!(
            "The system denied access to the save folder {display}. Check its permissions or use another folder."
        ),
        _ => format!(
            "The save folder {display} couldn’t be opened. {}",
            native_cause(error).unwrap_or("Use another folder for the copies.")
        ),
    }
}

#[cfg(windows)]
pub(crate) fn windows_save_folder_error(
    path: &std::path::Path,
    reason: crate::fs::PathRefusal,
) -> String {
    let path = crate::display::DisplayPath::new(path);
    match reason {
        crate::fs::PathRefusal::DeviceName => format!(
            "Windows reserves the save folder name {path} for a device. Choose another folder."
        ),
        crate::fs::PathRefusal::Namespace => format!(
            "Windows cannot use {path} as a save folder. Choose a DOS, volume GUID or UNC folder without device namespaces or streams."
        ),
    }
}

/// Canonical save-folder recovery wording for both front ends.
pub fn output_folder_unavailable(path: &std::path::Path) -> String {
    let path = crate::display::DisplayPath::new(path);
    format!(
        "The save folder isn’t available: {path}. Check that it exists and is connected, or use another folder."
    )
}
/// Known native write causes; unknown causes retain generic core guidance.
pub fn write_cause(error: &std::io::Error) -> Option<&'static str> {
    use std::io::ErrorKind;
    let code = error.raw_os_error().unwrap_or_default();
    #[cfg(unix)]
    let (full, read_only, denied) = {
        use rustix::io::Errno;
        (
            [Errno::NOSPC.raw_os_error(), Errno::DQUOT.raw_os_error()].contains(&code),
            code == Errno::ROFS.raw_os_error(),
            [Errno::ACCESS.raw_os_error(), Errno::PERM.raw_os_error()].contains(&code),
        )
    };
    #[cfg(windows)]
    let (full, read_only, denied) = windows_write_cause(code);
    if full {
        return Some("The save folder’s disk is full.");
    }
    if read_only || error.kind() == ErrorKind::ReadOnlyFilesystem {
        return Some("The save folder is on a read-only disk.");
    }
    if denied || error.kind() == ErrorKind::PermissionDenied {
        return Some("You don’t have permission to save in this folder.");
    }
    None
}
fn native_cause(error: &std::io::Error) -> Option<&'static str> {
    let code = error.raw_os_error()?;
    #[cfg(unix)]
    use rustix::io::Errno;
    let causes: &[(&[i32], &str)] = &[
        (
            &[
                #[cfg(windows)]
                2,
                #[cfg(windows)]
                3,
                #[cfg(unix)]
                Errno::NOENT.raw_os_error(),
            ],
            "The file or folder could not be found.",
        ),
        #[cfg(unix)]
        (
            &[Errno::LOOP.raw_os_error()],
            "The path resolves through too many symbolic links. Fix the links or select the original file.",
        ),
        #[cfg(windows)]
        (&[123], "This is not a valid Windows path."),
        #[cfg(windows)]
        (
            &[32, 33],
            "The file is open in another program. Close it and try again.",
        ),
        (
            &[
                #[cfg(windows)]
                5,
                #[cfg(unix)]
                Errno::ACCESS.raw_os_error(),
                #[cfg(unix)]
                Errno::PERM.raw_os_error(),
            ],
            "The system denied permission to access this location.",
        ),
        (
            &[
                #[cfg(windows)]
                50,
                #[cfg(unix)]
                Errno::NOTSUP.raw_os_error(),
            ],
            "This location does not support what the tool needs.",
        ),
        (
            &[
                #[cfg(windows)]
                53,
                #[cfg(windows)]
                67,
                #[cfg(unix)]
                Errno::HOSTUNREACH.raw_os_error(),
                #[cfg(unix)]
                Errno::NETUNREACH.raw_os_error(),
            ],
            "The server or network path could not be reached.",
        ),
    ];
    Some(
        causes
            .iter()
            .find(|(codes, _)| codes.contains(&code))
            .map_or(
                "The operation could not be completed at this location. Try again.",
                |(_, sentence)| *sentence,
            ),
    )
}
#[cfg(any(windows, test))]
fn windows_write_cause(code: i32) -> (bool, bool, bool) {
    ([39, 112, 1295].contains(&code), code == 19, code == 5)
}
/// Format counts using the source language’s digit grouping.
pub fn format_count(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + (digits.len() - 1) / 3);
    for (index, digit) in digits.bytes().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(char::from(digit));
    }
    grouped
}

/// Structured JSON-request reason; the protocol adapter supplies facts, not prose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestDocumentReason {
    /// An unsupported key was named.
    UnknownField(String),
    /// A key appeared more than once.
    DuplicateField(String),
    /// Bytes followed the complete document.
    TrailingCharacters,
    /// The document ended before completion.
    EndOfDocument,
    /// The document has a UTF-16 byte order mark or object signature.
    Utf16,
    /// The document has a UTF-32 byte order mark or object signature.
    Utf32,
    /// Invalid JSON syntax or UTF-8.
    Syntax,
    /// The JSON value has an incompatible type/shape.
    Type,
    /// A declared schema field has an incompatible value.
    FieldType(&'static str),
    /// An element of paths was not a path object.
    InputPathType(usize),
    /// A declared schema field is missing.
    MissingField(&'static str),
}
/// One safe authored request-document diagnostic, with no raw JSON values.
pub fn request_document_error(
    line: usize,
    column: usize,
    reason: &RequestDocumentReason,
) -> String {
    use crate::display::DisplayText;
    let reason = match reason {
        RequestDocumentReason::UnknownField(name) if name.is_empty() => {
            "unknown field (name omitted)".into()
        }
        RequestDocumentReason::UnknownField(name) => {
            format!("unknown field `{}`", DisplayText::new(name))
        }
        RequestDocumentReason::DuplicateField(name) if name.is_empty() => {
            "duplicate field (name omitted)".into()
        }
        RequestDocumentReason::DuplicateField(name) => {
            format!("duplicate field `{}`", DisplayText::new(name))
        }
        RequestDocumentReason::TrailingCharacters => "trailing characters".into(),
        RequestDocumentReason::EndOfDocument => "unexpected end of document (EOF)".into(),
        RequestDocumentReason::Utf16 => return "The request is UTF-16. Save it as UTF-8.".into(),
        RequestDocumentReason::Utf32 => return "The request is UTF-32. Save it as UTF-8.".into(),
        RequestDocumentReason::Syntax => "invalid JSON syntax".into(),
        RequestDocumentReason::Type => "invalid document type".into(),
        RequestDocumentReason::InputPathType(index) => format!(
            "paths[{}] must be a path object with encoding and base64.",
            format_count(index.saturating_add(1))
        ),
        RequestDocumentReason::FieldType("output_directory") => {
            "output_directory must be null or a path object with encoding and base64.".into()
        }
        RequestDocumentReason::FieldType("check") => "check must be true or false".into(),
        RequestDocumentReason::FieldType(field) => format!("{field} has an invalid value type"),
        RequestDocumentReason::MissingField(field) => format!("{field} is required"),
    };
    format!(
        "Invalid request document at line {}, column {}: {reason}",
        format_count(line),
        format_count(column)
    )
}
/// Interface I/O context whose human wording is shared and owned here.
#[derive(Clone, Copy)]
pub enum InterfaceIo {
    /// Read the CLI request document.
    ReadRequest,
    /// Start the CLI request reader.
    StartRequest,
    /// Capture the caller's working folder.
    WorkingFolder,
    /// Save the desktop preferences file.
    SaveSettings,
    /// Save an exact report file.
    SaveReport,
    /// Send a native open/reveal request.
    OpenPath,
}
/// Render a native failure without localized Rust ErrorKind text.
pub fn interface_io_error(operation: InterfaceIo, error: &std::io::Error) -> String {
    if let Some(details) = crate::failure::report_cleanup_details(error) {
        return details;
    }
    let sentence = match operation {
        InterfaceIo::ReadRequest => {
            "The request document couldn’t be read. Check its path and permissions."
        }
        InterfaceIo::StartRequest => "The request reader couldn’t be started. Try again.",
        InterfaceIo::WorkingFolder => {
            "The working folder isn’t available. Use an existing folder and try again."
        }
        InterfaceIo::SaveReport => {
            "The report couldn’t be saved. Check the save folder and try again."
        }
        InterfaceIo::OpenPath => "The open request couldn’t be sent. Try again.",
        InterfaceIo::SaveSettings => {
            "The app couldn’t save its settings. Check the settings folder’s permissions."
        }
    };
    error.raw_os_error().map_or_else(
        || sentence.into(),
        |code| {
            format!(
                "{sentence}\n[Native cause: {}]",
                crate::NativeDiagnostic::OsCode(code)
            )
        },
    )
}
/// Request-reader capacity failure.
pub const REQUEST_DOCUMENT_TOO_LARGE: &str = "Request document exceeds 8 MiB";
/// Stop handling could not be established.
pub const STOP_HANDLER_UNAVAILABLE: &str = "Stop requests couldn’t be enabled. Try again.";
/// The request reader disappeared without a complete document.
pub const REQUEST_READER_ENDED: &str =
    "The request reader stopped before the document was complete.";

fn selection_limit_explanation() -> String {
    let limit = format_count(crate::MAX_COLLECTED_ITEMS);
    format!("More than {limit} emails. Process the folder in parts.")
}

/// Selection-limit refusal, without presenting the retained prefix as the selection.
pub fn too_many_emails() -> String {
    format!(
        "Too many emails (more than {})",
        format_count(crate::MAX_COLLECTED_ITEMS)
    )
}

impl RequestDocumentReason {
    /// Keep short field names useful without echoing large/control-bearing request data.
    pub fn unknown_field(name: &str) -> Self {
        Self::UnknownField(safe_document_field(name))
    }
    /// Duplicate fields follow the same bounded diagnostic rule.
    pub fn duplicate_field(name: &str) -> Self {
        Self::DuplicateField(safe_document_field(name))
    }
}
fn safe_document_field(name: &str) -> String {
    if name.len() > 48 {
        return String::new();
    }
    let text = crate::display::DisplayText::new(name).to_string();
    if text == name && text.len() <= 48 {
        text
    } else {
        String::new()
    }
}

fn publication_admission_code(code: crate::ErrorCode) -> bool {
    use crate::ErrorCode::*;
    matches!(code, DestinationUnsupported | StageFailed | CleanupFailed)
}

pub(crate) fn blocks_copy(error: Option<crate::ErrorCode>) -> bool {
    error.is_some_and(publication_admission_code)
        || matches!(
            error,
            Some(
                crate::ErrorCode::BindFailed
                    | crate::ErrorCode::NoInputs
                    | crate::ErrorCode::InputLimitExceeded
                    | crate::ErrorCode::OutputOverlap
                    | crate::ErrorCode::OutputSeparationUnverified
            )
        )
}
pub(crate) fn review_save_folder_unavailable(path: &std::path::Path) -> String {
    let folder = crate::display::DisplayPath::new(path);
    format!(
        "The save folder {folder} is unavailable. No copies were written. Reconnect it or choose another folder, then press Check Again."
    )
}

/// Explain why a guarded attempt needs an updated Check.
pub const REVIEW_NEEDED: &str = "The inputs or save folder changed after Check. No copies were written. Review the updated Check, then press Remove Attachments again.";
/// Row label identifying a source that changed after Check.
pub const SOURCE_CHANGED_AFTER_CHECK: &str = "Changed after Check";

/// Repeat an interrupted removal for the same selection.
pub const CONTINUE_COPY: &str = "Continue";
/// Capability action label shared with counts and eligibility meaning.
pub fn remove_attachments_label() -> &'static str {
    "Remove Attachments"
}
/// A complete operation report could not be captured.
pub const REPORT_CAPTURE_FAILED: &str =
    "The processing report could not be captured. Save Report is unavailable for this run.";
/// An operation ended without a complete typed result.
pub const RUN_INCOMPLETE: &str =
    "Processing stopped unexpectedly. Results shown may be incomplete.";
/// A completed report was saved.
pub const REPORT_SAVED: &str = "Report saved.";

/// Exact report writing ended by unwinding, with no invented native cause.
pub const REPORT_WRITER_STOPPED: &str =
    "The report writer stopped unexpectedly. The report may not have been saved.";
/// Native advisory wording is owned here, separate from confirmation of viewer contents.
pub fn open_feedback(text: &str, detail: &str) -> String {
    if detail.is_empty() {
        text.into()
    } else {
        format!("{text} {}", crate::display::DisplayText::new(detail))
    }
}
/// Numeric native open status, not library-authored prose.
pub fn open_status_message(code: Option<i32>) -> String {
    code.map_or_else(
        || "The system didn’t accept the open request.".into(),
        |code| format!("The system didn’t accept the open request (exit {code})."),
    )
}

/// Native open/reveal advisory.
pub const OPEN_SENT: &str = "Open command sent.";
/// Native open/reveal advisory.
pub const OPEN_FAILED: &str = "The native open operation did not complete.";
/// Native open/reveal advisory.
pub const SHOW_EMAIL_FAILED: &str = "Couldn’t show the email. Check that it still exists.";
/// Native open/reveal advisory.
pub const SHOW_OUTPUT_FAILED: &str = "Couldn’t open the save folder.";
/// Native open/reveal advisory.
pub const SHOW_REPORT_FAILED: &str = "Couldn’t show the saved report.";
/// Native open/reveal advisory.
pub const WEBSITE_FAILED: &str = "Couldn’t open the project website.";
/// Native open/reveal advisory.
pub const LICENSES_FAILED: &str = "Couldn’t open bundled third-party notices.";

/// Summary of skipped discovery entries, absent when all counts are zero.
pub fn skipped_summary(skipped: crate::SkippedEntries) -> Option<String> {
    let count = skipped.hidden + skipped.link + skipped.reserved_name + skipped.other_extension;
    if count == 0 {
        return None;
    }
    if skipped.reserved_name == count {
        return Some(
            match crate::catalog::Plural::of(crate::catalog::Locale::English, count) {
                crate::catalog::Plural::One => "1 existing copy skipped".to_owned(),
                _ => format!("{} existing copies skipped", format_count(count)),
            },
        );
    }
    let parts: Vec<_> = [
        (skipped.hidden, "hidden", "hidden"),
        (skipped.link, "link", "links"),
        (skipped.reserved_name, "existing copy", "existing copies"),
        (skipped.other_extension, "not .eml", "not .eml"),
    ]
    .into_iter()
    .filter(|(count, _, _)| *count != 0)
    .map(|(count, singular, plural)| {
        format!(
            "{} {}",
            format_count(count),
            if crate::catalog::Plural::of(crate::catalog::Locale::English, count)
                == crate::catalog::Plural::One
            {
                singular
            } else {
                plural
            }
        )
    })
    .collect();
    Some(format!(
        "Skipped {}: {}",
        format_count(count),
        parts.join(", ")
    ))
}

/// A closed or failed output stream stops work after terminal observations.
pub fn delivery_stopped(done: usize, total: usize) -> String {
    format!(
        "Output could not be written, so processing stopped after {} of {} emails.",
        format_count(done),
        format_count(total)
    )
}

/// Confirmed and uncertain effects available even when delivery stops.
pub fn delivery_effects(outcome: &crate::RunOutcome) -> Option<String> {
    let published = outcome.published();
    let unknown = outcome.unknown_publication();
    let cleanup = outcome.unresolved_cleanup();
    (published + unknown + cleanup > 0).then(|| {
        format!(
            "Copies published: {}. Publication unconfirmed: {}. Cleanup unresolved: {}.",
            format_count(published),
            format_count(unknown),
            format_count(cleanup)
        )
    })
}

pub(crate) fn request_path(
    path: crate::RequestPath,
    f: &mut std::fmt::Formatter<'_>,
) -> std::fmt::Result {
    match path {
        crate::RequestPath::Input(index) => {
            write!(f, "Input path {}", format_count(index.saturating_add(1)))
        }
        crate::RequestPath::OutputDirectory => f.write_str("Save folder path"),
        crate::RequestPath::WorkingDirectory => f.write_str("Working directory path"),
    }
}

pub(crate) fn request_path_error(
    error: crate::RequestPathError,
    f: &mut std::fmt::Formatter<'_>,
) -> std::fmt::Result {
    use crate::{
        MAX_INPUT_PATH_BYTES, MAX_PATH_COMPONENTS, MAX_PATH_UNITS, PathViolation, RequestPathError,
    };
    match error {
        RequestPathError::NoPaths => f.write_str("The request has no paths."),
        RequestPathError::AbsoluteSelectionRequired => f.write_str("Input paths must be absolute."),
        RequestPathError::AbsoluteDestinationRequired => {
            f.write_str("The save folder path must be absolute.")
        }
        RequestPathError::TooManyInputs => {
            write!(f, "Selection too large. {}", selection_limit_explanation())
        }
        RequestPathError::InputPathsTooLarge => write!(
            f,
            "Input paths exceed {} native bytes in total.",
            format_count(MAX_INPUT_PATH_BYTES)
        ),
        RequestPathError::InvalidPath { path, violation } => match violation {
            PathViolation::Empty => write!(f, "{path} is empty."),
            PathViolation::EmbeddedNul => write!(f, "{path} contains a NUL character."),
            PathViolation::TooManyUnits => {
                write!(
                    f,
                    "{path} exceeds {} native path units.",
                    format_count(MAX_PATH_UNITS)
                )
            }
            PathViolation::TooManyComponents => {
                write!(
                    f,
                    "{path} exceeds {} path components.",
                    format_count(MAX_PATH_COMPONENTS)
                )
            }
        },
        RequestPathError::WorkingDirectoryNotAbsolute => {
            f.write_str("The captured working directory must be absolute.")
        }
    }
}

/// Spoken label with separate sentences for the name, status and removal counts.
pub fn accessible_email_label(
    name: &str,
    status: &str,
    removals: Option<Removals>,
    kept: usize,
) -> String {
    if let Some(kept) = kept_chip(kept) {
        return match removals {
            Some(count) if count.attachments > 0 => {
                format!("{name}. {status}. {} to remove. {kept}.", count.counts())
            }
            _ => format!("{name}. {status}. {kept}."),
        };
    }
    match removals {
        Some(count) => {
            let count = count.counts();
            format!("{name}. {status}. {count}.")
        }
        None => format!("{name}. {status}. Attachments are unknown."),
    }
}

pub(crate) const DELIVERY_DETAIL: &str = "Result delivery did not complete";

pub(crate) fn report_cleanup_explanation(
    primary: &std::io::Error,
    path: &std::path::Path,
    cleanup: &std::io::Error,
) -> String {
    let primary = interface_io_error(InterfaceIo::SaveReport, primary);
    let path = crate::display::DisplayPath::new(path);
    let cleanup = cleanup.raw_os_error().map_or_else(String::new, |code| {
        let diagnostic = crate::NativeDiagnostic::OsCode(code);
        format!(" [Cleanup: {diagnostic}]")
    });
    format!("{primary} The private report staging file could not be removed: {path}.{cleanup}")
}

/// Item omitted because a run-level failure prevented processing.
pub const NOT_PROCESSED_AFTER_FAILURE: &str = "The run ended before this email was processed.";

#[cfg(test)]
#[test]
fn publication_admission_refusals_own_the_verdict_in_both_modes() {
    use crate::{ErrorCode, ErrorPhase, OperationFailure};
    let totals = BatchTotals::from([], 1);
    for (code, label) in [
        (ErrorCode::DestinationUnsupported, "Folder not supported"),
        (ErrorCode::StageFailed, "Can’t save here"),
        (ErrorCode::CleanupFailed, "Can’t save here"),
    ] {
        let refusal = OperationFailure::new(code, ErrorPhase::Admission, "Synthetic refusal");
        assert_eq!(refusal.label(), label);
        assert!(blocks_copy(Some(code)));
        for mode in [
            HeadlineMode::Check { total: Some(1) },
            HeadlineMode::Done {
                incomplete_create: false,
            },
        ] {
            assert_eq!(totals.run_headline(mode, Some(&refusal)).verdict, label);
        }
    }
    let stage = OperationFailure::new(
        ErrorCode::StageFailed,
        ErrorPhase::Stage,
        "Synthetic failure",
    );
    assert_eq!(stage.label(), "Couldn’t save copy");
}
