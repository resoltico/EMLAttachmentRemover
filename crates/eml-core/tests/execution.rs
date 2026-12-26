//! Real serial copy publication and verification through the reusable business operation.
#![cfg(any(unix, windows))]
use eml_core::{
    AddressState, Counts, ErrorCode, ErrorPhase, Event, EventSink, FailureEffect, ItemOutcome,
    OutputLocation, RunControl, RunMode, RunRequest, RunResult, run,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
const INPUT: &[u8] = include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
const GOLDEN: &[u8] = include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml");
fn root() -> tempfile::TempDir {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/execution-tests");
    fs::create_dir_all(&parent).unwrap();
    tempfile::tempdir_in(parent).unwrap()
}
fn request(root: &Path, paths: &[&str], output: Option<&str>) -> RunRequest {
    RunRequest {
        paths: paths.iter().map(PathBuf::from).collect(),
        working_directory: root.to_owned(),
        output: output.map_or(OutputLocation::BesideSource, |path| {
            OutputLocation::Directory(path.into())
        }),
        mode: RunMode::Create,
    }
}
#[derive(Debug)]
struct Item {
    status: &'static str,
    code: Option<(ErrorCode, ErrorPhase)>,
    namespace_edges: u16,
    equality: Option<bool>,
    occupied_copy: Option<PathBuf>,
}
#[derive(Default)]
struct Sink {
    check: bool,
    items: Vec<Item>,
    summary: Option<Counts>,
    fail_item: bool,
    stop_after: Option<RunControl>,
    after_first: Option<Box<dyn FnOnce()>>,
    after_start: Option<Box<dyn FnOnce()>>,
    failed_cleanup: Vec<eml_core::fs::CleanupReceipt>,
}
fn namespace(receipt: eml_core::NamespaceObservation) {
    assert!(receipt.required_edges > 0 && receipt.required_edges <= 513);
    assert_eq!(receipt.completed_edges, receipt.required_edges);
    assert!(receipt.failed_edge_index.is_none());
    assert_eq!(
        receipt.receipt.unwrap().state,
        eml_core::fs::SyncState::Succeeded
    );
}
impl EventSink for Sink {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        match event {
            Event::Start(start) => {
                assert_eq!(start.check, self.check);
                if let Some(action) = self.after_start.take() {
                    action();
                }
            }
            Event::Item(event) => {
                let item = match &event.result {
                    ItemOutcome::Created(copy, metadata) => {
                        assert_eq!(copy.publication().address(), AddressState::Verified);
                        assert_eq!(
                            copy.publication().file_sync().unwrap().state,
                            eml_core::fs::SyncState::Succeeded
                        );
                        namespace(copy.publication().namespace_sync());
                        assert!(matches!(
                            copy.publication().cleanup().state,
                            eml_core::fs::CleanupState::Complete
                                | eml_core::fs::CleanupState::NotNeeded
                        ));
                        assert_eq!(copy.publication().cleanup().native_code, None);
                        assert_eq!(metadata.source_bytes, INPUT.len() as u64);
                        assert_eq!(metadata.copy_bytes, GOLDEN.len() as u64);
                        Item {
                            status: "created",
                            code: None,
                            namespace_edges: copy.publication().namespace_sync().required_edges,
                            equality: None,
                            occupied_copy: None,
                        }
                    }
                    ItemOutcome::Verified(copy, _) => {
                        let copy = copy.observation();
                        assert_eq!(copy.address, AddressState::Verified);
                        assert!(copy.stable);
                        assert_eq!(copy.bytes_equal, Some(true));
                        assert!(copy.file_sync.is_none());
                        assert!(copy.namespace_sync.is_unattempted());
                        Item {
                            status: "up_to_date",
                            code: None,
                            namespace_edges: copy.namespace_sync.required_edges,
                            equality: copy.bytes_equal,
                            occupied_copy: None,
                        }
                    }
                    ItemOutcome::Failed(failure)
                    | ItemOutcome::Refused(failure)
                    | ItemOutcome::Stopped(failure)
                    | ItemOutcome::Uncertain(failure) => {
                        assert!(failure.error().code().allows_phase(failure.error().phase()));
                        let FailureEffect::NotPublished { cleanup, .. } = failure.effect() else {
                            panic!("Unexpected publication failure: {failure:?}");
                        };
                        self.failed_cleanup.push(cleanup.clone());
                        Item {
                            status: "failed",
                            code: Some((failure.error().code(), failure.error().phase())),
                            namespace_edges: failure
                                .existing()
                                .map_or(0, |observed| observed.namespace_sync.required_edges),
                            equality: failure.existing().and_then(|observed| observed.bytes_equal),
                            occupied_copy: failure.error().occupied_copy_path().map(Path::to_owned),
                        }
                    }
                    ItemOutcome::NoChange(facts) => {
                        assert!(event.destination.is_none());
                        assert!(facts.source_bytes > 0);
                        Item {
                            status: "no_change",
                            code: None,
                            namespace_edges: 0,
                            equality: None,
                            occupied_copy: None,
                        }
                    }
                    ItemOutcome::Planned(_) => {
                        assert!(self.check, "Create execution cannot silently become a plan");
                        Item {
                            status: "planned",
                            code: None,
                            namespace_edges: 0,
                            equality: None,
                            occupied_copy: None,
                        }
                    }
                };
                self.items.push(item);
                if self.items.len() == 1
                    && let Some(action) = self.after_first.take()
                {
                    action();
                }
                if let Some(control) = &self.stop_after {
                    control.request_stop();
                }
                if self.fail_item {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
            }
            Event::Summary(outcome) => {
                assert!(self.summary.replace(outcome.counts()).is_none());
                let c = outcome.counts();
                assert_eq!(
                    c.no_change()
                        + c.created()
                        + c.up_to_date()
                        + c.planned()
                        + c.refused()
                        + c.failed()
                        + c.canceled()
                        + c.uncertain()
                        + c.not_processed(),
                    outcome.total()
                );
            }
        }
        Ok(())
    }
}
#[test]
fn real_run_creates_independent_golden_then_verifies_the_existing_copy() {
    let root = root();
    let source = root.path().join("a.eml");
    let copy = root.path().join("a.attachments-removed.eml");
    fs::write(&source, INPUT).unwrap();
    let req = request(root.path(), &["a.eml"], None);
    let mut first = Sink::default();
    let outcome = run(&req, &RunControl::default(), &mut first).unwrap();
    assert_eq!(outcome.result(), RunResult::Success, "{:?}", first.items);
    assert_eq!(outcome.counts().created(), 1);
    assert_eq!(first.items[0].status, "created");
    assert_eq!(first.items[0].namespace_edges, 1);
    assert_eq!(fs::read(&copy).unwrap(), GOLDEN);
    assert_eq!(fs::read(&source).unwrap(), INPUT);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            fs::metadata(root.path().join("a.eml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o666
        );
    }
    let mut second = Sink::default();
    let outcome = run(&req, &RunControl::default(), &mut second).unwrap();
    assert_eq!(outcome.result(), RunResult::Success, "{:?}", second.items);
    assert_eq!(outcome.counts().up_to_date(), 1);
    assert_eq!(second.items[0].status, "up_to_date");
    assert_eq!(second.items[0].namespace_edges, 0);
    assert_eq!(fs::read(&copy).unwrap(), GOLDEN);
    assert_eq!(fs::read(&source).unwrap(), INPUT);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    root.close().unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn unresolved_staging_cleanup_blocks_only_the_bound_directory_after_admission() {
    use eml_core::fs::CleanupState;
    use std::{os::unix::fs::MetadataExt, process::Command};

    struct DeleteDenial<'a>(&'a Path);
    impl Drop for DeleteDenial<'_> {
        fn drop(&mut self) {
            let _ = Command::new("/bin/chmod").arg("-N").arg(self.0).status();
        }
    }

    for output in [None, Some("out")] {
        let root = root();
        let input = root.path().join("input");
        let target = output.map_or_else(
            || input.clone(),
            |name| root.path().join(name).join("input"),
        );
        let sources = [
            "a-writable/a.eml",
            "m-locked/a.eml",
            "m-locked/b.eml",
            "m-locked/c.eml",
            "m-locked/matching.eml",
            "z-writable/z.eml",
        ];
        for name in sources {
            let source = input.join(name);
            fs::create_dir_all(source.parent().unwrap()).unwrap();
            fs::write(source, INPUT).unwrap();
        }
        let locked = target.join("m-locked");
        fs::create_dir_all(&locked).unwrap();
        let matching = locked.join("matching.attachments-removed.eml");
        fs::write(&matching, GOLDEN).unwrap();
        let before = fs::metadata(&matching).unwrap();

        let denial = DeleteDenial(&locked);
        assert!(
            Command::new("/bin/chmod")
                .args(["+a", "everyone deny delete_child"])
                .arg(&locked)
                .status()
                .unwrap()
                .success()
        );
        let mut sink = Sink::default();
        let outcome = run(
            &request(root.path(), &["input"], output),
            &RunControl::default(),
            &mut sink,
        )
        .unwrap();
        assert_eq!(outcome.counts().created(), 2);
        assert_eq!(outcome.counts().up_to_date(), 1);
        assert_eq!(outcome.counts().failed(), 3);
        assert!(outcome.run_error().is_none());
        let later_refusal = Some((ErrorCode::CleanupFailed, ErrorPhase::Admission));
        assert_eq!(
            sink.items.iter().map(|item| item.code).collect::<Vec<_>>(),
            [
                None,
                Some((ErrorCode::WriteFailed, ErrorPhase::Publish)),
                later_refusal,
                later_refusal,
                None,
                None
            ],
        );
        let [first, later @ ..] = sink.failed_cleanup.as_slice() else {
            panic!("Missing failed-item cleanup receipts");
        };
        assert_eq!(sink.items[4].status, "up_to_date");
        assert_eq!(first.state, CleanupState::Residual);
        for cleanup in later {
            assert_eq!(cleanup.state, CleanupState::NotNeeded);
            assert!(cleanup.residual_name.is_none());
        }
        let residual = locked.join(first.residual_name.as_ref().unwrap());
        assert_eq!(fs::read(&residual).unwrap(), GOLDEN);
        let entries = fs::read_dir(&locked)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        let mut expected = vec![matching.clone(), residual];
        if output.is_none() {
            expected
                .extend(["a.eml", "b.eml", "c.eml", "matching.eml"].map(|name| locked.join(name)));
        }
        assert_eq!(entries.len(), expected.len());
        assert!(expected.iter().all(|path| entries.contains(path)));
        for saved in [
            "a-writable/a.attachments-removed.eml",
            "z-writable/z.attachments-removed.eml",
        ] {
            assert_eq!(fs::read(target.join(saved)).unwrap(), GOLDEN);
        }
        assert_eq!(fs::read(&matching).unwrap(), GOLDEN);
        let after = fs::metadata(&matching).unwrap();
        assert_eq!(
            (after.ino(), after.modified().unwrap()),
            (before.ino(), before.modified().unwrap())
        );
        for name in sources {
            assert_eq!(fs::read(input.join(name)).unwrap(), INPUT);
        }
        drop(denial);
        root.close().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn explicit_source_leaf_link_uses_its_target_and_keeps_its_selected_name() {
    let root = root();
    fs::write(root.path().join("target.eml"), INPUT).unwrap();
    std::os::unix::fs::symlink("target.eml", root.path().join("alias.eml")).unwrap();
    let mut sink = Sink::default();
    let outcome = run(
        &request(root.path(), &["alias.eml"], None),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    assert_eq!(outcome.counts().created(), 1, "{:?}", sink.items);
    assert_eq!(
        fs::read(root.path().join("alias.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
    assert_eq!(fs::read(root.path().join("target.eml")).unwrap(), INPUT);
    assert_eq!(
        fs::read_link(root.path().join("alias.eml")).unwrap(),
        Path::new("target.eml")
    );
    assert!(!root.path().join("target.attachments-removed.eml").exists());
}
#[test]
fn new_multilevel_mirrors_have_all_required_namespace_edges_and_no_staging_residue() {
    let root = root();
    fs::create_dir_all(root.path().join("Inbox/deep")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    let source = root.path().join("Inbox/deep/a.eml");
    let copy = root.path().join("out/Inbox/deep/a.attachments-removed.eml");
    fs::write(&source, INPUT).unwrap();
    let req = request(root.path(), &["Inbox"], Some("out"));
    let mut sink = Sink::default();
    let outcome = run(&req, &RunControl::default(), &mut sink).unwrap();
    assert_eq!(outcome.result(), RunResult::Success, "{:?}", sink.items);
    assert_eq!(sink.items[0].namespace_edges, 5);
    assert_eq!(fs::read(&copy).unwrap(), GOLDEN);
    assert_eq!(fs::read(&source).unwrap(), INPUT);
    assert_eq!(fs::read_dir(copy.parent().unwrap()).unwrap().count(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in ["out/Inbox", "out/Inbox/deep"] {
            assert_eq!(
                fs::metadata(root.path().join(path))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                fs::metadata(root.path().join("out"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777
            );
        }
    }
    let mut second = Sink::default();
    let outcome = run(&req, &RunControl::default(), &mut second).unwrap();
    assert_eq!(outcome.result(), RunResult::Success, "{:?}", second.items);
    assert_eq!(second.items[0].namespace_edges, 0);
    root.close().unwrap();
}
#[test]
fn readable_different_readonly_copy_is_a_conflict_before_any_sync_access() {
    let root = root();
    let source = root.path().join("a.eml");
    let copy = root.path().join("a.attachments-removed.eml");
    fs::write(&source, INPUT).unwrap();
    fs::write(&copy, b"different owned data").unwrap();
    let permissions = fs::metadata(&copy).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&copy, readonly).unwrap();
    let mut sink = Sink::default();
    let outcome = run(
        &request(root.path(), &["a.eml"], None),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    fs::set_permissions(&copy, permissions).unwrap();
    assert_eq!(outcome.result(), RunResult::Failure);
    assert_eq!(
        sink.items[0].code,
        Some((ErrorCode::DestinationExists, ErrorPhase::Existing))
    );
    assert_eq!(sink.items[0].equality, Some(false));
    assert_eq!(sink.items[0].namespace_edges, 0);
    assert_eq!(fs::read(&copy).unwrap(), b"different owned data");
    assert_eq!(fs::read(&source).unwrap(), INPUT);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    root.close().unwrap();
}
#[test]
fn same_run_output_identity_names_its_winner_even_when_bytes_match() {
    let root = root();
    for name in ["a.eml", "b.eml"] {
        fs::write(root.path().join(name), INPUT).unwrap();
    }
    let a = root.path().join("a.attachments-removed.eml");
    let b = root.path().join("b.attachments-removed.eml");
    let (from, to) = (a.clone(), b.clone());
    let mut sink = Sink {
        after_first: Some(Box::new(move || fs::hard_link(from, to).unwrap())),
        ..Sink::default()
    };
    let outcome = run(
        &request(root.path(), &["a.eml", "b.eml"], None),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    assert_eq!(outcome.counts().created(), 1, "{:?}", sink.items);
    assert_eq!(outcome.counts().refused(), 1);
    assert_eq!(outcome.counts().up_to_date(), 0);
    assert_eq!(
        sink.items[1].code,
        Some((ErrorCode::DestinationExists, ErrorPhase::Existing))
    );
    assert_eq!(
        sink.items[1].occupied_copy.as_deref(),
        Some(Path::new("a.attachments-removed.eml"))
    );
    assert_eq!(fs::read(a).unwrap(), GOLDEN);
    assert_eq!(fs::read(b).unwrap(), GOLDEN);
    root.close().unwrap();
}
#[test]
fn matching_copy_observed_after_planning_reserves_its_identity() {
    let root = root();
    for name in ["a.eml", "b.eml", "c.eml"] {
        fs::write(root.path().join(name), INPUT).unwrap();
    }
    let b = root.path().join("b.attachments-removed.eml");
    let c = root.path().join("c.attachments-removed.eml");
    let (from, to) = (b.clone(), c.clone());
    let mut sink = Sink {
        after_first: Some(Box::new(move || {
            fs::write(&from, GOLDEN).unwrap();
            fs::hard_link(from, to).unwrap();
        })),
        ..Sink::default()
    };
    let outcome = run(
        &request(root.path(), &["a.eml", "b.eml", "c.eml"], None),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    assert_eq!(outcome.counts().created(), 1);
    assert_eq!(outcome.counts().up_to_date(), 1, "{:?}", sink.items);
    assert_eq!(outcome.counts().refused(), 1);
    assert_eq!(
        sink.items[2].code,
        Some((ErrorCode::DestinationCollision, ErrorPhase::Existing))
    );
    assert_eq!(fs::read(b).unwrap(), GOLDEN);
    assert_eq!(fs::read(c).unwrap(), GOLDEN);
}

#[test]
fn delivery_failure_retains_the_created_result_and_stops_the_next_source() {
    let root = root();
    for name in ["a.eml", "b.eml"] {
        fs::write(root.path().join(name), INPUT).unwrap();
    }
    let mut sink = Sink {
        fail_item: true,
        ..Sink::default()
    };
    let control = RunControl::default();
    let outcome = run(
        &request(root.path(), &["a.eml", "b.eml"], None),
        &control,
        &mut sink,
    )
    .unwrap();
    assert_eq!(outcome.result(), RunResult::Failure);
    assert_eq!(outcome.counts().created(), 1, "{:?}", sink.items);
    assert_eq!(outcome.counts().not_processed(), 1);
    assert!(!control.is_stopped());
    assert!(sink.summary.is_none());
    assert_eq!(
        fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
    assert!(!root.path().join("b.attachments-removed.eml").exists());
    root.close().unwrap();
}
#[test]
fn stop_after_a_published_terminal_item_keeps_its_complete_copy_and_counts() {
    for paths in [&["a.eml"][..], &["a.eml", "b.eml"]] {
        let root = root();
        for name in paths {
            fs::write(root.path().join(name), INPUT).unwrap();
        }
        let control = RunControl::default();
        let mut sink = Sink {
            stop_after: Some(control.clone()),
            ..Sink::default()
        };
        let outcome = run(&request(root.path(), paths, None), &control, &mut sink).unwrap();
        assert_eq!(outcome.result(), RunResult::Interrupted);
        assert_eq!(outcome.counts().created(), 1, "{:?}", sink.items);
        assert_eq!(outcome.counts().not_processed(), paths.len() - 1);
        assert_eq!(
            fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
            GOLDEN
        );
        assert!(!root.path().join("b.attachments-removed.eml").exists());
        root.close().unwrap();
    }
}
#[test]
#[cfg(windows)]
fn refused_namespaces_are_not_opened_and_do_not_suppress_a_walk() {
    let root = root();
    fs::create_dir(root.path().join("mail")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::write(root.path().join("mail/good.eml"), INPUT).unwrap();
    let req = request(
        root.path(),
        &[
            "mail",
            "CON.eml",
            "CON.eml",
            r"\\.\CON",
            "mail/good.eml:stream",
            r"\\?\GLOBALROOT\Device",
            r"\\?\C:\a\..\b",
            r"\\server",
            r"\\?\UNC\host\pipe\mail",
        ],
        Some("out"),
    );
    let result = run(&req, &RunControl::default(), &mut Sink::default()).unwrap();
    assert!(result.collection_complete());
    assert_eq!(result.counts().failed(), 7);
    assert_eq!(result.counts().created(), 1);
    assert_eq!(
        fs::read(root.path().join("out/mail/good.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
}

#[test]
fn missing_paths_and_symlink_loops_fail_independently_of_other_copies() {
    let root = root();
    fs::write(root.path().join("a.eml"), INPUT).unwrap();
    let copy = root.path().join("a.attachments-removed.eml");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("loop.eml", root.path().join("loop.eml")).unwrap();
        let mut sink = Sink::default();
        let outcome = run(
            &request(root.path(), &["a.eml", "loop.eml"], None),
            &RunControl::default(),
            &mut sink,
        )
        .unwrap();
        assert_eq!(outcome.result(), RunResult::Failure);
        assert!(outcome.collection_complete());
        assert!(outcome.run_error().is_none());
        assert_eq!(outcome.counts().failed(), 1);
        assert_eq!(outcome.counts().not_processed(), 0);
        assert_eq!(outcome.counts().created(), 1);
        assert_eq!(sink.items.len(), 2);
        assert_eq!(
            sink.items[1].code,
            Some((ErrorCode::ReadFailed, ErrorPhase::Admission))
        );
        assert_eq!(fs::read(&copy).unwrap(), GOLDEN);
        fs::remove_file(&copy).unwrap();
        assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), INPUT);
        fs::remove_file(root.path().join("loop.eml")).unwrap();
    }
    let mut sink = Sink::default();
    let outcome = run(
        &request(root.path(), &["a.eml", "missing.eml"], None),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    assert_eq!(outcome.result(), RunResult::Failure);
    assert!(outcome.collection_complete());
    assert!(outcome.run_error().is_none());
    assert_eq!(outcome.counts().failed(), 1);
    assert_eq!(outcome.counts().created(), 1);
    assert_eq!(outcome.counts().not_processed(), 0);
    assert_eq!(sink.items.len(), 2);
    assert_eq!(sink.items[0].status, "created");
    assert_eq!(
        sink.items[1].code,
        Some((ErrorCode::ReadFailed, ErrorPhase::Admission))
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    assert_eq!(fs::read(copy).unwrap(), GOLDEN);
    assert_eq!(fs::read(root.path().join("a.eml")).unwrap(), INPUT);
    root.close().unwrap();
}

#[test]
fn identical_readonly_copy_retains_equality_and_never_clears_its_attribute() {
    let root = root();
    let source = root.path().join("a.eml");
    let copy = root.path().join("a.attachments-removed.eml");
    fs::write(&source, INPUT).unwrap();
    fs::write(&copy, GOLDEN).unwrap();
    let modified = fs::metadata(&copy).unwrap().modified().unwrap();
    let permissions = fs::metadata(&copy).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&copy, readonly).unwrap();
    let mut sink = Sink::default();
    let outcome = run(
        &request(root.path(), &["a.eml"], None),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    let stayed_readonly = fs::metadata(&copy).unwrap().permissions().readonly();
    fs::set_permissions(&copy, permissions).unwrap();
    assert_eq!(outcome.result(), RunResult::Success, "{:?}", sink.items);
    assert_eq!(outcome.counts().up_to_date(), 1);
    assert_eq!(sink.items[0].equality, Some(true));
    assert!(stayed_readonly);
    assert_eq!(fs::metadata(&copy).unwrap().modified().unwrap(), modified);
    assert_eq!(fs::read(&copy).unwrap(), GOLDEN);
    assert_eq!(fs::read(&source).unwrap(), INPUT);
    root.close().unwrap();
}
#[test]
fn multiple_items_keep_frozen_missing_layout_provenance_without_retaining_batch_handles() {
    let root = root();
    fs::create_dir_all(root.path().join("Inbox/deep")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    for name in ["a.eml", "b.eml"] {
        fs::write(root.path().join("Inbox/deep").join(name), INPUT).unwrap();
    }
    let mut sink = Sink::default();
    let outcome = run(
        &request(root.path(), &["Inbox"], Some("out")),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    assert_eq!(outcome.result(), RunResult::Success, "{:?}", sink.items);
    assert_eq!(outcome.counts().created(), 2);
    assert_eq!(sink.items[0].namespace_edges, 5);
    assert_eq!(
        sink.items[1].namespace_edges,
        if cfg!(windows) { 5 } else { 1 }
    );
    for name in ["a.attachments-removed.eml", "b.attachments-removed.eml"] {
        assert_eq!(
            fs::read(root.path().join("out/Inbox/deep").join(name)).unwrap(),
            GOLDEN
        );
    }
    assert_eq!(
        fs::read_dir(root.path().join("out/Inbox/deep"))
            .unwrap()
            .count(),
        2
    );
    root.close().unwrap();
}

#[path = "support/directory_alias.rs"]
mod directory_alias;
#[test]
fn selected_aliases_keep_requested_paths_through_real_publication_and_verification() {
    for output in [None, Some("out")] {
        let root = root();
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::create_dir(root.path().join("out")).unwrap();
        fs::write(target.join("a.eml"), INPUT).unwrap();
        directory_alias::create(&target, &root.path().join("alias"));
        let req = request(root.path(), &["alias"], output);
        let mut first = Sink::default();
        let outcome = run(&req, &RunControl::default(), &mut first).unwrap();
        assert_eq!(outcome.result(), RunResult::Success, "{:?}", first.items);
        assert_eq!(outcome.counts().created(), 1);
        let copy = if output.is_some() {
            root.path().join("out/alias/a.attachments-removed.eml")
        } else {
            target.join("a.attachments-removed.eml")
        };
        assert_eq!(fs::read(&copy).unwrap(), GOLDEN);
        assert_eq!(fs::read(target.join("a.eml")).unwrap(), INPUT);
        let mut second = Sink::default();
        let outcome = run(&req, &RunControl::default(), &mut second).unwrap();
        assert_eq!(outcome.result(), RunResult::Success, "{:?}", second.items);
        assert_eq!(outcome.counts().up_to_date(), 1);
        assert_eq!(fs::read(copy).unwrap(), GOLDEN);
        root.close().unwrap();
    }
}

#[test]
fn losing_the_save_folder_after_one_copy_stops_the_remaining_run() {
    let root = root();
    for file in ["a.eml", "b.eml", "c.eml"] {
        fs::write(root.path().join(file), INPUT).unwrap();
    }
    let output = root.path().join("out");
    let moved = root.path().join("moved");
    fs::create_dir(&output).unwrap();
    let (from, to) = (output.clone(), moved.clone());
    let mut sink = Sink {
        after_first: Some(Box::new(move || fs::rename(from, to).unwrap())),
        ..Sink::default()
    };
    let outcome = run(
        &request(root.path(), &["a.eml", "b.eml", "c.eml"], Some("out")),
        &RunControl::default(),
        &mut sink,
    )
    .unwrap();
    let failure = outcome.run_error().unwrap();
    assert_eq!(
        (failure.code(), failure.phase()),
        (ErrorCode::BindFailed, ErrorPhase::Existing)
    );
    assert_eq!(failure.label(), "Save folder unavailable");
    assert!(failure.cleanup().is_none());
    assert_eq!(outcome.counts().created(), 1);
    assert_eq!(outcome.counts().failed(), 0);
    assert_eq!(outcome.counts().not_processed(), 2);
    assert_eq!(sink.items.len(), 1);
    assert!(!output.exists());
    assert_eq!(
        fs::read(moved.join("a.attachments-removed.eml")).unwrap(),
        GOLDEN
    );
    assert_eq!(fs::read_dir(moved).unwrap().count(), 1);
}

#[test]
fn losing_a_selected_directory_stops_the_batch_in_both_output_modes() {
    for output in [None, Some("out")] {
        for replace in [false, true] {
            let root = root();
            let source = root.path().join("source");
            let moved = root.path().join("moved");
            fs::create_dir(&source).unwrap();
            fs::create_dir(root.path().join("out")).unwrap();
            fs::write(root.path().join("0-first.eml"), INPUT).unwrap();
            for name in ["b.eml", "c.eml"] {
                fs::write(source.join(name), INPUT).unwrap();
            }
            let original = source.clone();
            let renamed = moved.clone();
            let mut sink = Sink {
                // Publish an independent item before moving the still unopened source tree.
                after_first: Some(Box::new(move || {
                    fs::rename(&original, &renamed).unwrap();
                    if replace {
                        fs::create_dir(original).unwrap();
                    }
                })),
                ..Sink::default()
            };
            let outcome = run(
                &request(root.path(), &["0-first.eml", "source"], output),
                &RunControl::default(),
                &mut sink,
            )
            .unwrap();
            let failure = outcome.run_error().unwrap();
            assert_eq!(
                (failure.code(), failure.phase()),
                (ErrorCode::BindFailed, ErrorPhase::Read)
            );
            assert_eq!(failure.label(), "Source folder unavailable");
            assert_eq!(
                failure.explanation(),
                "The folder with the emails is no longer available: source. Reconnect it and run again."
            );
            assert!(failure.cleanup().is_none());
            assert_eq!(outcome.counts().created(), 1);
            assert_eq!(outcome.counts().failed(), 0);
            assert_eq!(outcome.counts().not_processed(), 2);
            assert_eq!(sink.items.len(), 1);
            let saved = output.map_or_else(|| root.path().to_owned(), |_| root.path().join("out"));
            assert_eq!(
                fs::read(saved.join("0-first.attachments-removed.eml")).unwrap(),
                GOLDEN
            );
        }
    }
}

#[test]
fn losing_a_source_subfolder_or_an_explicit_parent_only_fails_its_emails() {
    for explicit in [false, true] {
        for output in [None, Some("out")] {
            let root = root();
            let sub = root.path().join("source/b");
            fs::create_dir_all(&sub).unwrap();
            fs::create_dir(root.path().join("out")).unwrap();
            for name in ["a.eml", "b/one.eml", "b/two.eml", "c.eml"] {
                fs::write(root.path().join("source").join(name), INPUT).unwrap();
            }
            let moved = root.path().join("moved");
            let mut sink = Sink {
                after_first: Some(Box::new(move || fs::rename(sub, moved).unwrap())),
                ..Sink::default()
            };
            let paths: &[_] = if explicit {
                &[
                    "source/a.eml",
                    "source/b/one.eml",
                    "source/b/two.eml",
                    "source/c.eml",
                ]
            } else {
                &["source"]
            };
            let outcome = run(
                &request(root.path(), paths, output),
                &RunControl::default(),
                &mut sink,
            )
            .unwrap();
            assert!(outcome.run_error().is_none());
            assert_eq!(outcome.counts().created(), 2);
            assert_eq!(outcome.counts().failed(), 2);
            assert_eq!(outcome.counts().not_processed(), 0);
            assert_eq!(
                sink.items
                    .iter()
                    .filter_map(|item| item.code)
                    .collect::<Vec<_>>(),
                [(ErrorCode::BindFailed, ErrorPhase::Read); 2]
            );
        }
    }
}

#[test]
fn exact_copy_names_choose_the_first_contender_in_run_order() {
    for clean in [false, true] {
        for reverse in [false, true] {
            let dir = root();
            for name in ["first", "second", "out"] {
                fs::create_dir(dir.path().join(name)).unwrap();
            }
            fs::write(dir.path().join("first/shared.eml"), INPUT).unwrap();
            let peer = if clean {
                b"Subject: clean\r\n\r\nbody".as_slice()
            } else {
                INPUT
            };
            fs::write(dir.path().join("second/shared.eml"), peer).unwrap();
            fs::write(dir.path().join("first/sibling.eml"), INPUT).unwrap();
            let mut paths = ["first/shared.eml", "second/shared.eml", "first/sibling.eml"];
            if reverse {
                paths.swap(0, 1);
            }
            let request = request(dir.path(), &paths, Some("out"));
            let mut sink = Sink::default();
            let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
            let counts = outcome.counts();
            assert_eq!(counts.no_change(), usize::from(clean));
            assert_eq!(counts.refused(), usize::from(!clean));
            assert_eq!(counts.created(), 2);
            assert!(
                sink.items
                    .iter()
                    .filter_map(|item| item.code)
                    .all(|(code, _)| code == ErrorCode::DestinationExists)
            );
            assert_eq!(fs::read_dir(dir.path().join("out")).unwrap().count(), 2);
            assert_eq!(
                fs::read(dir.path().join("out/sibling.attachments-removed.eml")).unwrap(),
                GOLDEN
            );
            assert_eq!(
                fs::read(dir.path().join("second/shared.eml")).unwrap(),
                peer
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn settlement_detects_save_folder_moved_before_or_after_no_change_work() {
    for completed in [0, 1, 2] {
        let scratch = root();
        let from = scratch.path().join("out");
        let to = scratch.path().join("moved");
        fs::create_dir(&from).unwrap();
        for index in 0..completed {
            fs::write(scratch.path().join(format!("{index}.eml")), INPUT).unwrap();
        }
        let tail = scratch.path().join("tail.eml");
        fs::write(&tail, b"Subject: Clean\r\n\r\nBody\r\n").unwrap();
        struct MoveAt<'a> {
            left: usize,
            from: &'a Path,
            to: &'a Path,
            sink: Sink,
        }
        impl EventSink for MoveAt<'_> {
            fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
                let move_now = matches!(event, Event::Start(_)) && self.left == 0
                    || matches!(event, Event::Item(_)) && self.left == 1;
                if matches!(event, Event::Item(_)) {
                    self.left = self.left.saturating_sub(1);
                }
                self.sink.emit(event)?;
                if move_now {
                    fs::rename(self.from, self.to)?;
                }
                Ok(())
            }
        }
        let request = request(scratch.path(), &["."], Some("out"));
        // Select files explicitly: the save directory is a sibling of the work.
        let request = RunRequest {
            paths: (0..completed)
                .map(|i| PathBuf::from(format!("{i}.eml")))
                .chain(std::iter::once(PathBuf::from("tail.eml")))
                .collect(),
            ..request
        };
        let mut sink = MoveAt {
            left: completed,
            from: &from,
            to: &to,
            sink: Sink::default(),
        };
        let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
        assert_eq!(outcome.counts().created(), completed);
        assert_eq!(outcome.counts().no_change(), 1);
        assert_eq!(
            outcome.run_error().unwrap().label(),
            "Save folder unavailable"
        );
        for index in 0..completed {
            assert_eq!(
                fs::read(to.join(format!("{index}.attachments-removed.eml"))).unwrap(),
                GOLDEN
            );
        }
    }
}

#[test]
fn disjoint_unicode_names_are_planned_and_saved_together() {
    let names = [
        "plan.eml",
        "note.eml",
        "rēķins.eml",
        "RE – offer.eml",
        "日本.eml",
    ];
    for output in [None, Some("out")] {
        let scratch = root();
        let source = scratch.path().join("source");
        fs::create_dir(&source).unwrap();
        let save = output.map_or_else(|| source.clone(), |name| scratch.path().join(name));
        if output.is_some() {
            fs::create_dir(&save).unwrap();
        }
        let mut paths = Vec::new();
        for name in names {
            let path = source.join(name);
            fs::write(&path, INPUT).unwrap();
            paths.push(path);
        }
        let mut request = RunRequest::from_absolute(
            paths,
            output.map_or(OutputLocation::BesideSource, |_| {
                OutputLocation::Directory(save.clone())
            }),
            RunMode::Check,
        )
        .unwrap();
        for mode in [RunMode::Check, RunMode::Create] {
            request.mode = mode;
            let mut sink = Sink {
                check: mode == RunMode::Check,
                ..Sink::default()
            };
            let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
            assert_eq!(outcome.result(), RunResult::Success, "{:?}", sink.items);
            if mode == RunMode::Check {
                assert_eq!(outcome.counts().planned(), names.len());
            } else {
                assert_eq!(outcome.counts().created(), names.len());
            }
            for name in names {
                let target = save.join(name).with_extension("attachments-removed.eml");
                assert_eq!(fs::read(source.join(name)).unwrap(), INPUT);
                if mode == RunMode::Check {
                    assert!(!target.exists());
                } else {
                    assert_eq!(fs::read(target).unwrap(), GOLDEN);
                }
            }
        }
    }
}

#[cfg(windows)]
#[test]
fn native_unicode_case_alias_names_the_first_created_copy() {
    let scratch = root();
    for dir in ["one", "two", "out"] {
        fs::create_dir(scratch.path().join(dir)).unwrap();
    }
    let paths = ["one/ē.eml", "two/Ē.eml"];
    for path in paths {
        fs::write(scratch.path().join(path), INPUT).unwrap();
    }
    let mut request = request(scratch.path(), &paths, Some("out"));
    for mode in [RunMode::Check, RunMode::Create] {
        request.mode = mode;
        let mut sink = Sink {
            check: mode == RunMode::Check,
            ..Sink::default()
        };
        let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
        if mode == RunMode::Check {
            assert_eq!(outcome.counts().planned(), 2);
            assert_eq!(fs::read_dir(scratch.path().join("out")).unwrap().count(), 0);
        } else {
            assert_eq!(outcome.counts().created(), 1);
            assert_eq!(outcome.counts().refused(), 1);
            assert_eq!(
                sink.items[1].code,
                Some((ErrorCode::DestinationExists, ErrorPhase::Existing))
            );
            let files = fs::read_dir(scratch.path().join("out"))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(
                sink.items[1]
                    .occupied_copy
                    .as_deref()
                    .and_then(Path::file_name),
                Some(files[0].file_name().as_os_str())
            );
            assert_eq!(fs::read(files[0].path()).unwrap(), GOLDEN);
        }
    }
}

#[test]
fn native_case_equivalence_preserves_mirror_reservations_and_decides_file_winners() {
    let scratch = tempfile::tempdir().unwrap();
    // Observe the scratch provider independently of the destination planner.
    let probe = scratch.path().join("CASE-PROBE");
    fs::write(&probe, b"probe").unwrap();
    let equivalent = scratch.path().join("case-probe").exists();
    fs::remove_file(probe).unwrap();
    for mirror in [false, true] {
        for established in [false, true] {
            let input = scratch.path().join(format!("{mirror}-{established}"));
            fs::create_dir(&input).unwrap();
            for dir in ["one", "two", "out", "one/Folder", "two/folder"] {
                fs::create_dir(input.join(dir)).unwrap();
            }
            #[cfg(target_os = "linux")]
            let reports_case_equivalence = {
                let directory = fs::File::open(input.join("out")).unwrap();
                rustix::fs::ioctl_getflags(&directory)
                    .is_ok_and(|flags| flags.bits() & 0x4000_0000 != 0)
            };
            #[cfg(not(target_os = "linux"))]
            let reports_case_equivalence = equivalent;
            let paths = if mirror {
                fs::write(input.join("one/Folder/a.eml"), INPUT).unwrap();
                fs::write(input.join("two/folder/b.eml"), INPUT).unwrap();
                if established {
                    fs::create_dir(input.join("out/Folder")).unwrap();
                    if !equivalent {
                        fs::create_dir(input.join("out/folder")).unwrap();
                    }
                }
                ["one/Folder", "two/folder"]
            } else {
                fs::write(input.join("one/a.eml"), INPUT).unwrap();
                fs::write(input.join("two/A.eml"), INPUT).unwrap();
                if established {
                    fs::write(input.join("out/a.attachments-removed.eml"), GOLDEN).unwrap();
                    if !equivalent {
                        fs::write(input.join("out/A.attachments-removed.eml"), GOLDEN).unwrap();
                    }
                }
                ["one/a.eml", "two/A.eml"]
            };
            let mut request = request(&input, &paths, Some("out"));
            for mode in [RunMode::Check, RunMode::Create] {
                request.mode = mode;
                let mut sink = Sink {
                    check: mode == RunMode::Check,
                    ..Sink::default()
                };
                let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
                if equivalent && (established || mirror && reports_case_equivalence) {
                    assert_eq!(outcome.counts().refused(), 2);
                    assert!(sink.items.iter().all(|item| {
                        item.code == Some((ErrorCode::DestinationCollision, ErrorPhase::Admission))
                    }));
                } else if equivalent && mode == RunMode::Create {
                    assert_eq!(outcome.counts().created(), 1, "{:?}", sink.items);
                    assert_eq!(outcome.counts().refused(), 1);
                    let expected = if mirror {
                        (ErrorCode::DestinationCollision, ErrorPhase::Admission)
                    } else {
                        (ErrorCode::DestinationExists, ErrorPhase::Existing)
                    };
                    assert_eq!(sink.items[1].code, Some(expected));
                    if !mirror {
                        let files = fs::read_dir(input.join("out"))
                            .unwrap()
                            .collect::<Result<Vec<_>, _>>()
                            .unwrap();
                        assert_eq!(files.len(), 1);
                        assert_eq!(
                            sink.items[1]
                                .occupied_copy
                                .as_deref()
                                .and_then(Path::file_name),
                            Some(files[0].file_name().as_os_str())
                        );
                        assert_eq!(fs::read(files[0].path()).unwrap(), GOLDEN);
                    }
                } else {
                    assert_eq!(outcome.result(), RunResult::Success, "{:?}", sink.items);
                    assert_eq!(
                        outcome.counts().created()
                            + outcome.counts().planned()
                            + outcome.counts().up_to_date(),
                        2
                    );
                }
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn settlement_preserves_copy_when_both_root_addresses_are_lost() {
    for stop in [false, true] {
        let scratch = root();
        let source = scratch.path().join("source");
        let save = scratch.path().join("save");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&save).unwrap();
        fs::write(source.join("mail.eml"), INPUT).unwrap();
        let moved_source = source.with_file_name("originals");
        let moved_save = save.with_file_name("published");
        let (source_move, save_move) = (moved_source.clone(), moved_save.clone());
        let control = RunControl::default();
        let stop_control = control.clone();
        let mut sink = Sink {
            after_first: Some(Box::new(move || {
                fs::rename(source, source_move).unwrap();
                fs::rename(save, save_move).unwrap();
                if stop {
                    stop_control.request_stop();
                }
            })),
            ..Sink::default()
        };
        let request = request(scratch.path(), &["source"], Some("save"));
        let outcome = run(&request, &control, &mut sink).unwrap();
        assert_eq!(outcome.interrupted(), stop);
        let loss = outcome
            .save_folder_loss()
            .expect("observed save-folder loss");
        assert_eq!(
            eml_core::CopyPreview::Retry.availability(true, true, None, Some(loss)),
            eml_core::CopyAvailability::Available,
        );
        // A stop after the item retains the checked save-folder fact. The
        // final source sweep checkpoints before starting a new observation.
        assert_eq!(
            outcome
                .additional_folder_loss()
                .is_some_and(|error| error.label() == "Source folder unavailable"),
            !stop
        );
        assert_eq!(outcome.counts().created(), 1);
        assert_eq!(outcome.published(), 1);
        assert_eq!(fs::read(moved_source.join("mail.eml")).unwrap(), INPUT);
        assert_eq!(
            fs::read(moved_save.join("source/mail.attachments-removed.eml")).unwrap(),
            GOLDEN
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn apfs_unicode_alias_groups_leave_disjoint_edits_available() {
    use std::fs::OpenOptions;
    let volume = tempfile::tempdir().unwrap();
    fs::write(volume.path().join("CASE"), b"case probe").unwrap();
    let insensitive = volume.path().join("case").exists();
    for (left, right) in [
        ("résumé", "agenda"),
        ("café", "cafe\u{301}"),
        ("RÉSUMÉ", "résumé"),
        ("café", "CAFE"),
        ("Straße", "STRASSE"),
        ("aΣ", "aς"),
        ("ffi", "ﬃ"),
        ("alpha", "ᴬlpha"),
    ] {
        for mirror in [false, true] {
            for established in [false, true] {
                for reverse in [false, true] {
                    let temp = tempfile::tempdir().unwrap();
                    let root = temp.path();
                    let out = root.join("out");
                    let oracle = root.join("oracle");
                    fs::create_dir(&out).unwrap();
                    fs::create_dir(&oracle).unwrap();
                    let mut paths = Vec::new();
                    let mut targets = Vec::new();
                    let mut aliases = false;
                    for (index, label) in [left, right, "notes"].into_iter().enumerate() {
                        let source = if mirror {
                            root.join(index.to_string())
                                .join(label)
                                .join(format!("{index}.eml"))
                        } else {
                            root.join(index.to_string()).join(format!("{label}.eml"))
                        };
                        fs::create_dir_all(source.parent().unwrap()).unwrap();
                        fs::write(&source, INPUT).unwrap();
                        let basename = source
                            .with_extension("attachments-removed.eml")
                            .file_name()
                            .unwrap()
                            .to_owned();
                        let spell = if mirror {
                            PathBuf::from(label)
                        } else {
                            PathBuf::from(&basename)
                        };
                        let occupied = OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(oracle.join(&spell));
                        let aliases_first = match occupied {
                            Ok(_) => false,
                            Err(error)
                                if index == 1 && error.kind() == io::ErrorKind::AlreadyExists =>
                            {
                                true
                            }
                            Err(error) => panic!("native exclusive name probe failed: {error}"),
                        };
                        aliases |= aliases_first;
                        let target = if mirror {
                            out.join(&spell).join(basename)
                        } else {
                            out.join(spell)
                        };
                        if established {
                            fs::create_dir_all(target.parent().unwrap()).unwrap();
                            if !aliases_first || mirror {
                                fs::write(&target, GOLDEN).unwrap();
                            }
                        }
                        paths.push(if mirror {
                            source.parent().unwrap().to_owned()
                        } else {
                            source
                        });
                        targets.push(target);
                    }
                    if reverse {
                        paths.reverse();
                    }
                    let mut request = RunRequest::from_absolute(
                        paths,
                        OutputLocation::Directory(out.clone()),
                        RunMode::Check,
                    )
                    .unwrap();
                    for mode in [RunMode::Check, RunMode::Create] {
                        request.mode = mode;
                        let mut sink = Sink {
                            check: mode == RunMode::Check,
                            ..Sink::default()
                        };
                        let outcome = run(&request, &RunControl::default(), &mut sink).unwrap();
                        let refused = outcome.counts().refused();
                        let compatibility_only = left == "alpha";
                        if compatibility_only {
                            assert!(!aliases, "native APFS kept modifier A distinct");
                        }
                        let conservative_mirror_collision = mirror
                            && insensitive
                            && !established
                            && matches!(left, "alpha" | "Straße" | "aΣ" | "ffi");
                        let both_fail =
                            aliases && (established || mirror) || conservative_mirror_collision;
                        let later_refused =
                            aliases && !established && !mirror && mode == RunMode::Create;
                        assert_eq!(
                            refused,
                            2 * usize::from(both_fail) + usize::from(later_refused),
                            "{left:?} {right:?} {mirror} {established} {reverse}: {:?}",
                            sink.items
                        );
                        let code = if later_refused {
                            (ErrorCode::DestinationExists, ErrorPhase::Existing)
                        } else {
                            (ErrorCode::DestinationCollision, ErrorPhase::Admission)
                        };
                        assert!(
                            sink.items
                                .iter()
                                .filter_map(|item| item.code)
                                .all(|actual| actual == code)
                        );
                        assert_eq!(outcome.counts().no_change(), 0);
                        assert_eq!(
                            outcome.counts().created()
                                + outcome.counts().up_to_date()
                                + outcome.counts().planned(),
                            3 - refused
                        );
                        if mode == RunMode::Check {
                            assert_eq!(targets[2].exists(), established);
                        } else {
                            for (index, target) in targets.iter().enumerate() {
                                if established || index == 2 || !both_fail {
                                    assert_eq!(fs::read(target).unwrap(), GOLDEN);
                                } else {
                                    assert!(!target.exists());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
