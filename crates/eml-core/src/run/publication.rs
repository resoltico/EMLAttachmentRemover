//! Candidate publication, independent effects and final qualification.
use super::*;

pub(super) fn no_cleanup() -> CleanupReceipt {
    CleanupReceipt {
        state: CleanupState::NotNeeded,
        residual_name: None,
        native_code: None,
    }
}
pub(super) fn new_copy_failure<'a>(
    error: OperationFailure,
    data: MessageMetadata<'a>,
    identity: Option<Identity>,
    file_sync: Option<crate::fs::SyncReceipt>,
    namespace_sync: NamespaceObservation,
    cleanup: CleanupReceipt,
) -> Box<ItemFailure<'a>> {
    let mut item = failure(error);
    let address = unpublished_address(item.error.code());
    item.metadata = Some(data);
    item.effect = FailureEffect::NotPublished {
        candidate_identity: identity,
        address,
        file_sync,
        namespace_sync,
        cleanup,
    };
    item
}
pub(super) fn source_before_publication(source: &PreparedSource) -> Result<(), OperationFailure> {
    source.revalidate().map_err(|error| match error {
        BoundFileError::Changed | BoundFileError::NotRegular => OperationFailure::new(
            ErrorCode::SourceChanged,
            ErrorPhase::Publish,
            "Source changed before or after the publication edge",
        ),
        BoundFileError::ObservationFailed(error) => OperationFailure::io(
            ErrorCode::ReadFailed,
            ErrorPhase::Read,
            "Source binding cannot be revalidated",
            error,
        ),
    })
}
pub(super) fn destination_still_absent(
    binding: &crate::binding::DestinationBinding,
    info: &crate::DestinationInfo,
    ids: &HashSet<Identity>,
    reserved: &HashSet<Identity>,
) -> Result<(), OperationFailure> {
    if let Some(entry) = binding
        .directory()
        .observe_child_if_present(info.basename())
        .map_err(|error| {
            OperationFailure::io(
                ErrorCode::BindFailed,
                ErrorPhase::Stage,
                "Final destination cannot be inspected",
                error,
            )
        })?
    {
        guard_existing_identity(entry.identity, ids, reserved, ErrorPhase::Publish)?;
        return Err(OperationFailure::new(
            ErrorCode::DestinationExists,
            ErrorPhase::Publish,
            "Another entry won the final destination before publication",
        ));
    }
    Ok(())
}
pub(super) fn stage_failure(
    error: crate::fs::StageFailure,
    checkpoint_stopped: bool,
) -> (
    OperationFailure,
    Option<crate::fs::SyncReceipt>,
    CleanupReceipt,
) {
    let phase = match error.operation {
        crate::fs::StageOperation::Create => ErrorPhase::Stage,
        crate::fs::StageOperation::Write => ErrorPhase::Write,
        crate::fs::StageOperation::Sync => ErrorPhase::Sync,
    };
    let code = if checkpoint_stopped {
        ErrorCode::Interrupted
    } else {
        match error.operation {
            crate::fs::StageOperation::Create => ErrorCode::StageFailed,
            crate::fs::StageOperation::Write => ErrorCode::WriteFailed,
            crate::fs::StageOperation::Sync => ErrorCode::FileSyncFailed,
        }
    };
    (
        OperationFailure::io(code, phase, "The copy could not be written", error.error),
        error.file_sync,
        error.cleanup,
    )
}
pub(super) fn reconcile_held_effect(
    state: crate::fs::PublicationState,
    binding: &crate::binding::DestinationBinding,
    identity: Identity,
    name: &std::ffi::OsStr,
) -> crate::fs::PublicationState {
    if state == crate::fs::PublicationState::Unknown
        && binding
            .directory()
            .observe_child_if_present(name)
            .ok()
            .flatten()
            .is_some_and(|entry| entry.identity == identity)
    {
        crate::fs::PublicationState::Published
    } else {
        state
    }
}
pub(super) fn record_publication_address(
    result: Result<(), OperationFailure>,
    state: &mut crate::fs::PublicationState,
    error: &mut Option<OperationFailure>,
) -> AddressState {
    match result {
        Ok(()) => {
            if *state == crate::fs::PublicationState::Unknown {
                *state = crate::fs::PublicationState::Published;
            }
            AddressState::Verified
        }
        Err(failure) => {
            let address = if failure.code() == ErrorCode::AddressChanged {
                AddressState::Changed
            } else {
                AddressState::Unknown
            };
            if error.is_none() {
                *error = Some(failure);
            }
            address
        }
    }
}
pub(super) fn verify_published_address(
    plan: &DestinationPlan<'_>,
    index: usize,
    binding: &crate::binding::DestinationBinding,
    identity: Identity,
    source: &PreparedSource,
    confirmed: &mut bool,
) -> Result<(), OperationFailure> {
    let finish = RunControl::default();
    binding
        .check_held(&finish, true)
        .map_err(final_address_error)?;
    let frame = plan
        .read_parent(index, &finish)
        .map_err(final_address_error)?
        .qualify(
            &binding.identities(),
            "Published copy's requested directory address changed",
        )?;
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    let entry = frame
        .directory()
        .observe_child_if_present(info.basename())
        .map_err(|error| {
            OperationFailure::io(
                ErrorCode::AddressUnverified,
                ErrorPhase::Address,
                "Published final name cannot be inspected",
                error,
            )
        })?;
    let Some(entry) = entry else {
        return Err(OperationFailure::new(
            if *confirmed {
                ErrorCode::AddressChanged
            } else {
                ErrorCode::AddressUnverified
            },
            ErrorPhase::Address,
            "Published final name is no longer present",
        ));
    };
    if entry.identity != identity {
        return Err(OperationFailure::new(
            if *confirmed {
                ErrorCode::AddressChanged
            } else {
                ErrorCode::AddressUnverified
            },
            ErrorPhase::Address,
            "Published final name now designates another object",
        ));
    }
    // Positive final candidate identity proves effect before later qualification.
    *confirmed = true;
    if entry.kind != EntryKind::File {
        return Err(OperationFailure::new(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "Published object is no longer an ordinary file",
        ));
    }
    let compared = qualify_published_file(&frame, info, identity, source, &finish)?;
    let final_frame = plan
        .read_parent(index, &finish)
        .map_err(final_address_error)?
        .qualify(
            frame.identities(),
            "Published address changed during final comparison",
        )?;
    let final_entry = final_frame
        .directory()
        .observe_child_if_present(info.basename())
        .map_err(|error| {
            OperationFailure::io(
                ErrorCode::AddressUnverified,
                ErrorPhase::Address,
                "Published address could not be rechecked",
                error,
            )
        })?;
    check_existing_observation(compared.signature(), final_entry).map_err(final_address_error)?;
    compared.revalidate().map_err(|error| {
        final_address_error(existing_error(ExistingComparisonError::Existing(error)))
    })?;
    source_before_publication(source)?;
    Ok(())
}
pub(super) fn publish_item<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    frame: crate::destination::ReadOnlyParent,
    context: &mut RunContext,
    control: &RunControl,
    data: MessageMetadata<'a>,
) -> ItemResult<'a> {
    let (mut binding, ready) =
        match prepare_candidate(plan, index, source, frame, context, control, data) {
            Ok(value) => value,
            Err(error) => return ItemResult::Failed(error),
        };
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    let identity = ready.identity();
    let file_sync = ready.file_sync();
    let before_edge =
        check_publication_edge(plan, index, source, &binding, identity, context, control);
    if let Err(error) = before_edge {
        let namespace = binding.namespace();
        let cleanup =
            binding.cleanup_before_publication(ready.cleanup(), &mut context.pending_layout);
        return ItemResult::Failed(new_copy_failure(
            error,
            data,
            Some(identity),
            Some(file_sync),
            namespace,
            cleanup,
        ));
    }
    let attempt = ready.publish(info.basename());
    let (mut evidence, candidate) = PublicationEvidence::from_attempt(attempt, &binding, info);
    evidence.observe_effect(source, &mut binding, context);
    // Keep the candidate alive through final identity observations. Stop cannot roll back the edge.
    if evidence.state != crate::fs::PublicationState::NotPublished {
        evidence.record_address(plan, index, &binding, source);
    }
    let cleanup = candidate.cleanup();
    if evidence.state == crate::fs::PublicationState::NotPublished {
        let namespace = binding.namespace();
        let cleanup = binding.cleanup_before_publication(cleanup, &mut context.pending_layout);
        return ItemResult::Failed(new_copy_failure(
            evidence.error.unwrap_or_else(|| {
                OperationFailure::new(
                    ErrorCode::WriteFailed,
                    ErrorPhase::Publish,
                    "Publication did not occur",
                )
            }),
            data,
            Some(identity),
            Some(file_sync),
            namespace,
            cleanup,
        ));
    }
    evidence.record_cleanup(&cleanup);
    evidence.into_result(data, binding.namespace(), cleanup)
}

fn qualify_published_file(
    frame: &crate::destination::QualifiedParent,
    info: &crate::DestinationInfo,
    identity: Identity,
    source: &PreparedSource,
    finish: &RunControl,
) -> Result<crate::ComparedExisting, OperationFailure> {
    let file = open_existing(frame.directory(), info).map_err(published_open_failure)?;
    if file.initial_signature().identity != identity {
        return Err(OperationFailure::new(
            ErrorCode::AddressChanged,
            ErrorPhase::Address,
            "Published file changed while reopening",
        ));
    }
    let compared = compare_existing(source, file, finish)
        .map_err(|error| published_comparison_failure(error.into_error()))?;
    if !compared.bytes_equal() {
        return Err(OperationFailure::new(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "Published file no longer matches verified bytes",
        ));
    }
    Ok(compared)
}

fn published_open_failure(error: BoundFileError) -> OperationFailure {
    match error {
        BoundFileError::ObservationFailed(error) => OperationFailure::io(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "Published file cannot be reopened without following links",
            error,
        ),
        _ => OperationFailure::new(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "Published file could not be rebound as ordinary",
        ),
    }
}

fn published_comparison_failure(error: ExistingComparisonError) -> OperationFailure {
    match error {
        ExistingComparisonError::Source(BoundFileError::Changed | BoundFileError::NotRegular) => {
            OperationFailure::new(
                ErrorCode::SourceChanged,
                ErrorPhase::Publish,
                "Source changed after publication",
            )
        }
        ExistingComparisonError::Source(BoundFileError::ObservationFailed(error))
        | ExistingComparisonError::Existing(BoundFileError::ObservationFailed(error))
        | ExistingComparisonError::Read(error) => OperationFailure::io(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "Final source/copy qualification could not complete",
            error,
        ),
        _ => OperationFailure::new(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "Final copy comparison could not be qualified",
        ),
    }
}

fn prepare_candidate<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    frame: crate::destination::ReadOnlyParent,
    context: &mut RunContext,
    control: &RunControl,
    data: MessageMetadata<'a>,
) -> Result<
    (
        crate::binding::DestinationBinding,
        crate::fs::ReadyCandidate,
    ),
    Box<ItemFailure<'a>>,
> {
    let binding = match crate::binding::DestinationBinding::acquire(
        plan,
        index,
        &frame,
        control,
        &mut context.pending_layout,
    ) {
        Ok(value) => value,
        Err(error) => {
            return Err(new_copy_failure(
                error.error,
                data,
                None,
                None,
                error.namespace,
                error.cleanup,
            ));
        }
    };
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    let before_stage = (|| {
        checkpoint(control, ErrorPhase::Stage)?;
        source_before_publication(source)?;
        destination_still_absent(
            &binding,
            info,
            &context.source_ids,
            &context.output_candidates,
        )
    })();
    if let Err(error) = before_stage {
        let namespace = binding.namespace();
        let cleanup = binding.cleanup_before_publication(no_cleanup(), &mut context.pending_layout);
        return Err(new_copy_failure(
            error, data, None, None, namespace, cleanup,
        ));
    }
    let mut checkpoint_stopped = false;
    let ready = match binding
        .directory()
        .stage_bytes(source.message().as_bytes(), || {
            if control.is_stopped() {
                checkpoint_stopped = true;
                Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
            } else {
                Ok(())
            }
        }) {
        Ok(value) => value,
        Err(error) => {
            let (error, sync, cleanup) = stage_failure(error, checkpoint_stopped);
            let namespace = binding.namespace();
            let cleanup = binding.cleanup_before_publication(cleanup, &mut context.pending_layout);
            return Err(new_copy_failure(
                error, data, None, sync, namespace, cleanup,
            ));
        }
    };
    Ok((binding, ready))
}

fn check_publication_edge(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &PreparedSource,
    binding: &crate::binding::DestinationBinding,
    identity: Identity,
    context: &RunContext,
    control: &RunControl,
) -> Result<(), OperationFailure> {
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    checkpoint(control, ErrorPhase::Publish)?;
    source_before_publication(source)?;
    binding.check_held(control, false)?;
    plan.read_parent(index, control)?.qualify(
        &binding.identities(),
        "Destination route changed before publication",
    )?;
    guard_existing_identity(
        identity,
        &context.source_ids,
        &context.output_candidates,
        ErrorPhase::Publish,
    )?;
    destination_still_absent(
        binding,
        info,
        &context.source_ids,
        &context.output_candidates,
    )?;
    checkpoint(control, ErrorPhase::Publish)
}

/// Observed facts while a real candidate continues to hold native identity.
/// Receipt qualification remains independent from whether publication happened.
struct PublicationEvidence {
    state: crate::fs::PublicationState,
    confirmed: bool,
    error: Option<OperationFailure>,
    address: AddressState,
    identity: Identity,
    file_sync: crate::fs::SyncReceipt,
}
impl PublicationEvidence {
    fn from_attempt(
        attempt: crate::fs::PublishAttempt,
        binding: &crate::binding::DestinationBinding,
        info: &crate::DestinationInfo,
    ) -> (Self, crate::fs::PublicationCandidate) {
        let collision = attempt.is_name_collision();
        let unsupported = attempt.is_unsupported();
        let (state, candidate, native_error) = (attempt.state, attempt.candidate, attempt.error);
        let identity = candidate.identity();
        let state = reconcile_held_effect(state, binding, identity, info.basename());
        let confirmed = state == crate::fs::PublicationState::Published;
        let error = native_error.map(|error| {
            OperationFailure::io(
                if collision {
                    ErrorCode::DestinationExists
                } else if unsupported {
                    ErrorCode::DestinationUnsupported
                } else {
                    ErrorCode::WriteFailed
                },
                ErrorPhase::Publish,
                "Atomic no-replace publication returned a native failure",
                error,
            )
        });
        let file_sync = candidate.file_sync();
        (
            Self {
                state,
                confirmed,
                error,
                address: AddressState::Unknown,
                identity,
                file_sync,
            },
            candidate,
        )
    }
    fn observe_effect(
        &mut self,
        source: &PreparedSource,
        binding: &mut crate::binding::DestinationBinding,
        context: &mut RunContext,
    ) {
        if self.state != crate::fs::PublicationState::NotPublished {
            context.output_candidates.insert(self.identity);
            if let Err(failure) = binding.final_sync()
                && self.error.is_none()
            {
                self.error = Some(failure);
            }
            if let Err(failure) = source_before_publication(source)
                && self.error.is_none()
            {
                self.error = Some(failure);
            }
        }
    }
    fn record_address(
        &mut self,
        plan: &DestinationPlan<'_>,
        index: usize,
        binding: &crate::binding::DestinationBinding,
        source: &PreparedSource,
    ) {
        self.address = record_publication_address(
            verify_published_address(
                plan,
                index,
                binding,
                self.identity,
                source,
                &mut self.confirmed,
            ),
            &mut self.state,
            &mut self.error,
        );
    }
    fn record_cleanup(&mut self, cleanup: &CleanupReceipt) {
        if (!matches!(
            cleanup.state,
            CleanupState::NotNeeded | CleanupState::Complete
        ) || cleanup.native_code.is_some())
            && self.error.is_none()
        {
            self.error = Some(OperationFailure::new(
                ErrorCode::CleanupFailed,
                ErrorPhase::Cleanup,
                "Owned staging cleanup or candidate release did not complete",
            ));
        }
    }
    fn into_result<'a>(
        mut self,
        data: MessageMetadata<'a>,
        namespace: NamespaceObservation,
        cleanup: CleanupReceipt,
    ) -> ItemResult<'a> {
        if self.confirmed {
            self.state = crate::fs::PublicationState::Published;
        }
        if self.state == crate::fs::PublicationState::Published {
            let publication = crate::PublishedCopy::observed(
                self.identity,
                self.address,
                Some(self.file_sync),
                namespace,
                cleanup,
            );
            if self.error.is_none() {
                match crate::CreatedCopy::qualify(publication) {
                    Ok(copy) => return ItemResult::Created(copy, data),
                    Err(publication) => {
                        let mut item = failure(OperationFailure::new(
                            ErrorCode::AddressUnverified,
                            ErrorPhase::Address,
                            "Published copy did not meet every qualification requirement",
                        ));
                        item.metadata = Some(data);
                        item.effect = FailureEffect::Published(*publication);
                        return ItemResult::Failed(item);
                    }
                }
            }
            let mut item = failure(self.error.expect("known publication failure"));
            item.metadata = Some(data);
            item.effect = FailureEffect::Published(publication);
            ItemResult::Failed(item)
        } else {
            let mut item = failure(self.error.unwrap_or_else(|| {
                OperationFailure::new(
                    ErrorCode::WriteFailed,
                    ErrorPhase::Publish,
                    "Publication could not be confirmed",
                )
            }));
            item.metadata = Some(data);
            item.effect = FailureEffect::Unknown(crate::UnknownPublication::observed(
                Some(self.identity),
                self.address,
                Some(self.file_sync),
                namespace,
                cleanup,
            ));
            ItemResult::Failed(item)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_file_failures_keep_the_observation_and_native_cause() {
        let native = || BoundFileError::ObservationFailed(std::io::Error::from_raw_os_error(5));
        for error in [
            published_open_failure(native()),
            published_comparison_failure(ExistingComparisonError::Source(native())),
            published_comparison_failure(ExistingComparisonError::Existing(native())),
            published_comparison_failure(ExistingComparisonError::Read(
                std::io::Error::from_raw_os_error(5),
            )),
        ] {
            assert_eq!(
                (error.code(), error.phase()),
                (ErrorCode::AddressUnverified, ErrorPhase::Address)
            );
            assert_eq!(error.native_error().unwrap().raw_os_error(), Some(5));
        }
        let source =
            published_comparison_failure(ExistingComparisonError::Source(BoundFileError::Changed));
        assert_eq!(
            (source.code(), source.phase()),
            (ErrorCode::SourceChanged, ErrorPhase::Publish)
        );
        assert!(source.native_error().is_none());
    }

    #[test]
    fn native_publication_observes_success_and_collision_without_losing_identity() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.eml");
        std::fs::write(&source, b"Subject: Test\r\n\r\nBody\r\n").unwrap();
        let request = RunRequest::from_absolute(
            vec![source],
            crate::OutputLocation::BesideSource,
            RunMode::Create,
        )
        .unwrap();
        let control = RunControl::default();
        let plan = plan_destinations(collect_sources(&request, &control).unwrap(), &control);
        let frame = plan.read_parent(0, &control).unwrap();
        let binding = crate::binding::DestinationBinding::acquire(
            &plan,
            0,
            &frame,
            &control,
            &mut crate::binding::PendingLayout::default(),
        )
        .ok()
        .unwrap();
        let info = plan.records()[0].destination().unwrap();
        for (contents, confirmed, expected) in [
            (b"published".as_slice(), true, None),
            (
                b"replacement".as_slice(),
                false,
                Some(ErrorCode::DestinationExists),
            ),
        ] {
            let ready = binding
                .directory()
                .stage_bytes(contents, || Ok(()))
                .unwrap();
            let identity = ready.identity();
            let attempt = ready.publish(info.basename());
            let (evidence, candidate) = PublicationEvidence::from_attempt(attempt, &binding, info);
            assert_eq!(evidence.confirmed, confirmed);
            assert_eq!(
                evidence.state == crate::fs::PublicationState::Published,
                confirmed
            );
            assert_eq!(
                evidence.error.as_ref().map(OperationFailure::code),
                expected
            );
            assert_eq!(evidence.identity, identity);
            assert!(candidate.cleanup().succeeded());
            assert_eq!(std::fs::read(info.native_path()).unwrap(), b"published");
        }
    }

    #[test]
    fn cleanup_preserves_prior_failure_and_fails_for_either_cleanup_signal() {
        for (state, native_code, primary, expected) in [
            (CleanupState::Complete, None, None, None),
            (
                CleanupState::Complete,
                Some(5),
                None,
                Some(ErrorCode::CleanupFailed),
            ),
            (
                CleanupState::Residual,
                None,
                None,
                Some(ErrorCode::CleanupFailed),
            ),
            (
                CleanupState::Residual,
                Some(5),
                Some(ErrorCode::WriteFailed),
                Some(ErrorCode::WriteFailed),
            ),
        ] {
            let mut observed = PublicationEvidence {
                state: crate::fs::PublicationState::Published,
                confirmed: true,
                error: primary.map(|code| {
                    OperationFailure::new(code, ErrorPhase::Publish, "Prior write failure")
                }),
                address: AddressState::Verified,
                identity: Identity::Posix {
                    device: 1,
                    inode: 2,
                },
                file_sync: crate::fs::SyncReceipt {
                    method: crate::fs::SyncMethod::Fsync,
                    state: crate::fs::SyncState::Succeeded,
                    native_code: None,
                },
            };
            observed.record_cleanup(&CleanupReceipt {
                state,
                residual_name: (state == CleanupState::Residual).then(|| "owned-stage".into()),
                native_code,
            });
            assert_eq!(
                observed.error.as_ref().map(OperationFailure::code),
                expected
            );
        }
    }
}
