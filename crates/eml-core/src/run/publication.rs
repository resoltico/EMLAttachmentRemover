//! Candidate publication, independent effects and final qualification.
use super::*;

pub(super) struct PublicationChecks {
    #[cfg(test)]
    pub(super) classification_progress: fn(usize, ErrorPhase, &RunControl),
    #[cfg(test)]
    pub(super) before_binding: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    pub(super) after_staging: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    pub(super) after_inspection: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    pub(super) after_destination_sync: fn(&DestinationPlan<'_>, usize),
    #[cfg(test)]
    pub(super) read_existing:
        fn(&DestinationPlan<'_>, &BoundFile, &mut [u8], u64) -> std::io::Result<usize>,
    pub(super) filesystem: fn(&BoundDirectory) -> crate::fs::FilesystemIdentity,
    pub(super) probe: fn(&BoundDirectory, &RunControl) -> Result<(), OperationFailure>,
    pub(super) mount_access:
        fn(&BoundDirectory) -> std::io::Result<crate::fs::PublicationCapability>,
    pub(super) capability: fn(&BoundDirectory) -> std::io::Result<crate::fs::PublicationCapability>,
    pub(super) unsupported_folder: Option<fn(&BoundDirectory) -> bool>,
    pub(super) entry_creation_access:
        fn(&BoundDirectory, EntryToCreate) -> std::io::Result<crate::fs::PublicationCapability>,
}

impl Default for PublicationChecks {
    fn default() -> Self {
        Self {
            #[cfg(test)]
            classification_progress: |_, _, _| {},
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
            filesystem: |directory| directory.identity().filesystem(),
            probe: probe_destination,
            mount_access: BoundDirectory::publication_mount_access,
            capability: BoundDirectory::publication_capability,
            #[cfg(target_os = "macos")]
            unsupported_folder: Some(|directory| {
                matches!(
                    directory.publication_capability(),
                    Ok(crate::fs::PublicationCapability::Unsupported)
                )
            }),
            #[cfg(not(target_os = "macos"))]
            unsupported_folder: None,
            entry_creation_access: BoundDirectory::entry_creation_access,
        }
    }
}

impl PublicationChecks {
    pub(super) fn admit(
        &self,
        directory: &BoundDirectory,
        mode: RunMode,
        context: &mut RunContext,
        control: &RunControl,
    ) -> Result<(), OperationFailure> {
        if mode == RunMode::Check {
            check_capability((self.mount_access)(directory))?;
        }
        let identity = directory.identity();
        context
            .publication_directories
            .require_resolved_cleanup(identity)?;
        let key = (mode == RunMode::Create, (self.filesystem)(directory));
        if let Some(result) = context.publication_probes.get(&key) {
            return result.clone();
        }
        let result = match mode {
            RunMode::Create => (self.probe)(directory, control),
            RunMode::Check => {
                // Predict the first write probe, including the configured root.
                self.check_entry_creation_access(directory, EntryToCreate::File)?;
                check_capability((self.capability)(directory))
            }
        };
        if result
            .as_ref()
            .err()
            .and_then(|error| error.cleanup())
            .is_some_and(|receipt| {
                context
                    .publication_directories
                    .record_cleanup(identity, receipt)
            })
        {
            return result;
        }
        // A failed attempt can reflect this folder or a transient error. Cache
        // only an established filesystem property so a sibling can still work.
        if result.as_ref().err().is_none_or(|error| {
            error.code() == ErrorCode::DestinationUnsupported
                || (mode == RunMode::Check
                    && error.native_error().is_some_and(|native| {
                        native.kind() == std::io::ErrorKind::ReadOnlyFilesystem
                    }))
        }) {
            context.publication_probes.insert(
                key,
                result.clone().map_err(OperationFailure::without_cleanup),
            );
        }
        result
    }

    pub(super) fn check_entry_creation_access(
        &self,
        directory: &BoundDirectory,
        entry: EntryToCreate,
    ) -> Result<(), OperationFailure> {
        check_capability((self.entry_creation_access)(directory, entry))
    }
}

fn check_capability(
    observation: std::io::Result<crate::fs::PublicationCapability>,
) -> Result<(), OperationFailure> {
    use crate::fs::PublicationCapability::*;
    use std::io::ErrorKind;

    let (code, cause, detail) = match observation {
        Ok(Supported) => return Ok(()),
        #[cfg(target_os = "macos")]
        Ok(Indeterminate) => return Ok(()),
        Ok(Unsupported) => (
            ErrorCode::DestinationUnsupported,
            ErrorKind::Unsupported.into(),
            "Save folder filesystem lacks no-replace renames",
        ),
        Ok(ReadOnly) => (
            ErrorCode::StageFailed,
            ErrorKind::ReadOnlyFilesystem.into(),
            "Save folder filesystem is read-only",
        ),
        Ok(Denied) => (
            ErrorCode::StageFailed,
            ErrorKind::PermissionDenied.into(),
            "Save folder denies creating the entry",
        ),
        Err(error) => (
            ErrorCode::StageFailed,
            error,
            "Save folder capability could not be established",
        ),
    };
    Err(OperationFailure::io(
        code,
        ErrorPhase::Admission,
        detail,
        cause,
    ))
}

fn probe_destination(
    directory: &BoundDirectory,
    control: &RunControl,
) -> Result<(), OperationFailure> {
    use std::io::ErrorKind;
    directory
        .probe_publication(|| {
            if control.is_stopped() {
                Err(ErrorKind::Interrupted.into())
            } else {
                Ok(())
            }
        })
        .map_err(|(error, cleanup)| probe_failure(error, cleanup, control.is_stopped()))
}

fn probe_failure(
    error: std::io::Error,
    cleanup: CleanupReceipt,
    stopped: bool,
) -> OperationFailure {
    use std::io::ErrorKind;
    let code = match error.kind() {
        ErrorKind::Unsupported | ErrorKind::CrossesDevices => ErrorCode::DestinationUnsupported,
        ErrorKind::Interrupted if stopped => ErrorCode::Interrupted,
        ErrorKind::Other if !cleanup.succeeded() => ErrorCode::CleanupFailed,
        _ => ErrorCode::StageFailed,
    };
    OperationFailure::io(
        code,
        ErrorPhase::Admission,
        "Save folder failed its private publication probe",
        error,
    )
    .with_cleanup(cleanup)
}

pub(super) fn publication_admission_failure<'a>(error: OperationFailure) -> Box<ItemFailure<'a>> {
    let receipt = error.cleanup().cloned();
    let mut item = failure(error);
    if let Some(receipt) = receipt
        && let FailureEffect::NotPublished { cleanup, .. } = &mut item.effect
    {
        *cleanup = receipt;
    }
    item
}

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
    binding: &crate::save_folder::DestinationBinding,
    info: &crate::DestinationInfo,
    context: &RunContext,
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
        if context.source_ids.contains(&entry.identity)
            || !context.published_outputs.contains_key(&entry.identity)
        {
            guard_existing_identity(
                entry.identity,
                &context.source_ids,
                &context.reserved_outputs,
                ErrorPhase::Publish,
            )?;
        }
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
        #[cfg(windows)]
        crate::fs::StageOperation::DownloadMark => ErrorPhase::Stage,
        crate::fs::StageOperation::Sync => ErrorPhase::Sync,
    };
    let code = if checkpoint_stopped {
        ErrorCode::Interrupted
    } else {
        match error.operation {
            crate::fs::StageOperation::Create => ErrorCode::StageFailed,
            crate::fs::StageOperation::Write => ErrorCode::WriteFailed,
            #[cfg(windows)]
            crate::fs::StageOperation::DownloadMark
                if error
                    .error
                    .get_ref()
                    .is_some_and(|cause| cause.is::<crate::fs::DownloadMarkTooLarge>()) =>
            {
                ErrorCode::DownloadMarkTooLarge
            }
            #[cfg(windows)]
            crate::fs::StageOperation::DownloadMark => ErrorCode::StageFailed,
            crate::fs::StageOperation::Sync => ErrorCode::FileSyncFailed,
        }
    };
    let detail = match error.operation {
        #[cfg(windows)]
        crate::fs::StageOperation::DownloadMark if code == ErrorCode::DownloadMarkTooLarge => {
            crate::fs::DownloadMarkTooLarge::DETAIL
        }
        #[cfg(windows)]
        crate::fs::StageOperation::DownloadMark => "The download mark could not be preserved",
        _ => "The copy could not be written",
    };
    (
        OperationFailure::io(code, phase, detail, error.error),
        error.file_sync,
        error.cleanup,
    )
}
pub(super) fn reconcile_held_effect(
    state: crate::fs::PublicationState,
    binding: &crate::save_folder::DestinationBinding,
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
    binding: &crate::save_folder::DestinationBinding,
    identity: Identity,
    source: &PreparedSource,
    confirmed: &mut bool,
) -> Result<FileSignature, OperationFailure> {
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
    let signature = compared.signature();
    check_existing_observation(signature, final_entry).map_err(final_address_error)?;
    compared.revalidate().map_err(|error| {
        final_address_error(existing_error(ExistingComparisonError::Existing(error)))
    })?;
    source_before_publication(source)?;
    Ok(signature)
}
pub(super) fn publish_item<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    frame: crate::destination::ReadOnlyParent,
    context: &mut RunContext,
    control: &RunControl,
    data: MessageMetadata<'a>,
) -> ItemOutcome<'a> {
    let (mut binding, ready) =
        match prepare_candidate(plan, index, source, frame, context, control, data) {
            Ok(value) => value,
            Err(error) => return ItemOutcome::from_failure(error),
        };
    let info = plan.records()[index]
        .destination()
        .expect("known destination");
    let identity = ready.identity();
    let file_sync = ready.file_sync();
    #[cfg(test)]
    (context.after_staging)(plan, index);
    let before_edge =
        check_publication_edge(plan, index, source, &binding, identity, context, control);
    if let Err(error) = before_edge {
        if error.code() == ErrorCode::DestinationExists {
            let cleanup = ready.cleanup();
            context
                .publication_directories
                .record_cleanup(binding.directory().identity(), &cleanup);
            return reconcile_winner(plan, index, source, context, control, data, cleanup);
        }
        let namespace = binding.namespace();
        let cleanup = binding
            .cleanup_before_publication(ready.cleanup(), &mut context.publication_directories);
        return ItemOutcome::from_failure(new_copy_failure(
            error,
            data,
            Some(identity),
            Some(file_sync),
            namespace,
            cleanup,
        ));
    }
    let attempt = ready.publish(info.basename());
    if attempt.can_reconcile_winner() {
        let cleanup = attempt.candidate.cleanup();
        context
            .publication_directories
            .record_cleanup(binding.directory().identity(), &cleanup);
        return reconcile_winner(plan, index, source, context, control, data, cleanup);
    }
    let (mut evidence, candidate) = PublicationEvidence::from_attempt(attempt, &binding, info);
    evidence.observe_effect(source, &mut binding, context);
    // Keep the candidate alive through final identity observations. Stop cannot roll back the edge.
    if evidence.state != crate::fs::PublicationState::NotPublished {
        #[cfg(test)]
        (context.after_destination_sync)(plan, index);
        if let Some(signature) = evidence.record_address(plan, index, &binding, source)
            && let Some(entries) = &mut context.published_entries
        {
            entries.push(crate::published_copies::PublishedEntry::verified(
                binding.directory(),
                info.basename(),
                signature,
            ));
        }
    }
    if evidence.confirmed
        && let Some(identity) = evidence.identity
    {
        context.published_outputs.entry(identity).or_insert(index);
    }
    let cleanup = candidate.cleanup();
    if evidence.state == crate::fs::PublicationState::NotPublished {
        let namespace = binding.namespace();
        let cleanup =
            binding.cleanup_before_publication(cleanup, &mut context.publication_directories);
        return ItemOutcome::from_failure(new_copy_failure(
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
    context
        .publication_directories
        .record_cleanup(binding.directory().identity(), &cleanup);
    evidence.record_cleanup(&cleanup);
    evidence.into_result(data, binding.namespace(), cleanup)
}

fn reconcile_winner<'a>(
    plan: &DestinationPlan<'_>,
    index: usize,
    source: &'a PreparedSource,
    context: &mut RunContext,
    control: &RunControl,
    data: MessageMetadata<'a>,
    cleanup: CleanupReceipt,
) -> ItemOutcome<'a> {
    if !cleanup.succeeded() {
        return ItemOutcome::from_failure(new_copy_failure(
            OperationFailure::new(
                ErrorCode::CleanupFailed,
                ErrorPhase::Cleanup,
                "Staging cleanup failed after another run published",
            ),
            data,
            None,
            None,
            NamespaceObservation::unattempted(),
            cleanup,
        ));
    }
    let inspected =
        inspect_existing(plan, index, source, context, control, data).and_then(|inspection| {
            require_reviewed_inspection(plan, index, source, &inspection, context, control)
                .map_err(|error| {
                    let mut item = failure(error);
                    item.metadata = Some(data);
                    item.existing = inspection.existing();
                    item
                })?;
            Ok(inspection)
        });
    let mut result = match inspected {
        Ok(Inspection::Matching(matched)) => {
            settle_existing(plan, index, source, &matched, context, control, data)
        }
        Ok(Inspection::Missing(_)) => {
            return ItemOutcome::from_failure(new_copy_failure(
                OperationFailure::new(
                    ErrorCode::AddressChanged,
                    ErrorPhase::Address,
                    "Competing output disappeared before comparison",
                ),
                data,
                None,
                None,
                NamespaceObservation::unattempted(),
                cleanup,
            ));
        }
        Err(item) => ItemOutcome::from_failure(item),
    };
    // Observing a matching winner creates no entries to clean up.
    if let Some(item) = result.failure_mut()
        && let FailureEffect::NotPublished {
            cleanup: receipt, ..
        } = &mut item.effect
        && receipt.state == CleanupState::NotNeeded
    {
        *receipt = cleanup;
    }
    result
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
        crate::save_folder::DestinationBinding,
        crate::fs::ReadyCandidate,
    ),
    Box<ItemFailure<'a>>,
> {
    #[cfg(test)]
    (context.before_binding)(plan, index);
    let binding = match crate::save_folder::DestinationBinding::acquire(
        plan,
        index,
        &frame,
        control,
        &mut context.publication_directories,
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
    let before_stage =
        checkpoint(control, ErrorPhase::Stage).and_then(|()| source_before_publication(source));
    if let Err(error) = before_stage {
        let namespace = binding.namespace();
        let cleanup =
            binding.cleanup_before_publication(no_cleanup(), &mut context.publication_directories);
        return Err(new_copy_failure(
            error, data, None, None, namespace, cleanup,
        ));
    }
    let mut checkpoint_stopped = false;
    let ready = match binding.directory().stage_copy(
        source.message().as_bytes(),
        Some(source.bound_file()),
        || {
            if control.is_stopped() {
                checkpoint_stopped = true;
                Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
            } else {
                Ok(())
            }
        },
    ) {
        Ok(value) => value,
        Err(error) => {
            let (error, sync, cleanup) = stage_failure(error, checkpoint_stopped);
            let namespace = binding.namespace();
            let cleanup =
                binding.cleanup_before_publication(cleanup, &mut context.publication_directories);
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
    binding: &crate::save_folder::DestinationBinding,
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
        &context.reserved_outputs,
        ErrorPhase::Publish,
    )?;
    destination_still_absent(binding, info, context)?;
    rebind_source_root(plan.sources(), index, ErrorPhase::Read)?;
    checkpoint(control, ErrorPhase::Publish)
}

/// Observed facts while a real candidate continues to hold native identity.
/// Receipt qualification remains independent from whether publication happened.
struct PublicationEvidence {
    state: crate::fs::PublicationState,
    confirmed: bool,
    error: Option<OperationFailure>,
    address: AddressState,
    identity: Option<Identity>,
    file_sync: crate::fs::SyncReceipt,
}
impl PublicationEvidence {
    fn from_attempt(
        attempt: crate::fs::PublishAttempt,
        binding: &crate::save_folder::DestinationBinding,
        info: &crate::DestinationInfo,
    ) -> (Self, crate::fs::PublicationCandidate) {
        let collision = attempt.is_name_collision();
        let unsupported = attempt.is_unsupported();
        let (state, candidate, native_error) = (attempt.state, attempt.candidate, attempt.error);
        let identity = candidate.identity();
        let state = identity.map_or(state, |identity| {
            reconcile_held_effect(state, binding, identity, info.basename())
        });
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
        let error = error.or_else(|| {
            attempt.identity_error.map(|cause| {
                OperationFailure::io(
                    ErrorCode::AddressUnverified,
                    ErrorPhase::Address,
                    "Held candidate identity could not be read after publication",
                    cause,
                )
            })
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
        binding: &mut crate::save_folder::DestinationBinding,
        context: &mut RunContext,
    ) {
        if self.state != crate::fs::PublicationState::NotPublished {
            if let Some(identity) = self.identity {
                context.reserved_outputs.insert(identity);
            }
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
        binding: &crate::save_folder::DestinationBinding,
        source: &PreparedSource,
    ) -> Option<FileSignature> {
        let identity = self.identity?;
        let result =
            verify_published_address(plan, index, binding, identity, source, &mut self.confirmed);
        let signature = result.as_ref().ok().copied();
        self.address =
            record_publication_address(result.map(|_| ()), &mut self.state, &mut self.error);
        signature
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
    ) -> ItemOutcome<'a> {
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
                    Ok(copy) => return ItemOutcome::Created(copy, data),
                    Err(publication) => {
                        let mut item = failure(OperationFailure::new(
                            ErrorCode::AddressUnverified,
                            ErrorPhase::Address,
                            "Published copy did not meet every qualification requirement",
                        ));
                        item.metadata = Some(data);
                        item.effect = FailureEffect::Published(*publication);
                        return ItemOutcome::from_failure(item);
                    }
                }
            }
            let mut item = failure(self.error.expect("known publication failure"));
            item.metadata = Some(data);
            item.effect = FailureEffect::Published(publication);
            ItemOutcome::from_failure(item)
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
                self.identity,
                self.address,
                Some(self.file_sync),
                namespace,
                cleanup,
            ));
            ItemOutcome::from_failure(item)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_refusals_keep_cleanup_and_distinguish_native_interrupts_from_stop() {
        use CleanupState::*;
        use std::io::ErrorKind;
        for (cause, state, stopped, code) in [
            (
                ErrorKind::CrossesDevices,
                Complete,
                false,
                ErrorCode::DestinationUnsupported,
            ),
            (
                ErrorKind::Unsupported,
                Unknown,
                false,
                ErrorCode::DestinationUnsupported,
            ),
            (
                ErrorKind::Interrupted,
                NotNeeded,
                false,
                ErrorCode::StageFailed,
            ),
            (
                ErrorKind::Interrupted,
                Complete,
                true,
                ErrorCode::Interrupted,
            ),
            (ErrorKind::Other, Complete, false, ErrorCode::StageFailed),
            (ErrorKind::Other, Unknown, false, ErrorCode::CleanupFailed),
        ] {
            let receipt = CleanupReceipt {
                state,
                ..no_cleanup()
            };
            let error = probe_failure(cause.into(), receipt.clone(), stopped);
            assert_eq!(error.code(), code);
            assert_eq!(error.cleanup(), Some(&receipt));
        }
    }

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
    fn a_competing_output_is_reconciled_against_its_current_address() {
        enum Winner {
            Matching,
            Different,
            Directory,
            Disappeared,
        }
        for winner in [
            Winner::Matching,
            Winner::Different,
            Winner::Directory,
            Winner::Disappeared,
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("source.eml");
            let input =
                include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
            std::fs::write(&path, input).unwrap();
            let request = RunRequest::from_absolute(
                vec![path],
                crate::OutputLocation::BesideSource,
                RunMode::Create,
            )
            .unwrap();
            let control = RunControl::default();
            let plan = plan_destinations(
                crate::collect_sources(&request, &control).unwrap(),
                &control,
            );
            let mut context = RunContext::new(plan.sources());
            let SourcePreparation::Edited(source) =
                bind_source(plan.sources(), 0, &control, false).unwrap()
            else {
                panic!("expected edit")
            };
            let data = metadata(&source);
            assert!(matches!(
                inspect_existing(&plan, 0, &source, &context, &control, data),
                Ok(Inspection::Missing(_))
            ));
            let bytes = match winner {
                Winner::Matching => {
                    include_bytes!("../../../../tests/contract/mime/golden/01-gmail-attachment.eml")
                        .as_slice()
                }
                _ => b"other",
            };
            let output = root.path().join("source.attachments-removed.eml");
            if matches!(winner, Winner::Directory) {
                std::fs::create_dir(&output).unwrap();
            } else {
                std::fs::write(&output, bytes).unwrap();
                if matches!(winner, Winner::Disappeared) {
                    std::fs::remove_file(&output).unwrap();
                }
            }
            let result = reconcile_winner(
                &plan,
                0,
                &source,
                &mut context,
                &control,
                data,
                no_cleanup(),
            );
            match winner {
                Winner::Matching => {
                    assert!(matches!(result, ItemOutcome::Verified(..)));
                    assert_eq!(std::fs::read(output).unwrap(), bytes);
                }
                Winner::Different | Winner::Directory => {
                    assert!(
                        matches!(result, ItemOutcome::Failed(item) | ItemOutcome::Refused(item) | ItemOutcome::Stopped(item) | ItemOutcome::Uncertain(item)
                        if item.error().code() == ErrorCode::DestinationExists
                        && item.error().explanation().contains("An existing entry"))
                    );
                    if matches!(winner, Winner::Directory) {
                        assert!(output.is_dir());
                    } else {
                        assert_eq!(std::fs::read(output).unwrap(), bytes);
                    }
                }
                Winner::Disappeared => {
                    let Some(item) = result.failure() else {
                        panic!("A vanished competing output must be refused");
                    };
                    assert_eq!(
                        (item.error().code(), item.error().phase()),
                        (ErrorCode::AddressChanged, ErrorPhase::Address)
                    );
                    assert!(!output.exists());
                }
            }
        }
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
        let plan = plan_destinations(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
        );
        let frame = plan.read_parent(0, &control).unwrap();
        let binding = crate::save_folder::DestinationBinding::acquire(
            &plan,
            0,
            &frame,
            &control,
            &mut crate::save_folder::PublicationDirectories::default(),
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
            assert_eq!(evidence.identity, Some(identity));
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
                identity: Some(Identity::Posix {
                    device: 1,
                    inode: 2,
                }),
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

#[cfg(test)]
#[test]
fn check_details_match_the_capability_observation() {
    use crate::fs::PublicationCapability::*;
    for (observation, detail) in [
        (
            Ok(Unsupported),
            "Save folder filesystem lacks no-replace renames",
        ),
        (Ok(ReadOnly), "Save folder filesystem is read-only"),
        (Ok(Denied), "Save folder denies creating the entry"),
        (
            Err(std::io::ErrorKind::Other.into()),
            "Save folder capability could not be established",
        ),
    ] {
        assert_eq!(check_capability(observation).unwrap_err().detail(), detail);
    }
}

#[cfg(test)]
#[test]
fn a_write_failure_checks_the_save_root_and_retains_its_native_diagnostic() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("a.eml");
    let output = root.path().join("out");
    std::fs::write(&source, b"Subject: example\r\n\r\nbody").unwrap();
    std::fs::create_dir(&output).unwrap();
    let request = RunRequest::from_absolute(
        vec![source],
        crate::OutputLocation::Directory(output.clone()),
        RunMode::Create,
    )
    .unwrap();
    let control = RunControl::default();
    let plan = plan_destinations(
        crate::collect_sources(&request, &control).unwrap(),
        &control,
    );
    let primary = OperationFailure::io(
        ErrorCode::WriteFailed,
        ErrorPhase::Write,
        "Staged write failed",
        std::io::Error::from_raw_os_error(9),
    );
    let mut item = failure(primary);
    assert!(lost_save_folder(&plan, Some(&mut item)).is_none());
    assert_eq!(item.error().label(), "Couldn’t save copy");
    std::fs::rename(&output, root.path().join("moved")).unwrap();
    let summary = lost_save_folder(&plan, Some(&mut item)).unwrap();
    assert_eq!(
        (summary.code(), summary.phase()),
        (ErrorCode::BindFailed, ErrorPhase::Existing)
    );
    assert!(summary.cleanup().is_none());
    assert_eq!(
        (item.error().code(), item.error().phase()),
        (ErrorCode::WriteFailed, ErrorPhase::Write)
    );
    assert_eq!(item.error().native_error().unwrap().raw_os_error(), Some(9));
    assert_eq!(item.error().label(), "Save folder unavailable");
    assert!(
        item.error()
            .explanation()
            .contains("Reconnect it or choose another folder.")
    );
}
