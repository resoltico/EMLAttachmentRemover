//! Native approval of a bounded actionable cohort. No authority enters the wire format.
use super::*;
use crate::source::{ContentIds, SourceContentId};
use std::{path::PathBuf, sync::Arc};

pub(super) type Cohort = HashMap<PathBuf, ReviewedEdit>;
pub(super) type MirrorEdges = HashSet<(Identity, Identity)>;

#[derive(Clone, Default)]
pub(super) struct CheckFacts {
    pub(super) cohort: Cohort,
    clean: HashMap<PathBuf, (FileSignature, crate::NoChange)>,
}

impl CheckFacts {
    pub(super) fn observe_clean(
        &mut self,
        plan: &DestinationPlan<'_>,
        classifications: &[Option<Classification>],
    ) {
        for (row, classification) in plan.sources().items().iter().zip(classifications) {
            if let (
                CollectedObservation::File { signature, .. },
                Some(Classification::NoChange(facts)),
            ) = (row.observation(), classification)
            {
                self.clean
                    .insert(row.native_path().to_owned(), (*signature, facts.to_owned()));
            }
        }
    }
}

/// A complete Check's actionable work, tied to native source versions and routes.
#[derive(Clone)]
pub struct ReviewedPlan {
    request: RunRequest,
    facts: Arc<CheckFacts>,
    pub(super) mirrors: MirrorEdges,
    pub(crate) published_copies: crate::published_copies::PublishedCopies,
}

/// Admission of a desktop Create or Continue.
pub enum GuardedRun {
    /// Execution started. The approval can be used to Continue after a stop.
    Executed(Box<(RunOutcome, ReviewedPlan)>),
    /// The batch requires a fresh Check. This attempt had no destination effects.
    ReviewRequired(Option<OperationFailure>),
    /// The read-only admission was stopped before execution.
    Interrupted,
}

pub(super) enum Review<'a> {
    None,
    Check(&'a mut Option<CheckFacts>),
    Guard {
        approved: &'a ReviewedPlan,
        state: &'a mut GuardState,
    },
}
pub(super) enum GuardState {
    Comparing,
    Interrupted,
    Executing,
    Executed(MirrorEdges, Vec<crate::published_copies::PublishedEntry>),
}

/// Check using the ordinary typed stream and additionally return native approval
/// when all actionable work was observed and the save folder was available.
pub fn check_review(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<(RunOutcome, Option<ReviewedPlan>), InvalidRequest> {
    if request.mode != RunMode::Check {
        return Err(InvalidRequest::CheckModeRequired);
    }
    let mut cohort = None;
    let outcome = run_with_review(
        request,
        control,
        sink,
        true,
        &PublicationChecks::default(),
        &mut Review::Check(&mut cohort),
    )?;
    Ok((
        outcome,
        cohort
            .filter(|facts| !facts.cohort.is_empty())
            .map(|facts| ReviewedPlan {
                request: request.clone(),
                facts: Arc::new(facts),
                mirrors: HashSet::new(),
                published_copies: Default::default(),
            }),
    ))
}

/// Compare the entire current cohort before probing, staging or synchronizing.
/// The same bounded destination plan is retained for use after admission.
pub fn run_reviewed(
    request: &RunRequest,
    approved: &ReviewedPlan,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<GuardedRun, InvalidRequest> {
    run_guarded(
        request,
        approved,
        control,
        sink,
        &PublicationChecks::default(),
    )
}

pub(super) fn run_guarded(
    request: &RunRequest,
    approved: &ReviewedPlan,
    control: &RunControl,
    sink: &mut impl EventSink,
    checks: &PublicationChecks,
) -> Result<GuardedRun, InvalidRequest> {
    if request.mode != RunMode::Create
        || request.paths != approved.request.paths
        || request.working_directory != approved.request.working_directory
        || request.output != approved.request.output
    {
        return Ok(GuardedRun::ReviewRequired(None));
    }
    let mut state = GuardState::Comparing;
    let outcome = run_with_review(
        request,
        control,
        sink,
        false,
        checks,
        &mut Review::Guard {
            approved,
            state: &mut state,
        },
    )?;
    Ok(match state {
        GuardState::Comparing => GuardedRun::ReviewRequired(outcome.run_error().cloned()),
        GuardState::Interrupted => GuardedRun::Interrupted,
        GuardState::Executing => GuardedRun::Executed(Box::new((outcome, approved.clone()))),
        GuardState::Executed(mirrors, published) => {
            let mut approval = approved.clone();
            approval.mirrors = mirrors;
            approval.published_copies.extend(published);
            GuardedRun::Executed(Box::new((outcome, approval)))
        }
    })
}

pub(super) fn complete_review(plan: &DestinationPlan<'_>, outcome: &RunOutcome) -> bool {
    plan.state() == DestinationPlanState::Complete
        && outcome.collection_complete
        && !outcome.interrupted
        && outcome.run_error.is_none()
        && outcome.delivery_failure.is_none()
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ReviewedEdit {
    source: FileSignature,
    content: ContentIds,
    copy_bytes: u64,
    source_route: Vec<Identity>,
    destination: PathBuf,
    destination_route: Vec<Identity>,
    action: PlanAction,
}
impl ReviewedEdit {
    pub(super) fn observe(
        plan: &DestinationPlan<'_>,
        index: usize,
        source: &PreparedSource,
        inspection: &Inspection,
        control: &RunControl,
    ) -> Result<Self, OperationFailure> {
        let CollectedObservation::File { signature, .. } =
            plan.sources().items()[index].observation()
        else {
            unreachable!("inspection requires an admitted source");
        };
        let (frame, action) = match inspection {
            Inspection::Missing(frame) => (frame, PlanAction::Create),
            Inspection::Matching(matched) => (&matched.frame, PlanAction::VerifyExisting),
        };
        Ok(Self {
            source: *signature,
            content: source.content_ids().ok_or_else(review_drift)?,
            copy_bytes: source.message().as_bytes().len() as u64,
            source_route: crate::destination::source_route(plan.sources(), index, control)?,
            destination: plan.records()[index]
                .destination()
                .expect("inspected route")
                .native_path()
                .to_owned(),
            destination_route: frame.prefix.clone(),
            action,
        })
    }

    fn admits(&self, current: &Self, mirrors: &MirrorEdges) -> bool {
        self.source == current.source
            && self.content == current.content
            && self.copy_bytes == current.copy_bytes
            && self.source_route == current.source_route
            && self.destination == current.destination
            && current
                .destination_route
                .starts_with(&self.destination_route)
            && current
                .destination_route
                .windows(2)
                .skip(self.destination_route.len() - 1)
                .all(|edge| mirrors.contains(&(edge[0], edge[1])))
            && (self.action == current.action || current.action == PlanAction::VerifyExisting)
    }
}
impl ReviewedPlan {
    pub(super) fn preflight_source(
        &self,
        sources: &crate::CollectedSources<'_>,
        index: usize,
        control: &RunControl,
        on_read: impl FnOnce(),
    ) -> Option<Classification> {
        let row = &sources.items()[index];
        let CollectedObservation::File { signature, .. } = row.observation() else {
            return None;
        };
        let path = row.native_path();
        if let Some(known) = self.facts.cohort.get(path) {
            let changed = || review_drift().for_changed_review_sources(vec![path.to_owned()]);
            if known.source != *signature {
                return Some(Classification::Refused(failure(changed())));
            }
            let identified = open_source(sources, index, control).and_then(|(file, signature)| {
                on_read();
                SourceContentId::from_bound(&file, signature, control).map_err(preparation_failure)
            });
            return Some(match identified {
                Ok(content) if content == known.content.source => Classification::Edit,
                Ok(_) => Classification::Refused(failure(changed())),
                Err(error) => Classification::Refused(error),
            });
        }
        self.facts.clean.get(path).and_then(|(previous, facts)| {
            (previous == signature).then(|| Classification::NoChange(facts.to_owned()))
        })
    }

    fn approved_edit(&self, path: &std::path::Path) -> Option<&ReviewedEdit> {
        self.facts.cohort.get(path)
    }
}

/// The whole current cohort is already classified. Qualify its destination
/// routes without re-preparing approved source bytes or creating anything.
pub(super) fn review_candidate(
    approved: &ReviewedPlan,
    plan: &DestinationPlan<'_>,
    outcome: &RunOutcome,
    classified: &[Option<Classification>],
    control: &RunControl,
    checks: &PublicationChecks,
) -> Result<Cohort, OperationFailure> {
    if !complete_review(plan, outcome) {
        return Err(outcome.run_error().cloned().unwrap_or_else(review_drift));
    }
    check_approved_sources(approved, plan, outcome, classified, control)?;
    let mut context = RunContext::new(plan.sources());
    #[cfg(test)]
    {
        context.after_inspection = checks.after_inspection;
    }
    context
        .publication_directories
        .track_reviewed_mirrors(&approved.mirrors);
    let mut current = HashMap::new();
    let mut changed_clean = Vec::new();
    let mut additional_source = None;
    for (index, row) in plan.sources().items().iter().enumerate() {
        checkpoint(control, ErrorPhase::Read)?;
        let path = row.native_path();
        if let Some(expected) = approved.approved_edit(path) {
            let observed =
                observe_reviewed_edit(plan, index, expected, &mut context, control, checks)
                    .map_err(|error| error.for_review_source(path.to_owned()))?;
            if !expected.admits(&observed, &approved.mirrors) {
                return Err(review_drift().for_review_source(path.to_owned()));
            }
            current.insert(path.to_owned(), observed);
        } else if matches!(classified[index], Some(Classification::Edit))
            && plan.records()[index].failure().is_none()
            && let Ok(SourcePreparation::Edited(source)) =
                bind_source(plan.sources(), index, control, true)
            && matches!(
                plan_prepared(
                    plan,
                    index,
                    &source,
                    &mut context,
                    control,
                    checks,
                    metadata(&source)
                ),
                ItemOutcome::Planned(_)
            )
        {
            // An unapproved source can still appear or become actionable after Check.
            if approved.facts.clean.contains_key(path) {
                changed_clean.push(path.to_owned());
            } else {
                additional_source.get_or_insert(path);
            }
        }
    }
    if !changed_clean.is_empty() {
        return Err(review_drift().for_changed_review_sources(changed_clean));
    }
    additional_source.map_or(Ok(current), |path| {
        Err(review_drift().for_review_source(path.to_owned()))
    })
}

fn check_approved_sources(
    approved: &ReviewedPlan,
    plan: &DestinationPlan<'_>,
    outcome: &RunOutcome,
    classified: &[Option<Classification>],
    control: &RunControl,
) -> Result<(), OperationFailure> {
    let mut unseen: HashSet<_> = approved.facts.cohort.keys().map(PathBuf::as_path).collect();
    let mut changed = Vec::new();
    let mut other = None;
    for (index, row) in plan.sources().items().iter().enumerate() {
        checkpoint(control, ErrorPhase::Read)?;
        if !unseen.remove(row.native_path()) {
            continue;
        }
        if let Some(Classification::Refused(refused)) = &classified[index]
            && !refused.error().changed_review_sources().is_empty()
        {
            changed.push(row.native_path().to_owned());
            continue;
        }
        if !matches!(classified[index], Some(Classification::Edit))
            || plan.records()[index].failure().is_some()
        {
            if let Some(refusal) = outcome
                .folder_refusals()
                .iter()
                .find(|refusal| refusal.items.iter().any(|item| item.index == index))
            {
                return Err(refusal.error.clone());
            }
            other.get_or_insert_with(|| {
                review_drift().for_review_source(row.native_path().to_owned())
            });
        }
    }
    changed.extend(unseen.into_iter().map(PathBuf::from));
    if !changed.is_empty() {
        return Err(review_drift().for_changed_review_sources(changed));
    }
    other.map_or(Ok(()), Err)
}

fn observe_reviewed_edit(
    plan: &DestinationPlan<'_>,
    index: usize,
    expected: &ReviewedEdit,
    context: &mut RunContext,
    control: &RunControl,
    checks: &PublicationChecks,
) -> Result<ReviewedEdit, OperationFailure> {
    let route = crate::destination::source_route(plan.sources(), index, control)?;
    if route != expected.source_route {
        return Err(review_drift());
    }
    let info = plan.records()[index]
        .destination()
        .ok_or_else(review_drift)?;
    if info.native_path() != expected.destination {
        return Err(review_drift());
    }
    let frame = plan.read_parent(index, control)?;
    for (&mirror, &owner) in frame.prefix.iter().skip(1).zip(info.mirror_owners()) {
        context
            .publication_directories
            .check_mirror_owner(mirror, owner)?;
    }
    let entry = if frame.complete {
        frame
            .directory
            .observe_child_if_present(info.basename())
            .map_err(|error| {
                OperationFailure::io(
                    ErrorCode::BindFailed,
                    ErrorPhase::Existing,
                    "Existing output cannot be inspected",
                    error,
                )
                .for_existing_copy()
            })?
    } else {
        None
    };
    let action = if let Some(entry) = entry {
        let file = existing_copy::bind_inspected_existing(
            &frame,
            info,
            entry,
            &context.source_ids,
            &context.reserved_outputs,
        )?;
        let signature = file.initial_signature();
        if signature.size != expected.copy_bytes
            || SourceContentId::from_bound(&file, signature, control).map_err(|_| review_drift())?
                != expected.content.copy
        {
            return Err(review_drift());
        }
        check_existing_observation(
            signature,
            plan.read_parent(index, control)?
                .qualify(&frame.prefix, "Existing output route changed after review")?
                .directory()
                .observe_child_if_present(info.basename())
                .map_err(|_| review_drift())?,
        )?;
        PlanAction::VerifyExisting
    } else {
        if expected.action != PlanAction::Create {
            return Err(review_drift());
        }
        let entry_kind = if frame.complete {
            EntryToCreate::File
        } else {
            EntryToCreate::Directory
        };
        admit_destination_for(
            plan,
            &frame.directory,
            context,
            control,
            checks,
            RunMode::Check,
        )?;
        checks.check_entry_creation_access(&frame.directory, entry_kind)?;
        PlanAction::Create
    };
    #[cfg(test)]
    (context.after_inspection)(plan, index);
    Ok(ReviewedEdit {
        source: expected.source,
        content: expected.content,
        copy_bytes: expected.copy_bytes,
        source_route: route,
        destination: info.native_path().to_owned(),
        destination_route: frame.prefix,
        action,
    })
}

fn changed_item(data: MessageMetadata<'_>) -> ItemOutcome<'_> {
    let mut item = failure(review_drift());
    item.metadata = Some(data);
    ItemOutcome::from_failure(item)
}

pub(super) fn unapproved_item<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &mut RunContext,
    control: &RunControl,
    checks: &PublicationChecks,
    data: MessageMetadata<'a>,
) -> ItemOutcome<'a> {
    let result = plan_prepared(plan, index, source, context, control, checks, data);
    match result {
        failure if failure.failure().is_some() => failure,
        _ => changed_item(data),
    }
}

pub(super) fn require_reviewed_inspection(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &PreparedSource,
    inspection: &Inspection,
    context: &RunContext,
    control: &RunControl,
) -> Result<(), OperationFailure> {
    let Some(cohort) = &context.admitted else {
        return Ok(());
    };
    let current = ReviewedEdit::observe(plan, index, source, inspection, control)?;
    if cohort
        .get(plan.sources().items()[index].native_path())
        .is_some_and(|approved| {
            approved.admits(&current, context.publication_directories.approved_mirrors())
        })
    {
        Ok(())
    } else {
        Err(review_drift())
    }
}

fn review_drift() -> OperationFailure {
    OperationFailure::new(
        ErrorCode::AddressChanged,
        ErrorPhase::Address,
        "Source or destination differs from the admitted review",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io};

    struct ReadOnlySink;
    impl EventSink for ReadOnlySink {
        fn emit(&mut self, _: Event<'_>) -> io::Result<()> {
            panic!("A changed cohort must be refused before Create starts");
        }
    }

    fn same_length_edit(
        before: &str,
        after: &str,
    ) -> (tempfile::TempDir, RunRequest, ReviewedPlan) {
        struct CheckSink;
        impl EventSink for CheckSink {
            fn emit(&mut self, _: Event<'_>) -> io::Result<()> {
                Ok(())
            }
        }

        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("01.eml");
        let later = root.path().join("02.eml");
        let template =
            include_str!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
        fs::write(&first, template).unwrap();
        fs::write(&later, template).unwrap();
        let mut request = RunRequest::from_absolute(
            vec![first, later.clone()],
            crate::OutputLocation::BesideSource,
            RunMode::Check,
        )
        .unwrap();
        let control = RunControl::default();
        let mut approval = check_review(&request, &control, &mut CheckSink)
            .unwrap()
            .1
            .expect("Check must approve both sources");
        let edited = template.replace(before, after);
        assert_ne!(edited, template);
        assert_eq!(edited.len(), template.len());
        fs::write(&later, &edited).unwrap();

        // Establish equal native facts without assuming any timestamp behavior.
        // Leave the original Check's other evidence in the approval.
        let collected = crate::collect_sources(&request, &control).unwrap();
        let changed = collected
            .items()
            .iter()
            .find(|item| item.native_path().ends_with("02.eml"))
            .unwrap();
        let CollectedObservation::File { signature, .. } = changed.observation() else {
            panic!("Edited source must still be a regular file");
        };
        Arc::make_mut(&mut approval.facts)
            .cohort
            .get_mut(changed.native_path())
            .unwrap()
            .source = *signature;
        request.mode = RunMode::Create;
        (root, request, approval)
    }

    fn no_destination_effects() -> PublicationChecks {
        PublicationChecks {
            probe: |_, _| panic!("A changed source must be refused before probing"),
            before_binding: |_, _| panic!("A changed source must be refused before write binding"),
            ..PublicationChecks::default()
        }
    }

    fn refuses_changed_cohort(before: &str, after: &str, expected_filename: &[u8]) {
        let (root, request, approval) = same_length_edit(before, after);
        let control = RunControl::default();
        let GuardedRun::ReviewRequired(Some(failure)) = run_guarded(
            &request,
            &approval,
            &control,
            &mut ReadOnlySink,
            &no_destination_effects(),
        )
        .unwrap() else {
            panic!("Changed approval evidence must require a fresh Check")
        };
        // Approval names the operational source path, including the verbatim
        // prefix that Windows admission adds to the requested spelling.
        let expected_native = crate::selection::WorkingContext::capture(&request.working_directory)
            .unwrap()
            .operand(&request.paths[1], std::path::Path::new(""))
            .unwrap();
        assert_eq!(failure.review_source(), Some(expected_native.as_path()));
        assert_eq!(
            failure.explanation(),
            "02.eml changed after Check. No copies were written. Review the updated Check, then press Remove Attachments again."
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);

        #[derive(Default)]
        struct RenewedSink(Vec<Vec<u8>>);
        impl EventSink for RenewedSink {
            fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
                if let Event::Item(item) = event
                    && let Some(data) = item.result.metadata()
                {
                    self.0.extend(data.removed.iter().filter_map(|part| {
                        part.filename.as_ref().map(|name| name.as_bytes().to_vec())
                    }));
                }
                Ok(())
            }
        }
        let mut check = request.clone();
        check.mode = RunMode::Check;
        let mut sink = RenewedSink::default();
        let (_, renewed) = check_review(&check, &control, &mut sink).unwrap();
        assert_eq!(sink.0, [b"report.pdf".to_vec(), expected_filename.to_vec()]);
        let original = fs::read(root.path().join("02.eml")).unwrap();
        let GuardedRun::Executed(execution) =
            run_reviewed(&request, &renewed.unwrap(), &control, &mut sink).unwrap()
        else {
            panic!("A fresh Check must approve the changed bytes");
        };
        assert_eq!(execution.0.counts().created(), 2);
        let golden = include_str!("../../../../tests/contract/mime/golden/01-gmail-attachment.eml");
        assert_eq!(
            fs::read(root.path().join("01.attachments-removed.eml")).unwrap(),
            golden.as_bytes()
        );
        assert_eq!(
            fs::read(root.path().join("02.attachments-removed.eml")).unwrap(),
            golden.replace(before, after).as_bytes()
        );
        assert_eq!(fs::read(root.path().join("02.eml")).unwrap(), original);
    }

    #[test]
    fn equal_native_signature_cannot_approve_changed_attachment_name() {
        refuses_changed_cohort("report.pdf", "report.zip", b"report.zip");
    }

    #[test]
    fn equal_native_signature_cannot_approve_changed_retained_body() {
        refuses_changed_cohort("Hello Bob,", "Hello Dad,", b"report.pdf");
    }

    #[test]
    fn changed_item_reprepared_for_execution_cannot_use_admitted_review() {
        let (root, request, approval) = same_length_edit("Hello Bob,", "Hello Dad,");
        let control = RunControl::default();
        let plan = plan_destinations(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
        );
        let index = plan
            .sources()
            .items()
            .iter()
            .position(|item| item.native_path().ends_with("02.eml"))
            .unwrap();
        let SourcePreparation::Edited(source) =
            bind_source(plan.sources(), index, &control, true).unwrap()
        else {
            panic!("Changed body must still leave an actionable attachment");
        };
        let mut context = RunContext::new(plan.sources());
        context.admitted = Some(approval.facts.cohort.clone());
        context
            .publication_directories
            .track_reviewed_mirrors(&approval.mirrors);
        let checks = no_destination_effects();
        context.before_binding = checks.before_binding;
        context.after_inspection = checks.after_inspection;

        // Isolate the per-item gate from cohort admission. Its prepared source
        // has the same native facts as the approval but different bytes.
        let failed_result = execute_prepared(
            &plan,
            index,
            &source,
            &mut context,
            &control,
            &checks,
            metadata(&source),
        );
        let item = failed_result
            .failure()
            .expect("Guarded execution must refuse the changed snapshot");
        assert_eq!(
            (item.error().code(), item.error().phase()),
            (ErrorCode::AddressChanged, ErrorPhase::Address)
        );
        assert!(!item_touched_destination(item));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }
}
