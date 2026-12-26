use super::*;

#[cfg(windows)]
#[test]
fn native_path_refusal_preserves_unknown_windows_roots() {
    for (codes, refused) in [([2, 3, 123, 267], true), ([5, 53, 67, 1921], false)] {
        for code in codes {
            let root =
                RootKind::path_failure("Selected path failed", io::Error::from_raw_os_error(code));
            let failure = match (root, refused) {
                (RootKind::RefusedItem(failure), true) | (RootKind::Failed(failure), false) => {
                    failure
                }
                _ => panic!("Wrong root classification for Windows error {code}"),
            };
            assert_eq!(failure.native_error().unwrap().raw_os_error(), Some(code));
        }
    }
}

fn request(root: &Path, output: OutputLocation) -> RunRequest {
    RunRequest {
        paths: vec![PathBuf::from("source")],
        working_directory: root.to_owned(),
        output,
        mode: crate::RunMode::Create,
    }
}
fn scratch() -> tempfile::TempDir {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/collection-tests");
    std::fs::create_dir_all(&parent).unwrap();
    tempfile::tempdir_in(parent).unwrap()
}
#[test]
fn report_charge_accepts_exact_bound_rejects_one_over_and_uses_larger_fact() {
    assert_eq!(MAX_COLLECTED_PATH_BYTES, 8_388_608);
    assert_eq!(path_total(8_388_598, 10, 9), Some(8_388_608));
    assert_eq!(path_total(8_388_598, 9, 10), Some(8_388_608));
    assert_eq!(path_total(8_388_598, 11, 9), None);
    assert_eq!(path_total(8_388_598, 9, 11), None);
    assert_eq!(path_total(8_388_408, 5, 200), Some(8_388_608));
    assert_eq!(path_total(usize::MAX, 1, 1), None);
}
#[test]
fn forced_hash_collision_does_not_merge_distinct_paths_or_hardlink_spellings() {
    let root = scratch();
    std::fs::write(root.path().join("a.eml"), b"owned a").unwrap();
    std::fs::write(root.path().join("b.eml"), b"owned b").unwrap();
    std::fs::hard_link(root.path().join("a.eml"), root.path().join("hard.eml")).unwrap();
    let mut req = request(root.path(), OutputLocation::BesideSource);
    req.paths = ["a.eml", "./a.eml", "b.eml", "a.eml", "hard.eml"]
        .map(PathBuf::from)
        .to_vec();
    let found = collect_with_hash(&req, &RunControl::default(), false, |_| 0).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    #[cfg(unix)]
    let expected = ["./a.eml", "b.eml", "hard.eml"].map(PathBuf::from).to_vec();
    #[cfg(windows)]
    let expected = ["a.eml", "b.eml", "hard.eml"].map(PathBuf::from).to_vec();
    assert_eq!(found.items().len(), expected.len());
    assert_eq!(
        (0..expected.len())
            .map(|index| found.display_path(index).unwrap().into_owned())
            .collect::<Vec<_>>(),
        expected
    );
    let ids: Vec<_> = found
        .items()
        .iter()
        .map(|item| match item.observation() {
            CollectedObservation::File { signature, .. } => signature.identity,
            _ => panic!("ordinary file"),
        })
        .collect();
    assert_eq!(ids[0], ids[2]);
    assert_ne!(ids[0], ids[1]);
    drop(found);
    root.close().unwrap();
}
#[test]
fn stop_during_real_discovery_retains_only_committed_work_and_no_output() {
    let root = scratch();
    std::fs::create_dir(root.path().join("source")).unwrap();
    std::fs::create_dir(root.path().join("output")).unwrap();
    for name in ["a.eml", "b.eml", "c.eml"] {
        std::fs::write(root.path().join("source").join(name), b"owned").unwrap();
    }
    let req = request(
        root.path(),
        OutputLocation::Directory(PathBuf::from("output")),
    );
    let control = RunControl::default();
    // Private hash injection chooses a deterministic semantic checkpoint;
    // all selection/enumeration/metadata operations remain actual filesystem I/O.
    let found = collect_with_hash(&req, &control, false, |path| {
        if Path::new(path).file_name() == Some(OsStr::new("b.eml")) {
            control.request_stop();
        }
        0
    })
    .unwrap();
    assert_eq!(found.state(), CollectionState::Interrupted);
    assert_eq!(found.items().len(), 1);
    assert_eq!(
        found.display_path(0).unwrap().as_ref(),
        Path::new("source/a.eml")
    );
    assert!(!found.collection_complete());
    assert!(found.run_error().is_none());
    assert_eq!(
        std::fs::read_dir(root.path().join("output"))
            .unwrap()
            .count(),
        0
    );
    drop(found);
    root.close().unwrap();
}
#[test]
fn actual_uninspectable_entry_blocks_explicit_output_without_fabricating_root_failure() {
    for explicit_output in [false, true] {
        let root = scratch();
        std::fs::create_dir_all(root.path().join("source/z-removed")).unwrap();
        std::fs::create_dir(root.path().join("output")).unwrap();
        std::fs::write(root.path().join("source/a.eml"), b"owned").unwrap();
        let req = request(
            root.path(),
            if explicit_output {
                OutputLocation::Directory(PathBuf::from("output"))
            } else {
                OutputLocation::BesideSource
            },
        );
        let removed = std::sync::atomic::AtomicBool::new(false);
        let found = collect_with_hash(&req, &RunControl::default(), false, |path| {
            if Path::new(path).file_name() == Some(OsStr::new("a.eml"))
                && !removed.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                std::fs::remove_dir(root.path().join("source/z-removed")).unwrap();
            }
            0
        })
        .unwrap();
        assert!(removed.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!found.collection_complete());
        if explicit_output {
            assert_eq!(found.state(), CollectionState::Unverified);
            assert_eq!(found.items().len(), 1);
            let error = found.run_error().unwrap();
            assert_eq!(error.code(), ErrorCode::BindFailed);
            assert!(
                error
                    .discovery_path()
                    .unwrap()
                    .ends_with("source/z-removed")
            );
            assert!(error.explanation().contains("z-removed"));
            assert!(error.explanation().contains("incomplete"));
            assert_eq!(error.phase(), ErrorPhase::Admission);
            assert_eq!(
                error.native_error().unwrap().kind(),
                io::ErrorKind::NotFound
            );
        } else {
            assert_eq!(found.state(), CollectionState::Collected);
            assert_eq!(found.items().len(), 2);
            assert_eq!(found.items()[1].origin(), SourceOrigin::Walked);
            let CollectedObservation::Failed(error) = found.items()[1].observation() else {
                panic!("discovery failure")
            };
            assert_eq!(error.code(), ErrorCode::ReadFailed);
            assert_eq!(error.phase(), ErrorPhase::Collection);
            assert!(found.run_error().is_none());
        }
        assert_eq!(
            std::fs::read_dir(root.path().join("output"))
                .unwrap()
                .count(),
            0
        );
        drop(found);
        root.close().unwrap();
    }
}
#[test]
fn a_reopened_source_root_with_another_identity_is_not_walked() {
    let root = scratch();
    for (name, child) in [
        ("source", "original.eml"),
        ("replacement", "substituted.eml"),
        ("later", "unrelated.eml"),
    ] {
        std::fs::create_dir(root.path().join(name)).unwrap();
        std::fs::write(root.path().join(name).join(child), b"owned").unwrap();
    }
    std::fs::write(root.path().join("first.eml"), b"owned").unwrap();
    let mut req = request(root.path(), OutputLocation::BesideSource);
    req.paths = ["first.eml", "source", "later"].map(PathBuf::from).to_vec();
    let first_observations = std::cell::Cell::new(0);
    let found = collect_with_hash(&req, &RunControl::default(), false, |path| {
        if Path::new(path).file_name() == Some(OsStr::new("first.eml")) {
            let count = first_observations.get() + 1;
            first_observations.set(count);
            // The first hash binds the selection. The second records the
            // first file after every root's original identity has been held.
            if count == 2 {
                std::fs::rename(root.path().join("source"), root.path().join("original")).unwrap();
                std::fs::rename(root.path().join("replacement"), root.path().join("source"))
                    .unwrap();
            }
        }
        0
    })
    .unwrap();
    assert_eq!(first_observations.get(), 2);
    assert_eq!(found.state(), CollectionState::InputAdmissionFailed);
    assert!(!found.collection_complete());
    assert_eq!(found.examined_entries(), 0);
    let [first, refused] = found.items() else {
        panic!("Only the first file and refused root should be reported");
    };
    assert!(matches!(
        first.observation(),
        CollectedObservation::File { .. }
    ));
    let CollectedObservation::Failed(error) = refused.observation() else {
        panic!("The rebound source root should be refused");
    };
    assert_eq!(error.code(), ErrorCode::SourceChanged);
    assert_eq!(error.phase(), ErrorPhase::Collection);
    assert!(root.path().join("original/original.eml").is_file());
    assert!(root.path().join("source/substituted.eml").is_file());
}
#[test]
fn late_explicit_root_failure_is_not_hidden_by_an_earlier_walked_file() {
    let root = scratch();
    std::fs::create_dir_all(root.path().join("source/z.eml")).unwrap();
    std::fs::write(root.path().join("source/a.eml"), b"owned").unwrap();
    let mut req = request(root.path(), OutputLocation::BesideSource);
    req.paths.push(PathBuf::from("source/z.eml"));
    let changed = std::sync::atomic::AtomicBool::new(false);
    let found = collect_with_hash(&req, &RunControl::default(), false, |path| {
        if Path::new(path).file_name() == Some(OsStr::new("a.eml"))
            && !changed.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            std::fs::remove_dir(root.path().join("source/z.eml")).unwrap();
            std::fs::write(root.path().join("source/z.eml"), b"owned changed type").unwrap();
        }
        0
    })
    .unwrap();
    assert!(changed.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(found.state(), CollectionState::InputAdmissionFailed);
    assert_eq!(found.items().len(), 3);
    assert_eq!(found.items()[1].origin(), SourceOrigin::Walked);
    assert!(matches!(
        found.items()[1].observation(),
        CollectedObservation::File { .. }
    ));
    assert_eq!(found.items()[2].origin(), SourceOrigin::Explicit);
    assert_eq!(found.request_index(2), Some(1));
    assert!(matches!(
        found.items()[2].observation(),
        CollectedObservation::Failed(_)
    ));
    assert!(!found.collection_complete());
    drop(found);
    root.close().unwrap();
}
#[test]
fn scripted_late_stop_preserves_observed_failure_and_completed_discovery() {
    let root = scratch();
    let req = request(root.path(), OutputLocation::BesideSource);
    let control = RunControl::default();
    let mut collector = Collector {
        result: CollectedSources::empty(&req),
        control: &control,
        published_copies: None,
        hash: |_: &OsStr| 0,
        entries: HashMap::new(),
        unknown: false,
        selected_walks: HashMap::new(),
        #[cfg(target_os = "macos")]
        apfs_walks: HashMap::new(),
        separation: Separation::default(),
    };
    collector.result.complete = true;
    // State mapping only: this does not claim an OS permission failure or
    // an actual late signal. The original scripted native cause stays intact.
    collector.unverified(
        "Captured context could not be verified",
        io::Error::from_raw_os_error(5),
    );
    assert!(collector.result.complete);
    control.request_stop();
    assert!(!collector.checkpoint());
    assert_eq!(collector.result.state(), CollectionState::Interrupted);
    assert!(collector.result.collection_complete());
    let failure = collector.result.run_error().unwrap();
    assert_eq!(failure.code(), ErrorCode::BindFailed);
    assert_eq!(failure.native_error().unwrap().raw_os_error(), Some(5));
    drop(collector);
    root.close().unwrap();
}
#[cfg(unix)]
#[test]
fn held_relative_and_replaced_absolute_cwd_names_are_not_deduplicated() {
    for hardlink in [false, true] {
        let root = scratch();
        let working = root.path().join("working");
        let moved = root.path().join("moved");
        std::fs::create_dir(&working).unwrap();
        std::fs::write(working.join("a.eml"), b"A").unwrap();
        let mut req = request(&working, OutputLocation::BesideSource);
        req.paths = vec![PathBuf::from("a.eml"), working.join("a.eml")];
        let changed = std::sync::atomic::AtomicBool::new(false);
        let found = collect_with_hash(&req, &RunControl::default(), false, |_| {
            if !changed.swap(true, std::sync::atomic::Ordering::Relaxed) {
                std::fs::rename(&working, &moved).unwrap();
                std::fs::create_dir(&working).unwrap();
                if hardlink {
                    std::fs::hard_link(moved.join("a.eml"), working.join("a.eml")).unwrap();
                } else {
                    std::fs::write(working.join("a.eml"), b"replacement").unwrap();
                }
            }
            0
        })
        .unwrap();
        assert_eq!(found.state(), CollectionState::Collected);
        assert_eq!(found.items().len(), 2);
        let facts: Vec<_> = found
            .items()
            .iter()
            .map(|item| match item.observation() {
                CollectedObservation::File { signature, parent } => (*signature, *parent),
                _ => panic!("ordinary distinct-context source"),
            })
            .collect();
        assert_eq!(facts[0].0.size, 1);
        if hardlink {
            assert_eq!(facts[0].0, facts[1].0);
        } else {
            assert_eq!(facts[1].0.size, 11);
            assert_ne!(facts[0].0.identity, facts[1].0.identity);
        }
        assert_ne!(facts[0].1, facts[1].1);
        assert_eq!(
            found.items()[0].native_path().as_os_str(),
            OsStr::new("a.eml")
        );
        assert_eq!(
            found.items()[1].native_path().as_os_str(),
            working.join("a.eml").as_os_str()
        );
        assert_eq!(std::fs::read(moved.join("a.eml")).unwrap(), b"A");
        let expected: &[u8] = if hardlink { b"A" } else { b"replacement" };
        assert_eq!(std::fs::read(working.join("a.eml")).unwrap(), expected);
        drop(found);
        root.close().unwrap();
    }
}
#[cfg(unix)]
#[test]
fn cross_anchor_directory_routes_share_a_proved_unchanged_working_view() {
    let root = scratch();
    std::fs::create_dir(root.path().join("source")).unwrap();
    std::fs::write(root.path().join("source/a.eml"), b"owned").unwrap();
    let mut req = request(root.path(), OutputLocation::BesideSource);
    let first = collect_with_hash(&req, &RunControl::default(), false, |_| 0).unwrap();
    let examined_once = first.examined_entries();
    drop(first);
    req.paths.push(root.path().join("source"));
    let found = collect_with_hash(&req, &RunControl::default(), false, |_| 0).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(found.roots.len(), 2);
    assert_eq!(found.examined_entries(), examined_once);
    assert_eq!(found.items().len(), 1);
    assert_eq!(found.request_index(0), Some(1));
    assert_eq!(found.items()[0].origin(), SourceOrigin::Walked);
    assert_eq!(
        found.source_path_bytes(),
        root.path()
            .join("source/a.eml")
            .as_os_str()
            .as_encoded_bytes()
            .len()
    );
    drop(found);
    root.close().unwrap();
}

#[test]
fn duplicate_walked_file_prefers_the_nearer_selected_directory() {
    let root = scratch();
    std::fs::create_dir_all(root.path().join("source/nested")).unwrap();
    std::fs::write(root.path().join("source/nested/a.eml"), b"owned").unwrap();
    for paths in [["source", "source/nested"], ["source/nested", "source"]] {
        let mut req = request(root.path(), OutputLocation::BesideSource);
        req.paths = paths.map(PathBuf::from).to_vec();
        let found = collect_with_hash(&req, &RunControl::default(), false, |_| 0).unwrap();
        assert!(found.collection_complete());
        assert_eq!(found.items().len(), 1);
        let selected = found.request_index(0).unwrap();
        assert_eq!(req.paths[selected], Path::new("source/nested"));
        assert_eq!(found.items()[0].relative_path(), Path::new("a.eml"));
    }
}

#[cfg(unix)]
#[test]
fn colliding_hashes_do_not_evict_a_source_before_its_next_observation() {
    let root = scratch();
    for name in ["a.eml", "b.eml"] {
        std::fs::write(root.path().join(name), b"owned").unwrap();
    }
    let mut req = request(root.path(), OutputLocation::BesideSource);
    req.paths = vec!["a.eml".into(), "b.eml".into(), root.path().join("a.eml")];
    let found = collect_with_hash(&req, &RunControl::default(), false, |_| 0).unwrap();
    assert!(found.collection_complete());
    assert_eq!(found.items().len(), 2);
    assert_eq!(found.request_index(0), Some(2));
    assert_eq!(found.request_index(1), Some(1));
}

#[test]
fn changed_signature_for_one_parent_and_basename_keeps_the_original_version_and_fails() {
    let root = scratch();
    std::fs::create_dir(root.path().join("source")).unwrap();
    std::fs::write(root.path().join("source/a.eml"), b"A").unwrap();
    let mut req = request(root.path(), OutputLocation::BesideSource);
    req.paths = vec!["source/a.eml".into(), "source".into()];
    let changed = std::cell::Cell::new(false);
    let found = collect_with_hash(&req, &RunControl::default(), false, |path| {
        if Path::new(path).file_name() == Some(OsStr::new("source")) && !changed.replace(true) {
            std::fs::write(root.path().join("source/a.eml"), b"replacement").unwrap();
        }
        0
    })
    .unwrap();
    assert!(changed.get());
    assert_eq!(found.items().len(), 1);
    let CollectedObservation::File { signature, .. } = found.items()[0].observation() else {
        panic!("Initial source version was discarded");
    };
    assert_eq!(signature.size, 1);
    assert_eq!(
        found.items()[0].version_failure().unwrap().code(),
        ErrorCode::SourceChanged
    );
    let plan = crate::plan_destinations(found, &RunControl::default());
    assert_eq!(
        plan.records()[0].failure().unwrap().code(),
        ErrorCode::SourceChanged
    );
    assert_eq!(
        std::fs::read(root.path().join("source/a.eml")).unwrap(),
        b"replacement"
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("source"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn a_preferred_spelling_cannot_erase_an_observed_source_version_conflict() {
    let root = scratch();
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("a.eml"), b"owned").unwrap();
    let mut request = request(root.path(), OutputLocation::BesideSource);
    request.paths.push("source/a.eml".into());
    let control = RunControl::default();
    let context = WorkingContext::capture(root.path()).unwrap();
    let parent = context.observe(Path::new("source")).ok().unwrap().identity;
    let signature = context
        .observe(Path::new("source/a.eml"))
        .ok()
        .unwrap()
        .file
        .unwrap();
    let mut result = CollectedSources::empty(&request);
    result.context = Some(context);
    result.roots = vec![
        Root {
            request_index: 0,
            kind: RootKind::Directory(parent),
        },
        Root {
            request_index: 1,
            kind: RootKind::File(signature, parent),
        },
    ];
    let mut collector = Collector {
        result,
        control: &control,
        published_copies: None,
        hash: |_: &OsStr| 0,
        entries: HashMap::new(),
        unknown: false,
        selected_walks: HashMap::new(),
        #[cfg(target_os = "macos")]
        apfs_walks: HashMap::new(),
        separation: Separation::default(),
    };
    let observed = CollectedObservation::File { signature, parent };
    let mut changed = signature;
    changed.size += 1;
    collector.push(0, "a.eml".into(), SourceOrigin::Walked, observed.clone());
    collector.push(
        0,
        "a.eml".into(),
        SourceOrigin::Walked,
        CollectedObservation::File {
            signature: changed,
            parent,
        },
    );
    let row = &collector.result.items()[0];
    assert_eq!(
        row.version_failure().unwrap().code(),
        ErrorCode::SourceChanged
    );
    collector.push(1, PathBuf::new(), SourceOrigin::Explicit, observed);
    assert_eq!(collector.result.items().len(), 1);
    let row = &collector.result.items()[0];
    assert_eq!(row.origin(), SourceOrigin::Walked);
    assert_eq!(
        row.version_failure().unwrap().code(),
        ErrorCode::SourceChanged
    );
    assert_eq!(std::fs::read(source.join("a.eml")).unwrap(), b"owned");
}

#[test]
fn walked_spelling_never_uses_an_explicit_alias_resolution() {
    let name = OsStr::new("observed.eml");
    let resolved = || Some(OsString::from("native.eml"));
    assert_eq!(
        entry_basename(SourceOrigin::Explicit, name, resolved),
        "native.eml"
    );
    assert_eq!(entry_basename(SourceOrigin::Explicit, name, || None), name);
    assert_eq!(
        entry_basename(SourceOrigin::Walked, name, || panic!(
            "Walk supplied the exact leaf"
        )),
        name
    );
}

#[cfg(unix)]
#[test]
fn only_observed_regular_files_receive_reserved_name_exclusion() {
    let root = scratch();
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let request = request(root.path(), OutputLocation::BesideSource);
    let control = RunControl::default();
    let mut collector = Collector {
        result: CollectedSources::empty(&request),
        control: &control,
        published_copies: None,
        hash: |_: &OsStr| 0,
        entries: HashMap::new(),
        unknown: false,
        selected_walks: HashMap::new(),
        #[cfg(target_os = "macos")]
        apfs_walks: HashMap::new(),
        separation: Separation::default(),
    };
    collector.result.context = Some(WorkingContext::capture(root.path()).unwrap());
    assert!(collector.bind_roots(false));
    let directory = collector
        .context()
        .directory(Path::new("source"))
        .ok()
        .unwrap();
    std::fs::write(source.join("copy.attachments-removed.eml"), b"reserved").unwrap();
    for name in [".gone.eml", "copy.attachments-removed.eml"] {
        collector.walk_entry(0, &directory, name.into(), Path::new(""), true, 1);
    }
    assert_eq!(collector.result.skipped.hidden, 1);
    assert_eq!(collector.result.skipped.reserved_name, 1);
    assert!(!collector.unknown);
    let output = root.path().join("output");
    std::fs::create_dir(&output).unwrap();
    collector.result.output = Some(BoundDirectory::open(&output).unwrap());
    std::fs::write(source.join(".present.eml"), b"hidden email").unwrap();
    collector.walk_entry(0, &directory, ".present.eml".into(), Path::new(""), true, 1);
    assert_eq!(collector.result.skipped.hidden, 2);
    for (name, eligible) in [
        ("gone.eml", false),
        ("gone.txt", true),
        ("visible.eml", true),
    ] {
        collector.record_failed_leaf(
            0,
            name.into(),
            eligible,
            OsStr::new(name),
            io::ErrorKind::NotFound.into(),
        );
    }
    assert_eq!(collector.result.skipped.other_extension, 1);
    assert_eq!(collector.result.items.len(), 1);
    assert_eq!(
        collector.result.items[0].native_path(),
        Path::new("source/visible.eml")
    );
    collector.result.output = None;
    collector.walk_entry(
        0,
        &directory,
        "gone.attachments-removed.eml".into(),
        Path::new(""),
        true,
        1,
    );
    assert_eq!(collector.result.skipped.reserved_name, 1);
    assert!(collector.result.items().iter().any(|row| {
        row.native_path().ends_with("gone.attachments-removed.eml")
            && matches!(row.observation(), CollectedObservation::Failed(_))
    }));
}
