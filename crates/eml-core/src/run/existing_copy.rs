//! Existing-copy inspection and qualification.
use super::*;

pub(super) fn existing_error(error: ExistingComparisonError) -> OperationFailure {
    match error {
        ExistingComparisonError::Interrupted => interrupted(ErrorPhase::Existing),
        ExistingComparisonError::SourceAlias => OperationFailure::new(
            ErrorCode::SourceDestinationAlias,
            ErrorPhase::Existing,
            "Existing output aliases the held source",
        ),
        ExistingComparisonError::Source(error) => source_error(error, ErrorPhase::Read),
        ExistingComparisonError::Existing(BoundFileError::ObservationFailed(error)) => {
            OperationFailure::io(
                ErrorCode::BindFailed,
                ErrorPhase::Existing,
                "Existing copy binding cannot be inspected",
                error,
            )
            .for_existing_copy()
        }
        ExistingComparisonError::Read(error) => OperationFailure::io(
            ErrorCode::ReadFailed,
            ErrorPhase::Existing,
            "Existing copy data cannot be read",
            error,
        )
        .for_existing_copy(),
        ExistingComparisonError::Existing(_) => OperationFailure::new(
            ErrorCode::DestinationExists,
            ErrorPhase::Existing,
            "Existing copy binding changed during comparison",
        ),
    }
}
pub(super) fn observation(
    identity: Identity,
    bytes_equal: Option<bool>,
    stable: bool,
) -> ExistingObservation {
    ExistingObservation {
        identity: Some(identity),
        bytes_equal,
        stable,
        address: AddressState::NotChecked,
        file_sync: None,
        namespace_sync: NamespaceObservation::unattempted(),
    }
}
pub(super) fn open_existing(
    parent: &BoundDirectory,
    info: &crate::DestinationInfo,
) -> Result<BoundFile, BoundFileError> {
    parent.open_file(info.basename(), false)
}

pub(super) struct MatchingInspection {
    pub(super) frame: crate::destination::ReadOnlyParent,
    pub(super) comparison: crate::ComparedExisting,
}
pub(super) enum Inspection {
    Missing(crate::destination::ReadOnlyParent),
    Matching(Box<MatchingInspection>),
}
impl Inspection {
    pub(super) fn existing(&self) -> Option<ExistingObservation> {
        match self {
            Self::Missing(_) => None,
            Self::Matching(matched) => Some(observation(
                matched.comparison.signature().identity,
                Some(true),
                true,
            )),
        }
    }
}
pub(super) fn inspect_existing<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &RunContext,
    control: &RunControl,
    data: MessageMetadata<'a>,
) -> Result<Inspection, Box<ItemFailure<'a>>> {
    let fail = |error, existing| {
        let mut item = failure(error);
        item.metadata = Some(data);
        item.existing = existing;
        item
    };
    checkpoint(control, ErrorPhase::Existing).map_err(|error| fail(error, None))?;
    let frame = plan
        .read_parent(index, control)
        .map_err(|error| fail(error, None))?;
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    for (&mirror, &owner) in frame.prefix.iter().skip(1).zip(info.mirror_owners()) {
        context
            .publication_directories
            .check_mirror_owner(mirror, owner)
            .map_err(|error| fail(error, None))?;
    }
    let entry = if frame.complete {
        frame
            .directory
            .observe_child_if_present(info.basename())
            .map_err(|error| {
                fail(
                    OperationFailure::io(
                        ErrorCode::BindFailed,
                        ErrorPhase::Existing,
                        "Existing output cannot be inspected",
                        error,
                    )
                    .for_existing_copy(),
                    None,
                )
            })?
    } else {
        None
    };
    let Some(entry) = entry else {
        source
            .revalidate()
            .map_err(|error| fail(source_error(error, ErrorPhase::Read), None))?;
        checkpoint(control, ErrorPhase::Existing).map_err(|error| fail(error, None))?;
        #[cfg(test)]
        (context.after_inspection)(plan, index);
        return Ok(Inspection::Missing(frame));
    };
    let initial = Some(observation(entry.identity, None, false));
    if let Some(&winner) = context.published_outputs.get(&entry.identity) {
        let error = OperationFailure::new(
            ErrorCode::DestinationExists,
            ErrorPhase::Existing,
            "Another item in this run already published this copy name",
        );
        let error = if let Some(path) = plan.display_path(winner) {
            error.for_occupied_copy(path)
        } else {
            error
        };
        return Err(fail(error, initial));
    }
    let bound = bind_inspected_existing(
        &frame,
        info,
        entry,
        &context.source_ids,
        &context.reserved_outputs,
    )
    .map_err(|error| fail(error, initial))?;
    #[cfg(not(test))]
    let comparison = compare_existing(source, bound, control);
    #[cfg(test)]
    let comparison = crate::existing_copy::compare_existing_with(
        source,
        bound,
        control,
        || source.revalidate(),
        |file, buffer, offset| (context.read_existing)(plan, file, buffer, offset),
    );
    let compared = match comparison {
        Ok(value) => value,
        Err(error) => {
            let observed = observation(error.identity(), error.bytes_equal(), error.stable());
            return Err(fail(comparison_failure(error), Some(observed)));
        }
    };
    let mut observed = observation(
        compared.signature().identity,
        Some(compared.bytes_equal()),
        true,
    );
    if let Err(error) = qualify_inspected_existing(
        plan,
        index,
        &frame,
        &compared,
        source,
        control,
        &mut observed,
    ) {
        observed.address = unpublished_address(error.code());
        return Err(fail(error, Some(observed)));
    }
    if !compared.bytes_equal() {
        return Err(fail(
            OperationFailure::new(
                ErrorCode::DestinationExists,
                ErrorPhase::Existing,
                "Existing output bytes differ from the verified copy",
            ),
            Some(observed),
        ));
    }
    #[cfg(test)]
    (context.after_inspection)(plan, index);
    Ok(Inspection::Matching(Box::new(MatchingInspection {
        frame,
        comparison: compared,
    })))
}
pub(super) fn check_existing_observation(
    expected: FileSignature,
    entry: Option<EntryObservation>,
) -> Result<(), OperationFailure> {
    let Some(entry) = entry else {
        return Err(OperationFailure::new(
            ErrorCode::AddressChanged,
            ErrorPhase::Address,
            "Previously observed existing output is missing",
        ));
    };
    if entry.identity != expected.identity {
        return Err(OperationFailure::new(
            ErrorCode::AddressChanged,
            ErrorPhase::Address,
            "Existing output address designates a different file",
        ));
    }
    if entry.kind != EntryKind::File || entry.file != Some(expected) {
        return Err(OperationFailure::new(
            ErrorCode::DestinationExists,
            ErrorPhase::Existing,
            "Existing output changed after byte comparison",
        ));
    }
    Ok(())
}
pub(super) fn comparison_failure(error: crate::ExistingComparisonFailure) -> OperationFailure {
    // Into-error preserves native causes without formatting source/header payload.
    existing_error(error.into_error())
}
pub(super) fn final_address_error(error: OperationFailure) -> OperationFailure {
    match error.code() {
        ErrorCode::AddressChanged => error,
        ErrorCode::SourceChanged => error.with_context(
            ErrorCode::SourceChanged,
            ErrorPhase::Publish,
            "Source binding changed during final qualification",
        ),
        _ => error.with_context(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "Requested copy address cannot be qualified",
        ),
    }
}
pub(super) fn guard_existing_identity(
    identity: Identity,
    ids: &HashSet<Identity>,
    reserved: &HashSet<Identity>,
    phase: ErrorPhase,
) -> Result<(), OperationFailure> {
    let code = if ids.contains(&identity) {
        Some(ErrorCode::SourceDestinationAlias)
    } else if reserved.contains(&identity) {
        Some(ErrorCode::DestinationCollision)
    } else {
        None
    };
    if let Some(code) = code {
        Err(OperationFailure::new(
            code,
            phase,
            "Output violates a run identity reservation",
        ))
    } else {
        Ok(())
    }
}
fn qualify_matching<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &PreparedSource,
    matched: &MatchingInspection,
    control: &RunControl,
    data: MessageMetadata<'a>,
) -> Result<crate::ExistingCopy, Box<ItemFailure<'a>>> {
    let compared = &matched.comparison;
    let mut observed = observation(compared.signature().identity, Some(true), true);
    let qualification =
        rebind_source_root(plan.sources(), index, ErrorPhase::Read).and_then(|_| {
            qualify_inspected_existing(
                plan,
                index,
                &matched.frame,
                compared,
                source,
                control,
                &mut observed,
            )
        });
    if let Err(error) = qualification {
        observed.address = unpublished_address(error.code());
        let mut item = failure(error);
        item.metadata = Some(data);
        item.existing = Some(observed);
        return Err(item);
    }
    observed.address = AddressState::Verified;
    Ok(crate::ExistingCopy::qualify(observed).expect("qualified read-only comparison"))
}

pub(super) fn settle_existing<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &PreparedSource,
    matched: &MatchingInspection,
    context: &mut RunContext,
    control: &RunControl,
    data: MessageMetadata<'a>,
) -> ItemOutcome<'a> {
    let copy = match qualify_matching(plan, index, source, matched, control, data) {
        Ok(copy) => copy,
        Err(item) => return ItemOutcome::from_failure(item),
    };
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    for (&mirror, &owner) in matched
        .frame
        .prefix
        .iter()
        .skip(1)
        .zip(info.mirror_owners())
    {
        if let Err(error) = context.publication_directories.claim_mirror(mirror, owner) {
            let mut item = failure(error);
            item.metadata = Some(data);
            item.existing = Some(copy.observation().clone());
            return ItemOutcome::from_failure(item);
        }
    }
    context
        .reserved_outputs
        .insert(matched.comparison.signature().identity);
    ItemOutcome::Verified(copy, data)
}

pub(super) fn bind_inspected_existing(
    frame: &crate::destination::ReadOnlyParent,
    info: &crate::DestinationInfo,
    entry: EntryObservation,
    ids: &HashSet<Identity>,
    reserved_outputs: &HashSet<Identity>,
) -> Result<BoundFile, OperationFailure> {
    if ids.contains(&entry.identity) {
        return Err(OperationFailure::new(
            ErrorCode::SourceDestinationAlias,
            ErrorPhase::Existing,
            "Existing output aliases a selected source",
        ));
    }
    if reserved_outputs.contains(&entry.identity) {
        return Err(OperationFailure::new(
            ErrorCode::DestinationCollision,
            ErrorPhase::Existing,
            "Existing output belongs to another item in this run",
        ));
    }
    if entry.kind != EntryKind::File {
        return Err(OperationFailure::new(
            ErrorCode::DestinationExists,
            ErrorPhase::Existing,
            "Existing output is not an ordinary regular file",
        ));
    }
    let bound = open_existing(&frame.directory, info)
        .map_err(|error| existing_error(ExistingComparisonError::Existing(error)))?;
    if Some(bound.initial_signature()) != entry.file {
        return Err(OperationFailure::new(
            ErrorCode::DestinationExists,
            ErrorPhase::Existing,
            "Existing output changed while opening",
        ));
    }
    // Repeat aliases against the actual opened ordinary object, not only metadata.
    if ids.contains(&bound.initial_signature().identity)
        || reserved_outputs.contains(&bound.initial_signature().identity)
    {
        let code = if ids.contains(&bound.initial_signature().identity) {
            ErrorCode::SourceDestinationAlias
        } else {
            ErrorCode::DestinationCollision
        };
        return Err(OperationFailure::new(
            code,
            ErrorPhase::Existing,
            "Opened existing output violates a run identity reservation",
        ));
    }
    Ok(bound)
}

pub(super) fn qualify_inspected_existing(
    plan: &DestinationPlan<'_>,
    index: usize,
    frame: &crate::destination::ReadOnlyParent,
    compared: &crate::ComparedExisting,
    source: &PreparedSource,
    control: &RunControl,
    observed: &mut ExistingObservation,
) -> Result<(), OperationFailure> {
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    checkpoint(control, ErrorPhase::Existing)?;
    let current = plan.read_parent(index, control)?.qualify(
        &frame.prefix,
        "Existing output route changed after inspection",
    )?;
    let entry = current
        .directory()
        .observe_child_if_present(info.basename())
        .map_err(|error| {
            observed.stable = false;
            OperationFailure::io(
                ErrorCode::AddressUnverified,
                ErrorPhase::Address,
                "Existing output address cannot be inspected",
                error,
            )
        })?;
    check_existing_observation(compared.signature(), entry)
        .inspect_err(|_| observed.stable = false)?;
    compared.revalidate().map_err(|error| {
        observed.stable = false;
        existing_error(ExistingComparisonError::Existing(error))
    })?;
    source
        .revalidate()
        .map_err(|error| source_error(error, ErrorPhase::Read))?;
    checkpoint(control, ErrorPhase::Existing)
}

#[test]
fn existing_copy_checks_both_reservation_sets_against_the_opened_identity() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("a.eml");
    std::fs::write(&source, b"source").unwrap();
    std::fs::write(root.path().join("a.attachments-removed.eml"), b"existing").unwrap();
    let request = RunRequest::from_absolute(
        vec![source],
        crate::OutputLocation::BesideSource,
        RunMode::Check,
    )
    .unwrap();
    let control = RunControl::default();
    let plan = plan_destinations(
        crate::collect_sources(&request, &control).unwrap(),
        &control,
    );
    let frame = plan.read_parent(0, &control).unwrap();
    let info = plan.records()[0].destination().unwrap();
    let mut entry = frame.directory.observe_child(info.basename()).unwrap();
    let held = entry.identity;
    // Keep the file signature intact while supplying an inconsistent entry
    // identity to verify the check that uses the actual opened handle.
    entry.identity = frame.directory.identity();
    assert_ne!(entry.identity, held);
    for (sources, outputs, expected) in [
        (
            HashSet::from([held]),
            HashSet::new(),
            ErrorCode::SourceDestinationAlias,
        ),
        (
            HashSet::new(),
            HashSet::from([held]),
            ErrorCode::DestinationCollision,
        ),
    ] {
        let Err(error) = bind_inspected_existing(&frame, info, entry, &sources, &outputs) else {
            panic!("The bound file identity is reserved");
        };
        assert_eq!(error.code(), expected);
    }
}
