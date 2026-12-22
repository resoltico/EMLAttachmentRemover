//! Current-item destination ownership, mirror policy and ordered namespace work.
use crate::fs::{
    CleanupReceipt, CleanupState, EntryKind, Identity, SyncMethod, SyncReceipt, SyncState,
};
use crate::{
    DestinationPlan, ErrorCode, ErrorPhase, NamespaceObservation, OperationFailure, RunControl,
    destination::ReadOnlyParent,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
    path::Component,
};
type MirrorCreation = crate::fs::CreatedDirectory;
type Directory = crate::fs::BoundDirectory;
type Root = crate::fs::BoundDirectory;

#[derive(Default)]
pub(super) struct PublicationDirectories {
    mirror_owners: HashMap<Identity, Identity>,
    known: HashSet<(Identity, Identity)>,
    reviewed: Option<HashSet<(Identity, Identity)>>,
    unresolved: HashSet<(Identity, OsString)>,
    blocked: HashSet<Identity>,
}
impl PublicationDirectories {
    pub(super) fn check_mirror_owner(
        &self,
        mirror: Identity,
        source: Identity,
    ) -> Result<(), OperationFailure> {
        if self
            .mirror_owners
            .get(&mirror)
            .is_some_and(|owner| *owner != source)
        {
            return Err(OperationFailure::new(
                ErrorCode::DestinationCollision,
                ErrorPhase::Admission,
                "Another selected source directory already uses this mirror",
            )
            .for_shared_mirror());
        }
        Ok(())
    }

    pub(super) fn claim_mirror(
        &mut self,
        mirror: Identity,
        source: Identity,
    ) -> Result<(), OperationFailure> {
        self.check_mirror_owner(mirror, source)?;
        self.mirror_owners.insert(mirror, source);
        Ok(())
    }

    pub(super) fn require_resolved_cleanup(
        &self,
        directory: Identity,
    ) -> Result<(), OperationFailure> {
        if self.blocked.contains(&directory) {
            return Err(OperationFailure::new(
                ErrorCode::CleanupFailed,
                ErrorPhase::Admission,
                "An earlier operation left cleanup unresolved in this save folder",
            ));
        }
        Ok(())
    }

    pub(super) fn record_cleanup(&mut self, directory: Identity, cleanup: &CleanupReceipt) -> bool {
        let unresolved = matches!(
            cleanup.state,
            CleanupState::Residual | CleanupState::Unknown
        );
        if unresolved {
            self.blocked.insert(directory);
        }
        unresolved
    }

    pub(super) fn track_reviewed_mirrors(&mut self, approved: &HashSet<(Identity, Identity)>) {
        self.reviewed = Some(approved.clone());
    }
    pub(super) fn approved_mirrors(&self) -> &HashSet<(Identity, Identity)> {
        self.reviewed.as_ref().expect("guarded execution")
    }
    pub(super) fn reviewed_mirrors(self) -> HashSet<(Identity, Identity)> {
        self.reviewed.unwrap_or_default()
    }

    fn created(&mut self, parent: Identity, child: Identity) {
        if let Some(reviewed) = &mut self.reviewed {
            reviewed.insert((parent, child));
        }
        self.known.insert((parent, child));
    }
    pub(super) fn failed_creation(
        &mut self,
        parent: Identity,
        name: &OsStr,
        cleanup: &CleanupReceipt,
    ) {
        if self.record_cleanup(parent, cleanup) {
            self.unresolved.insert((parent, name.to_owned()));
        }
    }
    fn requires(
        &mut self,
        parent: &Directory,
        child: Identity,
        control: &RunControl,
    ) -> Result<bool, OperationFailure> {
        let mut resolved = Vec::new();
        for (identity, name) in &self.unresolved {
            if *identity != parent.identity() {
                continue;
            }
            checkpoint(control)?;
            let observed = parent
                .observe_child_if_present(name)
                .map_err(|error| native("Unresolved created edge cannot be inspected", error))?;
            if let Some(observed) = observed
                && observed.kind == EntryKind::Directory
            {
                resolved.push(((*identity, name.clone()), observed.identity));
            }
        }
        for (address, identity) in resolved {
            self.unresolved.remove(&address);
            self.known.insert((address.0, identity));
        }
        Ok(self.known.contains(&(parent.identity(), child)))
    }
    fn completed(&mut self, parent: Identity, child: Identity) {
        self.known.remove(&(parent, child));
    }
    fn removed(&mut self, directory: Identity) {
        self.mirror_owners.remove(&directory);
        if let Some(reviewed) = &mut self.reviewed {
            reviewed.retain(|(parent, child)| *parent != directory && *child != directory);
        }
        self.known
            .retain(|(parent, child)| *parent != directory && *child != directory);
        self.unresolved.retain(|(parent, _)| *parent != directory);
    }
}

enum Mirror {
    Existing(Directory),
    Added(MirrorCreation),
}
impl Mirror {
    fn directory(&self) -> &Directory {
        match self {
            Self::Existing(directory) => directory,
            Self::Added(created) => created.directory(),
        }
    }
}
/// Ownership is separate from whether a newly observed edge needs synchronization.
pub(super) struct DestinationBinding {
    root: Root,
    mirrors: Vec<Mirror>,
    namespace: NamespaceProgress,
}
pub(super) struct BindingFailure {
    pub(super) error: OperationFailure,
    pub(super) namespace: NamespaceObservation,
    pub(super) cleanup: CleanupReceipt,
}
#[derive(Clone, Copy)]
struct NamespaceProgress(NamespaceObservation);
impl NamespaceProgress {
    fn new() -> Self {
        Self(NamespaceObservation {
            receipt: None,
            required_edges: 1,
            completed_edges: 0,
            failed_edge_index: None,
        })
    }
    fn mirror_edge(&mut self) {
        self.0.required_edges += 2;
        assert!(
            self.0.required_edges <= crate::MAX_NAMESPACE_EDGES,
            "admitted mirror route bounds namespace operations"
        );
    }
    fn record(&mut self, receipt: SyncReceipt) -> Result<(), OperationFailure> {
        if !receipt.succeeded() && !receipt.namespace_unsupported() {
            self.0.failed_edge_index = Some(self.0.completed_edges);
            self.0.receipt = Some(receipt);
            return Err(OperationFailure::new(
                ErrorCode::NamespaceSyncFailed,
                ErrorPhase::Sync,
                "A required directory synchronization failed",
            ));
        }
        self.0.receipt = Some(self.0.receipt.map_or(receipt, |previous| {
            weakest_namespace_receipt(previous, receipt)
        }));
        self.0.completed_edges += 1;
        Ok(())
    }
}
fn weakest_namespace_receipt(previous: SyncReceipt, next: SyncReceipt) -> SyncReceipt {
    if previous.state == SyncState::Unsupported {
        return previous;
    }
    if next.state == SyncState::Unsupported {
        return next;
    }
    use SyncMethod::*;
    match (previous.method, next.method) {
        (a, b) if a == b => previous,
        (FsyncFullfsyncUnsupported, Fsync | FsyncFullfsync) => previous,
        (Fsync | FsyncFullfsync, FsyncFullfsyncUnsupported) => next,
        (Fsync, FsyncFullfsync) => previous,
        (FsyncFullfsync, Fsync) => next,
        _ => unreachable!("one native backend cannot change synchronization families mid-item"),
    }
}
fn checkpoint(control: &RunControl) -> Result<(), OperationFailure> {
    if control.is_stopped() {
        Err(OperationFailure::new(
            ErrorCode::Interrupted,
            ErrorPhase::Stage,
            "Destination acquisition interrupted before publication",
        ))
    } else {
        Ok(())
    }
}
fn native(detail: &'static str, error: io::Error) -> OperationFailure {
    OperationFailure::io(ErrorCode::BindFailed, ErrorPhase::Stage, detail, error)
}
fn changed(detail: &'static str) -> OperationFailure {
    OperationFailure::new(ErrorCode::AddressChanged, ErrorPhase::Address, detail)
}
fn not_needed() -> CleanupReceipt {
    CleanupReceipt {
        state: CleanupState::NotNeeded,
        residual_name: None,
        native_code: None,
    }
}
fn root_directory(root: &Root) -> &Directory {
    root
}
fn root_from(
    read: crate::fs::BoundDirectory,
    control: &RunControl,
) -> Result<Root, OperationFailure> {
    checkpoint(control)?;
    read.check_binding()
        .map_err(|error| native("Destination directory cannot be verified", error))?;
    Ok(read)
}
fn open_existing(parent: &Directory, name: &OsStr, expected: Identity) -> io::Result<Directory> {
    let child = parent.open_child(name)?;
    if child.identity() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Opened mirror differs from observed identity",
        ));
    }
    child.check_binding()?;
    Ok(child)
}
fn create(parent: &Directory, name: &OsStr) -> Result<MirrorCreation, crate::fs::CreationFailure> {
    parent.create_child(name)
}

impl DestinationBinding {
    pub(super) fn acquire(
        plan: &DestinationPlan<'_>,
        index: usize,
        inspected: &ReadOnlyParent,
        control: &RunControl,
        pending: &mut PublicationDirectories,
    ) -> Result<Self, Box<BindingFailure>> {
        Self::acquire_with(
            plan,
            index,
            inspected,
            control,
            pending,
            cfg!(windows),
            Directory::sync_namespace,
        )
    }

    fn acquire_with(
        plan: &DestinationPlan<'_>,
        index: usize,
        inspected: &ReadOnlyParent,
        control: &RunControl,
        pending: &mut PublicationDirectories,
        sync_unowned_mirrors: bool,
        mut sync_namespace: impl FnMut(&Directory) -> SyncReceipt,
    ) -> Result<Self, Box<BindingFailure>> {
        let empty = |error| {
            Box::new(BindingFailure {
                error,
                namespace: NamespaceProgress::new().0,
                cleanup: not_needed(),
            })
        };
        pending
            .require_resolved_cleanup(inspected.directory.identity())
            .map_err(empty)?;
        let read = plan.rebind_root(index, control).map_err(empty)?;
        if read.identity() != inspected.prefix[0] {
            return Err(empty(changed("Destination root changed since inspection")));
        }
        let root = root_from(read, control).map_err(empty)?;
        let mut binding = Self {
            root,
            mirrors: Vec::new(),
            namespace: NamespaceProgress::new(),
        };
        let mut uncertain_cleanup = not_needed();
        let result = (|| {
            // Resolve the original selected root again after physical pinning.
            plan.rebind_root(index, control)?;
            let route = plan.mirror_route(index);
            let info = plan.records()[index]
                .destination()
                .expect("known destination");
            for (offset, (part, owner)) in route.components().zip(info.mirror_owners()).enumerate()
            {
                checkpoint(control)?;
                let Component::Normal(name) = part else {
                    unreachable!("frozen ordinary mirror names");
                };
                let expected = inspected.prefix.get(offset + 1).copied();
                let parent = binding.directory().clone();
                let observed = parent
                    .observe_child_if_present(name)
                    .map_err(|error| native("Mirror metadata cannot be inspected", error))?;
                let parent_identity = parent.identity();
                let created = binding.acquire_mirror(
                    name,
                    expected,
                    observed,
                    pending,
                    &mut uncertain_cleanup,
                )?;
                // Windows also flushes a possibly-new unowned edge. POSIX keeps
                // its narrower run-created-only namespace contract.
                let child_identity = binding.directory().identity();
                pending.claim_mirror(child_identity, *owner)?;
                let needs_sync = created
                    || pending.requires(&parent, child_identity, control)?
                    || (sync_unowned_mirrors && offset + 1 >= info.planned_prefix().len());
                if needs_sync {
                    pending.require_resolved_cleanup(child_identity)?;
                    pending.require_resolved_cleanup(parent_identity)?;
                    binding.namespace.mirror_edge();
                    checkpoint(control)?;
                    let receipt = sync_namespace(binding.directory());
                    binding.namespace.record(receipt)?;
                    checkpoint(control)?;
                    let receipt = sync_namespace(&parent);
                    binding.namespace.record(receipt)?;
                    pending.completed(parent_identity, child_identity);
                }
            }
            checkpoint(control)?;
            pending.require_resolved_cleanup(binding.directory().identity())?;
            if binding
                .directory()
                .name_limit()
                .map_err(|error| native("Destination name limit cannot be queried", error))?
                != info.name_limit()
            {
                return Err(native(
                    "Destination invalidates the frozen naming assumption",
                    io::Error::from(io::ErrorKind::InvalidInput),
                ));
            }
            binding.check_held(control, false)?;
            plan.read_parent(index, control)?.qualify(
                &binding.identities(),
                "Requested mirror route changed during acquisition",
            )?;
            Ok(())
        })();
        match result {
            Ok(()) => Ok(binding),
            Err(error) => {
                let namespace = binding.namespace.0;
                // This constructor has not staged message content. Its failed
                // create receipt describes layout, never a candidate component.
                uncertain_cleanup.residual_name = None;
                let remaining = binding.cleanup_before_publication(not_needed(), pending);
                let cleanup = merge_cleanup(uncertain_cleanup, remaining);
                Err(Box::new(BindingFailure {
                    error,
                    namespace,
                    cleanup,
                }))
            }
        }
    }
    fn acquire_mirror(
        &mut self,
        name: &OsStr,
        expected: Option<Identity>,
        observed: Option<crate::fs::EntryObservation>,
        pending: &mut PublicationDirectories,
        uncertain_cleanup: &mut CleanupReceipt,
    ) -> Result<bool, OperationFailure> {
        let parent_identity = self.directory().identity();
        if observed.is_none() && expected.is_none() {
            pending.require_resolved_cleanup(parent_identity)?;
        }
        let (mirror, created) = match observed {
            Some(observed) => {
                if observed.kind != EntryKind::Directory {
                    return Err(OperationFailure::new(
                        ErrorCode::DestinationExists,
                        ErrorPhase::Existing,
                        "Mirror component is not an ordinary directory",
                    ));
                }
                if expected.is_some_and(|expected| expected != observed.identity)
                    || (expected.is_none()
                        && pending.reviewed.as_ref().is_some_and(|edges| {
                            !edges.contains(&(parent_identity, observed.identity))
                        }))
                {
                    return Err(changed("A bound mirror changed since inspection"));
                }
                let opened =
                    open_existing(self.directory(), name, observed.identity).map_err(|error| {
                        native("Existing mirror cannot be bound for mutation", error)
                    })?;
                (Mirror::Existing(opened), false)
            }
            None if expected.is_some() => {
                return Err(changed("A bound mirror disappeared since inspection"));
            }
            None => match create(self.directory(), name) {
                Ok(created) => {
                    pending.created(parent_identity, created.directory().identity());
                    (Mirror::Added(created), true)
                }
                Err(error) if error.is_name_collision() && pending.reviewed.is_none() => {
                    let entry = self
                        .directory()
                        .observe_child_if_present(name)
                        .map_err(|error| native("Concurrent mirror cannot be inspected", error))?
                        .ok_or_else(|| {
                            native(
                                "Concurrent mirror could not be confirmed",
                                io::Error::from(io::ErrorKind::NotFound),
                            )
                        })?;
                    if entry.kind != EntryKind::Directory {
                        return Err(OperationFailure::new(
                            ErrorCode::DestinationExists,
                            ErrorPhase::Existing,
                            "Concurrent mirror is not an ordinary directory",
                        ));
                    }
                    let opened =
                        open_existing(self.directory(), name, entry.identity).map_err(|error| {
                            native("Concurrent ordinary mirror cannot be bound", error)
                        })?;
                    (Mirror::Existing(opened), false)
                }
                Err(error) => {
                    pending.failed_creation(parent_identity, name, &error.cleanup);
                    *uncertain_cleanup = error.cleanup;
                    return Err(native("Mirror creation could not be admitted", error.error));
                }
            },
        };
        self.mirrors.push(mirror);
        Ok(created)
    }
    pub(super) fn directory(&self) -> &Directory {
        self.mirrors
            .last()
            .map_or_else(|| root_directory(&self.root), Mirror::directory)
    }
    pub(super) fn identities(&self) -> Vec<Identity> {
        std::iter::once(root_directory(&self.root).identity())
            .chain(
                self.mirrors
                    .iter()
                    .map(|mirror| mirror.directory().identity()),
            )
            .collect()
    }
    pub(super) fn namespace(&self) -> NamespaceObservation {
        self.namespace.0
    }
    pub(super) fn final_sync(&mut self) -> Result<(), OperationFailure> {
        let receipt = self.directory().sync_namespace();
        self.namespace.record(receipt)
    }
    pub(super) fn check_held(
        &self,
        control: &RunControl,
        after_edge: bool,
    ) -> Result<(), OperationFailure> {
        self.root
            .check_binding()
            .map_err(|error| native("Held destination root cannot admit mutation", error))?;
        for mirror in &self.mirrors {
            if !after_edge {
                checkpoint(control)?;
            }
            mirror
                .directory()
                .check_binding()
                .map_err(|error| native("Held mirror cannot be verified", error))?;
        }
        Ok(())
    }
    pub(super) fn cleanup_before_publication(
        mut self,
        candidate: CleanupReceipt,
        pending: &mut PublicationDirectories,
    ) -> CleanupReceipt {
        // Record each receipt where its entry resides before merging it into the item receipt.
        pending.record_cleanup(self.directory().identity(), &candidate);
        let mut aggregate = candidate;
        while let Some(mirror) = self.mirrors.pop() {
            if let Mirror::Added(created) = mirror {
                let identity = created.directory().identity();
                let layout = created.remove_empty();
                pending.record_cleanup(self.directory().identity(), &layout);
                if layout.state == CleanupState::Complete {
                    pending.removed(identity);
                }
                aggregate = merge_cleanup(aggregate, layout);
            }
        }
        aggregate
    }
}
fn merge_cleanup(mut candidate: CleanupReceipt, layout: CleanupReceipt) -> CleanupReceipt {
    let rank = |state| match state {
        CleanupState::NotNeeded => 0,
        CleanupState::Complete => 1,
        CleanupState::Residual => 2,
        CleanupState::Unknown => 3,
    };
    if rank(layout.state) > rank(candidate.state) {
        candidate.state = layout.state;
    }
    if candidate.native_code.is_none() {
        candidate.native_code = layout.native_code;
    }
    // Only the candidate's name has the fixed residual slot's location meaning.
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recently_observed_unowned_mirrors_sync_only_under_the_required_policy() {
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected");
        let output = root.path().join("copies");
        std::fs::create_dir_all(selected.join("nested")).unwrap();
        std::fs::write(
            selected.join("nested/mail.eml"),
            b"Subject: Test\r\n\r\nBody",
        )
        .unwrap();
        let parent_path = output.join("selected");
        let child_path = parent_path.join("nested");
        std::fs::create_dir_all(&parent_path).unwrap();
        let request = crate::RunRequest::from_absolute(
            vec![selected],
            crate::OutputLocation::Directory(output.clone()),
            crate::RunMode::Create,
        )
        .unwrap();
        let control = RunControl::default();
        let plan = crate::plan_destinations(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
        );
        assert_eq!(
            plan.records()[0]
                .destination()
                .unwrap()
                .planned_prefix()
                .len(),
            2
        );

        // This ordinary directory appears after planning. No run owns its creation.
        let absent = plan.read_parent(0, &control).unwrap();
        assert!(!absent.complete);
        std::fs::create_dir(&child_path).unwrap();
        let inspected = plan.read_parent(0, &control).unwrap();
        assert!(inspected.complete);
        let parent = Directory::open(&parent_path).unwrap().identity();
        let child = Directory::open(&child_path).unwrap().identity();
        {
            let mut pending = PublicationDirectories::default();
            // A blocked folder cannot admit new work directly. Exercise the
            // mirror boundary with an already present directory and no prior identity.
            let mut binding = DestinationBinding {
                root: Directory::open(&parent_path).unwrap(),
                mirrors: Vec::new(),
                namespace: NamespaceProgress::new(),
            };
            pending.record_cleanup(
                parent,
                &CleanupReceipt {
                    state: CleanupState::Unknown,
                    ..not_needed()
                },
            );
            let name = OsStr::new("nested");
            let observed = binding.directory().observe_child(name).unwrap();
            let mut cleanup = not_needed();
            assert!(
                !binding
                    .acquire_mirror(name, None, Some(observed), &mut pending, &mut cleanup)
                    .unwrap()
            );
            assert_eq!(binding.directory().identity(), child);
        }
        for required in [false, true] {
            let mut pending = PublicationDirectories::default();
            let mut synchronized = Vec::new();
            let binding = DestinationBinding::acquire_with(
                &plan,
                0,
                &inspected,
                &control,
                &mut pending,
                required,
                |directory| {
                    synchronized.push(directory.identity());
                    directory.sync_namespace()
                },
            )
            .ok()
            .unwrap();
            let expected: &[Identity] = if required { &[child, parent] } else { &[] };
            assert_eq!(synchronized, expected, "required={required}");
            assert_eq!(
                binding.namespace().required_edges,
                1 + expected.len() as u16
            );
            assert_eq!(binding.namespace().completed_edges, expected.len() as u16);
            assert!(pending.known.is_empty() && pending.unresolved.is_empty());
            assert_eq!(
                binding
                    .cleanup_before_publication(not_needed(), &mut pending)
                    .state,
                CleanupState::NotNeeded
            );
            assert_eq!(Directory::open(&child_path).unwrap().identity(), child);
        }

        // Check the production entry point's choice independently of the
        // explicit policy inputs above.
        let mut pending = PublicationDirectories::default();
        let binding = DestinationBinding::acquire(&plan, 0, &inspected, &control, &mut pending)
            .ok()
            .unwrap();
        let platform_edges = if cfg!(windows) { 2 } else { 0 };
        assert_eq!(
            binding.namespace().required_edges,
            1 + platform_edges,
            "production mirror policy"
        );
        assert_eq!(binding.namespace().completed_edges, platform_edges);
        assert!(pending.known.is_empty() && pending.unresolved.is_empty());
        assert_eq!(
            binding
                .cleanup_before_publication(not_needed(), &mut pending)
                .state,
            CleanupState::NotNeeded
        );
        assert_eq!(Directory::open(&child_path).unwrap().identity(), child);
    }

    #[test]
    fn new_mirror_edges_sync_the_exact_child_and_held_parent_in_order() {
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected");
        let output = root.path().join("copies");
        std::fs::create_dir_all(selected.join("nested/deep")).unwrap();
        std::fs::create_dir(&output).unwrap();
        std::fs::write(
            selected.join("nested/deep/mail.eml"),
            b"Subject: Test\r\n\r\nBody",
        )
        .unwrap();
        let request = crate::RunRequest::from_absolute(
            vec![selected],
            crate::OutputLocation::Directory(output.clone()),
            crate::RunMode::Create,
        )
        .unwrap();
        let control = RunControl::default();
        let plan = crate::plan_destinations(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
        );
        let inspected = plan.read_parent(0, &control).unwrap();
        assert!(!inspected.complete);
        let mut synchronized = Vec::new();
        let unsupported = SyncReceipt {
            method: if cfg!(windows) {
                SyncMethod::FlushFileBuffers
            } else {
                SyncMethod::Fsync
            },
            state: SyncState::Unsupported,
            native_code: Some(if cfg!(windows) { 1 } else { 22 }),
        };
        let mut binding = DestinationBinding::acquire_with(
            &plan,
            0,
            &inspected,
            &control,
            &mut PublicationDirectories::default(),
            cfg!(windows),
            |directory| {
                synchronized.push(directory.identity());
                if synchronized.len() == 1 {
                    unsupported
                } else {
                    directory.sync_namespace()
                }
            },
        )
        .ok()
        .unwrap();
        let [base, first, second, third] =
            ["", "selected", "selected/nested", "selected/nested/deep"]
                .map(|path| Directory::open(&output.join(path)).unwrap().identity());
        assert_eq!(synchronized, [first, base, second, first, third, second]);
        assert_eq!(binding.namespace().required_edges, 7);
        assert_eq!(binding.namespace().completed_edges, 6);
        let stopped = RunControl::default();
        stopped.request_stop();
        let refusal = binding.check_held(&stopped, false).unwrap_err();
        assert_eq!(
            (refusal.code(), refusal.phase()),
            (ErrorCode::Interrupted, ErrorPhase::Stage)
        );
        binding.check_held(&stopped, true).unwrap();
        binding.final_sync().unwrap();
        assert_eq!(binding.namespace().receipt, Some(unsupported));
        assert_eq!(binding.namespace().completed_edges, 7);
        assert!(binding.namespace().permits_publication());
        drop(binding);

        // A subsequent attempt sees these directories as existing. Recovering a
        // pending edge still uses the same held parent for lookup and sync.
        let plan = crate::plan_destinations(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
        );
        let inspected = plan.read_parent(0, &control).unwrap();
        assert!(inspected.complete);
        let mut pending = PublicationDirectories::default();
        pending.created(first, second);
        synchronized.clear();
        let binding = DestinationBinding::acquire_with(
            &plan,
            0,
            &inspected,
            &control,
            &mut pending,
            cfg!(windows),
            |directory| {
                synchronized.push(directory.identity());
                directory.sync_namespace()
            },
        )
        .ok()
        .unwrap();
        assert_eq!(synchronized, [second, first]);
        assert_eq!(binding.namespace().required_edges, 3);
        assert_eq!(binding.namespace().completed_edges, 2);
        assert!(pending.known.is_empty());
        drop(binding);

        pending.created(first, second);
        synchronized.clear();
        let failure = DestinationBinding::acquire_with(
            &plan,
            0,
            &inspected,
            &control,
            &mut pending,
            cfg!(windows),
            |directory| {
                synchronized.push(directory.identity());
                if directory.identity() == first {
                    SyncReceipt {
                        state: SyncState::Failed,
                        native_code: Some(5),
                        ..unsupported
                    }
                } else {
                    unsupported
                }
            },
        )
        .err()
        .expect("The parent sync did not complete");
        assert_eq!(synchronized, [second, first]);
        assert_eq!(
            (failure.error.code(), failure.error.phase()),
            (ErrorCode::NamespaceSyncFailed, ErrorPhase::Sync)
        );
        assert_eq!(failure.namespace.required_edges, 3);
        assert_eq!(failure.namespace.completed_edges, 1);
        assert_eq!(failure.namespace.failed_edge_index, Some(1));
        assert_eq!(failure.namespace.receipt.unwrap().state, SyncState::Failed);
        assert_eq!(failure.namespace.receipt.unwrap().native_code, Some(5));
        assert_eq!(failure.cleanup.state, CleanupState::NotNeeded);
        assert!(pending.known.contains(&(first, second)));
        assert_eq!(
            Directory::open(&output.join("selected/nested"))
                .unwrap()
                .identity(),
            second
        );
    }

    #[test]
    fn concurrent_name_acquisition_accepts_only_an_unowned_ordinary_directory() {
        for ordinary in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let name = OsStr::new("mirror");
            let path = root.path().join(name);
            let directory = Directory::open(root.path()).unwrap();
            let observed = directory.observe_child_if_present(name).unwrap();
            assert!(observed.is_none());
            if ordinary {
                std::fs::create_dir(&path).unwrap();
            } else {
                std::fs::write(&path, b"concurrent entry").unwrap();
            }
            let unchanged_id = directory.observe_child(name).unwrap().identity;
            let mut binding = DestinationBinding {
                root: directory,
                mirrors: Vec::new(),
                namespace: NamespaceProgress::new(),
            };
            let mut pending = PublicationDirectories::default();
            let mut uncertainty = not_needed();
            let decision =
                binding.acquire_mirror(name, None, observed, &mut pending, &mut uncertainty);
            if ordinary {
                assert!(!decision.unwrap(), "The other creator owns this mirror");
                assert_eq!(binding.directory().identity(), unchanged_id);
            } else {
                let error = decision.unwrap_err();
                assert_eq!(
                    (error.code(), error.phase()),
                    (ErrorCode::DestinationExists, ErrorPhase::Existing)
                );
                assert!(binding.mirrors.is_empty());
                assert_eq!(std::fs::read(&path).unwrap(), b"concurrent entry");
            }
            assert!(uncertainty.succeeded());
            assert!(pending.known.is_empty() && pending.unresolved.is_empty());
            assert_eq!(
                binding
                    .cleanup_before_publication(not_needed(), &mut pending)
                    .state,
                CleanupState::NotNeeded
            );
            assert_eq!(
                Directory::open(root.path())
                    .unwrap()
                    .observe_child(name)
                    .unwrap()
                    .identity,
                unchanged_id
            );
        }
    }

    #[test]
    fn late_cleanup_releases_only_removed_owned_mirrors() {
        for occupied in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let selected = root.path().join("selected");
            let output = root.path().join("copies");
            let existing = output.join("selected");
            let owned = existing.join("nested");
            std::fs::create_dir_all(selected.join("nested")).unwrap();
            std::fs::create_dir_all(&existing).unwrap();
            std::fs::write(existing.join("keep"), b"existing output").unwrap();
            std::fs::write(
                selected.join("nested/mail.eml"),
                b"Subject: Test\r\n\r\nBody",
            )
            .unwrap();
            let request = crate::RunRequest::from_absolute(
                vec![selected],
                crate::OutputLocation::Directory(output),
                crate::RunMode::Create,
            )
            .unwrap();
            let control = RunControl::default();
            let plan = crate::plan_destinations(
                crate::collect_sources(&request, &control).unwrap(),
                &control,
            );
            let inspected = plan.read_parent(0, &control).unwrap();
            assert!(!inspected.complete);
            let mut pending = PublicationDirectories::default();
            let binding = DestinationBinding::acquire(&plan, 0, &inspected, &control, &mut pending)
                .ok()
                .unwrap();
            let parent_id = Directory::open(&existing).unwrap().identity();
            let owned_id = binding.directory().identity();
            // Model a pending receipt independently of the already-synchronized
            // native acquisition. Only successful removal can retire it.
            pending.created(parent_id, owned_id);
            if occupied {
                std::fs::write(owned.join("keep"), b"later entry").unwrap();
            }
            let cleanup = binding.cleanup_before_publication(not_needed(), &mut pending);
            assert_eq!(
                cleanup.state,
                if occupied {
                    CleanupState::Residual
                } else {
                    CleanupState::Complete
                }
            );
            assert_eq!(pending.known.contains(&(parent_id, owned_id)), occupied);
            assert_eq!(owned.exists(), occupied);
            assert_eq!(
                std::fs::read(existing.join("keep")).unwrap(),
                b"existing output"
            );
            if occupied {
                assert_eq!(std::fs::read(owned.join("keep")).unwrap(), b"later entry");
            }
        }
    }

    fn receipt(method: SyncMethod) -> SyncReceipt {
        SyncReceipt {
            method,
            state: SyncState::Succeeded,
            native_code: None,
        }
    }
    #[test]
    fn ordered_namespace_receipts_preserve_limitations_and_first_failed_edge() {
        let mut progress = NamespaceProgress::new();
        progress.mirror_edge();
        let limited = SyncReceipt {
            method: SyncMethod::FsyncFullfsyncUnsupported,
            state: SyncState::Succeeded,
            native_code: Some(22),
        };
        progress.record(limited).unwrap();
        progress
            .record(receipt(SyncMethod::FsyncFullfsync))
            .unwrap();
        assert_eq!(progress.0.receipt, Some(limited));
        assert_eq!(progress.0.completed_edges, 2);
        let failed = SyncReceipt {
            method: SyncMethod::Fsync,
            state: SyncState::Failed,
            native_code: Some(5),
        };
        let error = progress.record(failed).unwrap_err();
        assert_eq!(error.code(), ErrorCode::NamespaceSyncFailed);
        assert_eq!(progress.0.failed_edge_index, Some(2));
        assert_eq!(progress.0.completed_edges, 2);
        assert_eq!(progress.0.receipt, Some(failed));
    }
    #[test]
    fn namespace_receipt_uses_the_weakest_result_in_either_order() {
        use SyncMethod::{Fsync, FsyncFullfsync, FsyncFullfsyncUnsupported};
        let limited = SyncReceipt {
            method: FsyncFullfsyncUnsupported,
            state: SyncState::Succeeded,
            native_code: Some(22),
        };
        let unsupported = SyncReceipt {
            method: Fsync,
            state: SyncState::Unsupported,
            native_code: Some(95),
        };
        for (left, right, expected) in [
            (receipt(FsyncFullfsync), receipt(Fsync), receipt(Fsync)),
            (receipt(FsyncFullfsync), limited, limited),
            (receipt(Fsync), limited, limited),
            (receipt(Fsync), unsupported, unsupported),
        ] {
            for (first, second) in [(left, right), (right, left)] {
                let mut progress = NamespaceProgress::new();
                progress.mirror_edge();
                progress.record(first).unwrap();
                progress.record(second).unwrap();
                assert_eq!(progress.0.receipt, Some(expected));
            }
        }
    }

    #[test]
    fn layout_cleanup_preserves_candidate_location_and_first_failure_without_guessing_names() {
        let candidate = CleanupReceipt {
            state: CleanupState::Residual,
            residual_name: Some(".owned-stage".into()),
            native_code: Some(5),
        };
        let layout = CleanupReceipt {
            state: CleanupState::Residual,
            residual_name: Some("Inbox".into()),
            native_code: Some(13),
        };
        let combined = merge_cleanup(candidate, layout);
        assert_eq!(combined.state, CleanupState::Residual);
        assert_eq!(combined.residual_name, Some(".owned-stage".into()));
        assert_eq!(combined.native_code, Some(5));
        let only_layout = merge_cleanup(
            not_needed(),
            CleanupReceipt {
                state: CleanupState::Residual,
                residual_name: Some("Inbox".into()),
                native_code: Some(13),
            },
        );
        assert_eq!(only_layout.state, CleanupState::Residual);
        assert!(only_layout.residual_name.is_none());
        assert_eq!(only_layout.native_code, Some(13));
        let unknown = merge_cleanup(
            combined,
            CleanupReceipt {
                state: CleanupState::Unknown,
                residual_name: None,
                native_code: Some(2),
            },
        );
        assert_eq!(unknown.state, CleanupState::Unknown);
        assert_eq!(unknown.native_code, Some(5));
        assert_eq!(unknown.residual_name, Some(".owned-stage".into()));
    }
    #[test]
    fn publication_directories_qualifies_only_an_observed_directory_of_the_recorded_parent() {
        let root = tempfile::tempdir().unwrap();
        let context = crate::selection::WorkingContext::capture(root.path()).unwrap();
        let parent = context.directory(std::path::Path::new(".")).ok().unwrap();
        let name = OsStr::new("mirror");
        let child_path = root.path().join(name);
        let mut layout = PublicationDirectories::default();
        layout.failed_creation(
            parent.identity(),
            name,
            &CleanupReceipt {
                state: CleanupState::Unknown,
                residual_name: None,
                native_code: Some(5),
            },
        );
        let control = RunControl::default();
        std::fs::write(&child_path, b"ordinary file").unwrap();
        let file = parent.observe_child(name).unwrap().identity;
        assert!(!layout.requires(&parent, file, &control).unwrap());
        std::fs::remove_file(&child_path).unwrap();
        std::fs::create_dir(&child_path).unwrap();
        let child = parent.open_child(name).unwrap();
        assert!(!layout.requires(&child, child.identity(), &control).unwrap());
        assert!(
            layout
                .requires(&parent, child.identity(), &control)
                .unwrap()
        );
        layout.completed(parent.identity(), child.identity());
        assert!(
            !layout
                .requires(&parent, child.identity(), &control)
                .unwrap()
        );
    }

    #[test]
    fn a_mirror_has_one_source_owner_until_removed() {
        let identity = |inode| Identity::Posix { device: 1, inode };
        let (mirror, first, second) = (identity(2), identity(3), identity(4));
        let mut pending = PublicationDirectories::default();
        pending.claim_mirror(mirror, first).unwrap();
        pending.claim_mirror(mirror, first).unwrap();
        assert_eq!(
            pending.claim_mirror(mirror, second).unwrap_err().code(),
            ErrorCode::DestinationCollision
        );
        pending.check_mirror_owner(mirror, first).unwrap();
        pending.removed(mirror);
        pending.claim_mirror(mirror, second).unwrap();
    }

    #[test]
    fn pending_creation_epochs_do_not_overwrite_or_grant_cleanup_ownership() {
        let parent = Identity::Posix {
            device: 1,
            inode: 2,
        };
        let old = Identity::Posix {
            device: 1,
            inode: 3,
        };
        let next = Identity::Posix {
            device: 1,
            inode: 4,
        };
        let mut pending = PublicationDirectories::default();
        pending.created(parent, old);
        pending.failed_creation(
            parent,
            OsStr::new("Inbox"),
            &CleanupReceipt {
                state: CleanupState::Unknown,
                residual_name: None,
                native_code: None,
            },
        );
        pending.created(parent, next);
        assert!(pending.known.contains(&(parent, old)));
        assert!(pending.known.contains(&(parent, next)));
        assert_eq!(pending.unresolved.len(), 1);
        pending.completed(parent, next);
        assert!(pending.known.contains(&(parent, old)));
        assert_eq!(pending.unresolved.len(), 1);
        pending.removed(next);
        assert!(pending.known.contains(&(parent, old)));
        assert_eq!(pending.unresolved.len(), 1);
        pending.removed(parent);
        assert!(pending.known.is_empty());
        assert!(pending.unresolved.is_empty());
    }
}
