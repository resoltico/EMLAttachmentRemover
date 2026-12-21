//! Serial native execution through the typed event/outcome boundary.
use crate::fs::{
    BoundDirectory, BoundFile, BoundFileError, CleanupReceipt, CleanupState, EntryKind,
    EntryObservation, EntryToCreate, FileSignature, Identity,
};
use crate::{
    AddressState, CollectedObservation, CollectionState, Counts, DeliveryFailure, DeliveryPhase,
    DestinationPlan, DestinationPlanState, ErrorCode, ErrorPhase, Event, EventSink,
    ExistingComparisonError, ExistingObservation, FailureEffect, InvalidRequest, ItemEvent,
    ItemFailure, ItemResult, MessageMetadata, NamespaceObservation, OperationFailure, PlanAction,
    PlannedCopy, PreparationError, PreparedSource, ReportPath, RunControl, RunMode, RunOutcome,
    RunRequest, RunStart, SourceOrigin, SourcePreparation, SourcePreparationError,
    compare_existing,
    destination::{rebind_source_root, source_identities, source_parent},
    prepare_source,
};
use std::collections::{HashMap, HashSet};

/// Maximum removal entries fully admitted for reporting across one run.
pub const MAX_REMOVAL_ENTRIES: usize = 20_000;
/// Maximum variable removal metadata retained across one run.
pub const MAX_REMOVAL_METADATA_BYTES: usize = 6 * 1024 * 1024;
#[derive(Default)]
struct RemovalBudget {
    entries: usize,
    bytes: usize,
}

struct RunContext {
    source_ids: HashSet<Identity>,
    output_candidates: HashSet<Identity>,
    publication_directories: crate::binding::PublicationDirectories,
    admitted_removals: RemovalBudget,
    output_admission: Option<Result<(), OperationFailure>>,
    publication_probes: HashMap<u64, Result<(), OperationFailure>>,
    #[cfg(test)]
    after_staging: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    after_destination_sync: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    read_existing: fn(&DestinationPlan<'_>, &BoundFile, &mut [u8], u64) -> std::io::Result<usize>,
    #[cfg(test)]
    existing_file_sync:
        fn(&DestinationPlan<'_>, &crate::ComparedExisting) -> crate::fs::SyncReceipt,
}
impl RunContext {
    fn new(sources: &crate::CollectedSources<'_>) -> Self {
        Self {
            source_ids: source_identities(sources),
            output_candidates: HashSet::new(),
            publication_directories: crate::binding::PublicationDirectories::default(),
            admitted_removals: RemovalBudget::default(),
            output_admission: None,
            publication_probes: HashMap::new(),
            #[cfg(test)]
            after_staging: |_, _| {},
            #[cfg(test)]
            after_destination_sync: |_, _| {},
            #[cfg(test)]
            read_existing: |_, file, buffer, offset| file.read_at(buffer, offset),
            #[cfg(test)]
            existing_file_sync: |_, compared| compared.sync_file(),
        }
    }
}

fn unpublished_address(code: ErrorCode) -> AddressState {
    match code {
        ErrorCode::AddressChanged => AddressState::Changed,
        ErrorCode::AddressUnverified => AddressState::Unknown,
        _ => AddressState::NotChecked,
    }
}
fn failure<'a>(error: OperationFailure) -> Box<ItemFailure<'a>> {
    let address = unpublished_address(error.code());
    Box::new(ItemFailure {
        error,
        section: None,
        metadata: None,
        existing: None,
        effect: FailureEffect::NotPublished {
            candidate_identity: None,
            address,
            file_sync: None,
            namespace_sync: NamespaceObservation::unattempted(),
            cleanup: CleanupReceipt {
                state: CleanupState::NotNeeded,
                residual_name: None,
                native_code: None,
            },
        },
    })
}
fn interrupted(phase: ErrorPhase) -> OperationFailure {
    OperationFailure::new(
        ErrorCode::Interrupted,
        phase,
        "Started item interrupted before publication",
    )
}
fn checkpoint(control: &RunControl, phase: ErrorPhase) -> Result<(), OperationFailure> {
    if control.is_stopped() {
        Err(interrupted(phase))
    } else {
        Ok(())
    }
}
fn source_error(error: BoundFileError, phase: ErrorPhase) -> OperationFailure {
    match error {
        BoundFileError::NotRegular => OperationFailure::new(
            ErrorCode::SourceNotRegular,
            phase,
            "Opened source is not an ordinary regular file",
        ),
        BoundFileError::Changed => OperationFailure::new(
            ErrorCode::SourceChanged,
            phase,
            "Source differs from its admitted binding",
        ),
        BoundFileError::ObservationFailed(error) => OperationFailure::io(
            ErrorCode::ReadFailed,
            phase,
            "Source binding cannot be inspected",
            error,
        ),
    }
}
fn preparation_failure(error: SourcePreparationError) -> Box<ItemFailure<'static>> {
    let error = match error {
        SourcePreparationError::InterruptedRead => interrupted(ErrorPhase::Read),
        SourcePreparationError::Binding(error) => source_error(error, ErrorPhase::Read),
        SourcePreparationError::Read(error) => OperationFailure::io(
            ErrorCode::ReadFailed,
            ErrorPhase::Read,
            "Source data cannot be read",
            error,
        ),
        SourcePreparationError::Preparation(PreparationError::Interrupted) => {
            interrupted(ErrorPhase::Prepare)
        }
        SourcePreparationError::Preparation(error @ PreparationError::Refused { .. }) => {
            let code = ErrorCode::from_preparation(&error);
            let PreparationError::Refused {
                detail,
                section,
                kind,
            } = error
            else {
                unreachable!()
            };
            let mut item = failure(
                OperationFailure::new(code, ErrorPhase::Prepare, detail)
                    .for_message(kind)
                    .in_mime_section(section.clone()),
            );
            item.section = section;
            return item;
        }
    };
    failure(error)
}
fn bind_source(
    plan: &DestinationPlan<'_>,
    index: usize,
    control: &RunControl,
) -> Result<SourcePreparation, Box<ItemFailure<'static>>> {
    checkpoint(control, ErrorPhase::Read).map_err(failure)?;
    let sources = plan.sources();
    let row = &sources.items()[index];
    let CollectedObservation::File {
        signature,
        parent: expected_parent,
    } = row.observation()
    else {
        unreachable!("caller handles collection failures");
    };
    let parent = source_parent(sources, index, control, ErrorPhase::Read)
        .map_err(|error| failure(error.during_execution(ErrorPhase::Read)))?;
    let file = parent
        .open_file(
            row.native_path().file_name().expect("collected filename"),
            row.origin() == SourceOrigin::Explicit,
        )
        .map_err(|error| failure(source_error(error, ErrorPhase::Read)))?;
    // Keep the read-only parent live through initial file admission on both hosts.
    if parent.identity() != *expected_parent {
        return Err(failure(OperationFailure::new(
            ErrorCode::SourceChanged,
            ErrorPhase::Read,
            "Source parent differs from inventory",
        )));
    }
    prepare_source(file, *signature, control).map_err(preparation_failure)
}
fn metadata(source: &PreparedSource) -> MessageMetadata<'_> {
    MessageMetadata {
        source_bytes: source.source_length(),
        retention: source.message().retention(),
        copy_bytes: source.message().as_bytes().len() as u64,
        removed: source.message().removed(),
        stripped_fields: source.message().stripped_fields(),
    }
}
fn admit_metadata<'a>(
    source: &'a PreparedSource,
    control: &RunControl,
    admitted: &mut RemovalBudget,
) -> Result<MessageMetadata<'a>, Box<ItemFailure<'a>>> {
    checkpoint(control, ErrorPhase::Prepare).map_err(failure)?;
    let parts = source.message().removed();
    let mut bytes = 0;
    let entries = parts.len();
    for part in parts {
        checkpoint(control, ErrorPhase::Prepare).map_err(failure)?;
        bytes += part.section.len() + part.content_type.len();
        if let Some(filename) = &part.filename {
            bytes += filename.as_bytes().len() + std::mem::size_of_val(filename.malformed_ranges());
        }
    }
    let exceeds_limit =
        |entries, bytes| entries > MAX_REMOVAL_ENTRIES || bytes > MAX_REMOVAL_METADATA_BYTES;
    let total_entries = admitted.entries + entries;
    let total_bytes = admitted.bytes + bytes;
    let detail = if exceeds_limit(entries, bytes) {
        Some("This email alone exceeds the removal metadata limit")
    } else if exceeds_limit(total_entries, total_bytes) {
        Some("This run exceeds the removal metadata limit. Split the selection into smaller runs")
    } else {
        None
    };
    if let Some(detail) = detail {
        return Err(failure(OperationFailure::new(
            ErrorCode::LimitExceeded,
            ErrorPhase::Prepare,
            detail,
        )));
    }
    *admitted = RemovalBudget {
        entries: total_entries,
        bytes: total_bytes,
    };
    Ok(metadata(source))
}
fn execute_prepared<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &mut RunContext,
    control: &RunControl,
    publication_checks: &PublicationChecks,
    data: MessageMetadata<'a>,
) -> ItemResult<'a> {
    if plan.sources().request.mode == RunMode::DryRun && plan.sources().output_failure.is_some() {
        return ItemResult::Planned(PlannedCopy {
            action: PlanAction::Create,
            metadata: data,
            existing: None,
        });
    }
    let inspection = match inspect_existing(plan, index, source, context, control, data) {
        Ok(value) => value,
        Err(error) => return ItemResult::Failed(error),
    };
    #[cfg(test)]
    (publication_checks.after_inspection)(plan, index);
    if plan.sources().request.mode == RunMode::DryRun {
        let action = match &inspection {
            Inspection::Missing(frame) => {
                let entry = if frame.complete {
                    EntryToCreate::File
                } else {
                    EntryToCreate::Directory
                };
                if let Err(error) =
                    publication_checks.check_entry_creation_access(&frame.directory, entry)
                {
                    let mut item = failure(error);
                    item.metadata = Some(data);
                    return ItemResult::Failed(item);
                }
                PlanAction::Create
            }
            Inspection::Matching(_) => PlanAction::VerifyExisting,
        };
        return ItemResult::Planned(PlannedCopy {
            action,
            metadata: data,
            existing: inspection.existing(),
        });
    }
    match inspection {
        Inspection::Missing(frame) => {
            publish_item(plan, index, source, frame, context, control, data)
        }
        Inspection::Matching(matched) => {
            resynchronize_item(plan, index, source, *matched, context, control, data)
        }
    }
}

fn emit_item(
    plan: &DestinationPlan<'_>,
    index: usize,
    result: ItemResult<'_>,
    outcome: &mut RunOutcome,
    sink: &mut impl EventSink,
) -> bool {
    match &result {
        ItemResult::NoChange(_) => outcome.counts.no_change += 1,
        ItemResult::Created(..) => outcome.counts.created += 1,
        ItemResult::UpToDate(..) => outcome.counts.up_to_date += 1,
        ItemResult::Planned(_) => outcome.counts.planned += 1,
        ItemResult::Failed(error) => {
            outcome.counts.failed += 1;
            outcome.interrupted |= error.error().code() == ErrorCode::Interrupted;
        }
    }
    outcome.counts.not_processed -= 1;
    let source_display = plan.sources().display_path(index).expect("known source");
    let destination_display = (!matches!(result, ItemResult::NoChange(_)))
        .then(|| plan.display_path(index))
        .flatten();
    let event = ItemEvent {
        index,
        source: ReportPath {
            native: plan.sources().items()[index].native_path(),
            display: &source_display,
        },
        destination: plan.records()[index]
            .destination()
            .zip(destination_display.as_deref())
            .map(|(info, display)| ReportPath {
                native: info.native_path(),
                display,
            }),
        result,
    };
    if let Err(error) = sink.emit(Event::Item(&event)) {
        outcome.delivery_failure = Some(DeliveryFailure {
            phase: DeliveryPhase::Item,
            error: error.into(),
        });
        false
    } else {
        true
    }
}
/// Execute a real serial read-only run through the typed core event boundary.
/// Requires RunMode::DryRun before any filesystem I/O or event; no create request
/// is silently converted. This operation never stages, creates or synchronizes.
pub fn dry_run(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<RunOutcome, InvalidRequest> {
    if request.mode != RunMode::DryRun {
        return Err(InvalidRequest::DryRunModeRequired);
    }
    run(request, control, sink)
}
/// Execute the complete serial native workflow for Create or DryRun.
/// All business decisions, terminal counts and checked event delivery live here;
/// adapters only capture requests, request stop and render these observations.
pub fn run(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<RunOutcome, InvalidRequest> {
    run_inner(request, control, sink, false, &PublicationChecks::default())
}

/// Execute a read-only preview even when its configured save folder is missing.
pub fn preview(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<RunOutcome, InvalidRequest> {
    if request.mode != RunMode::DryRun {
        return Err(InvalidRequest::DryRunModeRequired);
    }
    run_inner(request, control, sink, true, &PublicationChecks::default())
}

fn run_inner(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
    preview_missing_output: bool,
    publication_checks: &PublicationChecks,
) -> Result<RunOutcome, InvalidRequest> {
    let sources = crate::collection::collect(request, control, preview_missing_output)?;
    let plan = crate::destination::plan_with_leaf_observation(sources, control, false);
    let total = plan.sources().items().len();
    let mut outcome = RunOutcome {
        total,
        counts: Counts {
            not_processed: total,
            ..Counts::default()
        },
        collection_complete: plan.sources().collection_complete(),
        // Planning only reports interruption after this one-way stop is set.
        interrupted: control.is_stopped(),
        run_error: plan
            .run_error()
            .or(plan.sources().run_error())
            .or(plan.sources().output_failure.as_ref())
            .cloned(),
        delivery_failure: None,
    };
    if total == 0 && outcome.run_error.is_none() && plan.state() == DestinationPlanState::Complete {
        outcome.run_error = Some(OperationFailure::new(
            ErrorCode::NoInputs,
            ErrorPhase::Collection,
            "Discovery found no work items",
        ));
    }
    let mut context = RunContext::new(plan.sources());
    #[cfg(test)]
    {
        context.after_staging = publication_checks.after_staging;
        context.after_destination_sync = publication_checks.after_destination_sync;
        context.read_existing = publication_checks.read_existing;
        context.existing_file_sync = publication_checks.existing_file_sync;
    }
    if !emit_start(
        plan.sources(),
        request.mode == RunMode::DryRun,
        plan.sources().output_failure.is_some(),
        &mut outcome,
        control,
        sink,
    ) {
        return Ok(outcome);
    }
    for index in 0..total {
        if control.is_stopped() {
            outcome.interrupted = true;
            break;
        }
        if outcome.interrupted {
            break;
        }
        let row = &plan.sources().items()[index];
        if plan.sources().state() == CollectionState::InputAdmissionFailed {
            if row.origin() == SourceOrigin::Explicit
                && let CollectedObservation::Failed(error) = row.observation()
                && !emit_item(
                    &plan,
                    index,
                    ItemResult::Failed(failure(error.clone())),
                    &mut outcome,
                    sink,
                )
            {
                break;
            }
            continue;
        }
        if plan.state() != DestinationPlanState::Complete {
            break;
        }
        if let Err(error) = rebind_source_root(plan.sources(), index, ErrorPhase::Read) {
            outcome.run_error = Some(error);
            break;
        }
        let source_failure = row.version_failure().or(match row.observation() {
            CollectedObservation::Failed(error) => Some(error),
            _ => None,
        });
        if let Some(error) = source_failure {
            if !emit_item(
                &plan,
                index,
                ItemResult::Failed(failure(error.clone())),
                &mut outcome,
                sink,
            ) {
                break;
            }
            continue;
        }
        let source = match bind_source(&plan, index, control) {
            Ok(SourcePreparation::Edited(source)) => source,
            Ok(SourcePreparation::NoChange(facts)) => {
                if !finish_item(
                    &plan,
                    index,
                    ItemResult::NoChange(facts),
                    false,
                    &mut outcome,
                    sink,
                ) {
                    break;
                }
                continue;
            }
            Err(error) => {
                if !finish_item(
                    &plan,
                    index,
                    ItemResult::Failed(error),
                    false,
                    &mut outcome,
                    sink,
                ) {
                    break;
                }
                continue;
            }
        };
        let data = match admit_metadata(&source, control, &mut context.admitted_removals) {
            Ok(data) => data,
            Err(error) => {
                if !emit_item(&plan, index, ItemResult::Failed(error), &mut outcome, sink) {
                    break;
                }
                continue;
            }
        };
        if let Some(error) = plan.records()[index].failure() {
            let mut item = failure(error.clone());
            item.metadata = Some(data);
            if !emit_item(&plan, index, ItemResult::Failed(item), &mut outcome, sink) {
                break;
            }
            continue;
        }
        if plan.sources().output_failure.is_none() {
            let admission =
                admit_edit_destination(&plan, index, &mut context, control, publication_checks);
            if let Err(error) = admission {
                let mut item = publication_admission_failure(error);
                item.metadata = Some(data);
                if !finish_item(
                    &plan,
                    index,
                    ItemResult::Failed(item),
                    true,
                    &mut outcome,
                    sink,
                ) {
                    break;
                }
                continue;
            }
        }
        if request.mode == RunMode::Create
            && let Err(error) = sink.copying(index)
        {
            outcome.delivery_failure = Some(DeliveryFailure {
                phase: DeliveryPhase::Item,
                error: error.into(),
            });
            break;
        }
        let result = execute_prepared(
            &plan,
            index,
            &source,
            &mut context,
            control,
            publication_checks,
            data,
        );
        if !finish_item(&plan, index, result, true, &mut outcome, sink) {
            break;
        }
    }
    emit_summary(&mut outcome, control, sink);
    Ok(outcome)
}

// This boundary is reached only with an edited source, an admitted metadata
// budget and a conflict-free reservation.
fn admit_edit_destination(
    plan: &DestinationPlan<'_>,
    index: usize,
    context: &mut RunContext,
    control: &RunControl,
    checks: &PublicationChecks,
) -> Result<(), OperationFailure> {
    let mode = plan.sources().request.mode;
    if plan.sources().output.is_some() && context.output_admission.is_none() {
        let rebound = plan.rebind_output_root()?;
        let checked = checks.admit(&rebound, mode, context, control);
        context.output_admission = Some(checked.clone().map_err(OperationFailure::without_cleanup));
        checked?;
    }
    if let Some(Err(error)) = &context.output_admission {
        return Err(error.clone());
    }
    let parent = plan.read_parent(index, control)?;
    checks.admit(&parent.directory, mode, context, control)
}

fn finish_item(
    plan: &DestinationPlan<'_>,
    index: usize,
    mut result: ItemResult<'_>,
    used_destination: bool,
    outcome: &mut RunOutcome,
    sink: &mut impl EventSink,
) -> bool {
    // Root loss at completion is separate from the item's qualification and receipts.
    let folder_loss = match &mut result {
        ItemResult::Failed(item) if item.error().is_lost_source_folder() => {
            Some(item.error().clone().with_context(
                ErrorCode::BindFailed,
                ErrorPhase::Read,
                item.error().detail(),
            ))
        }
        _ => rebind_source_root(plan.sources(), index, ErrorPhase::Read)
            .err()
            .or_else(|| {
                if !used_destination {
                    return None;
                }
                lost_save_folder(
                    plan,
                    match &mut result {
                        ItemResult::Failed(item) => Some(item),
                        _ => None,
                    },
                )
            }),
    };
    let Some(error) = folder_loss else {
        return emit_item(plan, index, result, outcome, sink);
    };
    outcome.run_error = Some(error);
    // Keep settled results, actual receipts, and existing-copy observations on save-folder loss.
    let retain = match &result {
        ItemResult::Planned(_) | ItemResult::NoChange(_) => false,
        ItemResult::Failed(item) => {
            item_touched_destination(item)
                || (item.error().is_lost_save_folder() && item.existing().is_some())
        }
        ItemResult::Created(..) | ItemResult::UpToDate(..) => true,
    };
    if retain {
        emit_item(plan, index, result, outcome, sink);
    }
    false
}

fn lost_save_folder(
    plan: &DestinationPlan<'_>,
    item: Option<&mut ItemFailure<'_>>,
) -> Option<OperationFailure> {
    if let Some(item) = &item
        && item.error.is_lost_save_folder()
    {
        return Some(
            item.error
                .clone()
                .with_context(
                    ErrorCode::BindFailed,
                    ErrorPhase::Existing,
                    item.error.detail(),
                )
                .without_cleanup(),
        );
    }
    let crate::OutputLocation::Directory(path) = &plan.sources().request.output else {
        return None;
    };
    // A preview can describe work even when its configured save folder never bound.
    plan.sources().output.as_ref()?;
    let root_error = plan.rebind_output_root().err()?;
    if let Some(item) = item {
        item.error = item.error.clone().for_lost_save_folder(path.clone());
    }
    Some(root_error)
}

fn item_touched_destination(item: &ItemFailure<'_>) -> bool {
    match item.effect() {
        FailureEffect::NotPublished { cleanup, .. } => {
            cleanup.state != CleanupState::NotNeeded
                || item.existing().is_some_and(|existing| {
                    existing.file_sync.is_some() || existing.namespace_sync.receipt.is_some()
                })
        }
        FailureEffect::Published(_) | FailureEffect::Unknown(_) => true,
    }
}

mod existing;
use existing::*;
mod publication;
use publication::*;

#[cfg(test)]
use crate::plan_destinations;
#[cfg(test)]
mod tests;

fn emit_start(
    sources: &crate::CollectedSources<'_>,
    dry_run: bool,
    output_unavailable: bool,
    outcome: &mut RunOutcome,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> bool {
    let start = RunStart {
        known: sources
            .items()
            .iter()
            .enumerate()
            .map(|(index, source)| crate::KnownSource {
                index,
                native: source.native_path().to_owned(),
                display: sources
                    .display_path(index)
                    .expect("known source")
                    .into_owned(),
            })
            .collect(),
        skipped: sources.skipped(),
        dry_run,
        total: outcome.total,
        collection_complete: outcome.collection_complete,
        run_error: outcome.run_error.clone(),
        output_unavailable,
    };
    if let Err(error) = sink.emit(Event::Start(&start)) {
        outcome.delivery_failure = Some(DeliveryFailure {
            phase: DeliveryPhase::Start,
            error: error.into(),
        });
        outcome.interrupted |= control.is_stopped();
        return false;
    }
    true
}

fn emit_summary(outcome: &mut RunOutcome, control: &RunControl, sink: &mut impl EventSink) {
    outcome.interrupted |= control.is_stopped();
    if outcome.delivery_failure.is_none()
        && let Err(error) = sink.emit(Event::Summary(outcome))
    {
        outcome.delivery_failure = Some(DeliveryFailure {
            phase: DeliveryPhase::Summary,
            error: error.into(),
        });
        outcome.interrupted |= control.is_stopped();
    }
    // A successfully delivered terminal summary fixes the semantic outcome.
    // A later stop cannot retroactively disagree with that completed stream.
}
