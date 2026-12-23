//! Structural metadata planning on actual owned files, without executing MIME/copies.
use eml_core::{
    DestinationObservation, DestinationPlanState, ErrorCode, OutputLocation, RunControl, RunMode,
    RunRequest, collect_sources, plan_destinations,
};
use std::{
    fs,
    path::{Path, PathBuf},
};
fn scratch() -> tempfile::TempDir {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/destination-tests");
    fs::create_dir_all(&parent).unwrap();
    tempfile::tempdir_in(parent).unwrap()
}

#[cfg(windows)]
#[test]
fn literal_mirrors_and_copy_names_cannot_merge_with_ordinary_names() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    for folder in ["in\\AUX", "in\\_AUX", "out"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for source in ["AUX\\first", "_AUX\\second", "CON", "_CON", "good"] {
        fs::write(
            root.join(format!("in\\{source}.eml")),
            b"Subject: test\n\nbody",
        )
        .unwrap();
    }
    let req = request(&root, &["in"], Some("out"));
    let control = RunControl::default();
    let plan = plan_destinations(collect_sources(&req, &control).unwrap(), &control);
    assert_eq!(plan.records().len(), 5);
    for row in plan.records() {
        let path = row.destination().unwrap().native_path();
        if path.ends_with("good.attachments-removed.eml")
            || path.ends_with("_CON.attachments-removed.eml")
        {
            assert!(row.failure().is_none());
        } else {
            assert!(path.parent().unwrap().ends_with("_AUX"));
            assert_eq!(
                row.failure().unwrap().code(),
                ErrorCode::DestinationCollision
            );
        }
    }
    assert!(!root.join("out\\in").exists());
}
fn request(root: &Path, paths: &[&str], output: Option<&str>) -> RunRequest {
    RunRequest {
        paths: paths.iter().map(PathBuf::from).collect(),
        working_directory: root.to_owned(),
        output: output.map_or(OutputLocation::BesideSource, |path| {
            OutputLocation::Directory(PathBuf::from(path))
        }),
        mode: RunMode::Check,
    }
}

#[test]
fn explicit_files_are_flat_and_walked_files_keep_root_and_relative_layout() {
    let root = scratch();
    fs::create_dir_all(root.path().join("Inbox/nested")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    for path in ["file.BIN", "Inbox/a.eml", "Inbox/nested/b.EML"] {
        fs::write(root.path().join(path), b"synthetic not MIME").unwrap();
    }
    let req = request(root.path(), &["file.BIN", "Inbox"], Some("out"));
    let sources = collect_sources(&req, &RunControl::default()).unwrap();
    let source_bytes = sources.source_path_bytes();
    let plan = plan_destinations(sources, &RunControl::default());
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    assert_eq!(plan.records().len(), 3);
    let expected = [
        "out/file.BIN.attachments-removed.eml",
        "out/Inbox/a.attachments-removed.eml",
        "out/Inbox/nested/b.attachments-removed.eml",
    ]
    .map(PathBuf::from);
    assert_eq!(
        (0..plan.records().len())
            .map(|index| plan.display_path(index).unwrap())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(plan.records().iter().all(|row| row.failure().is_none()));
    assert_eq!(
        plan.records()[0].destination().unwrap().observation(),
        DestinationObservation::Missing
    );
    assert_eq!(
        plan.records()[2].destination().unwrap().observation(),
        DestinationObservation::MissingParent
    );
    assert!(plan.reported_path_bytes() > source_bytes);
    assert_eq!(fs::read_dir(root.path().join("out")).unwrap().count(), 0);
    assert_eq!(
        fs::read(root.path().join("file.BIN")).unwrap(),
        b"synthetic not MIME"
    );
    drop(plan);
    root.close().unwrap();
}

#[test]
fn collisions_mark_all_contenders_even_when_existing_type_already_failed() {
    let root = scratch();
    fs::create_dir(root.path().join("left")).unwrap();
    fs::create_dir(root.path().join("right")).unwrap();
    fs::create_dir_all(root.path().join("out/a.attachments-removed.eml")).unwrap();
    fs::write(root.path().join("left/a.eml"), b"left").unwrap();
    fs::write(root.path().join("right/a.eml"), b"right").unwrap();
    let req = request(root.path(), &["left/a.eml", "right/a.eml"], Some("out"));
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    assert_eq!(plan.records().len(), 2);
    for record in plan.records() {
        assert_eq!(
            record.failure().unwrap().code(),
            ErrorCode::DestinationCollision
        );
        assert!(
            matches!(record.destination().unwrap().observation(), DestinationObservation::Present(value) if value.kind == eml_core::fs::EntryKind::Directory)
        );
    }
    assert!(root.path().join("out/a.attachments-removed.eml").is_dir());
    drop(plan);
    root.close().unwrap();
}

#[test]
fn missing_mirror_tail_reservations_use_the_bound_prefix_for_all_contenders() {
    let root = scratch();
    for (parent, name) in [("left", "a.eml"), ("right", "b.eml")] {
        fs::create_dir_all(root.path().join(parent).join("Inbox")).unwrap();
        fs::write(root.path().join(parent).join("Inbox").join(name), b"owned").unwrap();
    }
    fs::create_dir(root.path().join("out")).unwrap();
    let req = request(root.path(), &["left/Inbox", "right/Inbox"], Some("out"));
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    assert_eq!(plan.records().len(), 2);
    for (index, record) in plan.records().iter().enumerate() {
        assert_eq!(
            record.failure().unwrap().code(),
            ErrorCode::DestinationCollision
        );
        assert_eq!(record.failure().unwrap().label(), "Save folder conflict");
        assert!(
            record
                .failure()
                .unwrap()
                .explanation()
                .contains("Two selected folders would put copies in the same save folder.")
        );
        assert_eq!(
            record.destination().unwrap().observation(),
            DestinationObservation::MissingParent
        );
        assert_eq!(
            plan.display_path(index).unwrap().as_path(),
            Path::new(
                [
                    "out/Inbox/a.attachments-removed.eml",
                    "out/Inbox/b.attachments-removed.eml"
                ][index]
            )
        );
    }
    assert!(!root.path().join("out/Inbox").exists());
    drop(plan);
    root.close().unwrap();
}

#[test]
fn selected_reserved_names_and_hardlink_identities_protect_sources() {
    let root = scratch();
    fs::write(root.path().join("a.eml"), b"a").unwrap();
    fs::write(
        root.path().join("a.attachments-removed.eml"),
        b"selected generated name",
    )
    .unwrap();
    let req = request(root.path(), &["a.eml", "a.attachments-removed.eml"], None);
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(plan.sources().skipped().reserved_name, 0);
    assert_eq!(plan.records().len(), 2);
    assert!(plan.records().iter().any(|row| {
        row.failure()
            .is_some_and(|error| error.code() == ErrorCode::SourceDestinationAlias)
    }));
    assert!(matches!(
        plan.records()
            .iter()
            .find(|row| row.destination().unwrap().basename() == "a.attachments-removed.eml")
            .unwrap()
            .destination()
            .unwrap()
            .observation(),
        DestinationObservation::Present(_)
    ));
    drop(plan);
    fs::remove_file(root.path().join("a.attachments-removed.eml")).unwrap();
    fs::write(root.path().join("other.eml"), b"other selected source").unwrap();
    fs::hard_link(
        root.path().join("other.eml"),
        root.path().join("a.attachments-removed.eml"),
    )
    .unwrap();
    let req = request(root.path(), &["a.eml", "other.eml"], None);
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(
        plan.records()[0].failure().unwrap().code(),
        ErrorCode::SourceDestinationAlias
    );
    assert_eq!(
        fs::read(root.path().join("a.attachments-removed.eml")).unwrap(),
        b"other selected source"
    );
    drop(plan);
    root.close().unwrap();
}

#[test]
fn shortened_copy_names_use_their_full_stems_for_distinct_hashes() {
    let root = scratch();
    fs::create_dir(root.path().join("out")).unwrap();
    let a = format!("{}A.eml", "x".repeat(250));
    let b = format!("{}B.eml", "x".repeat(250));
    fs::write(root.path().join(&a), b"a").unwrap();
    fs::write(root.path().join(&b), b"b").unwrap();
    let req = request(root.path(), &[&a, &b], Some("out"));
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    for record in plan.records() {
        assert!(record.failure().is_none());
        let basename = record.destination().unwrap().basename().as_encoded_bytes();
        assert_eq!(basename.len(), 255);
        assert_eq!(basename[222], b'~');
        assert!(basename[223..231].iter().all(u8::is_ascii_hexdigit));
    }
    assert_ne!(
        plan.records()[0].destination().unwrap().basename(),
        plan.records()[1].destination().unwrap().basename()
    );
    assert_eq!(fs::read_dir(root.path().join("out")).unwrap().count(), 0);
    drop(plan);
    root.close().unwrap();
}

#[test]
fn planning_stop_retains_all_sources_and_completed_discovery_without_planning_rows() {
    let root = scratch();
    fs::write(root.path().join("a.eml"), b"owned").unwrap();
    let req = request(root.path(), &["a.eml"], None);
    let sources = collect_sources(&req, &RunControl::default()).unwrap();
    let control = RunControl::default();
    control.request_stop();
    let plan = plan_destinations(sources, &control);
    assert_eq!(plan.state(), DestinationPlanState::Interrupted);
    assert!(plan.sources().collection_complete());
    assert_eq!(plan.sources().items().len(), 1);
    assert_eq!(plan.records().len(), 1);
    assert!(plan.records()[0].is_unplanned());
    assert!(plan.run_error().is_none());
    drop(plan);
    root.close().unwrap();
}

#[test]
fn explicit_path_refusals_keep_their_native_failures_through_planning() {
    let root = scratch();
    fs::write(root.path().join("good.eml"), b"owned source").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("loop.eml", root.path().join("loop.eml")).unwrap();
    for (name, native_code) in [
        ("missing.eml", 2),
        #[cfg(unix)]
        ("loop.eml", rustix::io::Errno::LOOP.raw_os_error()),
    ] {
        let req = request(root.path(), &[name, "good.eml"], None);
        for stopped in [false, true] {
            let sources = collect_sources(&req, &RunControl::default()).unwrap();
            let control = RunControl::default();
            if stopped {
                control.request_stop();
            }
            let plan = plan_destinations(sources, &control);
            assert!(plan.sources().collection_complete());
            assert!(plan.sources().run_error().is_none());
            assert_eq!(
                plan.state(),
                if stopped {
                    DestinationPlanState::Interrupted
                } else {
                    DestinationPlanState::Complete
                }
            );
            assert_eq!(plan.records().len(), 2);
            let failed_index = (0..plan.records().len())
                .find(|&index| plan.sources().request_index(index) == Some(0))
                .unwrap();
            let failure = plan.records()[failed_index].failure().unwrap();
            assert_eq!(failure.code(), ErrorCode::ReadFailed);
            assert_eq!(
                failure.native_error().unwrap().raw_os_error(),
                Some(native_code)
            );
            let good = &plan.records()[1 - failed_index];
            assert_eq!(good.destination().is_some(), !stopped);
            assert_eq!(good.is_unplanned(), stopped);
        }
    }
    root.close().unwrap();
}

#[test]
fn ancestor_save_folder_reports_mirroring_into_a_selected_tree() {
    let root = scratch();
    fs::create_dir(root.path().join("mail")).unwrap();
    fs::write(root.path().join("mail/a.eml"), b"ordinary source").unwrap();
    let req = request(root.path(), &["mail"], Some("."));
    let control = RunControl::default();
    let plan = plan_destinations(collect_sources(&req, &control).unwrap(), &control);
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    assert!(plan.mirrors_into_source_tree());
}

#[test]
fn selected_dot_uses_captured_working_label_without_creating_the_mirror() {
    let root = scratch();
    fs::create_dir(root.path().join("working-label")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::write(root.path().join("working-label/a.eml"), b"owned").unwrap();
    let mut req = request(&root.path().join("working-label"), &["."], None);
    req.output = OutputLocation::Directory(root.path().join("out"));
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    assert!(plan.records()[0].failure().is_none());
    assert_eq!(
        plan.display_path(0).unwrap().as_path(),
        root.path()
            .join("out/working-label/a.attachments-removed.eml")
    );
    assert!(!root.path().join("out/working-label").exists());
    drop(plan);
    root.close().unwrap();
}

#[test]
fn nameless_nonroot_selection_keeps_selected_folder_label_after_normalization() {
    let root = scratch();
    fs::create_dir_all(root.path().join("selected/sub")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::write(root.path().join("selected/a.eml"), b"owned").unwrap();
    let req = request(root.path(), &["selected/sub/.."], Some("out"));
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    assert_eq!(plan.records().len(), 1);
    assert!(plan.records()[0].failure().is_none());
    assert_eq!(
        plan.display_path(0).unwrap().as_path(),
        Path::new("out/selected-folder/a.attachments-removed.eml")
    );
    assert_eq!(fs::read_dir(root.path().join("out")).unwrap().count(), 0);
    drop(plan);
    root.close().unwrap();
}

#[test]
fn blocked_existing_mirror_does_not_mint_a_name_or_reservation_from_ancestor_limit() {
    let root = scratch();
    fs::create_dir(root.path().join("Inbox")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::write(root.path().join("Inbox/a.eml"), b"owned").unwrap();
    fs::write(root.path().join("out/Inbox"), b"owned incompatible parent").unwrap();
    let req = request(root.path(), &["Inbox"], Some("out"));
    let plan = plan_destinations(
        collect_sources(&req, &RunControl::default()).unwrap(),
        &RunControl::default(),
    );
    assert_eq!(plan.state(), DestinationPlanState::Complete);
    assert_eq!(plan.records().len(), 1);
    assert_eq!(
        plan.records()[0].failure().unwrap().code(),
        ErrorCode::DestinationExists
    );
    assert!(plan.records()[0].destination().is_none());
    assert!(plan.display_path(0).is_none());
    assert_eq!(
        fs::read(root.path().join("out/Inbox")).unwrap(),
        b"owned incompatible parent"
    );
    drop(plan);
    root.close().unwrap();
}

#[test]
fn actual_combined_path_budget_retains_all_source_positions_and_only_admitted_destinations() {
    let root = scratch();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let normalized = fs::canonicalize(root.path()).unwrap();
        assert!(
            normalized.as_os_str().encode_wide().count() <= 499,
            "quota fixture requires a normalized scratch prefix of at most 499 UTF-16 units; run this test from a shorter checkout path"
        );
    }
    let a = "a".repeat(255);
    let b = "b".repeat(255);
    let c = "c".repeat(255);
    let d = "d".repeat(255);
    let source = root.path().join(&a).join(&b);
    let output = root.path().join(&c).join(&d);
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&output).unwrap();
    let factor = if cfg!(windows) { 2 } else { 1 };
    let count = 4096 / factor;
    let prefix = format!("{}{a}/{b}/", "./".repeat(250));
    let out = format!("{}{c}/{d}", "./".repeat(250));
    let mut paths = Vec::new();
    for index in 0..count {
        let name = format!("{index:04}.eml");
        fs::write(source.join(&name), b"owned").unwrap();
        paths.push(PathBuf::from(format!("{prefix}{name}")));
    }
    assert_eq!(paths[0].as_os_str().len(), 1020);
    let req = RunRequest {
        paths,
        working_directory: root.path().to_owned(),
        output: OutputLocation::Directory(out.into()),
        mode: RunMode::Check,
    };
    assert!(req.validate_path_limits().is_ok());
    let sources = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(sources.items().len(), count);
    assert!(sources.collection_complete());
    let source_charge = count * 1020 * factor;
    assert_eq!(sources.source_path_bytes(), source_charge);
    let plan = plan_destinations(sources, &RunControl::default());
    assert_eq!(plan.state(), DestinationPlanState::InputLimitExceeded);
    let planning_error = plan.run_error().unwrap();
    assert_eq!(planning_error.code(), ErrorCode::InputLimitExceeded);
    assert_eq!(planning_error.phase(), eml_core::ErrorPhase::Admission);
    assert!(plan.sources().run_error().is_none());
    assert!(plan.sources().collection_complete());
    assert_eq!(plan.sources().items().len(), count);
    assert_eq!(plan.records().len(), count);
    let destination_charge = 1040 * factor;
    let admitted = (8_388_608 - source_charge) / destination_charge;
    assert!(admitted < count);
    assert_eq!(
        plan.records()
            .iter()
            .filter(|row| row.destination().is_some())
            .count(),
        admitted
    );
    assert!(
        plan.records()[admitted..]
            .iter()
            .all(|row| row.is_unplanned())
    );
    assert_eq!(
        plan.reported_path_bytes(),
        source_charge + admitted * destination_charge
    );
    assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
    drop(plan);
    root.close().unwrap();
}

#[test]
fn ownership_names_and_execution_order_are_independent_of_argument_permutation() {
    let root = scratch();
    fs::create_dir_all(root.path().join("Inbox/deep")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    for file in ["Inbox/a.eml", "Inbox/deep/b.eml", "Inbox/deep/c.eml"] {
        fs::write(root.path().join(file), b"owned source").unwrap();
    }
    let selections = ["Inbox", "Inbox/deep", "Inbox/deep/b.eml"];
    let mut expected = None;
    for indices in [
        [0, 1, 2],
        [2, 1, 0],
        [1, 0, 2],
        [1, 2, 0],
        [0, 2, 1],
        [2, 0, 1],
    ] {
        let choices = indices.map(|index| selections[index]);
        let request = request(root.path(), &choices, Some("out"));
        let control = RunControl::default();
        let plan = plan_destinations(collect_sources(&request, &control).unwrap(), &control);
        let facts: Vec<_> = plan
            .records()
            .iter()
            .enumerate()
            .map(|(index, row)| {
                (
                    plan.sources().display_path(index).unwrap().into_owned(),
                    plan.display_path(index).unwrap(),
                    plan.sources().items()[index].origin(),
                    row.failure().map(|error| error.code()),
                )
            })
            .collect();
        assert_eq!(facts.len(), 3);
        assert_eq!(
            facts
                .iter()
                .filter(|(_, _, origin, _)| *origin == eml_core::SourceOrigin::Explicit)
                .count(),
            1
        );
        if let Some(expected) = &expected {
            assert_eq!(&facts, expected);
        } else {
            expected = Some(facts);
        }
    }
    assert_eq!(fs::read_dir(root.path().join("out")).unwrap().count(), 0);
}

#[test]
fn existing_hardlinked_outputs_refuse_all_contenders_without_changing_bytes() {
    let root = scratch();
    fs::create_dir(root.path().join("out")).unwrap();
    for name in ["a.eml", "b.eml"] {
        fs::write(root.path().join(name), b"source").unwrap();
    }
    let a = root.path().join("out/a.attachments-removed.eml");
    let b = root.path().join("out/b.attachments-removed.eml");
    fs::write(&a, b"existing winner").unwrap();
    fs::hard_link(&a, &b).unwrap();
    let req = request(root.path(), &["a.eml", "b.eml"], Some("out"));
    let control = RunControl::default();
    let plan = plan_destinations(collect_sources(&req, &control).unwrap(), &control);
    assert!(plan.records().iter().all(|row| {
        row.failure()
            .is_some_and(|e| e.code() == ErrorCode::DestinationCollision)
    }));
    assert_eq!(fs::read(a).unwrap(), b"existing winner");
    assert_eq!(fs::read(b).unwrap(), b"existing winner");
}

#[test]
fn portable_alias_notice_leaves_distinct_planned_basename_spellings_intact() {
    for (first, second) in [("Letter", "letter"), ("Café", "Cafe\u{301}"), ("aΣ", "aς")] {
        let root = scratch();
        for dir in ["left", "right", "out"] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        let names = [format!("left/{first}.eml"), format!("right/{second}.eml")];
        for name in &names {
            fs::write(root.path().join(name), b"source").unwrap();
        }
        let req = request(root.path(), &[&names[0], &names[1]], Some("out"));
        let control = RunControl::default();
        let plan = plan_destinations(collect_sources(&req, &control).unwrap(), &control);
        assert!(plan.possible_copy_aliases());
        assert!(
            plan.records()
                .iter()
                .all(|record| record.failure().is_none())
        );
        assert_ne!(
            plan.records()[0].destination().unwrap().basename(),
            plan.records()[1].destination().unwrap().basename()
        );
        assert_eq!(fs::read_dir(root.path().join("out")).unwrap().count(), 0);
    }
}

#[test]
fn planned_file_and_mirror_prefix_conflicts_refuse_all_contenders_before_writes() {
    let root = scratch();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::create_dir(root.path().join("a.attachments-removed.eml")).unwrap();
    fs::write(root.path().join("a.eml"), b"source").unwrap();
    fs::write(
        root.path().join("a.attachments-removed.eml/b.eml"),
        b"source",
    )
    .unwrap();
    let mirror = root.path().join("out/a.attachments-removed.eml");
    for existing in [false, true] {
        if existing {
            fs::create_dir(&mirror).unwrap();
        }
        let req = request(
            root.path(),
            &["a.eml", "a.attachments-removed.eml"],
            Some("out"),
        );
        let control = RunControl::default();
        let plan = plan_destinations(collect_sources(&req, &control).unwrap(), &control);
        assert_eq!(plan.records().len(), 2);
        for row in plan.records() {
            assert_eq!(
                row.failure().map(|error| error.code()),
                Some(ErrorCode::DestinationCollision),
                "Existing mirror: {existing}"
            );
        }
        assert_eq!(mirror.exists(), existing);
        assert!(!mirror.join("b.attachments-removed.eml").exists());
    }
}

#[test]
fn an_existing_file_used_as_a_mirror_refuses_all_known_contenders() {
    let root = scratch();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::create_dir(root.path().join("a.attachments-removed.eml")).unwrap();
    fs::write(root.path().join("a.eml"), b"source").unwrap();
    fs::write(
        root.path().join("a.attachments-removed.eml/b.eml"),
        b"source",
    )
    .unwrap();
    let blocker = root.path().join("out/a.attachments-removed.eml");
    fs::write(&blocker, b"winner").unwrap();
    let req = request(
        root.path(),
        &["a.eml", "a.attachments-removed.eml"],
        Some("out"),
    );
    let control = RunControl::default();
    let plan = plan_destinations(collect_sources(&req, &control).unwrap(), &control);
    assert_eq!(plan.records().len(), 2);
    assert!(plan.records().iter().all(|row| {
        row.failure()
            .is_some_and(|error| error.code() == ErrorCode::DestinationCollision)
    }));
    assert_eq!(fs::read(&blocker).unwrap(), b"winner");
    assert_eq!(fs::read_dir(root.path().join("out")).unwrap().count(), 1);
}

#[test]
fn disappearing_unselected_copy_and_parent_leave_a_missing_destination() {
    let root = scratch();
    let planned = "out/Inbox/nested/a.attachments-removed.eml";
    fs::create_dir_all(root.path().join("Inbox/nested")).unwrap();
    fs::create_dir_all(root.path().join("out/Inbox/nested")).unwrap();
    fs::write(root.path().join("Inbox/nested/a.eml"), b"original").unwrap();
    fs::write(root.path().join(planned), b"selected copy name").unwrap();
    let request = request(root.path(), &["Inbox"], Some("out"));
    let control = RunControl::default();
    let sources = collect_sources(&request, &control).unwrap();
    assert_eq!(sources.items().len(), 1);
    assert_eq!(sources.skipped().reserved_name, 0);
    fs::remove_file(root.path().join(planned)).unwrap();
    fs::remove_dir(root.path().join("out/Inbox/nested")).unwrap();
    let plan = plan_destinations(sources, &control);
    let index = (0..plan.records().len())
        .find(|&index| {
            plan.sources()
                .display_path(index)
                .is_some_and(|p| p == Path::new("Inbox/nested/a.eml"))
        })
        .unwrap();
    let record = &plan.records()[index];
    assert_eq!(
        record.destination().unwrap().observation(),
        DestinationObservation::MissingParent
    );
    assert!(record.failure().is_none());
    assert!(!root.path().join(planned).exists());
    assert_eq!(
        fs::read(root.path().join("Inbox/nested/a.eml")).unwrap(),
        b"original"
    );
}

#[test]
fn destination_display_preserves_relative_request_spelling() {
    let root = scratch();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::write(root.path().join("a.eml"), b"original").unwrap();
    let request = request(root.path(), &["a.eml"], Some("out/"));
    let control = RunControl::default();
    let plan = plan_destinations(collect_sources(&request, &control).unwrap(), &control);
    let record = &plan.records()[0];
    assert!(record.failure().is_none());
    let display = plan.display_path(0).unwrap();
    assert_eq!(display.as_os_str(), "out/a.attachments-removed.eml");
    let native = record.destination().unwrap().native_path();
    #[cfg(unix)]
    assert_eq!(native.as_os_str(), display.as_os_str());
    #[cfg(windows)]
    {
        let canonical = fs::canonicalize(root.path().join("out")).unwrap();
        assert_eq!(native, canonical.join("a.attachments-removed.eml"));
        assert!(matches!(
            native.components().next(),
            Some(std::path::Component::Prefix(prefix))
                if matches!(prefix.kind(), std::path::Prefix::VerbatimDisk(_) | std::path::Prefix::VerbatimUNC(..))
        ));
        assert_ne!(native.as_os_str(), display.as_os_str());
    }
}

#[test]
fn one_blocked_mirror_is_refused_without_creating_a_collision() {
    let root = scratch();
    fs::create_dir_all(root.path().join("Inbox/nested")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::write(root.path().join("Inbox/nested/a.eml"), b"owned source").unwrap();
    let blocker = root.path().join("out/Inbox");
    fs::write(&blocker, b"existing winner").unwrap();
    let request = request(root.path(), &["Inbox"], Some("out"));
    let control = RunControl::default();
    let plan = plan_destinations(collect_sources(&request, &control).unwrap(), &control);
    let [record] = plan.records() else {
        panic!("There is one known source");
    };
    assert_eq!(
        record.failure().unwrap().code(),
        ErrorCode::DestinationExists
    );
    assert!(!record.is_unplanned());
    assert!(record.destination().is_none());
    assert_eq!(fs::read(blocker).unwrap(), b"existing winner");
}

#[cfg(unix)]
mod selected_output_links {
    use super::*;
    use eml_core::{Event, EventSink, InvalidRequest, RunStart, SettledItem};
    use std::io;
    const INPUT: &[u8] =
        include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml");
    const GOLDEN: &[u8] =
        include_bytes!("../../../tests/contract/mime/golden/01-gmail-attachment.eml");

    #[derive(Default)]
    struct BindingEvents {
        start: Option<RunStart>,
        items: Vec<SettledItem>,
    }
    impl EventSink for BindingEvents {
        fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
            match event {
                Event::Start(s) => self.start = Some(s.clone()),
                Event::Item(i) => self.items.push(i.into()),
                Event::Summary(_) => {}
            }
            Ok(())
        }
    }
    #[cfg(unix)]
    #[test]
    fn the_selected_save_folder_follows_its_final_link() {
        let root = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(root.path()).unwrap();
        let input = folder.join("mail.eml");
        let output = folder.join("copies");
        let alias = folder.join("alias");
        let file_alias = folder.join("file-alias");
        fs::write(&input, INPUT).unwrap();
        fs::create_dir(&output).unwrap();
        std::os::unix::fs::symlink(&output, &alias).unwrap();
        std::os::unix::fs::symlink(&input, &file_alias).unwrap();
        let control = RunControl::default();
        let mut request = RunRequest::from_absolute(
            vec![input.clone()],
            OutputLocation::Directory(alias),
            RunMode::Check,
        )
        .unwrap();
        for mode in [RunMode::Check, RunMode::Create] {
            request.mode = mode;
            let result = eml_core::run(&request, &control, &mut BindingEvents::default()).unwrap();
            assert_eq!(result.result(), eml_core::RunResult::Success);
            request.output = OutputLocation::Directory(file_alias.clone());
            let mut capture = BindingEvents::default();
            let error = eml_core::run(&request, &control, &mut capture).unwrap_err();
            assert!(
                error
                    .into_failure()
                    .explanation()
                    .contains("is a link to something")
            );
            assert!(capture.start.is_none() && capture.items.is_empty());
            request.output = OutputLocation::Directory(folder.join("alias"));
        }
        assert_eq!(
            fs::read(output.join("mail.attachments-removed.eml")).unwrap(),
            GOLDEN
        );
        assert_eq!(fs::read(input).unwrap(), INPUT);
    }
    #[cfg(unix)]
    #[test]
    fn preview_refuses_an_existing_link_with_a_missing_target() {
        let root = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(root.path()).unwrap();
        let input = folder.join("mail.eml");
        let broken = folder.join("broken");
        fs::write(&input, b"Subject: Mail\r\n\r\nBody\r\n").unwrap();
        std::os::unix::fs::symlink(folder.join("missing"), &broken).unwrap();
        let request = RunRequest::from_absolute(
            vec![input],
            OutputLocation::Directory(broken),
            RunMode::Check,
        )
        .unwrap();
        let mut sink = BindingEvents::default();
        assert!(matches!(
            eml_core::preview(&request, &RunControl::default(), &mut sink),
            Err(InvalidRequest::OutputDirectory { link: true, .. })
        ));
        assert!(sink.start.is_none() && sink.items.is_empty());
    }
}
