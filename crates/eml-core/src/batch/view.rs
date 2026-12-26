//! Domain-owned row status and run presentation facts.
use super::{Batch, Kind, RunRecord, RunState, State};
use crate::{
    OperationFailure, SettledItem,
    catalog::{BatchTotals, Outcome, Severity},
};
use std::{collections::HashMap, path::PathBuf};

/// One reported row status, independent of presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStatus {
    /// An item outcome supported by observed facts.
    Settled(Outcome),
    /// Admitted work has not started.
    Waiting,
    /// The reviewed copy is waiting for a usable save folder.
    WaitingForSaveFolder,
    /// A Create is in flight.
    Copying,
    /// The earlier selected source is absent from the settled inventory.
    Missing,
    /// The native run could not start.
    StartFailed,
    /// The run terminated before starting this known item.
    UnprocessedAfterFailure,
}
impl RowStatus {
    /// Short status suitable for a row or spoken presentation.
    pub fn label(self) -> &'static str {
        match self {
            Self::Settled(o) => o.label(),
            Self::Waiting => "Waiting",
            Self::WaitingForSaveFolder => "Waiting for save folder",
            Self::Copying => "Copying…",
            Self::Missing => "No longer found",
            Self::StartFailed => "Couldn’t copy",
            Self::UnprocessedAfterFailure => Outcome::NotProcessed.label(),
        }
    }
    /// Full status explanation.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Settled(o) => o.explanation(),
            Self::Waiting => "Waiting to be copied.",
            Self::WaitingForSaveFolder => {
                "The save folder needs to be available before its copy names can be checked."
            }
            Self::Copying => "Processing this email.",
            Self::Missing => "This file was no longer there when the copies were made.",
            Self::StartFailed => "Couldn’t start processing. Try again.",
            Self::UnprocessedAfterFailure => crate::catalog::NOT_PROCESSED_AFTER_FAILURE,
        }
    }
    /// Severity used by filters and presentation.
    pub fn severity(self) -> Severity {
        match self {
            Self::Settled(o) => o.severity(),
            Self::Waiting | Self::Copying | Self::WaitingForSaveFolder => Severity::Pending,
            Self::Missing | Self::UnprocessedAfterFailure => Severity::Neutral,
            Self::StartFailed => Severity::Failure,
        }
    }
}
/// Row identity and known outcome facts.
pub struct Row {
    /// Native source key used to preserve row identity.
    pub key: PathBuf,
    /// Most recent facts describing the source or copy.
    pub item: SettledItem,
    /// Phase supplying the terminal outcome.
    pub kind: Kind,
    /// Current display state.
    pub status: RowStatus,
    /// Earlier safely navigable copy, when known.
    pub copy: Option<PathBuf>,
    /// The prior Create lies outside the active run’s inventory.
    pub historical: bool,
    /// A guarded Create found new source evidence since the approved Check.
    pub changed_after_check: bool,
}
impl Row {
    /// Construct a settled row from observed outcome facts.
    pub fn observed(item: SettledItem, kind: Kind, copy: Option<PathBuf>) -> Self {
        Self {
            key: item.source.clone(),
            status: RowStatus::Settled(item.outcome()),
            item,
            kind,
            copy,
            historical: false,
            changed_after_check: false,
        }
    }

    /// Status marker retained until the renewed Check is accepted for Create.
    pub fn review_change_label(&self) -> Option<&'static str> {
        self.changed_after_check
            .then_some(crate::catalog::SOURCE_CHANGED_AFTER_CHECK)
    }

    /// Presentation severity, retaining any stronger outcome diagnostic.
    pub fn severity(&self) -> Severity {
        let severity = self.status.severity();
        if (self.item.attachments_kept || self.changed_after_check) && !severity.is_problem() {
            Severity::Warning
        } else {
            severity
        }
    }

    /// Whether this row belongs in the problems filter.
    pub fn is_problem(&self) -> bool {
        self.severity().is_problem()
    }

    /// Short status when a protection kept attachments and no copy is needed.
    pub fn attachment_warning_label(&self) -> Option<&'static str> {
        (self.status == RowStatus::Settled(Outcome::NoChange) && self.item.attachments_kept)
            .then_some(crate::catalog::ATTACHMENTS_KEPT)
    }
}
fn rows<C>(batch: &Batch<C>) -> Vec<Row> {
    let waiting_for_folder = folder_unavailable(batch);
    let absent_create_status = if waiting_for_folder {
        Some(RowStatus::WaitingForSaveFolder)
    } else {
        batch.create.as_ref().map(|slot| {
            if batch.state() == State::Removing {
                return RowStatus::Waiting;
            }
            let run_failed = slot.report.as_ref().is_some_and(|handle| {
                handle.with_report(|report| {
                    report
                        .summary()
                        .is_some_and(|summary| summary.run_error().is_some())
                })
            });
            if run_failed {
                return RowStatus::UnprocessedAfterFailure;
            }
            if batch.state() == State::Stopped {
                return RowStatus::Settled(Outcome::NotProcessed);
            }
            if slot.launch_error
                || slot
                    .completion
                    .as_ref()
                    .is_some_and(|c| c.state == RunState::Rejected)
            {
                return RowStatus::StartFailed;
            }
            let complete = slot
                .completion
                .as_ref()
                .filter(|c| c.failure.is_none())
                .map(|c| {
                    c.report
                        .with_report(crate::batch::RunRecord::results_cover_inventory)
                })
                .unwrap_or(false);
            if complete {
                RowStatus::Missing
            } else {
                RowStatus::Settled(Outcome::Unknown)
            }
        })
    };
    let mut rows: HashMap<PathBuf, Row> = HashMap::new();
    let mut order = HashMap::new();
    for (kind, handle, previous) in [
        (
            Kind::Check,
            batch.displayed_check().and_then(|s| s.report.as_ref()),
            false,
        ),
        (
            Kind::Create,
            batch
                .previous_create
                .as_ref()
                .and_then(|s| s.report.as_ref()),
            true,
        ),
        (
            Kind::Create,
            batch.create.as_ref().and_then(|s| s.report.as_ref()),
            false,
        ),
    ] {
        let Some(handle) = handle else {
            continue;
        };
        handle.with_report(|report| {
            if !previous && let Some(start) = report.start() {
                let blocked: std::collections::HashSet<_> = report
                    .summary()
                    .into_iter()
                    .flat_map(crate::RunOutcome::folder_refusals)
                    .flat_map(|refusal| &refusal.items)
                    .map(|item| item.index)
                    .collect();
                for source in start.known.iter() {
                    let key = source.native.clone();
                    order.insert(key.clone(), (kind, source.index));
                    let status = if blocked.contains(&source.index) {
                        RowStatus::WaitingForSaveFolder
                    } else if kind == Kind::Create {
                        if batch.state() == State::Removing && report.copying == Some(source.index)
                        {
                            RowStatus::Copying
                        } else {
                            absent_create_status.unwrap_or(RowStatus::Waiting)
                        }
                    } else if report
                        .summary()
                        .is_some_and(|summary| summary.run_error().is_some())
                    {
                        RowStatus::UnprocessedAfterFailure
                    } else {
                        RowStatus::Waiting
                    };
                    if kind == Kind::Create
                        && matches!(status, RowStatus::Waiting | RowStatus::Copying)
                    {
                        if let Some(saved) = batch
                            .saved_copies
                            .get(&key)
                            .filter(|_| status != RowStatus::Copying)
                        {
                            rows.insert(
                                key.clone(),
                                Row::observed(
                                    saved.clone(),
                                    Kind::Create,
                                    saved.reveal_path().map(PathBuf::from),
                                ),
                            );
                            continue;
                        }
                        if let Some(row) = rows.get_mut(&key) {
                            if !row.historical {
                                row.kind = kind;
                                row.status = status;
                            }
                            continue;
                        }
                    }
                    rows.insert(
                        key.clone(),
                        Row {
                            key,
                            item: source.unobserved(),
                            kind,
                            status,
                            copy: None,
                            historical: false,
                            changed_after_check: false,
                        },
                    );
                }
            }
            for (index, item) in report.items().iter().enumerate() {
                let Some(key) = report.source_path(index) else {
                    continue;
                };
                let copy = (kind == Kind::Create)
                    .then(|| report.reveal_path(index))
                    .flatten();
                if previous && (!matches!(batch.state(), State::Removing) || copy.is_none()) {
                    continue;
                }
                let fallback = absent_create_status.filter(|_| kind == Kind::Check);
                let mut row = if let Some(status) = fallback {
                    let retained = matches!(
                        status,
                        RowStatus::Waiting | RowStatus::Copying | RowStatus::WaitingForSaveFolder
                    );
                    let item = if retained {
                        item.clone()
                    } else {
                        crate::KnownSource {
                            index: item.index,
                            native: key.clone(),
                            display: key.clone(),
                        }
                        .unobserved()
                    };
                    Row {
                        key: key.clone(),
                        item,
                        kind,
                        status,
                        copy: None,
                        historical: false,
                        changed_after_check: false,
                    }
                } else {
                    batch.project_item(item, kind, copy)
                };
                row.historical = previous && !batch.saved_copies.contains_key(&key);
                if !previous {
                    order.insert(key.clone(), (kind, item.index));
                }
                rows.insert(key, row);
            }
        });
    }
    let mut result: Vec<Row> = rows.into_values().collect();
    if batch.review_changes_pending() {
        for row in &mut result {
            row.changed_after_check = batch.changed_review_source(&row.key);
        }
    }
    let current_kind = if batch.create.is_some() {
        Kind::Create
    } else {
        Kind::Check
    };
    result.sort_by(|a, b| {
        let rank = |row: &Row| {
            order
                .get(&row.key)
                .filter(|(kind, _)| *kind == current_kind)
                .map(|(_, index)| *index)
                .unwrap_or(usize::MAX)
        };
        rank(a).cmp(&rank(b)).then_with(|| a.key.cmp(&b.key))
    });
    result
}

fn run_failure<C>(batch: &Batch<C>) -> Option<OperationFailure> {
    if batch.review_changes_pending()
        && let Some(rejection) = &batch.rejection
    {
        return Some(rejection.clone());
    }
    let slot = batch.displayed_run()?;
    if slot
        .completion
        .as_ref()
        .is_some_and(|c| c.state == RunState::Panicked)
    {
        return None;
    }
    if let Some(failure) = slot.completion.as_ref().and_then(|c| c.failure.as_ref()) {
        return Some(failure.clone());
    }
    slot.report
        .as_ref()?
        .with_report(|r| r.summary().and_then(crate::RunOutcome::run_error).cloned())
}
fn folder_unavailable<C>(batch: &Batch<C>) -> bool {
    batch.with_copy_observations(crate::save_folder_unavailable)
}
fn banner<C>(batch: &Batch<C>) -> String {
    let Some(slot) = batch.displayed_run() else {
        return String::new();
    };
    if slot.launch_error {
        return "Couldn’t start processing. Try again.".into();
    }
    if batch.review_changes_pending() {
        return batch.rejection.as_ref().map_or_else(
            || crate::catalog::REVIEW_NEEDED.into(),
            OperationFailure::review_rejection_explanation,
        );
    }
    if let Some(error) = run_failure(batch) {
        return if batch.create.is_none() {
            error.check_explanation()
        } else {
            error.explanation()
        };
    }
    if slot
        .completion
        .as_ref()
        .is_some_and(|c| matches!(c.state, RunState::Panicked | RunState::Incomplete))
    {
        return crate::catalog::RUN_INCOMPLETE.into();
    }
    slot.report.as_ref().map_or_else(String::new, |handle| {
        handle.with_report(|report| {
            report
                .summary()
                .into_iter()
                .flat_map(crate::RunOutcome::folder_refusals)
                .map(|refusal| refusal.error.explanation())
                .collect::<Vec<_>>()
                .join("\n")
        })
    })
}

/// Label of the action that renews a save-folder review.
pub const CHECK_AGAIN: &str = "Check Again";

/// Main workflow action offered by the batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryAction {
    /// No executable primary action is available.
    Inactive,
    /// The reviewed Create is available.
    RemoveAttachments,
    /// A cooperatively stopped Create can continue.
    Continue,
    /// A lost save folder requires a new read-only observation.
    CheckAgain,
}

/// Pure view of the current selection and run results.
pub struct BatchView {
    /// Ordered row observations.
    pub rows: Vec<Row>,
    /// Count of rows in the problems filter, including attachment warnings.
    pub problem_count: usize,
    /// Summary of emails with attachments-kept warnings in the batch.
    pub attachment_warning_summary: Option<String>,
    /// Outcome totals spanning the active batch.
    pub totals: BatchTotals,
    /// Copy bytes minus original bytes for the successfully saved copies.
    pub size_change_bytes: Option<i64>,
    /// Current selection lifecycle.
    pub state: State,
    /// Currently applicable primary operation.
    pub primary: PrimaryAction,
    /// Primary run-level diagnostic, if any.
    pub banner: String,
}

impl<C> Batch<C> {
    fn review_changes_pending(&self) -> bool {
        self.review_changed
            && !self.active.is_some_and(|(kind, _)| {
                kind == Kind::Create
                    && self
                        .create
                        .as_ref()
                        .and_then(|slot| slot.report.as_ref())
                        .is_some_and(|handle| handle.with_report(|report| report.start().is_some()))
            })
    }

    fn changed_review_source(&self, source: &std::path::Path) -> bool {
        self.rejection.as_ref().is_some_and(|error| {
            error
                .changed_review_sources()
                .binary_search_by(|path| path.as_path().cmp(source))
                .is_ok()
        })
    }

    /// Progress while a guarded Create rechecks its approved inventory before saving.
    pub fn rechecking_before_save(&self) -> Option<String> {
        if self.state() != State::Removing {
            return None;
        }
        let count = self.rechecking_count?;
        if self
            .create
            .as_ref()?
            .report
            .as_ref()
            .is_some_and(|handle| handle.with_report(|report| report.start().is_some()))
        {
            return None;
        }
        use crate::catalog::{Locale, Plural, format_count};
        let plural = Plural::of(Locale::English, count);
        let count = format_count(count);
        Some(match plural {
            Plural::One => format!("Rechecking {count} email before saving…"),
            _ => format!("Rechecking {count} emails before saving…"),
        })
    }

    /// Compute the full view without waiting on filesystem or worker actions.
    pub fn view(&self) -> BatchView {
        let rows = self.rows();
        let totals = self.totals(&rows);
        let warning_count = rows
            .iter()
            .filter(|row| row.item.attachments_kept && row.severity() == Severity::Warning)
            .count();
        BatchView {
            size_change_bytes: self.size_change_bytes(&rows),
            problem_count: rows.iter().filter(|row| row.is_problem()).count(),
            attachment_warning_summary: (warning_count > 0).then(|| {
                format!(
                    "{} with attachments kept",
                    crate::catalog::format_count(warning_count)
                )
            }),
            rows,
            totals,
            state: self.state(),
            primary: self.primary_action(),
            banner: self.banner(),
        }
    }

    /// Ordered row observations, with earlier Create facts retained on Continue.
    pub fn rows(&self) -> Vec<Row> {
        rows(self)
    }

    /// Preserve a verified earlier Create when a continuation verifies the same copy.
    pub fn project_item(&self, item: &SettledItem, kind: Kind, copy: Option<PathBuf>) -> Row {
        if kind == Kind::Create
            && item.outcome() == Outcome::AlreadyExists
            && let Some(previous) = self.saved_copies.get(&item.source)
            && previous.destination.as_ref() == copy.as_ref()
        {
            return Row::observed(previous.clone(), kind, copy);
        }
        let mut row = Row::observed(item.clone(), kind, copy);
        if kind == Kind::Check && self.review_changed {
            row.changed_after_check = self.changed_review_source(&row.key);
        }
        row
    }

    /// Aggregate outcomes from the latest run and prior successful creates.
    pub fn totals(&self, rows: &[Row]) -> BatchTotals {
        if !self.continuing
            && let Some(totals) = self
                .displayed_run()
                .and_then(|slot| slot.report.as_ref())
                .and_then(|handle| handle.with_report(RunRecord::settled_totals))
        {
            return totals;
        }
        BatchTotals::from(
            rows.iter().map(|row| {
                (
                    match row.status {
                        RowStatus::Settled(outcome) => Some(outcome),
                        RowStatus::UnprocessedAfterFailure => Some(Outcome::NotProcessed),
                        RowStatus::Waiting
                        | RowStatus::WaitingForSaveFolder
                        | RowStatus::Copying
                        | RowStatus::Missing
                        | RowStatus::StartFailed => None,
                    },
                    row.item.removals().unwrap_or_default(),
                )
            }),
            0,
        )
        .with_unclassified_failures(
            rows.iter()
                .filter(|row| row.status == RowStatus::StartFailed)
                .count(),
        )
    }

    /// Signed net change for copies saved over the whole selected batch.
    pub fn size_change_bytes(&self, rows: &[Row]) -> Option<i64> {
        rows.iter()
            .filter(|row| row.status == RowStatus::Settled(Outcome::CopySaved))
            .filter_map(|row| {
                let source = i64::try_from(row.item.source_bytes?).ok()?;
                let copy = i64::try_from(row.item.copy_bytes?).ok()?;
                Some(copy - source)
            })
            .reduce(i64::saturating_add)
    }

    /// Shared description of the copies' signed size change.
    pub fn size_change_summary(&self, rows: &[Row]) -> Option<String> {
        self.size_change_bytes(rows).map(|change| {
            let amount = crate::catalog::format_bytes(change.unsigned_abs());
            if change > 0 {
                format!("Copies are {amount} larger (removal note)")
            } else {
                format!("{amount} saved")
            }
        })
    }

    /// The workflow action valid for the current accepted state.
    pub fn primary_action(&self) -> PrimaryAction {
        if self.folder_unavailable() && matches!(self.state(), State::Ready | State::Stopped) {
            PrimaryAction::CheckAgain
        } else if self.copy_availability() == crate::CopyAvailability::Available {
            if self.state() == State::Stopped {
                PrimaryAction::Continue
            } else {
                PrimaryAction::RemoveAttachments
            }
        } else {
            PrimaryAction::Inactive
        }
    }

    /// Shared run-level failure diagnostic.
    pub fn run_failure(&self) -> Option<OperationFailure> {
        run_failure(self)
    }

    /// Whether a core observation established save-folder unavailability.
    pub fn folder_unavailable(&self) -> bool {
        folder_unavailable(self)
    }

    /// Shared run-level banner text.
    pub fn banner(&self) -> String {
        banner(self)
    }
}
