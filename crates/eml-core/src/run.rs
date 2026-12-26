//! Serial native execution through the typed event/outcome boundary.
use crate::fs::{
    BoundDirectory, BoundFile, BoundFileError, CleanupReceipt, CleanupState, EntryKind,
    EntryObservation, EntryToCreate, FileSignature, Identity,
};
use crate::{
    AddressState, CollectedObservation, CollectionState, Counts, DeliveryFailure, DeliveryPhase,
    DestinationPlan, DestinationPlanState, ErrorCode, ErrorPhase, Event, EventSink,
    ExistingComparisonError, ExistingObservation, FailureEffect, InvalidRequest, ItemEvent,
    ItemFailure, ItemOutcome, MessageMetadata, NamespaceObservation, OperationFailure, PlanAction,
    PlannedCopy, PreparationError, PreparedSource, ReportPath, RunControl, RunMode, RunOutcome,
    RunRequest, RunStart, SourceOrigin, SourcePreparation, SourcePreparationError,
    compare_existing,
    destination::{rebind_source_root, source_identities, source_parent},
};
use std::collections::{HashMap, HashSet};

/// Maximum removal detail entries included by default across one run.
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
    reviewed: Option<Cohort>,
    admitted: Option<Cohort>,
    reserved_outputs: HashSet<Identity>,
    published_outputs: HashMap<Identity, usize>,
    published_entries: Option<Vec<crate::published_copies::PublishedEntry>>,
    publication_directories: crate::save_folder::PublicationDirectories,
    admitted_removals: RemovalBudget,
    admitted_kept: RemovalBudget,
    output_admission: [Option<Result<(), OperationFailure>>; 2],
    publication_probes:
        HashMap<(bool, crate::fs::FilesystemIdentity), Result<(), OperationFailure>>,
    #[cfg(test)]
    before_binding: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    after_staging: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    after_inspection: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    after_destination_sync: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    read_existing: fn(&DestinationPlan<'_>, &BoundFile, &mut [u8], u64) -> std::io::Result<usize>,
}
impl RunContext {
    fn new(sources: &crate::CollectedSources<'_>) -> Self {
        Self {
            source_ids: source_identities(sources),
            reviewed: None,
            admitted: None,
            reserved_outputs: HashSet::new(),
            published_outputs: HashMap::new(),
            published_entries: None,
            publication_directories: crate::save_folder::PublicationDirectories::default(),
            admitted_removals: RemovalBudget::default(),
            admitted_kept: RemovalBudget::default(),
            output_admission: [None, None],
            publication_probes: HashMap::new(),
            #[cfg(test)]
            before_binding: |_, _| {},
            #[cfg(test)]
            after_staging: |_, _| {},
            #[cfg(test)]
            after_inspection: |_, _| {},
            #[cfg(test)]
            after_destination_sync: |_, _| {},
            #[cfg(test)]
            read_existing: |_, file, buffer, offset| file.read_at(buffer, offset),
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
        uncertain: false,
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
fn open_source(
    sources: &crate::CollectedSources<'_>,
    index: usize,
    control: &RunControl,
) -> Result<(BoundFile, FileSignature), Box<ItemFailure<'static>>> {
    #[cfg(test)]
    approval_work::open();
    checkpoint(control, ErrorPhase::Read).map_err(failure)?;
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
            sources.follows_source_leaf(row),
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
    if file.initial_signature() != *signature {
        return Err(failure(source_error(
            BoundFileError::Changed,
            ErrorPhase::Read,
        )));
    }
    Ok((file, *signature))
}

fn bind_source(
    sources: &crate::CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    identify_content: bool,
) -> Result<SourcePreparation, Box<ItemFailure<'static>>> {
    let (file, signature) = open_source(sources, index, control)?;
    crate::source::prepare_source_observed(
        file,
        signature,
        control,
        identify_content,
        || {},
        #[cfg(test)]
        |_| {},
    )
    .map_err(preparation_failure)
}

enum Classification {
    Edit,
    NoChange(crate::NoChange),
    Refused(Box<ItemFailure<'static>>),
}

fn observe_current_source(
    sources: &crate::CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    classification: Classification,
    identify_content: bool,
) -> Result<SourcePreparation, Box<ItemFailure<'static>>> {
    match classification {
        Classification::Edit => match bind_source(sources, index, control, identify_content)? {
            unchanged @ SourcePreparation::Edited(_) => Ok(unchanged),
            SourcePreparation::NoChange(_) => Err(failure(source_error(
                BoundFileError::Changed,
                ErrorPhase::Read,
            ))),
        },
        classified => {
            let (file, _) = open_source(sources, index, control)?;
            file.check_binding()
                .map_err(|error| failure(source_error(error, ErrorPhase::Read)))?;
            checkpoint(control, ErrorPhase::Read).map_err(failure)?;
            match classified {
                Classification::NoChange(facts) => Ok(SourcePreparation::NoChange(facts)),
                Classification::Refused(failure) => Err(failure),
                Classification::Edit => unreachable!(),
            }
        }
    }
}

fn metadata(source: &PreparedSource) -> MessageMetadata<'_> {
    MessageMetadata {
        source_bytes: source.source_length(),
        retention: source.message().retention(),
        kept: source.message().kept(),
        all_kept: source.message().kept(),
        attachments_kept: source.message().attachments_kept(),
        note: source.message().note(),
        copy_bytes: source.message().as_bytes().len() as u64,
        removed: source.message().removed(),
        all_removed: source.message().removed(),
        removed_bytes: source
            .message()
            .removed()
            .iter()
            .map(|part| part.bytes)
            .sum(),
        stripped_fields: source.message().stripped_fields(),
    }
}
fn detail_prefix<'a, T: 'a>(
    values: &'a [T],
    budget: &mut RemovalBudget,
    size: impl Fn(&T) -> usize,
) -> &'a [T] {
    let mut included = 0;
    for value in values {
        let bytes = size(value);
        if budget.entries == MAX_REMOVAL_ENTRIES
            || budget.bytes + bytes > MAX_REMOVAL_METADATA_BYTES
        {
            break;
        }
        budget.entries += 1;
        budget.bytes += bytes;
        included += 1;
    }
    &values[..included]
}

fn filename_bytes(name: Option<&crate::Filename>) -> usize {
    name.map_or(0, |name| {
        name.as_bytes().len() + std::mem::size_of_val(name.malformed_ranges())
    })
}

fn kept_bytes(part: &crate::KeptPart) -> usize {
    part.section.len() + part.content_type.len() + filename_bytes(part.filename.as_ref())
}

fn bound_detail<'a>(
    source: &'a PreparedSource,
    removed: &mut RemovalBudget,
    kept: &mut RemovalBudget,
) -> MessageMetadata<'a> {
    let mut data = metadata(source);
    data.removed = detail_prefix(data.removed, removed, |part| {
        part.section.len() + part.content_type.len() + filename_bytes(part.filename.as_ref())
    });
    data.kept = detail_prefix(data.kept, kept, kept_bytes);
    data
}
fn execute_prepared<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &mut RunContext,
    control: &RunControl,
    publication_checks: &PublicationChecks,
    data: MessageMetadata<'a>,
) -> ItemOutcome<'a> {
    if plan.sources().request.mode == RunMode::Check {
        return plan_prepared(
            plan,
            index,
            source,
            context,
            control,
            publication_checks,
            data,
        );
    }
    if context
        .admitted
        .as_ref()
        .is_some_and(|cohort| !cohort.contains_key(plan.sources().items()[index].native_path()))
    {
        return unapproved_item(
            plan,
            index,
            source,
            context,
            control,
            publication_checks,
            data,
        );
    }
    let inspection = match inspect_existing(plan, index, source, context, control, data) {
        Ok(value) => value,
        Err(error) => return ItemOutcome::from_failure(error),
    };
    if context.admitted.is_some()
        && let Err(error) =
            require_reviewed_inspection(plan, index, source, &inspection, context, control)
                .and_then(|()| source_before_publication(source))
    {
        let mut item = failure(error);
        item.metadata = Some(data);
        item.existing = inspection.existing();
        return ItemOutcome::from_failure(item);
    }
    match inspection {
        Inspection::Matching(matched) => {
            settle_existing(plan, index, source, &matched, context, control, data)
        }
        Inspection::Missing(frame) => {
            if let Err(error) = admit_destination_for(
                plan,
                &frame.directory,
                context,
                control,
                publication_checks,
                RunMode::Create,
            ) {
                let mut item = publication_admission_failure(error);
                item.metadata = Some(data);
                return ItemOutcome::from_failure(item);
            }
            publish_item(plan, index, source, frame, context, control, data)
        }
    }
}

fn plan_prepared<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &mut RunContext,
    control: &RunControl,
    publication_checks: &PublicationChecks,
    data: MessageMetadata<'a>,
) -> ItemOutcome<'a> {
    if plan.sources().output_failure.is_some() {
        return ItemOutcome::Planned(PlannedCopy {
            action: PlanAction::DeferredDestination,
            metadata: data,
            existing: None,
        });
    }
    let inspection = match inspect_existing(plan, index, source, context, control, data) {
        Ok(value) => value,
        Err(error) => return ItemOutcome::from_failure(error),
    };
    if let Err(error) = checkpoint(control, ErrorPhase::Read).and_then(|()| {
        source
            .revalidate()
            .map_err(|error| source_error(error, ErrorPhase::Read))
    }) {
        let mut item = failure(error);
        item.existing = inspection.existing();
        return ItemOutcome::from_failure(item);
    }
    let (action, existing) = match &inspection {
        Inspection::Missing(frame) => {
            let entry = if frame.complete {
                EntryToCreate::File
            } else {
                EntryToCreate::Directory
            };
            if let Err(error) = admit_destination_for(
                plan,
                &frame.directory,
                context,
                control,
                publication_checks,
                RunMode::Check,
            )
            .and_then(|()| publication_checks.check_entry_creation_access(&frame.directory, entry))
            {
                let mut item = publication_admission_failure(error);
                item.metadata = Some(data);
                return ItemOutcome::from_failure(item);
            }
            (PlanAction::Create, None)
        }
        Inspection::Matching(_) => (PlanAction::VerifyExisting, inspection.existing()),
    };
    if let Some(reviewed) = &mut context.reviewed {
        let edit = match ReviewedEdit::observe(plan, index, source, &inspection, control) {
            Ok(edit) => edit,
            Err(error) => return ItemOutcome::from_failure(failure(error)),
        };
        reviewed.insert(plan.sources().items()[index].native_path().to_owned(), edit);
    }
    ItemOutcome::Planned(PlannedCopy {
        action,
        metadata: data,
        existing,
    })
}

fn emit_item(
    plan: &DestinationPlan<'_>,
    index: usize,
    result: ItemOutcome<'_>,
    outcome: &mut RunOutcome,
    sink: &mut impl EventSink,
) -> bool {
    match &result {
        ItemOutcome::NoChange(_) => outcome.counts.no_change += 1,
        ItemOutcome::Created(..) => outcome.counts.created += 1,
        ItemOutcome::Verified(..) => outcome.counts.up_to_date += 1,
        ItemOutcome::Planned(copy) => {
            outcome.counts.planned += 1;
            outcome.presentation.plans.observe(copy.action());
        }
        ItemOutcome::Stopped(_) => {
            outcome.counts.canceled += 1;
            outcome.interrupted = true;
        }
        ItemOutcome::Uncertain(_) => outcome.counts.uncertain += 1,
        ItemOutcome::Refused(_) => outcome.counts.refused += 1,
        ItemOutcome::Failed(_) => outcome.counts.failed += 1,
    }
    outcome.presentation.observe(
        Some(crate::catalog::Outcome::from(&result)),
        crate::catalog::Removals {
            attachments: result.metadata().map_or(0, |data| data.removal_count()),
        },
    );
    let facts = crate::catalog::OutcomeFacts::from(&result);
    outcome.published += usize::from(facts.publication == crate::catalog::Publication::Published);
    outcome.unknown_publication +=
        usize::from(facts.publication == crate::catalog::Publication::Unknown);
    outcome.unresolved_cleanup += usize::from(matches!(
        facts.cleanup.state,
        CleanupState::Residual | CleanupState::Unknown
    ));
    outcome.counts.not_processed -= 1;
    let source_display = plan.sources().display_path(index).expect("known source");
    let destination_display = (!matches!(result, ItemOutcome::NoChange(_)))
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
/// Requires RunMode::Check before any filesystem I/O or event; no create request
/// is silently converted. This operation never stages, creates or synchronizes.
pub fn check(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<RunOutcome, InvalidRequest> {
    if request.mode != RunMode::Check {
        return Err(InvalidRequest::CheckModeRequired);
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
    if request.mode != RunMode::Check {
        return Err(InvalidRequest::CheckModeRequired);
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
    let mut review = Review::None;
    run_with_review(
        request,
        control,
        sink,
        preview_missing_output,
        publication_checks,
        &mut review,
    )
}

fn run_with_review(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
    preview_missing_output: bool,
    publication_checks: &PublicationChecks,
    review: &mut Review<'_>,
) -> Result<RunOutcome, InvalidRequest> {
    let sources = match review {
        Review::Guard { approved, .. } => {
            crate::collection::collect_continuation(request, control, &approved.published_copies)?
        }
        _ => crate::collection::collect(request, control, preview_missing_output)?,
    };
    run_collected(request, control, sink, publication_checks, review, sources)
}

/// Run native command-line selections with final-component wildcards on Windows.
#[cfg(windows)]
pub fn run_command_paths(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<RunOutcome, InvalidRequest> {
    let sources = crate::collection::collect_patterns(request, control)?;
    run_collected(
        request,
        control,
        sink,
        &PublicationChecks::default(),
        &mut Review::None,
        sources,
    )
}

fn run_collected(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
    publication_checks: &PublicationChecks,
    review: &mut Review<'_>,
    mut sources: crate::CollectedSources<'_>,
) -> Result<RunOutcome, InvalidRequest> {
    sources.order_for_run();
    let total = sources.items().len();
    let mut outcome = RunOutcome {
        presentation: Default::default(),
        published: 0,
        unknown_publication: 0,
        unresolved_cleanup: 0,
        selected_paths: request.paths.len(),
        email_count: sources
            .items()
            .iter()
            .filter(|row| matches!(row.observation(), CollectedObservation::File { .. }))
            .count(),
        residue: Vec::new(),
        mirrors_into_source_tree: false,
        possible_copy_aliases: false,
        total,
        counts: Counts {
            not_processed: total,
            ..Counts::default()
        },
        collection_complete: sources.collection_complete(),
        interrupted: control.is_stopped(),
        run_error: sources
            .run_error()
            .or(sources.output_failure.as_ref())
            .cloned(),
        additional_folder_loss: None,
        folder_refusals: Vec::new(),
        delivery_failure: None,
    };
    if total == 0
        && outcome.run_error.is_none()
        && sources.state() == CollectionState::Collected
        && !control.is_stopped()
    {
        outcome.run_error = Some(OperationFailure::no_inputs(sources.skipped().reserved_name));
    }
    if !matches!(review, Review::Guard { .. })
        && !emit_start(
            &sources,
            request.mode == RunMode::Check,
            sources.output_failure.is_some(),
            &mut outcome,
            control,
            sink,
        )
    {
        return Ok(outcome);
    }
    let mut classified: Vec<_> = (0..total).map(|_| None).collect();
    let mut admitted_kept = RemovalBudget::default();
    let mut plan = crate::destination::plan_edits(
        sources,
        control,
        true,
        publication_checks.unsupported_folder,
        |sources, index| {
            let mut started = false;
            let known = if let Review::Guard { approved, .. } = review {
                approved.preflight_source(sources, index, control, || {
                    started = true;
                    #[cfg(test)]
                    approval_work::read();
                })
            } else {
                None
            };
            let classification = known.unwrap_or_else(|| {
                let prepared =
                    open_source(sources, index, control).and_then(|(file, signature)| {
                        crate::source::prepare_source_observed(
                            file,
                            signature,
                            control,
                            false,
                            || started = true,
                            #[cfg(test)]
                            |phase| {
                                (publication_checks.classification_progress)(index, phase, control)
                            },
                        )
                        .map_err(preparation_failure)
                    });
                match prepared {
                    Ok(SourcePreparation::Edited(_)) => Classification::Edit,
                    Ok(SourcePreparation::NoChange(mut facts)) => {
                        let count =
                            detail_prefix(&facts.kept, &mut admitted_kept, kept_bytes).len();
                        facts.kept.truncate(count);
                        facts.kept.shrink_to_fit();
                        Classification::NoChange(facts)
                    }
                    Err(error) => Classification::Refused(error),
                }
            });
            let editable = matches!(classification, Classification::Edit);
            classified[index] = Some(classification);
            #[cfg(test)]
            if started {
                (publication_checks.classification_progress)(index, ErrorPhase::Admission, control);
            }
            crate::destination::EditObservation { editable, started }
        },
    );
    outcome.folder_refusals = std::mem::take(&mut plan.folder_refusals);
    outcome.residue = plan.residue().to_vec();
    outcome.mirrors_into_source_tree = plan.mirrors_into_source_tree();
    outcome.possible_copy_aliases = request.mode == RunMode::Check && plan.possible_copy_aliases();
    if let Some(error) = plan.run_error() {
        outcome.run_error = Some(error.clone());
    }
    let mut admitted = None;
    if let Review::Guard { approved, state } = review {
        if control.is_stopped() {
            **state = GuardState::Interrupted;
            return Ok(outcome);
        }
        // Overlap is an in-stream refusal with its own inventory and report.
        if plan.sources().state() != CollectionState::OutputOverlap {
            let current = review_candidate(
                approved,
                &plan,
                &outcome,
                &classified,
                control,
                publication_checks,
            );
            if control.is_stopped() {
                **state = GuardState::Interrupted;
                return Ok(outcome);
            }
            match current {
                Ok(current) => admitted = Some(current),
                Err(error) => {
                    outcome.run_error = Some(error);
                    return Ok(outcome);
                }
            }
        }
        **state = GuardState::Executing;
        if !emit_start(
            plan.sources(),
            request.mode == RunMode::Check,
            plan.sources().output_failure.is_some(),
            &mut outcome,
            control,
            sink,
        ) {
            return Ok(outcome);
        }
    }
    if control.is_stopped() {
        // Full read refusals and no-change results are already observations.
        // Earlier eligible edits remain pending. Only the active edit can be
        // canceled by a stop during destination planning.
        for (index, classification) in classified.into_iter().enumerate() {
            let result = match classification {
                Some(Classification::NoChange(facts)) => ItemOutcome::NoChange(facts),
                Some(Classification::Refused(item))
                    if item.error().code() != ErrorCode::Interrupted
                        || plan.interrupted_item == Some(index) =>
                {
                    ItemOutcome::from_failure(item)
                }
                Some(Classification::Edit) if plan.interrupted_item == Some(index) => {
                    ItemOutcome::from_failure(failure(interrupted(ErrorPhase::Admission)))
                }
                _ => continue,
            };
            if !emit_item(&plan, index, result, &mut outcome, sink) {
                break;
            }
        }
        observe_settlement(&plan, control, &mut outcome);
        emit_summary(&mut outcome, control, sink);
        return Ok(outcome);
    }
    let mut context = RunContext::new(plan.sources());
    context.admitted_kept = admitted_kept;
    context.admitted = admitted;
    let mut checked = CheckFacts::default();
    if matches!(review, Review::Check(_)) {
        checked.observe_clean(&plan, &classified);
        context.reviewed = Some(HashMap::new());
    }
    if let Review::Guard { approved, .. } = review {
        context.published_entries = Some(Vec::new());
        context
            .publication_directories
            .track_reviewed_mirrors(&approved.mirrors);
    }
    #[cfg(test)]
    {
        context.before_binding = publication_checks.before_binding;
        context.after_staging = publication_checks.after_staging;
        context.after_inspection = publication_checks.after_inspection;
        context.after_destination_sync = publication_checks.after_destination_sync;
        context.read_existing = publication_checks.read_existing;
    }
    for (index, classification) in classified.into_iter().enumerate() {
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
                    ItemOutcome::from_failure(failure(error.clone())),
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
        if plan.records()[index].folder_refused() {
            continue;
        }
        if let Err(error) = rebind_source_root(plan.sources(), index, ErrorPhase::Read) {
            outcome.observe_folder_loss(error);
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
                ItemOutcome::from_failure(failure(error.clone())),
                &mut outcome,
                sink,
            ) {
                break;
            }
            continue;
        }
        if matches!(classification, Some(Classification::Edit))
            && plan.sources().output.is_some()
            && let Err(error) = plan.rebind_output_root()
        {
            outcome.observe_folder_loss(error);
            break;
        }
        let classification = classification.expect("classified source in admitted plan");
        let source = match observe_current_source(
            plan.sources(),
            index,
            control,
            classification,
            context.reviewed.is_some() || context.admitted.is_some(),
        ) {
            Ok(SourcePreparation::Edited(source)) => source,
            Ok(SourcePreparation::NoChange(facts)) => {
                if !finish_item(
                    &plan,
                    index,
                    ItemOutcome::NoChange(facts),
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
                    ItemOutcome::from_failure(error),
                    false,
                    &mut outcome,
                    sink,
                ) {
                    break;
                }
                continue;
            }
        };
        let data = bound_detail(
            &source,
            &mut context.admitted_removals,
            &mut context.admitted_kept,
        );
        if let Some(error) = plan.records()[index].failure() {
            let mut item = failure(error.clone());
            item.metadata = Some(data);
            if !finish_item(
                &plan,
                index,
                ItemOutcome::from_failure(item),
                true,
                &mut outcome,
                sink,
            ) {
                break;
            }
            continue;
        }
        if request.mode == RunMode::Create
            && context
                .admitted
                .as_ref()
                .is_none_or(|cohort| cohort.contains_key(row.native_path()))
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
    observe_settlement(&plan, control, &mut outcome);
    emit_summary(&mut outcome, control, sink);
    match review {
        Review::Check(cohort) => {
            if complete_review(&plan, &outcome)
                && let Some(cohort_facts) = context.reviewed.take()
            {
                checked.cohort = cohort_facts;
                **cohort = Some(checked);
            }
        }
        Review::Guard { state, .. } => {
            **state = GuardState::Executed(
                context.publication_directories.reviewed_mirrors(),
                context
                    .published_entries
                    .take()
                    .expect("guard records publication history"),
            );
        }
        Review::None => {}
    }
    Ok(outcome)
}

fn admit_destination_for(
    plan: &DestinationPlan<'_>,
    parent: &BoundDirectory,
    context: &mut RunContext,
    control: &RunControl,
    checks: &PublicationChecks,
    mode: RunMode,
) -> Result<(), OperationFailure> {
    admit_output_root(plan, parent, context, control, checks, mode)?;
    checks.admit(parent, mode, context, control)
}

fn admit_output_root(
    plan: &DestinationPlan<'_>,
    parent: &BoundDirectory,
    context: &mut RunContext,
    control: &RunControl,
    checks: &PublicationChecks,
    mode: RunMode,
) -> Result<(), OperationFailure> {
    let slot = usize::from(mode == RunMode::Create);
    if plan.sources().output.is_some() && context.output_admission[slot].is_none() {
        let rebound = plan.rebind_output_root()?;
        // A complete mirror can be on a different mount. Only the directory
        // used for publication must provide the rename primitive.
        let checked = if rebound.identity().filesystem() != parent.identity().filesystem()
            && checks
                .unsupported_folder
                .is_some_and(|check| check(&rebound))
        {
            Ok(())
        } else {
            checks.admit(&rebound, mode, context, control)
        };
        context.output_admission[slot] =
            Some(checked.clone().map_err(OperationFailure::without_cleanup));
        checked?;
    }
    if let Some(Err(error)) = &context.output_admission[slot] {
        return Err(error.clone());
    }
    Ok(())
}

fn finish_item(
    plan: &DestinationPlan<'_>,
    index: usize,
    mut result: ItemOutcome<'_>,
    used_destination: bool,
    outcome: &mut RunOutcome,
    sink: &mut impl EventSink,
) -> bool {
    // Observe both roots independently so a source loss cannot hide save-folder loss.
    let source_loss = match &result {
        ItemOutcome::Failed(item)
        | ItemOutcome::Refused(item)
        | ItemOutcome::Stopped(item)
        | ItemOutcome::Uncertain(item)
            if item.error().is_lost_source_folder() =>
        {
            Some(
                item.error()
                    .clone()
                    .with_context(
                        ErrorCode::BindFailed,
                        ErrorPhase::Read,
                        item.error().detail(),
                    )
                    .without_cleanup(),
            )
        }
        _ => rebind_source_root(plan.sources(), index, ErrorPhase::Read).err(),
    };
    let save_loss = used_destination
        .then(|| lost_save_folder(plan, result.failure_mut()))
        .flatten();
    let Some(loss) = source_loss.as_ref().or(save_loss.as_ref()).cloned() else {
        return emit_item(plan, index, result, outcome, sink);
    };
    let source_lost = source_loss.is_some();
    for error in source_loss.into_iter().chain(save_loss) {
        outcome.observe_folder_loss(error);
    }
    let result = match result {
        ItemOutcome::Planned(copy) => {
            let mut item = failure(loss);
            item.existing = copy.existing().cloned();
            item.uncertain = true;
            ItemOutcome::from_failure(item)
        }
        ItemOutcome::NoChange(_) => {
            let mut item = failure(loss);
            item.uncertain = true;
            ItemOutcome::from_failure(item)
        }
        ItemOutcome::Failed(mut item)
        | ItemOutcome::Refused(mut item)
        | ItemOutcome::Stopped(mut item)
        | ItemOutcome::Uncertain(mut item) => {
            if item.error().code() != ErrorCode::Interrupted
                && !item_touched_destination(&item)
                && (item.existing().is_none() || source_lost)
            {
                item.uncertain = true;
                item.metadata = None;
            }
            ItemOutcome::from_failure(item)
        }
        settled => settled,
    };
    emit_item(plan, index, result, outcome, sink);
    false
}

fn observe_settlement(plan: &DestinationPlan<'_>, control: &RunControl, outcome: &mut RunOutcome) {
    if plan.sources().state() != CollectionState::Collected {
        return;
    }
    // Root observations are independent of cancellation and prior per-item receipts.
    if plan.sources().output.is_some()
        && let Err(error) = plan.rebind_output_root()
    {
        outcome.observe_folder_loss(error);
    }
    // When stopped, preserve root loss already observed without starting
    // further native operations on every unprocessed selection.
    for index in 0..plan.sources().roots.len() {
        if control.is_stopped() {
            break;
        }
        if let Err(error) =
            crate::destination::observe_source_root(plan.sources(), index, ErrorPhase::Read)
        {
            outcome.observe_folder_loss(error);
            break;
        }
    }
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
        FailureEffect::NotPublished { cleanup, .. } => cleanup.state != CleanupState::NotNeeded,
        FailureEffect::Published(_) | FailureEffect::Unknown(_) => true,
    }
}

mod approval;
use approval::*;
pub use approval::{GuardedRun, ReviewedPlan, check_review, run_reviewed};

mod existing_copy;
use existing_copy::*;
mod publication;
use publication::*;

#[cfg(test)]
use crate::plan_destinations;
#[cfg(test)]
mod tests;

fn emit_start(
    sources: &crate::CollectedSources<'_>,
    check: bool,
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
        check,
        total: outcome.total,
        selected_paths: outcome.selected_paths,
        email_count: outcome.email_count,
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

#[cfg(test)]
pub(crate) mod approval_work {
    use std::cell::Cell;

    thread_local! {
        static OPENS: Cell<usize> = const { Cell::new(0) };
        static READS: Cell<usize> = const { Cell::new(0) };
        static PREPARES: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn open() {
        OPENS.set(OPENS.get() + 1);
    }
    pub(crate) fn read() {
        READS.set(READS.get() + 1);
    }
    pub(crate) fn prepare() {
        PREPARES.set(PREPARES.get() + 1);
    }
    pub(super) fn take() -> (usize, usize, usize) {
        (OPENS.replace(0), READS.replace(0), PREPARES.replace(0))
    }
}
