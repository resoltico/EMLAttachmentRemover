//! Real owned files exercise the reusable read-only business boundary.
use eml_core::{
    CollectedObservation, CollectionState, ErrorCode, ErrorPhase, InvalidRequest, OutputLocation,
    RequestPathError, RunControl, RunMode, RunRequest, SourceOrigin, collect_sources,
};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};
fn scratch() -> tempfile::TempDir {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/collection-tests");
    fs::create_dir_all(&parent).unwrap();
    tempfile::tempdir_in(parent).unwrap()
}
fn request(cwd: &Path, paths: &[&str]) -> RunRequest {
    RunRequest {
        paths: paths.iter().map(PathBuf::from).collect(),
        working_directory: cwd.to_owned(),
        output: OutputLocation::BesideSource,
        mode: RunMode::Create,
    }
}
fn displays(result: &eml_core::CollectedSources<'_>) -> Vec<PathBuf> {
    (0..result.items().len())
        .map(|index| result.display_path(index).unwrap().into_owned())
        .collect()
}

#[test]
fn output_preflight_is_read_only_and_does_not_authorize_later_collection() {
    let root = scratch();
    let output = root.path().join("copies");
    let mut req = request(root.path(), &["missing-source.eml"]);
    req.output = OutputLocation::Directory(output.clone());
    assert!(matches!(
        eml_core::check_output_location(&req),
        Err(InvalidRequest::OutputDirectory { .. })
    ));
    assert!(
        !output.exists(),
        "Preflight created the missing destination"
    );
    fs::write(&output, b"ordinary file is not a directory").unwrap();
    assert!(matches!(
        eml_core::check_output_location(&req),
        Err(InvalidRequest::OutputDirectory { .. })
    ));
    assert_eq!(
        fs::read(&output).unwrap(),
        b"ordinary file is not a directory"
    );
    fs::remove_file(&output).unwrap();
    fs::create_dir(&output).unwrap();
    eml_core::check_output_location(&req).unwrap();
    assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
    fs::remove_dir(&output).unwrap();
    assert!(matches!(
        collect_sources(&req, &RunControl::default()),
        Err(InvalidRequest::OutputDirectory { .. })
    ));
    root.close().unwrap();
}

#[test]
fn ordered_dfs_skips_only_walked_names_and_explicit_occurrences_own_entries() {
    let root = scratch();
    fs::create_dir_all(root.path().join("selected/nested")).unwrap();
    fs::create_dir_all(root.path().join("selected/.hidden")).unwrap();
    fs::create_dir_all(root.path().join("selected/ignored.attachments-removed.eml")).unwrap();
    for (path, body) in [
        ("selected/a.EML", "a"),
        ("selected/b.eml", "b"),
        ("selected/nested/c.eml", "c"),
        ("selected/nested/d.txt", "not walked"),
        ("selected/.hidden/e.eml", "explicit hidden"),
        (
            "selected/ignored.attachments-removed.eml/inside.eml",
            "not walked",
        ),
        ("selected/plain.txt", "explicit any suffix"),
        ("selected/skip.attachments-removed.eml", "not walked"),
    ] {
        fs::write(root.path().join(path), body).unwrap();
    }
    let req = request(
        root.path(),
        &[
            "selected",
            "selected/nested/c.eml",
            "selected/plain.txt",
            "selected/.hidden/e.eml",
        ],
    );
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert_eq!(
        displays(&found),
        [
            "selected/a.EML",
            "selected/b.eml",
            "selected/ignored.attachments-removed.eml/inside.eml",
            "selected/nested/c.eml",
            "selected/plain.txt",
            "selected/.hidden/e.eml"
        ]
        .map(PathBuf::from)
    );
    assert_eq!(
        found
            .items()
            .iter()
            .map(|item| item.origin())
            .collect::<Vec<_>>(),
        [
            SourceOrigin::Walked,
            SourceOrigin::Walked,
            SourceOrigin::Walked,
            SourceOrigin::Explicit,
            SourceOrigin::Explicit,
            SourceOrigin::Explicit
        ]
    );
    assert_eq!(found.request_index(3), Some(1));
    assert_eq!(found.items()[3].relative_path(), Path::new(""));
    assert!(
        found
            .items()
            .iter()
            .all(|item| matches!(item.observation(), CollectedObservation::File { .. }))
    );
    assert!(found.run_error().is_none());
    // Contents deliberately are not MIME: collection must not prepare or rewrite them.
    assert_eq!(
        fs::read(root.path().join("selected/plain.txt")).unwrap(),
        b"explicit any suffix"
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    drop(found);
    root.close().unwrap();
}

#[test]
fn missing_paths_and_link_loops_allow_unrelated_discovery() {
    let root = scratch();
    fs::write(root.path().join("first.eml"), b"first").unwrap();
    fs::write(root.path().join("last.eml"), b"last").unwrap();
    fs::create_dir(root.path().join("folder")).unwrap();
    fs::write(root.path().join("folder/unexpanded.eml"), b"unexpanded").unwrap();
    let req = request(
        root.path(),
        &[
            "first.eml",
            "missing",
            "first.eml/child.eml",
            "folder",
            "last.eml",
        ],
    );
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert_eq!(
        displays(&found),
        [
            "first.eml",
            "missing",
            "first.eml/child.eml",
            &format!("folder{}unexpanded.eml", std::path::MAIN_SEPARATOR),
            "last.eml",
        ]
        .map(PathBuf::from)
    );
    assert_eq!(found.request_index(4), Some(4));
    let CollectedObservation::Failed(error) = found.items()[1].observation() else {
        panic!("missing root must be retained as failure");
    };
    assert_eq!(error.code(), ErrorCode::ReadFailed);
    assert_eq!(error.phase(), ErrorPhase::Admission);
    assert_eq!(error.native_error().unwrap().raw_os_error(), Some(2));
    assert!(error.source().is_some());
    assert_eq!(found.items()[1].origin(), SourceOrigin::Explicit);
    assert!(
        matches!(found.items()[2].observation(), CollectedObservation::Failed(error)
        if error.code() == ErrorCode::ReadFailed && error.phase() == ErrorPhase::Admission)
    );
    assert!(found.run_error().is_none());
    assert!(found.examined_entries() > 0);
    drop(found);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("loop", root.path().join("loop")).unwrap();
        let req = request(root.path(), &["first.eml", "loop", "folder", "last.eml"]);
        let found = collect_sources(&req, &RunControl::default()).unwrap();
        assert_eq!(found.state(), CollectionState::Collected);
        assert!(found.collection_complete());
        assert_eq!(
            displays(&found),
            [
                PathBuf::from("first.eml"),
                PathBuf::from("loop"),
                Path::new("folder").join("unexpanded.eml"),
                PathBuf::from("last.eml")
            ]
        );
        assert_eq!(found.request_index(3), Some(3));
        let CollectedObservation::Failed(error) = found.items()[1].observation() else {
            panic!("loop must be retained as an item failure");
        };
        assert_eq!(
            error.native_error().unwrap().raw_os_error(),
            Some(rustix::io::Errno::LOOP.raw_os_error())
        );
        assert!(found.run_error().is_none());
        assert!(found.examined_entries() > 0);
    }
    root.close().unwrap();
}

#[test]
fn genuine_prerequisite_errors_are_prestream_and_keep_their_causes() {
    let root = scratch();
    fs::write(root.path().join("file"), b"owned").unwrap();
    let mut req = request(root.path(), &["file"]);
    req.output = OutputLocation::Directory(PathBuf::from("file"));
    let error = collect_sources(&req, &RunControl::default()).err().unwrap();
    assert!(
        matches!(&error, InvalidRequest::OutputDirectory { error: cause, .. } if cause.kind() == std::io::ErrorKind::NotADirectory)
    );
    assert!(error.source().is_some());
    req.output = OutputLocation::Directory(PathBuf::from("missing-output"));
    let error = collect_sources(&req, &RunControl::default()).err().unwrap();
    assert!(
        matches!(&error, InvalidRequest::OutputDirectory { error: cause, .. } if cause.raw_os_error() == Some(2))
    );
    assert_eq!(
        error.to_string(),
        "The save folder isn’t available: missing-output. Check that it exists and is connected, or use another folder."
    );
    req.working_directory = root.path().join("file");
    assert!(matches!(
        collect_sources(&req, &RunControl::default()),
        Err(InvalidRequest::WorkingDirectory { .. })
    ));
    req.paths = vec![PathBuf::from("file"); eml_core::MAX_COLLECTED_ITEMS + 1];
    assert!(matches!(
        collect_sources(&req, &RunControl::default()),
        Err(InvalidRequest::Paths(RequestPathError::TooManyInputs))
    ));
    assert!(!root.path().join("missing-output").exists());
    root.close().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn walked_special_entries_are_reported_only_for_eligible_eml_names() {
    let root = scratch();
    fs::create_dir_all(root.path().join("selected/.hidden")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    for name in [
        "selected/eligible.eml",
        "selected/wrong-extension.txt",
        "selected/.hidden/ineligible.eml",
    ] {
        rustix::fs::mkfifoat(
            rustix::fs::CWD,
            root.path().join(name),
            rustix::fs::Mode::RUSR,
        )
        .unwrap();
    }
    let mut req = request(root.path(), &["selected"]);
    req.output = OutputLocation::Directory(PathBuf::from("out"));
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert!(found.collection_complete());
    assert_eq!(displays(&found), [PathBuf::from("selected/eligible.eml")]);
    let CollectedObservation::Failed(error) = found.items()[0].observation() else {
        panic!("A FIFO cannot be processed as a regular source");
    };
    assert_eq!(error.code(), ErrorCode::SourceNotRegular);
    assert_eq!(error.phase(), ErrorPhase::Collection);
}

#[test]
fn scanning_hidden_subtrees_for_output_overlap_does_not_count_their_contents() {
    let root = scratch();
    fs::create_dir_all(root.path().join("selected/.hidden")).unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    for name in [
        "mail.eml",
        "copy.attachments-removed.eml",
        "notes.txt",
        ".hidden/mail.eml",
        ".hidden/.nested.eml",
        ".hidden/copy.attachments-removed.eml",
        ".hidden/notes.txt",
    ] {
        fs::write(root.path().join("selected").join(name), b"message").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("mail.eml", root.path().join("selected/.hidden/link.eml")).unwrap();
    let mut req = request(root.path(), &["selected"]);
    req.output = OutputLocation::Directory(PathBuf::from("out"));

    let found = collect_sources(&req, &RunControl::default()).unwrap();

    assert!(found.collection_complete());
    assert_eq!(displays(&found), [PathBuf::from("selected/mail.eml")]);
    assert_eq!(
        found.skipped(),
        eml_core::SkippedEntries {
            hidden: 1,
            link: 0,
            reserved_name: 1,
            other_extension: 1,
        }
    );
}

#[cfg(unix)]
#[test]
fn largest_admitted_source_spelling_keeps_the_native_refusal() {
    let root = scratch();
    let spelling = "x".repeat(eml_core::MAX_PATH_UNITS);
    let req = request(root.path(), &[&spelling]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();

    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert!(found.run_error().is_none());
    assert_eq!(found.items().len(), 1);
    assert_eq!(found.items()[0].native_path(), Path::new(&spelling));
    let CollectedObservation::Failed(error) = found.items()[0].observation() else {
        panic!("The filesystem must refuse the overlong name");
    };
    assert_eq!(error.code(), ErrorCode::ReadFailed);
    assert_eq!(
        error.native_error().unwrap().raw_os_error(),
        Some(rustix::io::Errno::NAMETOOLONG.raw_os_error())
    );

    std::os::unix::fs::symlink("loop", root.path().join("loop")).unwrap();
    let req = request(root.path(), &[&spelling, "loop"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(found.items()[0].native_path(), Path::new(&spelling));
    assert!(found.collection_complete());
}

#[cfg(unix)]
#[test]
fn inaccessible_discovered_directory_leaves_disjoint_output_and_siblings_eligible() {
    use std::os::unix::fs::PermissionsExt;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let root = scratch();
    let locked = root.path().join("selected/locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(
        root.path().join("selected/readable.eml"),
        b"ordinary source",
    )
    .unwrap();
    fs::write(root.path().join("explicit.eml"), b"ordinary source").unwrap();
    fs::create_dir(root.path().join("out")).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let mut req = request(root.path(), &["selected", "explicit.eml"]);
    req.output = OutputLocation::Directory(root.path().join("out"));
    let control = RunControl::default();
    let observed = collect_sources(&req, &control);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    let observed = observed.unwrap();
    assert_eq!(observed.state(), CollectionState::Collected);
    assert!(!observed.collection_complete());
    assert!(observed.run_error().is_none());
    assert_eq!(observed.items().len(), 3);
    assert!(
        matches!(observed.items()[0].observation(), CollectedObservation::Failed(error)
        if error.code() == ErrorCode::ReadFailed && error.phase() == ErrorPhase::Collection)
    );
    assert!(
        observed.items()[1..]
            .iter()
            .all(|item| matches!(item.observation(), CollectedObservation::File { .. }))
    );
}

#[test]
fn explicit_output_checks_hidden_and_generated_branches_before_any_write() {
    for branch in [".hidden", "generated.attachments-removed.eml"] {
        let root = scratch();
        fs::create_dir_all(root.path().join("selected").join(branch).join("output")).unwrap();
        fs::write(root.path().join("selected/a.eml"), b"owned source").unwrap();
        let mut req = request(root.path(), &["selected"]);
        req.output =
            OutputLocation::Directory(PathBuf::from("selected").join(branch).join("output"));
        req.mode = RunMode::Check;
        let found = collect_sources(&req, &RunControl::default()).unwrap();
        assert_eq!(found.state(), CollectionState::OutputOverlap, "{branch}");
        assert_eq!(found.run_error().unwrap().code(), ErrorCode::OutputOverlap);
        assert!(!found.collection_complete());
        assert_eq!(
            fs::read(root.path().join("selected/a.eml")).unwrap(),
            b"owned source"
        );
        assert_eq!(
            fs::read_dir(root.path().join("selected").join(branch).join("output"))
                .unwrap()
                .count(),
            0
        );
        drop(found);
        root.close().unwrap();
    }
}

#[test]
fn discovery_order_compares_unicode_code_points_across_platforms() {
    let root = scratch();
    fs::create_dir(root.path().join("order")).unwrap();
    for name in ["\u{10000}.eml", "\u{e000}.eml"] {
        fs::write(root.path().join("order").join(name), b"owned").unwrap();
    }
    let req = request(root.path(), &["order"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    let names: Vec<_> = found
        .items()
        .iter()
        .map(|item| item.native_path().file_name().unwrap().to_owned())
        .collect();
    let expected = ["\u{e000}.eml", "\u{10000}.eml"];
    assert_eq!(names, expected.map(std::ffi::OsString::from));
    drop(found);
    root.close().unwrap();
}

#[test]
fn source_charge_counts_complete_display_or_expanded_reported_native_value() {
    let root = scratch();
    fs::write(root.path().join("a.eml"), b"owned").unwrap();
    for spelling in [String::from("a.eml"), format!("{}a.eml", "./".repeat(100))] {
        let req = RunRequest {
            paths: vec![PathBuf::from(&spelling)],
            working_directory: root.path().to_owned(),
            output: OutputLocation::BesideSource,
            mode: RunMode::Check,
        };
        let found = collect_sources(&req, &RunControl::default()).unwrap();
        assert_eq!(found.state(), CollectionState::Collected);
        assert_eq!(found.items().len(), 1);
        assert_eq!(
            found.display_path(0).unwrap().as_os_str(),
            req.paths[0].as_os_str()
        );
        #[cfg(unix)]
        {
            assert_eq!(
                found.items()[0].native_path().as_os_str(),
                req.paths[0].as_os_str()
            );
            assert_eq!(found.source_path_bytes(), spelling.len());
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let expected_native = eml_core::fs::PathContext::capture(root.path())
                .unwrap()
                .resolve(Path::new("a.eml"))
                .unwrap();
            assert_eq!(
                found.items()[0].native_path().as_os_str(),
                expected_native.as_os_str()
            );
            let original_bytes = spelling.encode_utf16().count() * 2;
            let reported_bytes = expected_native.as_os_str().encode_wide().count() * 2;
            assert_eq!(
                found.source_path_bytes(),
                original_bytes.max(reported_bytes)
            );
        }
        drop(found);
    }
    root.close().unwrap();
}

#[test]
fn actual_work_and_depth_boundaries_keep_bounded_known_prefixes() {
    let root = scratch();
    fs::create_dir(root.path().join("many")).unwrap();
    for index in 0..32768 {
        fs::write(
            root.path().join("many").join(format!("{index:04}.eml")),
            b"",
        )
        .unwrap();
    }
    let req = request(root.path(), &["many"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(found.items().len(), 32768);
    drop(found);
    fs::write(root.path().join("many/32768.eml"), b"").unwrap();
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert!(found.run_error().unwrap().is_selection_limit());
    assert_eq!(found.state(), CollectionState::InputLimitExceeded);
    assert_eq!(found.items().len(), 32768);
    assert_eq!(
        displays(&found),
        (0..32768)
            .map(|index| PathBuf::from("many").join(format!("{index:04}.eml")))
            .collect::<Vec<_>>()
    );
    assert!(!found.collection_complete());
    assert_eq!(
        found.run_error().unwrap().code(),
        ErrorCode::InputLimitExceeded
    );
    drop(found);
    let mut leaf = root.path().join("depth");
    fs::create_dir(&leaf).unwrap();
    for _ in 1..64 {
        leaf.push("d");
        fs::create_dir(&leaf).unwrap();
    }
    fs::write(leaf.join("a.eml"), b"owned depth").unwrap();
    let req = request(root.path(), &["depth"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(found.items().len(), 1);
    drop(found);
    fs::create_dir(leaf.join("overflow")).unwrap();
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::InputLimitExceeded);
    assert!(!found.run_error().unwrap().is_selection_limit());
    assert_eq!(found.items().len(), 1);
    drop(found);
    let mut overlap = req.clone();
    overlap.output = OutputLocation::Directory(leaf.join("overflow"));
    let found = collect_sources(&overlap, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::OutputOverlap);
    assert_eq!(found.run_error().unwrap().code(), ErrorCode::OutputOverlap);
    // The held output ancestry proves overlap before walking the source.
    assert!(found.items().is_empty());
    drop(found);
    root.close().unwrap();
}

#[test]
fn initially_stopped_collection_retains_no_metadata_only_root_as_work() {
    let root = scratch();
    fs::write(root.path().join("source.eml"), b"owned").unwrap();
    let req = request(root.path(), &["source.eml"]);
    let control = RunControl::default();
    control.request_stop();
    let found = collect_sources(&req, &control).unwrap();
    assert_eq!(found.state(), CollectionState::Interrupted);
    assert!(found.items().is_empty());
    assert!(!found.collection_complete());
    assert!(found.run_error().is_none());
    drop(found);
    root.close().unwrap();
}

#[path = "support/directory_alias.rs"]
mod directory_alias;

#[test]
fn selected_directory_aliases_coalesce_only_proven_leaf_entries_and_walked_aliases_are_excluded() {
    let root = scratch();
    fs::create_dir(root.path().join("target")).unwrap();
    fs::create_dir(root.path().join("outside")).unwrap();
    fs::write(root.path().join("target/a.eml"), b"owned alias body").unwrap();
    fs::write(root.path().join("outside/not-walked.eml"), b"outside").unwrap();
    directory_alias::create(&root.path().join("target"), &root.path().join("alpha"));
    directory_alias::create(&root.path().join("target"), &root.path().join("beta"));
    directory_alias::create(
        &root.path().join("outside"),
        &root.path().join("target/walked-link"),
    );
    let req = request(root.path(), &["alpha", "beta"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(
        found.state(),
        CollectionState::Collected,
        "Selected alias observations: {:?}",
        found
            .items()
            .iter()
            .map(|item| (item.native_path(), item.observation()))
            .collect::<Vec<_>>()
    );
    assert_eq!(displays(&found), ["alpha/a.eml"].map(PathBuf::from));
    let ids: Vec<_> = found
        .items()
        .iter()
        .map(|item| match item.observation() {
            CollectedObservation::File { signature, .. } => signature.identity,
            _ => panic!("ordinary alias target file"),
        })
        .collect();
    assert_eq!(ids.len(), 1);
    for (item, expected) in found.items().iter().zip(["alpha"]) {
        assert_eq!(
            item.native_path().parent().unwrap().file_name(),
            Some(std::ffi::OsStr::new(expected))
        );
        #[cfg(windows)]
        assert_eq!(fs::read(item.native_path()).unwrap(), b"owned alias body");
        #[cfg(unix)]
        assert_eq!(
            fs::read(root.path().join(item.native_path())).unwrap(),
            b"owned alias body"
        );
    }
    drop(found);
    // Remove only the owned static aliases before recursive fixture teardown.
    #[cfg(unix)]
    for path in ["alpha", "beta", "target/walked-link"] {
        fs::remove_file(root.path().join(path)).unwrap();
    }
    #[cfg(windows)]
    for path in ["alpha", "beta", "target/walked-link"] {
        fs::remove_dir(root.path().join(path)).unwrap();
    }
    root.close().unwrap();
}

#[cfg(windows)]
#[test]
fn walked_literal_parent_is_reported_as_usable_extended_native_path() {
    use std::os::windows::ffi::OsStrExt;
    let root = scratch();
    fs::create_dir(root.path().join("selected")).unwrap();
    let context = eml_core::fs::PathContext::capture(root.path()).unwrap();
    let literal_parent = context
        .resolve(Path::new("selected"))
        .unwrap()
        .join("folder. ");
    fs::create_dir(&literal_parent).unwrap();
    fs::write(literal_parent.join("a.eml"), b"literal parent body").unwrap();
    fs::create_dir(root.path().join("selected/folder")).unwrap();
    fs::write(
        root.path().join("selected/folder/a.eml"),
        b"different trimmed control",
    )
    .unwrap();
    let req = request(root.path(), &["selected"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(found.items().len(), 2);
    let index = found
        .items()
        .iter()
        .position(|item| {
            item.relative_path().as_os_str() == std::ffi::OsStr::new(r"folder. \a.eml")
        })
        .unwrap();
    let item = &found.items()[index];
    let native: Vec<_> = item.native_path().as_os_str().encode_wide().collect();
    assert!(native.starts_with(&[92, 92, 63, 92]));
    let expected_tail: Vec<_> = r"\folder. \a.eml".encode_utf16().collect();
    assert!(native.ends_with(&expected_tail));
    assert_eq!(
        fs::read(item.native_path()).unwrap(),
        b"literal parent body"
    );
    assert_eq!(
        found.display_path(index).unwrap().as_os_str(),
        std::ffi::OsStr::new(r"selected\folder. \a.eml")
    );
    drop(found);
    root.close().unwrap();
}

#[test]
fn actual_directory_entry_bound_accepts_exact_total_and_refuses_next_name() {
    let root = scratch();
    let folder = root.path().join("entries");
    fs::create_dir(&folder).unwrap();
    for index in 0..99_998 {
        fs::write(folder.join(format!("entry-{index:06}.txt")), b"").unwrap();
    }
    #[cfg(unix)]
    let operand = folder.clone();
    #[cfg(windows)]
    let operand = eml_core::fs::PathContext::capture(root.path())
        .unwrap()
        .resolve(&folder)
        .unwrap();
    let directory = eml_core::fs::BoundDirectory::open(&operand).unwrap();
    // This raw native stream is an oracle for provider dot-entry behavior,
    // independent of core's examination counter and skip policy.
    let raw_count = directory
        .read_entries()
        .unwrap()
        .try_fold(0, |count, entry| entry.map(|_| count + 1))
        .unwrap();
    assert!((99_998..=100_000).contains(&raw_count));
    drop(directory);
    for index in 0..100_000 - raw_count {
        fs::write(folder.join(format!("fill-{index}.txt")), b"").unwrap();
    }
    let req = request(root.path(), &["entries"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert_eq!(found.examined_entries(), 100_000);
    assert!(found.items().is_empty());
    drop(found);
    fs::write(folder.join("one-over.txt"), b"").unwrap();
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::InputLimitExceeded);
    assert_eq!(found.examined_entries(), 100_000);
    assert!(found.items().is_empty());
    assert!(!found.collection_complete());
    drop(found);
    root.close().unwrap();
}

#[test]
fn explicitly_named_reserved_files_coalesce_only_repeated_operands() {
    let root = scratch();
    fs::write(root.path().join("mail.eml"), b"original").unwrap();
    let copy = "mail.attachments-removed.eml";
    let other = "other.no-attachments.eml";
    fs::write(root.path().join(copy), b"copy").unwrap();
    fs::hard_link(root.path().join(copy), root.path().join(other)).unwrap();

    let req = request(root.path(), &[copy, "mail.eml", copy, other, other]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(
        displays(&found),
        [copy, "mail.eml", other].map(PathBuf::from)
    );
    assert_eq!(found.skipped().reserved_name, 0);
    assert_eq!(found.request_index(0), Some(0));
}

#[test]
fn explicit_reserved_name_suffix_does_not_skip_missing_operands() {
    let root = scratch();
    fs::write(root.path().join("mail.eml"), b"original").unwrap();
    let missing = "missing.attachments-removed.eml";
    let req = request(root.path(), &["mail.eml", missing, missing]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert_eq!(displays(&found), ["mail.eml", missing].map(PathBuf::from));
    assert_eq!(found.skipped().reserved_name, 0);
    let CollectedObservation::Failed(error) = found.items()[1].observation() else {
        panic!("Expected a missing-source refusal");
    };
    assert_eq!(error.code(), ErrorCode::ReadFailed);
    assert_eq!(error.phase(), ErrorPhase::Admission);
    assert_eq!(
        error.native_error().unwrap().kind(),
        std::io::ErrorKind::NotFound
    );

    #[cfg(unix)]
    {
        let looping = "loop.attachments-removed.eml";
        std::os::unix::fs::symlink(looping, root.path().join(looping)).unwrap();
        let req = request(root.path(), &["mail.eml", looping, looping]);
        let found = collect_sources(&req, &RunControl::default()).unwrap();
        assert_eq!(found.state(), CollectionState::Collected);
        assert!(found.collection_complete());
        assert_eq!(displays(&found), ["mail.eml", looping].map(PathBuf::from));
        assert_eq!(found.skipped().reserved_name, 0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn explicit_reserved_name_suffix_does_not_skip_a_fifo() {
    let root = scratch();
    let fifo = "pipe.attachments-removed.eml";
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        root.path().join(fifo),
        rustix::fs::Mode::RUSR,
    )
    .unwrap();
    fs::write(root.path().join("good.eml"), b"Subject: Test\n\nbody").unwrap();
    let req = request(root.path(), &[fifo, "good.eml"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert_eq!(found.skipped().reserved_name, 0);
    assert_eq!(displays(&found), [fifo, "good.eml"].map(PathBuf::from));
    let CollectedObservation::Failed(error) = found.items()[0].observation() else {
        panic!("Expected a nonregular-source refusal");
    };
    assert_eq!(error.code(), ErrorCode::SourceNotRegular);
    assert_eq!(error.phase(), ErrorPhase::Admission);
}

#[cfg(windows)]
#[test]
fn hidden_and_dot_count_once_and_system_alone_is_eligible() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
    let root = scratch();
    for (name, flags) in [
        (".both.eml", FILE_ATTRIBUTE_HIDDEN),
        ("hidden.eml", FILE_ATTRIBUTE_HIDDEN),
        ("visible.eml", FILE_ATTRIBUTE_SYSTEM),
    ] {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .attributes(flags)
            .open(root.path().join(name))
            .unwrap();
    }
    let branch = root.path().join("private");
    fs::create_dir_all(branch.join("out")).unwrap();
    fs::write(branch.join("nested.eml"), b"Subject: test\n\nbody").unwrap();
    assert!(
        std::process::Command::new("attrib.exe")
            .arg("+H")
            .arg(&branch)
            .status()
            .unwrap()
            .success()
    );
    let mut req = request(root.path(), &[".", "hidden.eml"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.skipped().hidden, 3);
    assert_eq!(found.items().len(), 2);
    assert!(
        found
            .items()
            .iter()
            .any(|item| item.native_path().ends_with("visible.eml"))
    );
    assert!(
        found
            .items()
            .iter()
            .any(|item| item.native_path().ends_with("hidden.eml"))
    );
    drop(found);
    req.output = OutputLocation::Directory(branch.join("out"));
    let blocked = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(blocked.state(), CollectionState::OutputOverlap);
}

#[test]
fn explicitly_selected_directory_with_reserved_name_suffix_is_walked() {
    let root = scratch();
    let folder = "folder.attachments-removed.eml";
    let child = "folder.attachments-removed.eml/mail.eml";
    fs::create_dir(root.path().join(folder)).unwrap();
    fs::write(root.path().join(child), b"original").unwrap();
    let req = request(root.path(), &[folder]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(found.skipped().reserved_name, 0);
    assert_eq!(displays(&found), [PathBuf::from(child)]);
}

#[cfg(unix)]
#[test]
fn explicit_alias_includes_reserved_name_and_followed_kind() {
    use std::os::unix::fs::symlink;
    let root = scratch();
    let path = root.path();
    fs::write(path.join("mail.eml"), b"original").unwrap();
    fs::write(path.join("copy.attachments-removed.eml"), b"copy").unwrap();
    fs::create_dir(path.join("folder")).unwrap();
    fs::write(path.join("folder/nested.eml"), b"nested").unwrap();
    symlink("mail.eml", path.join("file-alias.attachments-removed.eml")).unwrap();
    symlink("copy.attachments-removed.eml", path.join("copy-alias.eml")).unwrap();
    let folder = "folder-alias.attachments-removed.eml";
    symlink("folder", path.join(folder)).unwrap();
    let req = request(
        path,
        &[
            "file-alias.attachments-removed.eml",
            "copy-alias.eml",
            folder,
        ],
    );
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert_eq!(found.skipped().reserved_name, 0);
    assert_eq!(
        displays(&found),
        [
            "file-alias.attachments-removed.eml",
            "copy-alias.eml",
            "folder-alias.attachments-removed.eml/nested.eml"
        ]
        .map(PathBuf::from)
    );

    let dangling = "dangling.attachments-removed.eml";
    symlink("missing.eml", path.join(dangling)).unwrap();
    let req = request(path, &[dangling]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert_eq!(found.skipped().reserved_name, 0);
    assert_eq!(displays(&found), [PathBuf::from(dangling)]);
    assert!(matches!(found.items()[0].observation(),
        CollectedObservation::Failed(error) if error.code() == ErrorCode::ReadFailed));

    let looping = "loop.attachments-removed.eml";
    symlink(looping, path.join(looping)).unwrap();
    let req = request(path, &[looping, looping, folder]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.state(), CollectionState::Collected);
    assert!(found.collection_complete());
    assert_eq!(found.skipped().reserved_name, 0);
    assert_eq!(
        displays(&found),
        [PathBuf::from(looping), Path::new(folder).join("nested.eml")]
    );
    assert!(
        matches!(found.items()[0].observation(), CollectedObservation::Failed(error)
        if error.native_error().unwrap().raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()))
    );
}

#[test]
fn repeated_explicit_spelling_coalesces_but_distinct_hard_link_names_remain() {
    let root = scratch();
    fs::write(root.path().join("source.eml"), b"owned source").unwrap();
    fs::hard_link(
        root.path().join("source.eml"),
        root.path().join("distinct.eml"),
    )
    .unwrap();
    let req = request(root.path(), &["source.eml", "source.eml", "distinct.eml"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.items().len(), 2);
    let names: Vec<_> = found
        .items()
        .iter()
        .map(|item| item.native_path().file_name().unwrap())
        .collect();
    assert!(names.contains(&std::ffi::OsStr::new("source.eml")));
    assert!(names.contains(&std::ffi::OsStr::new("distinct.eml")));
}

#[cfg(unix)]
#[test]
fn final_symlink_leaf_remains_distinct_from_its_target() {
    let root = scratch();
    fs::write(root.path().join("source.eml"), b"owned source").unwrap();
    std::os::unix::fs::symlink("source.eml", root.path().join("link.eml")).unwrap();
    let req = request(root.path(), &["source.eml", "link.eml", "source.eml"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(
        found.items().len(),
        2,
        "A distinct symlink leaf is not the same directory entry as its target"
    );
    let names: Vec<_> = found
        .items()
        .iter()
        .map(|item| item.native_path().file_name().unwrap())
        .collect();
    assert!(names.contains(&std::ffi::OsStr::new("source.eml")));
    assert!(names.contains(&std::ffi::OsStr::new("link.eml")));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_preserves_unproven_unicode_and_case_leaf_spellings() {
    let root = scratch();
    let source = root.path().join("café.eml");
    fs::write(&source, b"owned source").unwrap();
    let decomposed = root.path().join("cafe\u{301}.eml");
    if !decomposed.exists() {
        fs::hard_link(&source, &decomposed).unwrap();
    }
    fs::hard_link(&source, root.path().join("distinct.eml")).unwrap();
    // Either an alias or a separately stored hardlink: Linux realpath does not
    // prove a shared native leaf spelling. Exact repeated operands still merge.
    let req = request(
        root.path(),
        &["café.eml", "cafe\u{301}.eml", "café.eml", "distinct.eml"],
    );
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.items().len(), 3);
    let names: Vec<_> = found
        .items()
        .iter()
        .map(|item| item.native_path().file_name().unwrap())
        .collect();
    for name in ["café.eml", "cafe\u{301}.eml", "distinct.eml"] {
        assert!(names.contains(&std::ffi::OsStr::new(name)));
    }
    fs::write(root.path().join("Mixed.EML"), b"case source").unwrap();
    let lower = root.path().join("mixed.eml");
    if !lower.exists() {
        fs::hard_link(root.path().join("Mixed.EML"), &lower).unwrap();
    }
    let req = request(root.path(), &["Mixed.EML", "mixed.eml", "Mixed.EML"]);
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.items().len(), 2);
    let names: Vec<_> = found
        .items()
        .iter()
        .map(|item| item.native_path().file_name().unwrap())
        .collect();
    assert!(names.contains(&std::ffi::OsStr::new("Mixed.EML")));
    assert!(names.contains(&std::ffi::OsStr::new("mixed.eml")));
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn native_entry_spelling_coalesces_aliases_but_keeps_distinct_hard_link_names() {
    let root = scratch();
    let source = root.path().join("café.eml");
    fs::write(&source, b"owned source").unwrap();
    let decomposed = root.path().join("cafe\u{301}.eml");
    let unicode_entries = if decomposed.exists() {
        1
    } else {
        fs::hard_link(&source, &decomposed).unwrap();
        2 // A case/normalization-sensitive filesystem has two actual leaf names.
    };
    fs::hard_link(&source, root.path().join("distinct.eml")).unwrap();
    let req = request(
        root.path(),
        &["café.eml", "cafe\u{301}.eml", "café.eml", "distinct.eml"],
    );
    let found = collect_sources(&req, &RunControl::default()).unwrap();
    assert_eq!(found.items().len(), unicode_entries + 1);
    fs::write(root.path().join("Mixed.EML"), b"case source").unwrap();
    let lower = root.path().join("mixed.eml");
    let case_entries = if lower.exists() {
        1
    } else {
        fs::hard_link(root.path().join("Mixed.EML"), &lower).unwrap();
        2
    };
    let req = request(root.path(), &["Mixed.EML", "mixed.eml"]);
    assert_eq!(
        collect_sources(&req, &RunControl::default())
            .unwrap()
            .items()
            .len(),
        case_entries
    );
}

#[test]
fn collection_reports_naturally_ordered_work_and_excluded_entries() {
    let root = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(root.path()).unwrap();
    for name in [
        "b10.eml",
        "bA.eml",
        "b-1.eml",
        "b2.eml",
        "B3.eml",
        "A10.eml",
        "a1.eml",
        "b02.eml",
        "b9999999999999999999999999999999999999999.eml",
        "b999999999999999999999999999999999999999.eml",
        ".hidden.eml",
        "earlier.attachments-removed.eml",
        "other.emlx",
    ] {
        fs::write(folder.join(name), b"Subject: Test\r\n\r\nBody").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("b2.eml", folder.join("link.eml")).unwrap();
    let request =
        RunRequest::from_absolute(vec![folder], OutputLocation::BesideSource, RunMode::Check)
            .unwrap();
    let result = collect_sources(&request, &RunControl::default()).unwrap();
    assert_eq!(result.state(), CollectionState::Collected);
    let actual: Vec<_> = (0..result.items().len())
        .map(|index| {
            result
                .display_path(index)
                .unwrap()
                .file_name()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        actual,
        [
            "a1.eml",
            "A10.eml",
            "b-1.eml",
            "b2.eml",
            "b02.eml",
            "B3.eml",
            "b10.eml",
            "b999999999999999999999999999999999999999.eml",
            "b9999999999999999999999999999999999999999.eml",
            "bA.eml",
        ]
        .map(std::ffi::OsString::from)
    );
    assert_eq!(
        result.skipped(),
        eml_core::SkippedEntries {
            hidden: 1,
            link: usize::from(cfg!(unix)),
            reserved_name: 1,
            other_extension: 1,
        }
    );
}

#[test]
fn automatic_scans_distinguish_reserved_regular_files_and_directories() {
    let dir = scratch();
    let folder = dir.path().join("in");
    fs::create_dir(&folder).unwrap();
    let output = dir.path().join("out");
    fs::create_dir(&output).unwrap();
    for (name, filename) in [
        ("tree.no-attachments.eml", "previous.NO-ATTACHMENTS.EML"),
        (
            "tree.attachments-removed.eml",
            "current.ATTACHMENTS-REMOVED.EML",
        ),
    ] {
        let nested = folder.join(name);
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("source.eml"), b"Subject: nested\r\n\r\nbody").unwrap();
        fs::write(folder.join(filename), b"Subject: reserved\r\n\r\nbody").unwrap();
    }
    for configured in [None, Some(output)] {
        let mut req = request(dir.path(), &["in"]);
        if let Some(output) = configured {
            req.output = OutputLocation::Directory(output);
        }
        let found = collect_sources(&req, &RunControl::default()).unwrap();
        assert_eq!(found.items().len(), 2);
        assert_eq!(found.skipped().reserved_name, 2);
        assert!(
            found
                .items()
                .iter()
                .all(|item| item.native_path().ends_with("source.eml"))
        );
    }
}

#[test]
fn nested_selections_share_one_walk_across_anchors_and_operand_orders() {
    let root = scratch();
    let mut path = root.path().join("tree");
    fs::create_dir(&path).unwrap();
    // Two entries at each level: one next directory and one skipped file.
    for _ in 0..24 {
        fs::write(path.join("notes.txt"), b"not mail").unwrap();
        path.push("child");
        fs::create_dir(&path).unwrap();
    }
    fs::write(path.join("message.eml"), b"Subject: Test\r\n\r\nBody").unwrap();
    fs::write(
        root.path().join("tree/top.eml"),
        b"Subject: Top\r\n\r\nBody",
    )
    .unwrap();
    let single = request(root.path(), &["tree"]);
    let one_walk = collect_sources(&single, &RunControl::default())
        .unwrap()
        .examined_entries();
    assert!((50..=100).contains(&one_walk));
    let mut selection = vec!["tree".to_owned()];
    for index in 1..=24 {
        selection.push(format!("tree{}", "/child".repeat(index)));
    }
    for arrangement in 0..3 {
        for reverse in [false, true] {
            let mut operands: Vec<_> = selection
                .iter()
                .enumerate()
                .map(|(index, path)| {
                    if arrangement > 0 && index % 2 == arrangement - 1 {
                        root.path()
                            .join(path)
                            .into_os_string()
                            .into_string()
                            .unwrap()
                    } else {
                        path.clone()
                    }
                })
                .collect();
            if reverse {
                operands.reverse();
            }
            operands.extend(operands.clone());
            let refs: Vec<_> = operands.iter().map(String::as_str).collect();
            let request = request(root.path(), &refs);
            let inventory = collect_sources(&request, &RunControl::default()).unwrap();
            assert!(inventory.collection_complete());
            assert_eq!(inventory.examined_entries(), one_walk);
            assert_eq!(inventory.skipped().other_extension, 24);
            assert_eq!(inventory.items().len(), 2);
            let owner = |name| {
                let (index, item) = inventory
                    .items()
                    .iter()
                    .enumerate()
                    .find(|(_, item)| {
                        item.native_path().file_name() == Some(std::ffi::OsStr::new(name))
                    })
                    .unwrap();
                assert_eq!(item.relative_path(), Path::new(name));
                &request.paths[inventory.request_index(index).unwrap()]
            };
            for (name, relative) in [
                ("top.eml", &selection[0]),
                ("message.eml", selection.last().unwrap()),
            ] {
                let selected = owner(name);
                assert_eq!(root.path().join(selected), root.path().join(relative));
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn apfs_selected_descendants_share_native_spelling_routes() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Tree");
    let child = dir.join("Café");
    fs::create_dir_all(&child).unwrap();
    fs::write(
        dir.join("top.eml"),
        b"Subject: Top

Body",
    )
    .unwrap();
    fs::write(
        child.join("nested.eml"),
        b"Subject: Nested

Body",
    )
    .unwrap();
    for index in 0..64 {
        fs::write(child.join(format!("{index}.txt")), b"skip").unwrap();
    }
    let one_walk = collect_sources(&request(root.path(), &["Tree"]), &RunControl::default())
        .unwrap()
        .examined_entries();

    for alias in ["Tree/Café", "tree/café", "Tree/Café"] {
        if !root.path().join(alias).is_dir() {
            continue;
        }
        for absolute in [false, true] {
            let selected = if absolute {
                root.path().join(alias)
            } else {
                alias.into()
            };
            for reverse in [false, true] {
                let mut operands = [PathBuf::from("Tree"), selected.clone()];
                if reverse {
                    operands.reverse();
                }
                let req = request(
                    root.path(),
                    &operands.each_ref().map(|operand| operand.to_str().unwrap()),
                );
                let found = collect_sources(&req, &RunControl::default()).unwrap();
                assert!(found.collection_complete());
                assert_eq!(found.items().len(), 2);
                assert_eq!(found.examined_entries(), one_walk);
                assert_eq!(found.skipped().other_extension, 64);
                let nested = found
                    .items()
                    .iter()
                    .position(|item| item.native_path().ends_with("nested.eml"))
                    .unwrap();
                assert_eq!(
                    found.items()[nested].relative_path(),
                    Path::new("nested.eml")
                );
                assert_eq!(req.paths[found.request_index(nested).unwrap()], selected);
                assert_eq!(
                    found.display_path(nested).unwrap(),
                    selected.join("nested.eml")
                );
            }
        }
    }

    // A genuinely different casing on a sensitive volume remains an ordinary
    // second subtree, preserving both its inventory and the original child's.
    let distinct = root.path().join("Tree/café");
    match fs::create_dir(&distinct) {
        Ok(()) => {
            fs::write(
                distinct.join("distinct.eml"),
                b"Subject: Distinct

Body",
            )
            .unwrap();
            let req = request(root.path(), &["Tree/café", "Tree"]);
            let found = collect_sources(&req, &RunControl::default()).unwrap();
            assert!(found.collection_complete());
            assert_eq!(found.items().len(), 3);
            assert_eq!(found.skipped().other_extension, 64);
            let nested = found
                .items()
                .iter()
                .find(|item| item.native_path().ends_with("nested.eml"))
                .unwrap();
            assert_eq!(nested.relative_path(), Path::new("Café/nested.eml"));
        }
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists),
    }
}
