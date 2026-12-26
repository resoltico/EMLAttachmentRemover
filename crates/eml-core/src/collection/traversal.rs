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
                self.directory_access_error(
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
                    if self.separation.qualifying {
                        if self.separation.examined == MAX_DIRECTORY_ENTRIES {
                            self.separation_limit(
                                "Hidden output separation exceeds the directory examination bound",
                            );
                            return;
                        }
                        self.separation.examined += 1;
                    } else {
                        if self.result.examined == MAX_DIRECTORY_ENTRIES {
                            self.limit("Directory examination exceeds the entry bound");
                            return;
                        }
                        self.result.examined += 1;
                    }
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
    pub(super) fn qualify_hidden_routes(&mut self) {
        if self.separation.pending.is_empty() || !self.active() {
            return;
        }
        self.separation.qualifying = true;
        for route in std::mem::take(&mut self.separation.pending) {
            if !self.checkpoint() {
                break;
            }
            if self
                .selected_root(route.root, &route.suffix, route.identity)
                .is_some()
            {
                continue;
            }
            let opened = self
                .context()
                .directory(self.expression(route.root))
                .map_err(selection_io)
                .and_then(|mut directory| {
                    let RootKind::Directory(expected) = self.result.roots[route.root].kind else {
                        return Err(io::ErrorKind::InvalidData.into());
                    };
                    if directory.identity() != expected {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    for name in route.suffix.iter() {
                        directory = directory.open_child(name)?;
                    }
                    if directory.identity() != route.identity {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    Ok(directory)
                });
            match opened {
                Ok(directory) => self.walk(route.root, directory, route.suffix, false, route.depth),
                Err(error) => self.directory_access_error(
                    route.root,
                    route.suffix,
                    "Hidden directory could not be rebound for output separation",
                    error,
                ),
            }
        }
        self.separation.qualifying = false;
    }

    fn separation_limit(&mut self, detail: &'static str) {
        self.block(
            CollectionState::Unverified,
            OperationFailure::new(
                ErrorCode::OutputSeparationUnverified,
                ErrorPhase::Admission,
                detail,
            ),
        );
    }

    fn directory_access_error(
        &mut self,
        root: usize,
        suffix: PathBuf,
        detail: &'static str,
        error: io::Error,
    ) {
        if error.kind() != io::ErrorKind::PermissionDenied {
            self.discovery_error(root, suffix, detail, error);
            return;
        }
        if !self.separation.qualifying {
            self.unknown = true;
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

    fn discovery_error(
        &mut self,
        root: usize,
        suffix: PathBuf,
        detail: &'static str,
        error: io::Error,
    ) {
        let separation_only = self.separation.qualifying;
        if !separation_only {
            self.unknown = true;
        }
        if self.result.output.is_some() {
            self.block_discovery(
                root,
                &suffix,
                OperationFailure::io(
                    if separation_only {
                        ErrorCode::OutputSeparationUnverified
                    } else {
                        ErrorCode::BindFailed
                    },
                    ErrorPhase::Admission,
                    detail,
                    error,
                ),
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
        if !self.separation.qualifying {
            self.result.complete = false;
        }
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
        if dot && self.result.output.is_none() {
            if eligible {
                self.result.skipped.hidden += 1;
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
        if eligible && hidden {
            self.result.skipped.hidden += 1;
        }
        let child_eligible = eligible && !hidden;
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
            EntryKind::File if child_eligible && reserved_copy_name(&name) => {
                if !self.published_copies.is_some_and(|copies| {
                    observed
                        .file
                        .is_some_and(|signature| copies.contains(directory, &name, signature))
                }) {
                    self.result.skipped.reserved_name += 1;
                }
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
    pub(super) fn selected_root(
        &self,
        root: usize,
        suffix: &Path,
        identity: Identity,
    ) -> Option<usize> {
        let context = self.context();
        let expression = self.expression(root);
        let key = context.traversal_key(expression, suffix)?;
        let roots = self.selected_walks.get(&(key, identity))?;
        let anchor = usize::from(expression.is_relative());
        let local = roots[anchor];
        let shares_working_view = roots[1 - anchor].is_some() && context.same_working_view();
        if shares_working_view {
            roots[0].or(roots[1])
        } else {
            local
        }
    }

    #[cfg(target_os = "macos")]
    fn apfs_selected_root(&self, directory: &BoundDirectory) -> Option<usize> {
        let roots = self.apfs_walks.get(&directory.identity())?;
        let key = self.context().apfs_traversal_key(directory)?;
        roots.get(&key).copied()
    }

    pub(super) fn preferred_walk(&self, root: usize, directory: &BoundDirectory) -> usize {
        #[cfg(target_os = "macos")]
        if let Some(selected) = self.apfs_selected_root(directory) {
            return selected;
        }
        self.selected_root(root, Path::new(""), directory.identity())
            .unwrap_or(root)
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
        // A selected descendant on this anchored route gets its own walk,
        // regardless of which root was selected first.
        if self.selected_root(root, &child_suffix, identity).is_some() {
            return;
        }
        let open =
            || directory.open_child(child_suffix.file_name().expect("discovered child name"));
        // Only a possible selected-directory match warrants opening an edge
        // before the depth/hidden checks. Reuse that same held child to walk.
        #[cfg(target_os = "macos")]
        let opened = self.apfs_walks.contains_key(&identity).then(open);
        #[cfg(target_os = "macos")]
        if opened
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|child| {
                child.identity() == identity && self.apfs_selected_root(child).is_some()
            })
        {
            return;
        }
        if depth == MAX_WALK_DEPTH {
            if self.separation.qualifying || !child_eligible && self.result.output.is_some() {
                self.separation_limit("Hidden output separation exceeds the directory depth bound");
                return;
            }
            self.limit("Directory nesting exceeds the walk bound");
            self.result
                .error
                .as_mut()
                .expect("depth limit failure")
                .mark_depth_limit();
            return;
        }
        if !child_eligible && !self.separation.qualifying {
            let Some(total) =
                path_total(self.separation.path_bytes, 0, native_bytes(&child_suffix))
            else {
                self.separation_limit("Hidden output separation exceeds the pending path bound");
                return;
            };
            self.separation.path_bytes = total;
            self.separation.pending.push(HiddenRoute {
                root,
                suffix: child_suffix,
                depth: depth + 1,
                identity,
            });
            return;
        }
        #[cfg(target_os = "macos")]
        let opened = opened.unwrap_or_else(open);
        #[cfg(not(target_os = "macos"))]
        let opened = open();
        match opened {
            Ok(child) if child.identity() == identity => {
                self.walk(root, child, child_suffix, child_eligible, depth + 1);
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
            Err(error) => self.directory_access_error(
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
        crate::RunMode::Check,
    )
    .unwrap();
    let mut result = CollectedSources::empty(&request);
    result.context = Some(WorkingContext::capture(&request.working_directory).unwrap());
    let control = RunControl::default();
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
    assert!(collector.bind_roots(false));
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
