//! Native approval of a bounded actionable cohort. No authority enters the wire format.
use super::*;
use crate::source::SourceContentId;
use std::path::PathBuf;

pub(super) type Cohort = HashMap<PathBuf, ReviewedEdit>;
pub(super) type MirrorEdges = HashSet<(Identity, Identity)>;

/// A complete Check's actionable work, tied to native source versions and routes.
#[derive(Clone)]
pub struct ReviewedPlan {
    request: RunRequest,
    cohort: Cohort,
    pub(super) mirrors: MirrorEdges,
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
    Check(&'a mut Option<Cohort>),
    Guard {
        approved: &'a ReviewedPlan,
        state: &'a mut GuardState,
    },
}
pub(super) enum GuardState {
    Comparing,
    Interrupted,
    Executing,
    Executed(MirrorEdges),
}

/// Check using the ordinary typed stream and additionally return native approval
/// when all actionable work was observed and the save folder was available.
pub fn check_review(
    request: &RunRequest,
    control: &RunControl,
    sink: &mut impl EventSink,
) -> Result<(RunOutcome, Option<ReviewedPlan>), InvalidRequest> {
    if request.mode != RunMode::DryRun {
        return Err(InvalidRequest::DryRunModeRequired);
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
        cohort.filter(|c| !c.is_empty()).map(|cohort| ReviewedPlan {
            request: request.clone(),
            cohort,
            mirrors: HashSet::new(),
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
        GuardState::Executed(mirrors) => {
            let mut approval = approved.clone();
            approval.mirrors = mirrors;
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
    content_id: SourceContentId,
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
            content_id: source.content_id().ok_or_else(review_drift)?,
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
            && self.content_id == current.content_id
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
    pub(super) fn admits(
        &self,
        current: &Cohort,
        plan: &DestinationPlan<'_>,
        outcome: &RunOutcome,
    ) -> bool {
        complete_review(plan, outcome)
            && self.cohort.len() == current.len()
            && self.cohort.iter().all(|(path, approved)| {
                current
                    .get(path)
                    .is_some_and(|candidate| approved.admits(candidate, &self.mirrors))
            })
    }
}

/// Reserve the full structural cohort first, then inspect one prepared candidate
/// at a time. Execution re-prepares only the current item against that inventory.
pub(super) fn review_candidate(
    plan: &DestinationPlan<'_>,
    classified: &[Option<Classification>],
    control: &RunControl,
    checks: &PublicationChecks,
) -> Cohort {
    let mut context = RunContext::new(plan.sources());
    context.reviewed = Some(HashMap::new());
    if plan.state() != DestinationPlanState::Complete {
        return HashMap::new();
    }
    for (index, classification) in classified.iter().enumerate() {
        if control.is_stopped() {
            break;
        }
        if !matches!(classification, Some(Classification::Edit))
            || plan.records()[index].failure().is_some()
        {
            continue;
        }
        if let Ok(SourcePreparation::Edited(source)) =
            bind_source(plan.sources(), index, control, true)
            && admit_destination_for(plan, index, &mut context, control, checks, RunMode::DryRun)
                .is_ok()
        {
            plan_prepared(
                plan,
                index,
                &source,
                &mut context,
                control,
                checks,
                metadata(&source),
            );
        }
    }
    context.reviewed.take().unwrap()
}

fn changed_item(data: MessageMetadata<'_>) -> ItemResult<'_> {
    let mut item = failure(review_drift());
    item.metadata = Some(data);
    ItemResult::Failed(item)
}

fn unapproved_item<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &mut RunContext,
    control: &RunControl,
    checks: &PublicationChecks,
    data: MessageMetadata<'a>,
) -> ItemResult<'a> {
    let result = match admit_destination_for(plan, index, context, control, checks, RunMode::DryRun)
    {
        Ok(()) => plan_prepared(plan, index, source, context, control, checks, data),
        Err(error) => {
            let mut item = publication_admission_failure(error);
            item.metadata = Some(data);
            ItemResult::Failed(item)
        }
    };
    match result {
        failure @ ItemResult::Failed(_) => failure,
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

pub(super) fn execute_reviewed_item<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &mut RunContext,
    control: &RunControl,
    checks: &PublicationChecks,
    data: MessageMetadata<'a>,
) -> ItemResult<'a> {
    if context
        .admitted
        .as_ref()
        .is_none_or(|cohort| !cohort.contains_key(plan.sources().items()[index].native_path()))
    {
        return unapproved_item(plan, index, source, context, control, checks, data);
    }
    let inspection = match inspect_existing(plan, index, source, context, control, data) {
        Ok(value) => value,
        Err(error) => return ItemResult::Failed(error),
    };
    #[cfg(test)]
    (checks.after_inspection)(plan, index);
    if let Err(error) =
        require_reviewed_inspection(plan, index, source, &inspection, context, control)
            .and_then(|()| source_before_publication(source))
    {
        let mut item = failure(error);
        item.metadata = Some(data);
        item.existing = inspection.existing();
        return ItemResult::Failed(item);
    }
    let frame = match &inspection {
        Inspection::Missing(frame) => frame,
        Inspection::Matching(matched) => &matched.frame,
    };
    let admission = admit_output_root(plan, context, control, checks, RunMode::Create)
        .and_then(|()| checks.admit(&frame.directory, RunMode::Create, context, control));
    if let Err(error) = admission {
        let mut item = publication_admission_failure(error);
        item.metadata = Some(data);
        return ItemResult::Failed(item);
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
            RunMode::DryRun,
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
        approval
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
            existing_file_sync: |_, _| panic!("A changed source must be refused before resync"),
            ..PublicationChecks::default()
        }
    }

    fn refuses_changed_cohort(before: &str, after: &str, expected_filename: &[u8]) {
        let (root, request, approval) = same_length_edit(before, after);
        let control = RunControl::default();
        assert!(matches!(
            run_guarded(
                &request,
                &approval,
                &control,
                &mut ReadOnlySink,
                &no_destination_effects()
            )
            .unwrap(),
            GuardedRun::ReviewRequired(_)
        ));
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
        check.mode = RunMode::DryRun;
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
        context.admitted = Some(approval.cohort);
        context
            .publication_directories
            .track_reviewed_mirrors(&approval.mirrors);
        let checks = no_destination_effects();
        context.before_binding = checks.before_binding;
        context.existing_file_sync = checks.existing_file_sync;

        // Isolate the per-item gate from cohort admission. Its prepared source
        // has the same native facts as the approval but different bytes.
        let ItemResult::Failed(item) = execute_reviewed_item(
            &plan,
            index,
            &source,
            &mut context,
            &control,
            &checks,
            metadata(&source),
        ) else {
            panic!("Guarded execution must refuse the changed snapshot");
        };
        assert_eq!(
            (item.error().code(), item.error().phase()),
            (ErrorCode::AddressChanged, ErrorPhase::Address)
        );
        assert!(!item_touched_destination(&item));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }
}
