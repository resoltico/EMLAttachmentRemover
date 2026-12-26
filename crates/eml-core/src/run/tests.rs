use super::*;
use std::{fs, path::Path};

const EDIT_INPUT: &[u8] =
    include_bytes!("../../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
const EDIT_COPY: &[u8] =
    include_bytes!("../../../../tests/contract/mime/golden/01-gmail-attachment.eml");

#[derive(Default)]
struct ObservedItems(Vec<usize>);

impl EventSink for ObservedItems {
    fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
        if let Event::Item(item) = event {
            self.0.push(item.index);
        }
        Ok(())
    }
}

#[test]
fn folder_unsupported_groups_missing_copies_and_preserves_matching_and_supported_rows() {
    thread_local! {
        static CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let root = tempfile::tempdir().unwrap();
    let blocked = root.path().join("a-unsupported");
    let working = root.path().join("b-supported");
    fs::create_dir(&blocked).unwrap();
    fs::create_dir(&working).unwrap();
    let originals = [
        blocked.join("a.eml"),
        blocked.join("b.eml"),
        blocked.join("c.eml"),
        working.join("d.eml"),
    ];
    for source in &originals {
        fs::write(source, EDIT_INPUT).unwrap();
    }
    let matching = blocked.join("c.attachments-removed.eml");
    fs::write(&matching, EDIT_COPY).unwrap();
    let modified = fs::metadata(&matching).unwrap().modified().unwrap();
    let checks = PublicationChecks {
        unsupported_folder: Some(|directory| {
            CHECKS.set(CHECKS.get() + 1);
            directory.requested_path().ends_with("a-unsupported")
        }),
        classification_progress: |index, _, _| {
            assert!(index >= 2, "a blocked source reached MIME preparation");
        },
        ..PublicationChecks::default()
    };
    for mode in [RunMode::Check, RunMode::Create] {
        CHECKS.set(0);
        let request = RunRequest::from_absolute(
            originals.to_vec(),
            crate::OutputLocation::BesideSource,
            mode,
        )
        .unwrap();
        let mut events = ObservedItems::default();
        let result = run_inner(
            &request,
            &RunControl::default(),
            &mut events,
            false,
            &checks,
        )
        .unwrap();
        assert_eq!(CHECKS.get(), 2);
        assert_eq!(events.0, [2, 3]);
        assert_eq!(result.counts().not_processed(), 2);
        assert_eq!(result.counts().refused(), 0);
        assert_eq!(result.result(), crate::RunResult::Failure);
        let [refusal] = result.folder_refusals() else {
            panic!("expected one directory refusal");
        };
        assert!(refusal.directory.ends_with("a-unsupported"));
        assert_eq!(refusal.error.code(), ErrorCode::DestinationUnsupported);
        assert_eq!(
            refusal
                .items
                .iter()
                .map(|item| item.index)
                .collect::<Vec<_>>(),
            [0, 1]
        );
        if mode == RunMode::Check {
            assert_eq!(result.counts().planned(), 2);
        } else {
            assert_eq!(result.counts().created(), 1);
            assert_eq!(result.counts().up_to_date(), 1);
        }
        assert!(!blocked.join("a.attachments-removed.eml").exists());
        assert!(!blocked.join("b.attachments-removed.eml").exists());
        assert_eq!(fs::read(&matching).unwrap(), EDIT_COPY);
        assert_eq!(
            fs::metadata(&matching).unwrap().modified().unwrap(),
            modified
        );
    }
}

#[test]
fn folder_unsupported_during_guard_rejects_all_writes_before_publication() {
    let root = tempfile::tempdir().unwrap();
    let changed = root.path().join("changed");
    fs::create_dir(&changed).unwrap();
    let originals = [root.path().join("a.eml"), changed.join("b.eml")];
    for source in &originals {
        fs::write(source, EDIT_INPUT).unwrap();
    }
    let mut request = RunRequest::from_absolute(
        originals.to_vec(),
        crate::OutputLocation::BesideSource,
        RunMode::Check,
    )
    .unwrap();
    let control = RunControl::default();
    let (_, review) = check_review(&request, &control, &mut ObservedItems::default()).unwrap();
    request.mode = RunMode::Create;
    let checks = PublicationChecks {
        unsupported_folder: Some(|directory| directory.requested_path().ends_with("changed")),
        probe: |_, _| panic!("the guarded run must refuse before probing"),
        ..PublicationChecks::default()
    };
    let GuardedRun::ReviewRequired(Some(failure)) = run_guarded(
        &request,
        &review.unwrap(),
        &control,
        &mut ObservedItems::default(),
        &checks,
    )
    .unwrap() else {
        panic!("an approved destination no longer supports publishing");
    };
    assert_eq!(failure.code(), ErrorCode::DestinationUnsupported);
    assert!(
        failure
            .unsupported_save_folder_path()
            .unwrap()
            .ends_with("changed")
    );
    assert!(!root.path().join("a.attachments-removed.eml").exists());
    assert!(!changed.join("b.attachments-removed.eml").exists());
}

#[test]
fn folder_unsupported_uses_the_mirrors_closest_bound_parent() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("input");
    let output = root.path().join("output");
    let sources = [
        input.join("unsupported/deeper/a.eml"),
        input.join("supported/b.eml"),
    ];
    for source in &sources {
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(source, EDIT_INPUT).unwrap();
    }
    let unsupported = output.join("input/unsupported");
    let supported = output.join("input/supported");
    fs::create_dir_all(&unsupported).unwrap();
    fs::create_dir_all(&supported).unwrap();
    let request = RunRequest::from_absolute(
        vec![input],
        crate::OutputLocation::Directory(output),
        RunMode::Create,
    )
    .unwrap();
    let checks = PublicationChecks {
        unsupported_folder: Some(|directory| directory.requested_path().ends_with("unsupported")),
        ..PublicationChecks::default()
    };
    let result = run_inner(
        &request,
        &RunControl::default(),
        &mut ObservedItems::default(),
        false,
        &checks,
    )
    .unwrap();
    let [refusal] = result.folder_refusals() else {
        panic!("expected one directory refusal");
    };
    assert!(refusal.directory.ends_with(Path::new("input/unsupported")));
    assert_eq!(refusal.items.len(), 1);
    assert!(
        refusal.items[0]
            .native
            .ends_with("unsupported/deeper/a.eml")
    );
    assert!(!unsupported.join("deeper").exists());
    assert_eq!(
        fs::read(supported.join("b.attachments-removed.eml")).unwrap(),
        EDIT_COPY
    );
    assert_eq!(result.counts().not_processed(), 1);
    assert_eq!(result.counts().created(), 1);
}

#[test]
fn folder_admission_interruption_does_not_stop_the_previous_email() {
    thread_local! {
        static STOP: std::cell::RefCell<Option<RunControl>> = const { std::cell::RefCell::new(None) };
    }
    let root = tempfile::tempdir().unwrap();
    let stop = root.path().join("stop");
    fs::create_dir(&stop).unwrap();
    let originals = [root.path().join("a.eml"), stop.join("b.eml")];
    for source in &originals {
        fs::write(source, EDIT_INPUT).unwrap();
    }
    let request = RunRequest::from_absolute(
        originals.to_vec(),
        crate::OutputLocation::BesideSource,
        RunMode::Check,
    )
    .unwrap();
    let control = RunControl::default();
    STOP.replace(Some(control.clone()));
    let checks = PublicationChecks {
        unsupported_folder: Some(|directory| {
            if directory.requested_path().ends_with("stop") {
                STOP.take().unwrap().request_stop();
            }
            false
        }),
        ..PublicationChecks::default()
    };
    let mut events = ObservedItems::default();
    let result = run_inner(&request, &control, &mut events, false, &checks).unwrap();
    assert!(result.interrupted());
    assert!(events.0.is_empty());
    assert_eq!(result.counts().not_processed(), 2);
    assert_eq!(result.counts().canceled(), 0);
}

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
                kind: crate::Refusal::Malformed,
                section: section.map(str::to_owned),
                detail: "Protected test entity",
            },
        ));
        assert_eq!(item.section(), section);
        assert_eq!(item.error().code(), ErrorCode::Malformed);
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
        retention: crate::Retention::default(),
        kept: &[],
        all_kept: &[],
        attachments_kept: false,
        note: crate::NoteFacts {
            entries: 0,
            bytes: 0,
        },
        source_bytes: 4,
        copy_bytes: 2,
        removed: &[],
        all_removed: &[],
        removed_bytes: 0,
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
    let output = root.path().join("source.attachments-removed.eml");
    let moved = root.path().join("previous-copy.eml");
    fs::write(&input, EDIT_INPUT).unwrap();
    fs::write(&output, EDIT_COPY).unwrap();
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
    let SourcePreparation::Edited(source) = bind_source(plan.sources(), 0, &control, false)
        .ok()
        .unwrap()
    else {
        panic!("expected edit")
    };
    let info = plan.records()[0].destination().unwrap();
    let file = open_existing(&frame.directory, info).unwrap();
    let compared = crate::compare_existing(&source, file, &control).unwrap();
    assert!(compared.bytes_equal());
    let identity = compared.signature().identity;
    let mut observed = observation(identity, Some(true), true);
    qualify_inspected_existing(
        &plan,
        0,
        &frame,
        &compared,
        &source,
        &control,
        &mut observed,
    )
    .unwrap();
    fs::rename(&output, &moved).unwrap();
    fs::write(&output, EDIT_COPY).unwrap();
    assert_ne!(
        frame
            .directory
            .observe_child(info.basename())
            .unwrap()
            .identity,
        identity
    );
    let error = qualify_inspected_existing(
        &plan,
        0,
        &frame,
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
    assert_eq!(fs::read(input).unwrap(), EDIT_INPUT);
    for path in [output, moved] {
        assert_eq!(fs::read(path).unwrap(), EDIT_COPY);
    }
}

#[test]
fn mirrored_destinations_probe_once_per_filesystem_for_eligible_edits() {
    use std::{cell::RefCell, path::Path};
    thread_local! {
        static PROBED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    }
    fn filesystem(directory: &BoundDirectory) -> u64 {
        u64::from(directory.requested_path().ends_with("refusing"))
    }
    fn probe(directory: &BoundDirectory, _: &RunControl) -> Result<(), OperationFailure> {
        let volume = filesystem(directory);
        PROBED.with_borrow_mut(|probed| probed.push(volume));
        if volume == 0 {
            Ok(())
        } else {
            #[cfg(unix)]
            let native = rustix::io::Errno::NOTSUP.raw_os_error();
            #[cfg(windows)]
            let native = windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED as i32;
            Err(OperationFailure::io(
                ErrorCode::DestinationUnsupported,
                ErrorPhase::Admission,
                "Test filesystem refuses publication",
                std::io::Error::from_raw_os_error(native),
            )
            .with_cleanup(CleanupReceipt {
                state: CleanupState::Complete,
                ..no_cleanup()
            }))
        }
    }
    #[derive(Default)]
    struct Observed {
        rejected: usize,
    }
    impl EventSink for Observed {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(event) = event
                && event
                    .source
                    .display
                    .parent()
                    .is_some_and(|parent| parent.ends_with("refusing"))
            {
                let Some(result) = event.result.failure() else {
                    panic!("Refusing filesystem should stop the item");
                };
                assert_eq!(
                    (result.error().code(), result.error().phase()),
                    (ErrorCode::DestinationUnsupported, ErrorPhase::Admission)
                );
                assert!(
                    result
                        .error()
                        .explanation()
                        .contains("no-overwrite renames")
                );
                assert!(result.error().native_diagnostic().is_some());
                assert!(result.metadata().is_some(), "Probe needs an eligible edit");
                assert_eq!(
                    result.error().cleanup().map(|receipt| receipt.state),
                    (self.rejected == 0).then_some(CleanupState::Complete)
                );
                self.rejected += 1;
            }
            Ok(())
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for folder in ["a", "b", "c", "refusing"] {
        let source = root.join("inbox").join(folder);
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(root.join("out/inbox").join(folder)).unwrap();
        let body = EDIT_INPUT;
        std::fs::write(source.join("a.eml"), body).unwrap();
        if folder == "refusing" {
            std::fs::write(source.join("b.eml"), body).unwrap();
        }
    }
    let request = RunRequest::from_absolute(
        vec![root.join("inbox")],
        crate::OutputLocation::Directory(root.join("out")),
        RunMode::Create,
    )
    .unwrap();
    let mut sink = Observed::default();
    let result = run_inner(
        &request,
        &RunControl::default(),
        &mut sink,
        false,
        &PublicationChecks {
            filesystem: |directory| crate::fs::FilesystemIdentity::Posix(filesystem(directory)),
            probe,
            ..PublicationChecks::default()
        },
    )
    .unwrap();
    assert_eq!(sink.rejected, 2);
    assert_eq!(result.counts().created(), 3);
    assert_eq!(result.counts().refused(), 2);
    PROBED.with_borrow(|observed| assert_eq!(observed.as_slice(), [0, 1]));
    assert_eq!(
        std::fs::read_dir(root.join(Path::new("out/inbox/refusing")))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn unresolved_probe_cleanup_blocks_only_that_directory_for_the_run() {
    use std::{cell::Cell, io::ErrorKind};

    thread_local! {
        static CLEANUP: Cell<CleanupState> = const { Cell::new(CleanupState::NotNeeded) };
        static PROBE_CALLS: Cell<usize> = const { Cell::new(0) };
    }

    fn probe(directory: &BoundDirectory, _: &RunControl) -> Result<(), OperationFailure> {
        PROBE_CALLS.set(PROBE_CALLS.get() + 1);
        if directory.requested_path().ends_with("writable") {
            return Ok(());
        }
        // An unsupported error with unknown cleanup must stay local as well.
        let state = CLEANUP.get();
        let code = if state == CleanupState::Unknown {
            ErrorCode::DestinationUnsupported
        } else {
            ErrorCode::StageFailed
        };
        Err(OperationFailure::io(
            code,
            ErrorPhase::Admission,
            "Test publication probe refusal",
            ErrorKind::PermissionDenied.into(),
        )
        .with_cleanup(CleanupReceipt {
            state,
            residual_name: (state == CleanupState::Residual).then(|| "owned-stage".into()),
            native_code: None,
        }))
    }

    let temp = tempfile::tempdir().unwrap();
    let restricted_path = temp.path().join("restricted");
    let sibling_path = temp.path().join("writable");
    fs::create_dir(&restricted_path).unwrap();
    fs::create_dir(&sibling_path).unwrap();
    let source = restricted_path.join("a.eml");
    fs::write(&source, b"Subject: Test\r\n\r\nBody\r\n").unwrap();
    let request = RunRequest::from_absolute(
        vec![source],
        crate::OutputLocation::BesideSource,
        RunMode::Create,
    )
    .unwrap();
    let control = RunControl::default();
    let sources = crate::collect_sources(&request, &control).unwrap();
    let restricted = BoundDirectory::open(&restricted_path).unwrap();
    let reopened = BoundDirectory::open(&restricted_path).unwrap();
    let sibling = BoundDirectory::open(&sibling_path).unwrap();
    assert_eq!(
        restricted.identity().filesystem(),
        sibling.identity().filesystem()
    );
    let checks = PublicationChecks {
        probe,
        ..PublicationChecks::default()
    };

    for state in [
        CleanupState::Residual,
        CleanupState::Unknown,
        CleanupState::NotNeeded,
        CleanupState::Complete,
    ] {
        CLEANUP.set(state);
        PROBE_CALLS.set(0);
        let mut context = RunContext::new(&sources);
        let mut admit =
            |directory| checks.admit(directory, RunMode::Create, &mut context, &control);
        let first = admit(&restricted).unwrap_err();
        assert_eq!(first.cleanup().unwrap().state, state);

        let next = admit(&reopened).unwrap_err();
        if matches!(state, CleanupState::NotNeeded | CleanupState::Complete) {
            assert_eq!(next.code(), ErrorCode::StageFailed);
            assert_eq!(next.cleanup().unwrap().state, state);
            assert_eq!(PROBE_CALLS.get(), 2);
            admit(&sibling).unwrap();
        } else {
            assert_eq!(next.code(), ErrorCode::CleanupFailed);
            assert_eq!(next.phase(), ErrorPhase::Admission);
            assert!(next.cleanup().is_none());
            assert_eq!(PROBE_CALLS.get(), 1);
            admit(&sibling).unwrap();
            let after_sibling = admit(&reopened).unwrap_err();
            assert_eq!(after_sibling.code(), ErrorCode::CleanupFailed);
            assert!(after_sibling.cleanup().is_none());
            assert_eq!(PROBE_CALLS.get(), 2);
        }
    }
}

#[test]
fn check_requires_directory_write_access_for_the_first_probe_or_a_new_copy() {
    use crate::fs::PublicationCapability;

    type Verdict = Result<PlanAction, (ErrorCode, ErrorPhase)>;

    #[derive(Default)]
    struct Observed(Vec<(std::ffi::OsString, Verdict)>);

    impl EventSink for Observed {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(item) = event {
                let result = match &item.result {
                    ItemOutcome::Planned(plan) => {
                        if plan.action() == PlanAction::VerifyExisting {
                            assert_eq!(plan.existing().unwrap().bytes_equal, Some(true));
                        }
                        Ok(plan.action())
                    }
                    ItemOutcome::Failed(item)
                    | ItemOutcome::Refused(item)
                    | ItemOutcome::Stopped(item)
                    | ItemOutcome::Uncertain(item) => {
                        Err((item.error().code(), item.error().phase()))
                    }
                    _ => panic!("Check cannot publish or synchronize copies"),
                };
                self.0
                    .push((item.source.native.file_name().unwrap().to_owned(), result));
            }
            Ok(())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let input = EDIT_INPUT;
    for folder in ["restricted", "writable"] {
        fs::create_dir_all(root.join("input").join(folder)).unwrap();
    }
    for path in ["restricted/a.eml", "restricted/b.eml", "writable/c.eml"] {
        fs::write(root.join("input").join(path), input).unwrap();
    }
    let child = root.join("out/input/restricted");
    fs::create_dir_all(&child).unwrap();
    let saved = child.join("a.attachments-removed.eml");
    fs::write(&saved, EDIT_COPY).unwrap();

    let request = RunRequest::from_absolute(
        vec![root.join("input")],
        crate::OutputLocation::Directory(root.join("out")),
        RunMode::Check,
    )
    .unwrap();
    let denied = Err((ErrorCode::StageFailed, ErrorPhase::Admission));
    for separate_filesystem in [false, true] {
        let mut checks = PublicationChecks {
            entry_creation_access: |directory, entry| {
                if directory.requested_path().ends_with("restricted") {
                    assert_eq!(entry, EntryToCreate::File);
                    Ok(PublicationCapability::Denied)
                } else {
                    let expected = if directory.requested_path().ends_with("out") {
                        EntryToCreate::File
                    } else {
                        EntryToCreate::Directory
                    };
                    assert_eq!(entry, expected);
                    Ok(PublicationCapability::Supported)
                }
            },
            ..PublicationChecks::default()
        };
        if separate_filesystem {
            checks.filesystem = |directory| {
                crate::fs::FilesystemIdentity::Posix(u64::from(
                    directory.requested_path().ends_with("restricted"),
                ))
            };
        }
        let mut sink = Observed::default();
        let outcome =
            run_inner(&request, &RunControl::default(), &mut sink, false, &checks).unwrap();
        assert!(outcome.run_error().is_none());
        assert_eq!(
            sink.0,
            [
                ("a.eml".into(), Ok(PlanAction::VerifyExisting)),
                ("b.eml".into(), denied),
                ("c.eml".into(), Ok(PlanAction::Create)),
            ]
        );
    }
    assert_eq!(fs::read(saved).unwrap(), EDIT_COPY);
    assert_eq!(fs::read_dir(child).unwrap().count(), 1);
    assert!(!root.join("out/input/writable").exists());
}

#[test]
fn check_admission_predicts_each_publication_capability() {
    #[derive(Default)]
    struct Observed(Option<OperationFailure>);
    impl EventSink for Observed {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(item) = event
                && let Some(failure) = item.result.failure()
            {
                self.0 = Some(failure.error().clone());
            }
            Ok(())
        }
    }
    use crate::fs::PublicationCapability;
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("a.eml");
    let output = temp.path().join("out");
    std::fs::write(&input, EDIT_INPUT).unwrap();
    std::fs::create_dir(&output).unwrap();
    let request = RunRequest::from_absolute(
        vec![input],
        crate::OutputLocation::Directory(output.clone()),
        RunMode::Check,
    )
    .unwrap();
    type Capability = fn(&BoundDirectory) -> std::io::Result<PublicationCapability>;
    let capabilities: [Capability; 4] = [
        |_| Ok(PublicationCapability::Supported),
        |_| Ok(PublicationCapability::Unsupported),
        |_| Ok(PublicationCapability::ReadOnly),
        |_| Ok(PublicationCapability::Denied),
    ];
    let expected = [
        None,
        Some((ErrorCode::DestinationUnsupported, "no-overwrite renames")),
        Some((ErrorCode::StageFailed, "read-only disk")),
        Some((ErrorCode::StageFailed, "permission to save")),
    ];
    for (capability, expected) in capabilities.into_iter().zip(expected) {
        let mut observed = Observed::default();
        let result = run_inner(
            &request,
            &RunControl::default(),
            &mut observed,
            false,
            &PublicationChecks {
                capability,
                ..PublicationChecks::default()
            },
        )
        .unwrap();
        match expected {
            Some((code, wording)) => {
                let error = observed.0.as_ref().unwrap();
                assert_eq!((error.code(), error.phase()), (code, ErrorPhase::Admission));
                assert!(error.explanation().contains(wording));
                assert_eq!(result.totals().plans, crate::catalog::PlanCounts::default());
                let refused = usize::from(code == ErrorCode::DestinationUnsupported);
                assert_eq!(result.counts().refused(), refused);
                assert_eq!(result.counts().failed(), 1 - refused);
            }
            None => assert_eq!(result.counts().planned(), 1),
        }
        assert_eq!(std::fs::read_dir(&output).unwrap().count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn a_moved_save_folder_keeps_the_staged_cleanup_with_its_item() {
    #[derive(Default)]
    struct Observed {
        failed: usize,
    }
    impl EventSink for Observed {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(event) = event
                && let Some(item) = event.result.failure()
            {
                self.failed += 1;
                assert_eq!(event.index, 1);
                assert_eq!(item.error().label(), "Save folder unavailable");
                assert_eq!(item.error().code(), ErrorCode::BindFailed);
                assert_eq!(item.error().phase(), ErrorPhase::Existing);
                assert_eq!(item.error().detail(), "Destination root cannot be bound");
                let FailureEffect::NotPublished {
                    cleanup,
                    candidate_identity,
                    ..
                } = item.effect()
                else {
                    panic!("The staged candidate never reached publication");
                };
                assert!(candidate_identity.is_some());
                assert_eq!(cleanup.state, CleanupState::Complete);
                assert!(cleanup.residual_name.is_none());
            }
            Ok(())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("out");
    fs::create_dir(&output).unwrap();
    let paths = ["a.eml", "b.eml", "c.eml"].map(|name| root.path().join(name));
    for path in &paths {
        fs::write(path, EDIT_INPUT).unwrap();
    }
    let request = RunRequest::from_absolute(
        paths.into(),
        crate::OutputLocation::Directory(output.clone()),
        RunMode::Create,
    )
    .unwrap();
    let mut sink = Observed::default();
    let result = run_inner(
        &request,
        &RunControl::default(),
        &mut sink,
        false,
        &PublicationChecks {
            after_staging: |plan, index| {
                if index == 1 {
                    let crate::OutputLocation::Directory(path) = &plan.sources().request.output
                    else {
                        unreachable!();
                    };
                    assert_eq!(fs::read_dir(path).unwrap().count(), 2);
                    fs::rename(path, path.with_file_name("moved")).unwrap();
                }
            },
            ..PublicationChecks::default()
        },
    )
    .unwrap();
    let error = result.run_error().unwrap();
    assert_eq!(
        (error.code(), error.phase()),
        (ErrorCode::BindFailed, ErrorPhase::Existing)
    );
    assert!(error.cleanup().is_none());
    assert_eq!(sink.failed, 1);
    assert_eq!(result.counts().created(), 1);
    assert_eq!(result.counts().failed(), 1);
    assert_eq!(result.counts().not_processed(), 1);
    assert_eq!(
        fs::read_dir(output.with_file_name("moved"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>(),
        [std::ffi::OsString::from("a.attachments-removed.eml")]
    );
}

#[cfg(unix)]
fn move_selected_source(plan: &DestinationPlan<'_>, _: usize) {
    let source = &plan.sources().request.paths[0];
    fs::rename(source, source.with_file_name("moved")).unwrap();
    if source.ends_with("replace") {
        fs::create_dir(source).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn losing_the_final_items_source_after_staging_prevents_publication() {
    struct ObserveCleanup(bool);

    impl EventSink for ObserveCleanup {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(event) = event {
                assert_eq!(event.index, 0);
                let Some(item) = event.result.failure() else {
                    panic!(
                        "The staged copy must remain unpublished: {:?}",
                        event.result
                    );
                };
                assert_eq!(
                    (item.error().code(), item.error().phase()),
                    (ErrorCode::BindFailed, ErrorPhase::Read)
                );
                let FailureEffect::NotPublished {
                    candidate_identity,
                    cleanup,
                    ..
                } = item.effect()
                else {
                    panic!("An in-flight receipt must show an unpublished candidate");
                };
                assert!(candidate_identity.is_some());
                assert_eq!(cleanup.state, CleanupState::Complete);
                assert!(cleanup.residual_name.is_none());
                assert!(!std::mem::replace(&mut self.0, true));
            }
            Ok(())
        }
    }

    for mirrored in [false, true] {
        for name in ["source", "replace"] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join(name);
            let output = root.path().join("out");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&output).unwrap();
            let bytes = EDIT_INPUT;
            fs::write(source.join("a.eml"), bytes).unwrap();
            let request = RunRequest::from_absolute(
                vec![source.clone()],
                if mirrored {
                    crate::OutputLocation::Directory(output.clone())
                } else {
                    crate::OutputLocation::BesideSource
                },
                RunMode::Create,
            )
            .unwrap();
            let mut sink = ObserveCleanup(false);
            let result = run_inner(
                &request,
                &RunControl::default(),
                &mut sink,
                false,
                &PublicationChecks {
                    after_staging: move_selected_source,
                    ..PublicationChecks::default()
                },
            )
            .unwrap();

            let error = result
                .run_error()
                .expect("selected source must stop the run");
            assert_eq!(error.label(), "Source folder unavailable");
            assert_eq!(
                (error.code(), error.phase()),
                (ErrorCode::BindFailed, ErrorPhase::Read)
            );
            assert!(error.cleanup().is_none());
            assert!(sink.0);
            assert_eq!(result.counts().created(), 0);
            assert_eq!(result.counts().failed(), 1);
            assert_eq!(result.counts().not_processed(), 0);
            let moved = root.path().join("moved");
            assert_eq!(fs::read(moved.join("a.eml")).unwrap(), bytes);
            assert_eq!(fs::read_dir(moved).unwrap().count(), 1);
            assert_eq!(fs::read_dir(output).unwrap().count(), 0);
            if name == "replace" {
                assert_eq!(fs::read_dir(source).unwrap().count(), 0);
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn losing_the_final_items_source_after_inspection_prevents_check_or_existing_success() {
    struct NoItem;

    impl EventSink for NoItem {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(item) = event {
                let Some(failure) = item.result.failure() else {
                    panic!("Expected unsettled result");
                };
                assert!(failure.uncertain());
            }
            Ok(())
        }
    }

    for (mode, existing) in [
        (RunMode::Check, false),
        (RunMode::Check, true),
        (RunMode::Create, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("replace");
        let output = root.path().join("out");
        fs::create_dir(&source).unwrap();
        fs::create_dir_all(output.join("replace")).unwrap();
        let bytes = EDIT_INPUT;
        fs::write(source.join("a.eml"), bytes).unwrap();
        let copy = output.join("replace/a.attachments-removed.eml");
        if existing {
            fs::write(&copy, EDIT_COPY).unwrap();
        }
        let request =
            RunRequest::from_absolute(vec![source], crate::OutputLocation::Directory(output), mode)
                .unwrap();
        let result = run_inner(
            &request,
            &RunControl::default(),
            &mut NoItem,
            false,
            &PublicationChecks {
                after_inspection: move_selected_source,
                ..PublicationChecks::default()
            },
        )
        .unwrap();
        let error = result
            .run_error()
            .expect("selected source must stop the run");
        assert_eq!(
            (error.code(), error.phase()),
            (ErrorCode::BindFailed, ErrorPhase::Read)
        );
        assert!(error.cleanup().is_none());
        assert_eq!(result.counts().not_processed(), 0);
        assert_eq!(result.counts().uncertain(), 1);
        assert_eq!(result.counts().planned(), 0);
        assert_eq!(result.counts().up_to_date(), 0);
        if existing {
            assert_eq!(fs::read(copy).unwrap(), EDIT_COPY);
        } else {
            assert!(!copy.exists());
        }
    }
}

#[cfg(unix)]
fn check_final_plan_after_save_folder_move(expected: PlanAction) {
    use crate::OutputLocation;

    #[derive(Default)]
    struct Plans(Vec<PlanAction>);

    impl EventSink for Plans {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(event) = event {
                match &event.result {
                    ItemOutcome::Planned(copy) => self.0.push(copy.action),
                    ItemOutcome::Failed(item)
                    | ItemOutcome::Refused(item)
                    | ItemOutcome::Stopped(item)
                    | ItemOutcome::Uncertain(item) => {
                        assert!(item.uncertain());
                        if let Some(compared) = item.existing() {
                            assert_eq!(compared.bytes_equal, Some(true));
                            assert!(compared.stable);
                        }
                    }
                    _ => panic!("Expected a read-only observation"),
                }
            }
            Ok(())
        }
    }

    fn move_output<const REPLACE: bool>(plan: &DestinationPlan<'_>, _: usize) {
        let OutputLocation::Directory(output) = &plan.sources().request.output else {
            panic!("The test must use a chosen save folder");
        };
        fs::rename(output, output.with_file_name("moved")).unwrap();
        if REPLACE {
            fs::create_dir(output).unwrap();
        }
    }

    for (lost, after_inspection) in [
        (false, PublicationChecks::default().after_inspection),
        (true, move_output::<false> as _),
        (true, move_output::<true> as _),
    ] {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("a.eml");
        let output = root.path().join("out");
        fs::create_dir(&output).unwrap();
        let bytes = EDIT_INPUT;
        fs::write(&source, bytes).unwrap();
        if expected == PlanAction::VerifyExisting {
            fs::write(output.join("a.attachments-removed.eml"), EDIT_COPY).unwrap();
        }
        let request = RunRequest::from_absolute(
            vec![source],
            OutputLocation::Directory(output),
            RunMode::Check,
        )
        .unwrap();
        let mut plans = Plans::default();
        let outcome = run_inner(
            &request,
            &RunControl::default(),
            &mut plans,
            false,
            &PublicationChecks {
                after_inspection,
                ..PublicationChecks::default()
            },
        )
        .unwrap();
        if lost {
            let error = outcome
                .run_error()
                .expect("The lost save folder must stop Check");
            assert_eq!(
                (error.code(), error.phase()),
                (ErrorCode::BindFailed, ErrorPhase::Existing)
            );
            assert_eq!(error.label(), "Save folder unavailable");
            assert!(error.cleanup().is_none());
            assert!(plans.0.is_empty());
        } else {
            assert!(outcome.run_error().is_none());
            assert_eq!(plans.0, [expected]);
        }
        assert_eq!(outcome.counts().planned(), usize::from(!lost));
        assert_eq!(outcome.counts().failed(), 0);
        assert_eq!(outcome.counts().not_processed(), 0);
        assert_eq!(outcome.counts().uncertain(), usize::from(lost));
    }
}

#[cfg(unix)]
#[test]
fn losing_the_final_items_save_folder_prevents_a_create_plan() {
    check_final_plan_after_save_folder_move(PlanAction::Create);
}

#[cfg(unix)]
#[test]
fn losing_the_final_items_save_folder_prevents_a_verify_existing_plan() {
    check_final_plan_after_save_folder_move(PlanAction::VerifyExisting);
}

#[cfg(unix)]
#[test]
fn save_folder_loss_after_qualification_preserves_final_create_receipts() {
    struct Qualified(bool);

    impl EventSink for Qualified {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(event) = event {
                assert_eq!(event.index, 0);
                assert!(!std::mem::replace(&mut self.0, true));
                match &event.result {
                    ItemOutcome::Created(copy, _) => {
                        let copy = copy.publication();
                        assert_eq!(copy.address(), AddressState::Verified);
                        assert!(copy.file_sync().unwrap().succeeded());
                        assert!(copy.namespace_sync().succeeded());
                        assert_eq!(copy.cleanup().state, CleanupState::Complete);
                    }
                    ItemOutcome::Verified(copy, _) => {
                        let observed = copy.observation();
                        assert_eq!(observed.address, AddressState::Verified);
                        assert!(observed.file_sync.is_none());
                        assert!(observed.namespace_sync.is_unattempted());
                    }
                    unexpected => panic!("Expected a qualified result: {unexpected:?}"),
                }
            }
            Ok(())
        }
    }

    for existing in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("a.eml");
        let output = root.path().join("out");
        fs::create_dir(&output).unwrap();
        let bytes = EDIT_INPUT;
        fs::write(&source, bytes).unwrap();
        if existing {
            fs::write(output.join("a.attachments-removed.eml"), EDIT_COPY).unwrap();
        }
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
        let SourcePreparation::Edited(source) =
            bind_source(plan.sources(), 0, &control, false).unwrap()
        else {
            panic!("expected edit")
        };
        let mut context = RunContext::new(plan.sources());
        let result = execute_prepared(
            &plan,
            0,
            &source,
            &mut context,
            &control,
            &PublicationChecks::default(),
            metadata(&source),
        );
        let moved = output.with_file_name("moved");
        fs::rename(&output, &moved).unwrap();
        let mut outcome = RunOutcome {
            presentation: Default::default(),
            selected_paths: 0,
            email_count: 0,
            residue: Vec::new(),
            mirrors_into_source_tree: false,
            possible_copy_aliases: false,
            published: 0,
            unknown_publication: 0,
            unresolved_cleanup: 0,
            total: 1,
            counts: Counts {
                not_processed: 1,
                ..Counts::default()
            },
            collection_complete: true,
            interrupted: false,
            run_error: None,
            additional_folder_loss: None,
            folder_refusals: Vec::new(),
            delivery_failure: None,
        };
        let mut sink = Qualified(false);
        assert!(!finish_item(
            &plan,
            0,
            result,
            true,
            &mut outcome,
            &mut sink
        ));
        let error = outcome
            .run_error()
            .expect("The lost save folder must stop Create");
        assert_eq!(
            (error.code(), error.phase()),
            (ErrorCode::BindFailed, ErrorPhase::Existing)
        );
        assert!(error.cleanup().is_none());
        assert!(sink.0);
        assert_eq!(outcome.counts().created(), usize::from(!existing));
        assert_eq!(outcome.counts().up_to_date(), usize::from(existing));
        assert_eq!(outcome.counts().not_processed(), 0);
        assert_eq!(
            fs::read(moved.join("a.attachments-removed.eml")).unwrap(),
            EDIT_COPY
        );
    }
}

#[cfg(unix)]
#[test]
fn a_failed_winner_qualification_preserves_losing_candidate_cleanup() {
    const COPY: &str = "a.attachments-removed.eml";

    struct ReceiptSink(bool);

    impl EventSink for ReceiptSink {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(event) = event {
                assert_eq!(event.index, 0);
                assert!(!std::mem::replace(&mut self.0, true));
                let Some(item) = event.result.failure() else {
                    panic!("Expected a failed competing-copy qualification");
                };
                let FailureEffect::NotPublished { cleanup, .. } = item.effect() else {
                    panic!("This run did not publish the matching copy");
                };
                assert_eq!(cleanup.state, CleanupState::Complete);
                assert!(cleanup.residual_name.is_none());
                let winner = item.existing().expect("The matching bytes were observed");
                assert_eq!(winner.bytes_equal, Some(true));
                assert!(winner.file_sync.is_none());
                assert!(winner.namespace_sync.is_unattempted());
                assert_ne!(winner.address, AddressState::Verified);
            }
            Ok(())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("a.eml");
    let output = root.path().join("out");
    fs::create_dir(&output).unwrap();
    fs::write(&source, EDIT_INPUT).unwrap();
    let request = RunRequest::from_absolute(
        vec![source],
        crate::OutputLocation::Directory(output.clone()),
        RunMode::Create,
    )
    .unwrap();
    let mut sink = ReceiptSink(false);
    let outcome = run_inner(
        &request,
        &RunControl::default(),
        &mut sink,
        false,
        &PublicationChecks {
            after_staging: |plan, _| {
                let crate::OutputLocation::Directory(output) = &plan.sources().request.output
                else {
                    panic!("Expected a chosen save folder");
                };
                assert_eq!(fs::read_dir(output).unwrap().count(), 1);
                assert!(!output.join(COPY).exists());
                fs::write(output.join(COPY), EDIT_COPY).unwrap();
            },
            after_inspection: |plan, _| {
                let crate::OutputLocation::Directory(output) = &plan.sources().request.output
                else {
                    panic!("Expected a chosen save folder");
                };
                if let Ok(bytes) = fs::read(output.join(COPY)) {
                    assert_eq!(fs::read_dir(output).unwrap().count(), 1);
                    assert_eq!(bytes, EDIT_COPY);
                    fs::rename(output, output.with_file_name("moved")).unwrap();
                }
            },
            ..PublicationChecks::default()
        },
    )
    .unwrap();
    let error = outcome
        .run_error()
        .expect("The lost save folder must stop Create");
    assert_eq!(
        (error.code(), error.phase()),
        (ErrorCode::BindFailed, ErrorPhase::Existing)
    );
    assert!(error.cleanup().is_none());
    assert!(sink.0);
    assert_eq!(outcome.counts().failed(), 1);
    assert_eq!(outcome.counts().not_processed(), 0);
    assert_eq!(
        fs::read(output.with_file_name("moved").join(COPY)).unwrap(),
        EDIT_COPY
    );
}

#[cfg(unix)]
fn check_destination_receipts_after_folder_move(existing: bool) {
    use crate::OutputLocation;

    struct Receipts {
        address_verified: bool,
        existing: bool,
        saw_item: bool,
    }

    impl EventSink for Receipts {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            let Event::Item(event) = event else {
                return Ok(());
            };
            assert!(!std::mem::replace(&mut self.saw_item, true));
            match &event.result {
                ItemOutcome::Created(copy, _) if self.address_verified && !self.existing => {
                    let copy = copy.publication();
                    assert_eq!(copy.address(), AddressState::Verified);
                    assert!(copy.file_sync().unwrap().succeeded());
                    assert!(copy.namespace_sync().succeeded());
                    assert_eq!(copy.cleanup().state, CleanupState::Complete);
                }
                ItemOutcome::Verified(copy, _) if self.address_verified && self.existing => {
                    let copy = copy.observation();
                    assert_eq!(copy.address, AddressState::Verified);
                    assert!(copy.file_sync.is_none());
                    assert!(copy.namespace_sync.is_unattempted());
                }
                ItemOutcome::Failed(item)
                | ItemOutcome::Refused(item)
                | ItemOutcome::Stopped(item)
                | ItemOutcome::Uncertain(item)
                    if !self.address_verified =>
                {
                    if self.existing {
                        let copy = item.existing().unwrap();
                        assert_eq!(copy.bytes_equal, Some(true));
                        assert_ne!(copy.address, AddressState::Verified);
                        assert!(copy.file_sync.is_none());
                        assert!(copy.namespace_sync.is_unattempted());
                    } else {
                        let FailureEffect::Published(copy) = item.effect() else {
                            panic!("The effect must record the published copy");
                        };
                        assert_ne!(copy.address(), AddressState::Verified);
                        assert!(copy.file_sync().unwrap().succeeded());
                        assert!(copy.namespace_sync().succeeded());
                        assert_eq!(copy.cleanup().state, CleanupState::Complete);
                    }
                }
                other => panic!("Unexpected destination result: {other:?}"),
            }
            Ok(())
        }
    }

    fn move_output(plan: &DestinationPlan<'_>, _: usize) {
        let OutputLocation::Directory(output) = &plan.sources().request.output else {
            panic!("The test must use a chosen save folder");
        };
        fs::rename(output, output.with_file_name("moved")).unwrap();
    }

    for (beside_source, move_destination) in [(false, false), (true, false), (false, true)] {
        let phase = if move_destination {
            ErrorPhase::Existing
        } else {
            ErrorPhase::Read
        };
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let output = root.path().join("out");
        fs::create_dir(&source).unwrap();
        fs::create_dir_all(output.join("source")).unwrap();
        let bytes = EDIT_INPUT;
        fs::write(source.join("a.eml"), bytes).unwrap();
        let copy = if beside_source {
            source.join("a.attachments-removed.eml")
        } else {
            output.join("source/a.attachments-removed.eml")
        };
        if existing {
            fs::write(&copy, EDIT_COPY).unwrap();
        }
        let request = RunRequest::from_absolute(
            vec![source],
            if beside_source {
                OutputLocation::BesideSource
            } else {
                OutputLocation::Directory(output)
            },
            RunMode::Create,
        )
        .unwrap();
        let address_verified = !existing && !beside_source && phase == ErrorPhase::Read;
        let mut sink = Receipts {
            address_verified,
            existing,
            saw_item: false,
        };
        let move_folder = if move_destination {
            move_output
        } else {
            move_selected_source
        };
        let checks = if existing {
            PublicationChecks {
                after_inspection: move_folder,
                ..PublicationChecks::default()
            }
        } else {
            PublicationChecks {
                after_destination_sync: move_folder,
                ..PublicationChecks::default()
            }
        };
        let result =
            run_inner(&request, &RunControl::default(), &mut sink, false, &checks).unwrap();
        let diagnostic = result
            .run_error()
            .expect("The moved folder must stop the run");
        assert_eq!(
            (diagnostic.code(), diagnostic.phase()),
            (ErrorCode::BindFailed, phase)
        );
        assert!(diagnostic.cleanup().is_none());
        assert_eq!(result.result(), crate::RunResult::Failure);
        assert!(sink.saw_item);
        assert_eq!(
            result.counts().created(),
            usize::from(address_verified && !existing)
        );
        assert_eq!(
            result.counts().up_to_date(),
            usize::from(address_verified && existing)
        );
        let source_lost_before_matching_qualification = existing && phase == ErrorPhase::Read;
        assert_eq!(
            result.counts().uncertain(),
            usize::from(source_lost_before_matching_qualification)
        );
        assert_eq!(
            result.counts().failed(),
            usize::from(!address_verified && !source_lost_before_matching_qualification)
        );
        let actual_copy = match (beside_source, phase) {
            (true, _) => root.path().join("moved/a.attachments-removed.eml"),
            (false, ErrorPhase::Existing) => {
                root.path().join("moved/source/a.attachments-removed.eml")
            }
            _ => copy,
        };
        assert_eq!(fs::read(actual_copy).unwrap(), EDIT_COPY);
    }
}

#[cfg(unix)]
#[test]
fn post_publication_folder_loss_preserves_proven_destination_receipts() {
    check_destination_receipts_after_folder_move(false);
}

#[cfg(unix)]
#[test]
fn existing_copy_folder_loss_preserves_proven_destination_receipts() {
    check_destination_receipts_after_folder_move(true);
}

#[test]
fn matching_copy_never_requires_dry_run_capability_or_publication_probe() {
    struct Sink;
    impl EventSink for Sink {
        fn emit(&mut self, _: Event<'_>) -> std::io::Result<()> {
            Ok(())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("a.eml");
    let output = root.path().join("out");
    fs::create_dir(&output).unwrap();
    fs::write(&source, EDIT_INPUT).unwrap();
    let copy = output.join("a.attachments-removed.eml");
    fs::write(&copy, EDIT_COPY).unwrap();
    let modified = fs::metadata(&copy).unwrap().modified().unwrap();
    let checks = PublicationChecks {
        probe: |_, _| panic!("A matching copy must never trigger a write probe"),
        mount_access: |_| panic!("A matching copy does not require writable storage"),
        capability: |_| panic!("No publication capability needed for a matching copy"),
        entry_creation_access: |_, _| panic!("No new entry needed for a matching copy"),
        before_binding: |_, _| panic!("A matching copy uses only a read-only binding"),
        ..PublicationChecks::default()
    };
    for mode in [RunMode::Check, RunMode::Create] {
        let request = RunRequest::from_absolute(
            vec![source.clone()],
            crate::OutputLocation::Directory(output.clone()),
            mode,
        )
        .unwrap();
        let outcome =
            run_inner(&request, &RunControl::default(), &mut Sink, false, &checks).unwrap();
        assert_eq!(outcome.result(), crate::RunResult::Success);
        assert_eq!(
            outcome.counts().planned(),
            usize::from(mode == RunMode::Check)
        );
        assert_eq!(
            outcome.counts().up_to_date(),
            usize::from(mode == RunMode::Create)
        );
        assert_eq!(fs::read(&source).unwrap(), EDIT_INPUT);
        assert_eq!(fs::read(&copy).unwrap(), EDIT_COPY);
        assert_eq!(fs::metadata(&copy).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read_dir(&output).unwrap().count(), 1);
    }
}

#[cfg(unix)]
fn fail_existing_read<const REMOVE: bool, const REPLACE: bool>(
    plan: &DestinationPlan<'_>,
    _: &BoundFile,
    _: &mut [u8],
    offset: u64,
) -> std::io::Result<usize> {
    assert_eq!(offset, 0);
    let crate::OutputLocation::Directory(path) = &plan.sources().request.output else {
        panic!("Expected a chosen save folder");
    };
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path.with_file_name("read-attempted"))
        .expect("A failed existing-copy read must not be retried");
    if REMOVE {
        fs::rename(path, path.with_file_name("moved")).unwrap();
        if REPLACE {
            fs::create_dir(path).unwrap();
        }
    }
    Err(std::io::Error::from_raw_os_error(
        rustix::io::Errno::IO.raw_os_error(),
    ))
}

#[cfg(unix)]
#[test]
fn existing_copy_read_failure_stops_check_and_create_only_when_the_save_folder_is_lost() {
    struct ReadFailureSink(Option<Identity>);

    impl EventSink for ReadFailureSink {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(event) = event {
                assert_eq!(event.index, 0);
                let Some(item) = event.result.failure() else {
                    panic!("Expected an existing-copy read failure");
                };
                assert_eq!(
                    (item.error().code(), item.error().phase()),
                    (ErrorCode::ReadFailed, ErrorPhase::Existing)
                );
                assert_eq!(
                    item.error()
                        .native_error()
                        .and_then(std::io::Error::raw_os_error),
                    Some(rustix::io::Errno::IO.raw_os_error())
                );
                let observed = item.existing().expect("The existing copy was opened");
                assert_eq!(observed.bytes_equal, None);
                assert!(!observed.stable);
                assert_eq!(observed.address, AddressState::NotChecked);
                assert!(observed.file_sync.is_none());
                assert!(observed.namespace_sync.receipt.is_none());
                assert!(self.0.replace(observed.identity.unwrap()).is_none());
            }
            Ok(())
        }
    }

    for mode in [RunMode::Check, RunMode::Create] {
        for (lose_output, read_existing) in [
            (false, fail_existing_read::<false, false> as _),
            (true, fail_existing_read::<true, false> as _),
            (true, fail_existing_read::<true, true> as _),
        ] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("a.eml");
            let output = root.path().join("out");
            fs::create_dir(&output).unwrap();
            let bytes = EDIT_INPUT;
            let copy = "a.attachments-removed.eml";
            fs::write(&source, bytes).unwrap();
            fs::write(output.join(copy), EDIT_COPY).unwrap();
            let identity = BoundDirectory::open(&output)
                .unwrap()
                .observe_child(std::ffi::OsStr::new(copy))
                .unwrap()
                .identity;
            let request = RunRequest::from_absolute(
                vec![source],
                crate::OutputLocation::Directory(output.clone()),
                mode,
            )
            .unwrap();
            let mut sink = ReadFailureSink(None);
            let result = run_inner(
                &request,
                &RunControl::default(),
                &mut sink,
                false,
                &PublicationChecks {
                    read_existing,
                    ..PublicationChecks::default()
                },
            )
            .unwrap();
            if lose_output {
                let error = result
                    .run_error()
                    .expect("A lost save folder must stop the run");
                assert_eq!(
                    (error.code(), error.phase()),
                    (ErrorCode::BindFailed, ErrorPhase::Existing)
                );
                assert_eq!(error.label(), "Save folder unavailable");
                assert!(error.cleanup().is_none());
                assert_eq!(
                    fs::read(output.with_file_name("moved").join(copy)).unwrap(),
                    EDIT_COPY
                );
            } else {
                assert!(result.run_error().is_none());
                assert_eq!(fs::read(output.join(copy)).unwrap(), EDIT_COPY);
            }
            assert_eq!(sink.0, Some(identity));
            assert_eq!(result.counts().failed(), 1);
            assert_eq!(result.counts().not_processed(), 0);
        }
    }
}

#[test]
fn read_only_mount_preflight_is_check_only_and_probe_cache_respects_error_scope() {
    use crate::fs::PublicationCapability as Capability;
    use std::io::{self, ErrorKind};

    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let first = BoundDirectory::open(&first).unwrap();
    let second = BoundDirectory::open(&second).unwrap();
    let request = RunRequest::from_absolute(
        vec![root.path().join("mail.eml")],
        crate::OutputLocation::BesideSource,
        RunMode::Check,
    )
    .unwrap();
    let control = RunControl::default();
    let sources = crate::collect_sources(&request, &control).unwrap();
    let supported = |_: &BoundDirectory, _| Ok(Capability::Supported);
    let mut context = RunContext::new(&sources);
    let checks = PublicationChecks {
        mount_access: |_| Ok(Capability::ReadOnly),
        entry_creation_access: supported,
        probe: |_, _| Ok(()),
        ..PublicationChecks::default()
    };
    assert_eq!(
        checks
            .admit(&first, RunMode::Check, &mut context, &control)
            .unwrap_err()
            .native_error()
            .unwrap()
            .kind(),
        ErrorKind::ReadOnlyFilesystem,
    );
    checks
        .admit(&first, RunMode::Create, &mut context, &control)
        .unwrap();

    fn observed(directory: &BoundDirectory) -> io::Result<Capability> {
        if directory.requested_path().ends_with("first") {
            Err(ErrorKind::ReadOnlyFilesystem.into())
        } else {
            Ok(Capability::Supported)
        }
    }

    let checks = PublicationChecks {
        filesystem: |_| crate::fs::FilesystemIdentity::Posix(41),
        mount_access: |_| Ok(Capability::Supported),
        capability: observed,
        entry_creation_access: supported,
        probe: |directory, _| {
            observed(directory).map(|_| ()).map_err(|error| {
                OperationFailure::io(
                    ErrorCode::StageFailed,
                    ErrorPhase::Admission,
                    "Synthetic probe failure",
                    error,
                )
            })
        },

        ..PublicationChecks::default()
    };
    for (mode, second_allowed) in [(RunMode::Check, false), (RunMode::Create, true)] {
        let mut context = RunContext::new(&sources);
        assert!(checks.admit(&first, mode, &mut context, &control).is_err());
        assert_eq!(
            checks.admit(&second, mode, &mut context, &control).is_ok(),
            second_allowed
        );
    }
    let checks = PublicationChecks {
        capability: |directory| {
            if directory.requested_path().ends_with("first") {
                Ok(Capability::Denied)
            } else {
                Ok(Capability::Supported)
            }
        },
        ..checks
    };
    let mut context = RunContext::new(&sources);
    assert!(
        checks
            .admit(&first, RunMode::Check, &mut context, &control)
            .is_err()
    );
    checks
        .admit(&second, RunMode::Check, &mut context, &control)
        .unwrap();
}

#[test]
fn item_terminal_observations_keep_interruption_and_prior_source_folder_loss() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("mail.eml");
    fs::write(&path, b"Subject: Test\r\n\r\nBody").unwrap();
    let request = RunRequest::from_absolute(
        vec![path],
        crate::OutputLocation::BesideSource,
        RunMode::Check,
    )
    .unwrap();
    let control = RunControl::default();
    let plan = plan_destinations(
        crate::collect_sources(&request, &control).unwrap(),
        &control,
    );
    struct NoEvents;
    impl EventSink for NoEvents {
        fn emit(&mut self, _: Event<'_>) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut sink = NoEvents;
    let new_outcome = || RunOutcome {
        presentation: Default::default(),
        selected_paths: 0,
        email_count: 0,
        residue: Vec::new(),
        mirrors_into_source_tree: false,
        possible_copy_aliases: false,
        published: 0,
        unknown_publication: 0,
        unresolved_cleanup: 0,
        total: 1,
        counts: Counts {
            not_processed: 1,
            ..Counts::default()
        },
        collection_complete: true,
        interrupted: false,
        run_error: None,
        additional_folder_loss: None,
        folder_refusals: Vec::new(),
        delivery_failure: None,
    };
    let mut outcome = new_outcome();
    assert!(emit_item(
        &plan,
        0,
        ItemOutcome::from_failure(failure(interrupted(ErrorPhase::Prepare))),
        &mut outcome,
        &mut sink
    ));
    assert!(outcome.interrupted());

    let error = OperationFailure::new(
        ErrorCode::BindFailed,
        ErrorPhase::Read,
        "Earlier source binding was lost",
    )
    .for_lost_source_folder(root.path().to_owned());
    let mut outcome = new_outcome();
    assert!(!finish_item(
        &plan,
        0,
        ItemOutcome::from_failure(failure(error)),
        true,
        &mut outcome,
        &mut sink
    ));
    assert_eq!(
        outcome.run_error().unwrap().label(),
        "Source folder unavailable"
    );
}

#[test]
fn no_change_never_reaches_destination_admission_inspection_or_writes() {
    struct NoDestination(usize);
    impl EventSink for NoDestination {
        fn copying(&mut self, _: usize) -> std::io::Result<()> {
            panic!("no-change reached the copy workflow");
        }
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Item(item) = event {
                assert!(matches!(item.result, ItemOutcome::NoChange(_)));
                assert!(item.destination.is_none());
                assert!(item.result.metadata().is_none());
                self.0 += 1;
            }
            Ok(())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("input");
    let output = root.path().join("output");
    fs::create_dir_all(&input).unwrap();
    fs::create_dir_all(output.join("input")).unwrap();
    let occupied = output.join("input/occupied.attachments-removed.eml");
    fs::write(&occupied, b"unrelated occupant").unwrap();
    for filename in ["clean.eml", "occupied.eml"] {
        fs::write(input.join(filename), b"Subject: clean\r\n\r\nbody").unwrap();
    }
    let checks = PublicationChecks {
        classification_progress: |_, _, _| {},
        before_binding: |_, _| panic!("binding"),
        after_staging: |_, _| panic!("staging"),
        after_inspection: |_, _| panic!("destination inspection"),
        after_destination_sync: |_, _| panic!("destination synchronization"),
        read_existing: |_, _, _, _| panic!("existing copy read"),
        filesystem: |_| panic!("publication filesystem lookup"),
        probe: |_, _| panic!("publication probe"),
        mount_access: |_| panic!("mount access probe"),
        capability: |_| panic!("read-only capability probe"),
        unsupported_folder: None,
        entry_creation_access: |_, _| panic!("creation access check"),
    };
    for mode in [RunMode::Check, RunMode::Create] {
        let request = RunRequest::from_absolute(
            vec![input.clone()],
            crate::OutputLocation::Directory(output.clone()),
            mode,
        )
        .unwrap();
        let control = RunControl::default();
        let plan = crate::destination::plan_with_leaf_observation(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
            false,
        );
        assert!(plan.records().iter().all(|record| matches!(
            record.destination().unwrap().observation(),
            crate::DestinationObservation::Unobserved
        )));
        let mut sink = NoDestination(0);
        let outcome = run_inner(&request, &control, &mut sink, false, &checks).unwrap();
        assert_eq!(sink.0, 2);
        assert_eq!(outcome.counts().no_change(), 2);
        assert_eq!(outcome.result(), crate::RunResult::Success);
        assert_eq!(fs::read(&occupied).unwrap(), b"unrelated occupant");
        assert_eq!(fs::read_dir(output.join("input")).unwrap().count(), 1);
    }
}

#[test]
fn removal_detail_byte_budget_omits_one_byte_over_without_changing_edit_facts() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("source.eml");
    fs::write(&input, EDIT_INPUT).unwrap();
    let request = RunRequest::from_absolute(
        vec![input],
        crate::OutputLocation::BesideSource,
        RunMode::Check,
    )
    .unwrap();
    let control = RunControl::default();
    let sources = crate::collect_sources(&request, &control).unwrap();
    let plan = plan_destinations(sources, &control);
    let SourcePreparation::Edited(source) =
        bind_source(plan.sources(), 0, &control, false).unwrap()
    else {
        panic!("expected edit")
    };
    // Hand-authored metadata: section "2", "application/pdf", "report.pdf".
    let charge = 1 + 15 + 10;
    let mut budget = RemovalBudget {
        entries: 0,
        bytes: MAX_REMOVAL_METADATA_BYTES - charge + 1,
    };
    let omitted = bound_detail(&source, &mut budget, &mut RemovalBudget::default());
    assert_eq!(omitted.removal_count(), 1);
    assert_eq!(omitted.omitted_removal_count(), 1);
    assert_eq!(omitted.removed_bytes(), source.message().removed()[0].bytes);
    assert_eq!(budget.entries, 0);
    budget.bytes -= 1;
    let admitted = bound_detail(&source, &mut budget, &mut RemovalBudget::default());
    assert_eq!(admitted.removed.len(), 1);
    assert_eq!(budget.bytes, MAX_REMOVAL_METADATA_BYTES);
}

#[test]
fn classification_stop_reports_the_started_read_and_no_copy_effect() {
    struct Capture<'a> {
        stop_at_start: bool,
        control: &'a RunControl,
        canceled: Vec<(usize, ErrorPhase)>,
        no_change: usize,
    }
    impl EventSink for Capture<'_> {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            match event {
                Event::Start(start) => {
                    assert!(start.collection_complete);
                    assert_eq!(start.total, 3);
                    if self.stop_at_start {
                        self.control.request_stop();
                    }
                }
                Event::Item(event) => {
                    if matches!(event.result, ItemOutcome::NoChange(_)) {
                        assert_eq!(event.index, 0);
                        self.no_change += 1;
                        return Ok(());
                    }
                    let Some(item) = event.result.failure() else {
                        panic!("expected only a canceled observation");
                    };
                    assert!(event.result.stopped());
                    assert!(matches!(
                        item.effect(),
                        FailureEffect::NotPublished {
                            candidate_identity: None,
                            file_sync: None,
                            cleanup: CleanupReceipt {
                                state: CleanupState::NotNeeded,
                                ..
                            },
                            ..
                        }
                    ));
                    self.canceled.push((event.index, item.error().phase()));
                }
                Event::Summary(summary) => {
                    assert!(summary.interrupted() && summary.collection_complete());
                    assert_eq!(summary.counts().canceled(), self.canceled.len());
                    assert_eq!(
                        summary.counts().not_processed() + self.canceled.len() + self.no_change,
                        3
                    );
                }
            }
            Ok(())
        }
    }
    let root = tempfile::tempdir().unwrap();
    let paths = ["a.eml", "b.eml", "c.eml"].map(|file| root.path().join(file));
    for path in &paths {
        fs::write(path, EDIT_INPUT).unwrap();
    }
    fs::write(&paths[0], b"Subject: already clean\r\n\r\nBody\r\n").unwrap();
    type StopAtPhase = fn(usize, ErrorPhase, &RunControl);
    for mode in [RunMode::Check, RunMode::Create] {
        let request =
            RunRequest::from_absolute(paths.to_vec(), crate::OutputLocation::BesideSource, mode)
                .unwrap();
        let phases: [(Option<ErrorPhase>, StopAtPhase); 4] = [
            (None, |_, _, _| {}),
            (Some(ErrorPhase::Read), |index, phase, control| {
                if index == 1 && phase == ErrorPhase::Read {
                    control.request_stop();
                }
            }),
            (Some(ErrorPhase::Prepare), |index, phase, control| {
                if index == 1 && phase == ErrorPhase::Prepare {
                    control.request_stop();
                }
            }),
            (Some(ErrorPhase::Admission), |index, phase, control| {
                if index == 1 && phase == ErrorPhase::Admission {
                    control.request_stop();
                }
            }),
        ];
        for (expected, classification_progress) in phases {
            let control = RunControl::default();
            let mut sink = Capture {
                stop_at_start: expected.is_none(),
                control: &control,
                canceled: vec![],
                no_change: 0,
            };
            let outcome = run_inner(
                &request,
                &control,
                &mut sink,
                false,
                &PublicationChecks {
                    classification_progress,
                    probe: |_, _| panic!("stopped classification must not probe publication"),
                    ..PublicationChecks::default()
                },
            )
            .unwrap();
            assert_eq!(
                sink.canceled,
                expected
                    .map(|phase| (1, phase))
                    .into_iter()
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                outcome.counts().no_change(),
                usize::from(expected.is_some())
            );
            assert_eq!(outcome.published(), 0);
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), paths.len());
        }
    }
}

struct ReviewSink<'a> {
    stop_after_copy: Option<&'a RunControl>,
    events: usize,
}

impl EventSink for ReviewSink<'_> {
    fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
        self.events += 1;
        if let Event::Item(item) = event
            && matches!(item.result, ItemOutcome::Created(..))
            && let Some(control) = self.stop_after_copy
        {
            control.request_stop();
        }
        Ok(())
    }
}

fn approved(request: &RunRequest) -> ReviewedPlan {
    let check = RunRequest {
        mode: RunMode::Check,
        ..request.clone()
    };
    let (outcome, review) = check_review(
        &check,
        &RunControl::default(),
        &mut ReviewSink {
            stop_after_copy: None,
            events: 0,
        },
    )
    .unwrap();
    assert_eq!(outcome.published(), 0);
    review.expect("actionable complete Check")
}

#[test]
fn guarded_cohort_rejects_late_edits_before_probe_or_binding() {
    use std::cell::Cell;
    thread_local! {
        static PROBES: Cell<usize> = const { Cell::new(0) };
        static BINDINGS: Cell<usize> = const { Cell::new(0) };
    }
    let control = RunControl::default();
    let checks = PublicationChecks {
        probe: |directory, control| {
            PROBES.set(PROBES.get() + 1);
            (PublicationChecks::default().probe)(directory, control)
        },
        before_binding: |_, _| BINDINGS.set(BINDINGS.get() + 1),
        ..PublicationChecks::default()
    };
    for change in [
        "late",
        "replacement",
        "newly eligible",
        "removed verification",
        "changed verification",
        "bound folder",
    ] {
        let root = tempfile::tempdir().unwrap();
        let inputs = root.path().join("inputs");
        let output = root.path().join("output");
        fs::create_dir(&inputs).unwrap();
        fs::create_dir(&output).unwrap();
        let a = inputs.join("01.eml");
        let b = inputs.join("02.eml");
        let a_copy = output.join("01.attachments-removed.eml");
        let b_copy = output.join("02.attachments-removed.eml");
        fs::write(&a, EDIT_INPUT).unwrap();
        if change == "newly eligible" {
            fs::write(&b, b"Subject: Plain\r\n\r\nBody\r\n").unwrap();
        }
        if matches!(change, "removed verification" | "changed verification") {
            fs::write(&b, EDIT_INPUT).unwrap();
            fs::write(&b_copy, EDIT_COPY).unwrap();
        }
        let request = RunRequest::from_absolute(
            vec![a.clone(), b.clone()]
                .into_iter()
                .filter(|p| p.exists())
                .chain((change == "late").then_some(inputs.clone()))
                .collect(),
            crate::OutputLocation::Directory(output.clone()),
            RunMode::Create,
        )
        .unwrap();
        let review = approved(&request);
        match change {
            "late" | "newly eligible" => fs::write(&b, EDIT_INPUT).unwrap(),
            "replacement" => {
                let mut replacement = EDIT_INPUT.to_vec();
                let offset = replacement.iter().position(|byte| *byte == b'G').unwrap();
                replacement[offset] = b'H';
                // Keep the first object alive so this same-length replacement
                // has a different identity even with identical native timestamps.
                let next_version = root.path().join("next-version");
                fs::write(&next_version, replacement).unwrap();
                fs::rename(&a, root.path().join("previous-version")).unwrap();
                fs::rename(&next_version, &a).unwrap();
            }
            "removed verification" => fs::remove_file(&b_copy).unwrap(),
            "changed verification" => {
                let mut different = EDIT_COPY.to_vec();
                different[0] ^= 1;
                fs::write(&b_copy, different).unwrap();
            }
            "bound folder" => {
                fs::rename(&output, root.path().join("old-output")).unwrap();
                fs::create_dir(&output).unwrap();
            }
            _ => unreachable!(),
        }
        let original = fs::read(&a).unwrap();
        let mut sink = ReviewSink {
            stop_after_copy: None,
            events: 0,
        };
        assert!(
            matches!(
                run_guarded(&request, &review, &control, &mut sink, &checks).unwrap(),
                GuardedRun::ReviewRequired(_)
            ),
            "{change}"
        );
        assert_eq!(sink.events, 0, "{change}");
        assert_eq!((PROBES.replace(0), BINDINGS.replace(0)), (0, 0), "{change}");
        assert_eq!(
            fs::read_dir(&output).unwrap().count(),
            usize::from(change == "changed verification"),
            "{change}"
        );
        assert!(!a_copy.exists(), "{change}");
        assert_eq!(fs::read(&a).unwrap(), original);
        if change == "late" {
            let GuardedRun::Executed(execution) =
                run_guarded(&request, &approved(&request), &control, &mut sink, &checks).unwrap()
            else {
                panic!("Renewed approval should execute")
            };
            let (outcome, _) = *execution;
            assert_eq!(outcome.published(), 2);
            assert!(PROBES.replace(0) > 0);
            assert_eq!(BINDINGS.replace(0), 2);
            assert_eq!(fs::read(a_copy).unwrap(), EDIT_COPY);
            // The folder operand mirrors its newly discovered file.
            assert_eq!(
                fs::read(output.join("inputs").join(b_copy.file_name().unwrap())).unwrap(),
                EDIT_COPY
            );
            // Existing copies may narrow the approved actions and exercise the sync observer.
            let GuardedRun::Executed(execution) =
                run_guarded(&request, &approved(&request), &control, &mut sink, &checks).unwrap()
            else {
                panic!("Matching copies should be verified")
            };
            let (outcome, _) = *execution;
            assert_eq!(outcome.counts().up_to_date(), 2);
            PROBES.set(0);
            BINDINGS.set(0);
        }
    }
}

#[test]
fn continue_skips_counting_only_unchanged_copies_published_by_the_batch() {
    #[derive(Default)]
    struct Skipped(usize);
    impl EventSink for Skipped {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            if let Event::Start(start) = event {
                self.0 = start.skipped.reserved_name;
            }
            Ok(())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let input = root.path();
    for name in ["01.eml", "02.eml"] {
        fs::write(input.join(name), EDIT_INPUT).unwrap();
    }
    fs::write(input.join("old.attachments-removed.eml"), EDIT_COPY).unwrap();
    let request = RunRequest::from_absolute(
        vec![input.to_owned()],
        crate::OutputLocation::BesideSource,
        RunMode::Create,
    )
    .unwrap();
    let control = RunControl::default();
    let GuardedRun::Executed(execution) = run_reviewed(
        &request,
        &approved(&request),
        &control,
        &mut ReviewSink {
            stop_after_copy: Some(&control),
            events: 0,
        },
    )
    .unwrap() else {
        panic!("initial approval should execute");
    };
    let (stopped, approval) = *execution;
    assert!(stopped.interrupted());
    assert_eq!(stopped.counts().created(), 1);
    let mut skipped = Skipped::default();
    let GuardedRun::Executed(execution) =
        run_reviewed(&request, &approval, &RunControl::default(), &mut skipped).unwrap()
    else {
        panic!("continuation should execute");
    };
    let (continued, approval) = *execution;
    assert_eq!(skipped.0, 1, "the one copy that predated this batch");
    assert_eq!(continued.counts().created(), 1);
    assert_eq!(continued.counts().up_to_date(), 1);

    let own = input.join("01.attachments-removed.eml");
    fs::rename(&own, input.join("moved.attachments-removed.eml")).unwrap();
    fs::write(&own, EDIT_COPY).unwrap();
    let GuardedRun::Executed(execution) =
        run_reviewed(&request, &approval, &RunControl::default(), &mut skipped).unwrap()
    else {
        panic!("both destinations still have the expected bytes");
    };
    assert_eq!(
        skipped.0, 3,
        "the pre-existing, renamed and replacement entries"
    );
    assert_eq!(execution.0.counts().up_to_date(), 2);
}

#[test]
fn reviewed_continue_reuses_qualified_copies_and_accepts_unrelated_clean_input() {
    let root = tempfile::tempdir().unwrap();
    let inputs = root.path().join("inputs");
    let output = root.path().join("output");
    fs::create_dir(&inputs).unwrap();
    fs::create_dir(&output).unwrap();
    for file in ["01.eml", "02.eml"] {
        fs::write(inputs.join(file), EDIT_INPUT).unwrap();
    }
    let request = RunRequest::from_absolute(
        vec![inputs.clone()],
        crate::OutputLocation::Directory(output),
        RunMode::Create,
    )
    .unwrap();
    let control = RunControl::default();
    let mut sink = ReviewSink {
        stop_after_copy: Some(&control),
        events: 0,
    };
    let GuardedRun::Executed(execution) =
        run_reviewed(&request, &approved(&request), &control, &mut sink).unwrap()
    else {
        panic!("Initial approval should execute")
    };
    let (stopped, approval) = *execution;
    assert!(stopped.interrupted());
    assert_eq!(stopped.published(), 1);
    fs::write(inputs.join("03.eml"), b"Subject: Plain\r\n\r\nBody\r\n").unwrap();
    let control = RunControl::default();
    let mut sink = ReviewSink {
        stop_after_copy: None,
        events: 0,
    };
    fs::write(inputs.join("04.eml"), EDIT_INPUT).unwrap();
    assert!(matches!(
        run_reviewed(&request, &approval, &control, &mut sink).unwrap(),
        GuardedRun::ReviewRequired(_)
    ));
    assert_eq!(sink.events, 0);
    fs::remove_file(inputs.join("04.eml")).unwrap();
    let GuardedRun::Executed(execution) =
        run_reviewed(&request, &approval, &control, &mut sink).unwrap()
    else {
        panic!("Only the independently clean input changed")
    };
    let (continued, _) = *execution;
    assert_eq!(continued.counts().up_to_date(), 1);
    assert_eq!(continued.counts().created(), 1);
    assert_eq!(continued.counts().no_change(), 1);
}

#[test]
fn verification_target_lost_after_review_admission_cannot_be_recreated() {
    struct LoseTarget<'a> {
        path: &'a Path,
        error: Option<(ErrorCode, ErrorPhase)>,
    }
    impl EventSink for LoseTarget<'_> {
        fn emit(&mut self, event: Event<'_>) -> std::io::Result<()> {
            match event {
                Event::Start(_) => fs::remove_file(self.path)?,
                Event::Item(item) => {
                    let Some(failure) = item.result.failure() else {
                        panic!("Missing verification target must produce a refusal");
                    };
                    let error = failure.error();
                    self.error = Some((error.code(), error.phase()));
                    assert!(!item_touched_destination(failure));
                }
                _ => {}
            }
            Ok(())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("mail.eml");
    let copy = root.path().join("mail.attachments-removed.eml");
    fs::write(&input, EDIT_INPUT).unwrap();
    fs::write(&copy, EDIT_COPY).unwrap();
    let request = RunRequest::from_absolute(
        vec![input.clone()],
        crate::OutputLocation::BesideSource,
        RunMode::Create,
    )
    .unwrap();
    let mut sink = LoseTarget {
        path: &copy,
        error: None,
    };
    let GuardedRun::Executed(execution) = run_guarded(
        &request,
        &approved(&request),
        &RunControl::default(),
        &mut sink,
        &PublicationChecks {
            probe: |_, _| panic!("A missing verification target must not reach a probe"),
            before_binding: |_, _| {
                panic!("A missing verification target must not bind for writing")
            },
            ..PublicationChecks::default()
        },
    )
    .unwrap() else {
        panic!("Read-only admission should see the existing copy");
    };
    let (outcome, _) = *execution;
    assert_eq!(
        sink.error,
        Some((ErrorCode::AddressChanged, ErrorPhase::Address))
    );
    assert_eq!(outcome.counts().failed(), 1);
    assert_eq!(outcome.published(), 0);
    assert!(!copy.exists());
    assert_eq!(fs::read(input).unwrap(), EDIT_INPUT);
}

#[test]
fn reviewed_session_hashes_the_cohort_once_and_prepares_only_edited_sources() {
    let root = tempfile::tempdir().unwrap();
    let edited = root.path().join("a.eml");
    let clean = root.path().join("b.eml");
    fs::write(&edited, EDIT_INPUT).unwrap();
    fs::write(&clean, b"Subject: Plain\r\n\r\nBody\r\n").unwrap();
    let request = RunRequest::from_absolute(
        vec![edited, clean],
        crate::OutputLocation::BesideSource,
        RunMode::Create,
    )
    .unwrap();
    let approved = approved(&request);
    approval_work::take();
    let mut sink = ReviewSink {
        stop_after_copy: None,
        events: 0,
    };
    let crate::SessionResult::Reviewed(GuardedRun::Executed(execution)) = crate::Session::execute(
        crate::SessionRequest::Reviewed {
            request: &request,
            approved: &approved,
        },
        &RunControl::default(),
        &mut sink,
    )
    .unwrap() else {
        panic!("the unchanged review must execute")
    };
    let (outcome, _) = *execution;
    assert_eq!(outcome.counts().created(), 1);
    assert_eq!(outcome.counts().no_change(), 1);
    // Two opens/reads for the edit, a stat-only open for the clean message,
    // and only the execution read runs the MIME preparer.
    assert_eq!(approval_work::take(), (3, 2, 1));
}
