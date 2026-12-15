//! Directory traversal under the held collection context.
use super::*;

impl<'a, F: Fn(&OsStr) -> u64> Collector<'a, '_, F> {
    pub(super) fn walk(
        &mut self,
        root: usize,
        directory: BoundDirectory,
        suffix: PathBuf,
        eligible: bool,
        depth: usize,
    ) {
        if !self.checkpoint() {
            return;
        }
        if self.block_observed_overlap(directory.identity()) {
            return;
        }
        let mut names = Vec::new();
        let entries = match directory.read_entries() {
            Ok(entries) => entries,
            Err(error) => {
                self.discovery_error(
                    root,
                    suffix,
                    "Selected directory could not be enumerated",
                    error,
                );
                return;
            }
        };
        for entry in entries {
            if !self.checkpoint() {
                return;
            }
            match entry {
                Ok(name) => {
                    if self.result.examined == MAX_DIRECTORY_ENTRIES {
                        self.limit("Directory examination exceeds the entry bound");
                        return;
                    }
                    self.result.examined += 1;
                    names.push((DiscoveryName::new(&name), name));
                }
                Err(error) => {
                    self.discovery_error(root, suffix, "Directory enumeration failed", error);
                    return;
                }
            }
        }
        names.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        for (_, name) in names {
            if !self.checkpoint() {
                return;
            }
            self.walk_entry(root, &directory, name, &suffix, eligible, depth);
            if !self.active() {
                return;
            }
        }
    }
    fn discovery_error(
        &mut self,
        root: usize,
        suffix: PathBuf,
        detail: &'static str,
        error: io::Error,
    ) {
        self.unknown = true;
        if self.result.output.is_some() {
            self.block_discovery(
                root,
                &suffix,
                OperationFailure::io(ErrorCode::BindFailed, ErrorPhase::Admission, detail, error),
            );
        } else {
            self.push(
                root,
                suffix,
                SourceOrigin::Walked,
                CollectedObservation::Failed(OperationFailure::io(
                    ErrorCode::ReadFailed,
                    ErrorPhase::Collection,
                    detail,
                    error,
                )),
            );
        }
    }
    fn block_discovery(&mut self, root: usize, suffix: &Path, failure: OperationFailure) {
        let expression = self.expression(root);
        let path = self
            .context()
            .operand(expression, suffix)
            .unwrap_or_else(|_| append(expression, suffix));
        let Some(total) = path_total(self.result.path_bytes, 0, native_bytes(&path))
            .filter(|_| validate_native_path(&path).is_ok())
        else {
            self.limit("Discovery failure path exceeds run bounds");
            return;
        };
        self.result.path_bytes = total;
        self.result.complete = false;
        self.block(CollectionState::Unverified, failure.at_discovery(path));
    }
    pub(super) fn record_failed_leaf(
        &mut self,
        root: usize,
        suffix: PathBuf,
        eligible: bool,
        name: &OsStr,
        error: io::Error,
    ) {
        if eligible && eml_name(name) {
            self.push(
                root,
                suffix,
                SourceOrigin::Walked,
                CollectedObservation::Failed(OperationFailure::io(
                    ErrorCode::ReadFailed,
                    ErrorPhase::Collection,
                    "File metadata could not be read",
                    error,
                )),
            );
        } else if eligible {
            self.result.skipped.other_extension += 1;
        }
    }

    pub(super) fn walk_entry(
        &mut self,
        root: usize,
        directory: &BoundDirectory,
        name: OsString,
        suffix: &Path,
        eligible: bool,
        depth: usize,
    ) {
        if matches!(name.as_encoded_bytes(), b"." | b"..") {
            return;
        }
        let dot = name.as_encoded_bytes().starts_with(b".");
        let generated = generated_copy_name(&name);
        #[cfg(unix)]
        let skipped_name = dot || generated;
        #[cfg(windows)]
        let skipped_name = dot;
        if self.result.output.is_none() && skipped_name {
            if dot {
                self.result.skipped.hidden += 1;
            } else {
                self.result.skipped.generated_copy += 1;
            }
            return;
        }
        let child_suffix = append(suffix, Path::new(&name));
        if validate_native_path(&append(self.expression(root), &child_suffix)).is_err() {
            self.limit("Discovered path exceeds native spelling bounds");
            return;
        }
        let (hidden, observed) = match directory.inspect_child(&name) {
            Ok(observed) => (observed.hidden, Ok(observed)),
            Err(crate::fs::InspectionFailure::Leaf { error, hidden }) => (hidden, Err(error)),
            Err(crate::fs::InspectionFailure::Unknown(error)) => {
                self.discovery_error(
                    root,
                    child_suffix,
                    "Directory entry could not be inspected",
                    error,
                );
                return;
            }
        };
        let hidden = dot || hidden;
        if eligible {
            if hidden {
                self.result.skipped.hidden += 1;
            } else if generated {
                self.result.skipped.generated_copy += 1;
            }
        }
        let child_eligible = eligible && !hidden && !generated;
        if !child_eligible && self.result.output.is_none() {
            return;
        }
        let observed = match observed {
            Ok(entry) => entry,
            Err(error) => {
                self.record_failed_leaf(root, child_suffix, child_eligible, &name, error);
                return;
            }
        };
        match observed.kind {
            EntryKind::Directory => self.descend(
                root,
                directory,
                child_suffix,
                child_eligible,
                depth,
                observed.identity,
            ),
            EntryKind::Symlink | EntryKind::Reparse if child_eligible => {
                self.result.skipped.link += 1;
            }
            EntryKind::File if child_eligible && eml_name(&name) => self.push(
                root,
                child_suffix,
                SourceOrigin::Walked,
                CollectedObservation::File {
                    signature: observed.file.expect("ordinary observation has signature"),
                    parent: directory.identity(),
                },
            ),
            EntryKind::Special if child_eligible && eml_name(&name) => self.push(
                root,
                child_suffix,
                SourceOrigin::Walked,
                CollectedObservation::Failed(OperationFailure::new(
                    ErrorCode::SourceNotRegular,
                    ErrorPhase::Collection,
                    "Discovered input is not an ordinary file",
                )),
            ),
            EntryKind::File | EntryKind::Special if child_eligible => {
                self.result.skipped.other_extension += 1;
            }
            _ => {}
        }
    }
    fn descend(
        &mut self,
        root: usize,
        directory: &BoundDirectory,
        child_suffix: PathBuf,
        child_eligible: bool,
        depth: usize,
        identity: Identity,
    ) {
        // A proved ordinary-directory match is already overlap;
        // refusing a later depth/open cannot erase that observation.
        if self.block_observed_overlap(identity) {
            return;
        }
        if depth == MAX_WALK_DEPTH {
            self.limit("Directory nesting exceeds the walk bound");
            self.result
                .error
                .as_mut()
                .expect("depth limit failure")
                .mark_depth_limit();
            return;
        }
        match directory.open_child(child_suffix.file_name().expect("discovered child name")) {
            Ok(child) if child.identity() == identity => {
                self.walk(root, child, child_suffix, child_eligible, depth + 1)
            }
            Ok(_) => {
                let failure = OperationFailure::new(
                    ErrorCode::SourceChanged,
                    ErrorPhase::Collection,
                    "Discovered directory identity changed before descent",
                );
                if self.result.output.is_some() {
                    self.block_discovery(root, &child_suffix, OperationFailure::new(
                                    ErrorCode::BindFailed, ErrorPhase::Admission,
                                    "Output separation could not be qualified after a directory identity changed",
                                ));
                } else {
                    self.unknown = true;
                    self.push(
                        root,
                        child_suffix,
                        SourceOrigin::Walked,
                        CollectedObservation::Failed(failure),
                    );
                }
            }
            Err(error) => self.discovery_error(
                root,
                child_suffix,
                "Discovered directory could not be opened",
                error,
            ),
        }
    }
}

#[test]
fn descent_refuses_a_directory_reopened_with_a_different_identity() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let nested = source.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("original.eml"), b"original").unwrap();
    let request = RunRequest::from_absolute(
        vec![source.clone()],
        OutputLocation::BesideSource,
        crate::RunMode::DryRun,
    )
    .unwrap();
    let mut result = CollectedSources::empty(&request);
    result.context = Some(WorkingContext::capture(&request.working_directory).unwrap());
    let control = RunControl::default();
    let mut collector = Collector {
        result,
        control: &control,
        hash: |_: &OsStr| 0,
        entries: HashMap::new(),
        unknown: false,
    };
    assert!(collector.bind_roots());
    let parent = collector
        .context()
        .directory(&source)
        .map_err(selection_io)
        .unwrap();
    let observed = parent.observe_child(OsStr::new("nested")).unwrap().identity;
    std::fs::rename(&nested, source.join("original")).unwrap();
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(nested.join("substituted.eml"), b"substituted").unwrap();

    collector.descend(0, &parent, "nested".into(), true, 1, observed);
    collector.finish_admission();
    assert!(!collector.result.collection_complete());
    assert_eq!(collector.result.examined_entries(), 0);
    let [item] = collector.result.items() else {
        panic!("Only the changed directory should be reported");
    };
    let CollectedObservation::Failed(error) = item.observation() else {
        panic!("The rebound directory should be refused");
    };
    assert_eq!(error.code(), ErrorCode::SourceChanged);
    assert_eq!(error.phase(), ErrorPhase::Collection);
    assert!(source.join("original/original.eml").is_file());
    assert!(nested.join("substituted.eml").is_file());
}
