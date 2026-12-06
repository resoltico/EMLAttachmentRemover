use super::*;
use std::{fs, path::Path};

#[test]
fn publication_checkpoint_reports_a_requested_stop_in_its_own_phase() {
    let control = RunControl::default();
    checkpoint(&control, ErrorPhase::Publish).unwrap();
    control.request_stop();
    let failure = checkpoint(&control, ErrorPhase::Publish).unwrap_err();
    assert_eq!(
        (failure.code(), failure.phase()),
        (ErrorCode::Interrupted, ErrorPhase::Publish)
    );
}

#[test]
fn published_address_distinguishes_changed_from_unverified() {
    use crate::fs::PublicationState;

    for (code, expected) in [
        (ErrorCode::AddressChanged, AddressState::Changed),
        (ErrorCode::AddressUnverified, AddressState::Unknown),
    ] {
        let mut state = PublicationState::Published;
        let mut error = None;
        let failure = OperationFailure::new(code, ErrorPhase::Address, "Synthetic observation");
        assert_eq!(
            record_publication_address(Err(failure), &mut state, &mut error),
            expected
        );
        assert_eq!(state, PublicationState::Published);
        assert_eq!(error.unwrap().code(), code);
    }
}

#[test]
fn address_confirmation_preserves_absence_and_primary_failure() {
    use crate::fs::PublicationState::{NotPublished, Published, Unknown};

    let mut primary = Some(OperationFailure::io(
        ErrorCode::WriteFailed,
        ErrorPhase::Publish,
        "Earlier publication diagnostic",
        std::io::Error::from_raw_os_error(5),
    ));
    for (mut state, expected) in [
        (Unknown, Published),
        (Published, Published),
        (NotPublished, NotPublished),
    ] {
        assert_eq!(
            record_publication_address(Ok(()), &mut state, &mut primary),
            AddressState::Verified
        );
        assert_eq!(state, expected);
    }
    let later = OperationFailure::new(
        ErrorCode::AddressChanged,
        ErrorPhase::Address,
        "Later address diagnostic",
    );
    let mut state = Published;
    assert_eq!(
        record_publication_address(Err(later), &mut state, &mut primary),
        AddressState::Changed
    );
    let primary = primary.unwrap();
    assert_eq!(primary.code(), ErrorCode::WriteFailed);
    assert_eq!(primary.native_error().unwrap().raw_os_error(), Some(5));
}

#[test]
fn final_address_errors_preserve_cause_and_distinguish_source_change() {
    for (code, phase, expected) in [
        (
            ErrorCode::AddressChanged,
            ErrorPhase::Address,
            (ErrorCode::AddressChanged, ErrorPhase::Address),
        ),
        (
            ErrorCode::SourceChanged,
            ErrorPhase::Read,
            (ErrorCode::SourceChanged, ErrorPhase::Publish),
        ),
        (
            ErrorCode::ReadFailed,
            ErrorPhase::Read,
            (ErrorCode::AddressUnverified, ErrorPhase::Address),
        ),
    ] {
        let error = OperationFailure::io(
            code,
            phase,
            "Final native observation",
            std::io::Error::from_raw_os_error(5),
        );
        let mapped = final_address_error(error);
        assert_eq!((mapped.code(), mapped.phase()), expected);
        assert_eq!(mapped.native_error().unwrap().raw_os_error(), Some(5));
    }
}

#[test]
fn preparation_failure_keeps_the_native_mime_section() {
    for section in [None, Some("2.1")] {
        let item = preparation_failure(SourcePreparationError::Preparation(
            PreparationError::Refused {
                kind: crate::Refusal::Protected,
                section: section.map(str::to_owned),
                forwarded: None,
                detail: "Protected test entity",
            },
        ));
        assert_eq!(item.section(), section);
        assert_eq!(item.error().code(), ErrorCode::Protected);
    }
}

#[test]
fn final_existing_observation_distinguishes_address_and_same_file_changes() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/run-tests");
    fs::create_dir_all(&base).unwrap();
    let root = tempfile::tempdir_in(base).unwrap();
    fs::write(root.path().join("copy"), b"owned").unwrap();
    fs::write(root.path().join("other"), b"other").unwrap();
    let context = crate::selection::WorkingContext::capture(root.path()).unwrap();
    let directory = context
        .directory(Path::new("."))
        .unwrap_or_else(|_| panic!("Owned directory must bind"));
    let original = directory
        .observe_child(std::ffi::OsStr::new("copy"))
        .unwrap();
    let expected = original.file.unwrap();
    check_existing_observation(expected, Some(original)).unwrap();
    let missing = directory
        .observe_child_if_present(std::ffi::OsStr::new("missing"))
        .unwrap();
    let absent = check_existing_observation(expected, missing).unwrap_err();
    assert_eq!(
        (absent.code(), absent.phase()),
        (ErrorCode::AddressChanged, ErrorPhase::Address)
    );
    let other = directory
        .observe_child(std::ffi::OsStr::new("other"))
        .unwrap();
    let different = check_existing_observation(expected, Some(other)).unwrap_err();
    assert_eq!(
        (different.code(), different.phase()),
        (ErrorCode::AddressChanged, ErrorPhase::Address)
    );
    fs::write(root.path().join("copy"), b"changed owned contents").unwrap();
    let changed = directory
        .observe_child(std::ffi::OsStr::new("copy"))
        .unwrap();
    assert_eq!(changed.identity, expected.identity);
    let same_file = check_existing_observation(expected, Some(changed)).unwrap_err();
    assert_eq!(
        (same_file.code(), same_file.phase()),
        (ErrorCode::DestinationExists, ErrorPhase::Existing)
    );
    // A typed same-ID type inconsistency is a classifier control, not an OS
    // file-to-directory conversion or interference experiment.
    let mut inconsistent = original;
    inconsistent.kind = EntryKind::Special;
    inconsistent.file = None;
    let kind = check_existing_observation(expected, Some(inconsistent)).unwrap_err();
    assert_eq!(
        (kind.code(), kind.phase()),
        (ErrorCode::DestinationExists, ErrorPhase::Existing)
    );
    drop(directory);
    drop(context);
    root.close().unwrap();
}
#[test]
fn stage_checkpoint_origin_is_distinct_from_a_native_interrupted_error() {
    for checkpoint_stopped in [false, true] {
        let sync = crate::fs::SyncReceipt {
            method: crate::fs::SyncMethod::Fsync,
            state: crate::fs::SyncState::Succeeded,
            native_code: None,
        };
        let original = crate::fs::StageFailure {
            operation: crate::fs::StageOperation::Write,
            error: std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Scripted operation interruption",
            ),
            file_sync: Some(sync),
            cleanup: CleanupReceipt {
                state: CleanupState::Residual,
                residual_name: Some(".owned-stage".into()),
                native_code: Some(5),
            },
        };
        let (error, receipt, cleanup) = stage_failure(original, checkpoint_stopped);
        assert_eq!(
            error.code(),
            if checkpoint_stopped {
                ErrorCode::Interrupted
            } else {
                ErrorCode::WriteFailed
            }
        );
        assert_eq!(error.phase(), ErrorPhase::Write);
        assert_eq!(receipt, Some(sync));
        assert_eq!(cleanup.state, CleanupState::Residual);
        assert_eq!(cleanup.native_code, Some(5));
        assert_eq!(
            error.native_error().unwrap().kind(),
            std::io::ErrorKind::Interrupted
        );
    }
}

#[test]
fn prepublication_receipts_keep_changed_unverified_and_unchecked_addresses_distinct() {
    let metadata = MessageMetadata {
        source_bytes: 4,
        copy_bytes: 2,
        removed: &[],
        stripped_fields: &[],
    };
    for (code, phase, expected) in [
        (
            ErrorCode::AddressChanged,
            ErrorPhase::Address,
            AddressState::Changed,
        ),
        (
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            AddressState::Unknown,
        ),
        (
            ErrorCode::WriteFailed,
            ErrorPhase::Write,
            AddressState::NotChecked,
        ),
    ] {
        let error = || OperationFailure::new(code, phase, "Synthetic publication observation");
        let before_stage = failure(error());
        let attempted = new_copy_failure(
            error(),
            metadata,
            None,
            None,
            NamespaceObservation::unattempted(),
            no_cleanup(),
        );
        for item in [before_stage, attempted] {
            assert_eq!(item.error().code(), code);
            let FailureEffect::NotPublished { address, .. } = item.effect() else {
                panic!("A prepublication failure must have no published effect");
            };
            assert_eq!(*address, expected);
        }
    }
}

#[test]
fn only_an_unknown_effect_can_be_confirmed_by_an_observed_candidate_identity() {
    use crate::fs::PublicationState::{NotPublished, Published, Unknown};
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.eml");
    std::fs::write(&source, b"Subject: Test\r\n\r\nBody\r\n").unwrap();
    let request = RunRequest {
        paths: vec![source.clone()],
        output: crate::OutputLocation::BesideSource,
        working_directory: root.path().to_owned(),
        mode: RunMode::Create,
    };
    let control = RunControl::default();
    let plan = plan_destinations(
        crate::collect_sources(&request, &control).unwrap(),
        &control,
    );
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
    let name = info.basename();
    let source_identity = binding
        .directory()
        .observe_child(source.file_name().unwrap())
        .unwrap()
        .identity;
    assert_eq!(
        reconcile_held_effect(Unknown, &binding, source_identity, name),
        Unknown
    );
    std::fs::write(info.native_path(), b"Complete copy").unwrap();
    let candidate = binding.directory().observe_child(name).unwrap().identity;
    assert_ne!(candidate, source_identity);
    for (state, checked_id, expected) in [
        (Unknown, candidate, Published),
        (Unknown, source_identity, Unknown),
        (NotPublished, candidate, NotPublished),
        (Published, source_identity, Published),
    ] {
        assert_eq!(
            reconcile_held_effect(state, &binding, checked_id, name),
            expected
        );
    }
}

#[cfg(unix)]
#[test]
fn existing_copy_address_is_checked_again_after_comparison() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("source.eml");
    let output = root.path().join("source.no-attachments.eml");
    let moved = root.path().join("previous-copy.eml");
    let bytes = b"Subject: Test\r\n\r\nBody\r\n";
    fs::write(&input, bytes).unwrap();
    fs::write(&output, bytes).unwrap();
    let request = RunRequest::from_absolute(
        vec![input.clone()],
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
    let binding = crate::binding::DestinationBinding::acquire(
        &plan,
        0,
        &frame,
        &control,
        &mut crate::binding::PendingLayout::default(),
    )
    .ok()
    .unwrap();
    let source = bind_source(&plan, 0, &control).ok().unwrap();
    let info = plan.records()[0].destination().unwrap();
    let file = open_existing(binding.directory(), info).unwrap();
    let compared = crate::compare_existing(&source, file, &control).unwrap();
    assert!(compared.bytes_equal());
    let identity = compared.signature().identity;
    let mut observed = observation(identity, Some(true), true);
    qualify_existing_address(
        &plan,
        0,
        &binding,
        &compared,
        &source,
        &control,
        &mut observed,
    )
    .unwrap();
    fs::rename(&output, &moved).unwrap();
    fs::write(&output, bytes).unwrap();
    assert_ne!(
        binding
            .directory()
            .observe_child(info.basename())
            .unwrap()
            .identity,
        identity
    );
    let error = qualify_existing_address(
        &plan,
        0,
        &binding,
        &compared,
        &source,
        &control,
        &mut observed,
    )
    .expect_err("The identical bytes belong to a different file at the requested address");
    assert_eq!(
        (error.code(), error.phase()),
        (ErrorCode::AddressChanged, ErrorPhase::Address)
    );
    assert!(!observed.stable);
    assert_eq!(observed.bytes_equal, Some(true));
    for path in [input, output, moved] {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}
