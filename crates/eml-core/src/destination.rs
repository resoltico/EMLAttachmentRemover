//! Frozen read-only destination layout, naming and reservations. No MIME or writes.
mod residue;
use crate::fs::{BoundDirectory, EntryKind, EntryObservation, Identity};
use crate::{
    CollectedObservation, CollectedSources, CollectionState, ErrorCode, ErrorPhase, FolderRefusal,
    KnownSource, OperationFailure, OutputLocation, RunControl, SourceOrigin,
    collection::{RootKind, path_total},
    copy_basename,
    request::{native_bytes, validate_native_path},
    selection::{SelectionError, WorkingContext, append},
};
use residue::ResidueScan;
pub use residue::{ResidualFile, Residue};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io,
    path::{Component, Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

/// Structural planning outcome, separate from discovery and terminal item results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestinationPlanState {
    /// Structural planning finished, including per-position failures/collisions.
    Complete,
    /// The consumed collection outcome prevents planning or any writable use.
    CollectionBlocked,
    /// Cooperative stop retained every known source position without new work.
    Interrupted,
    /// Combined report paths exceeded the run budget before file processing.
    InputLimitExceeded,
}
/// What an actual no-follow metadata inspection established; no byte/sync claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestinationObservation {
    /// No successful leaf observation occurred, including inspection failures.
    Unobserved,
    /// An ordinary route's missing parent was positively observed.
    MissingParent,
    /// The final component was absent at the held existing parent.
    Missing,
    /// Exact observed entry facts; even a dangling link is present.
    Present(EntryObservation),
}
/// Immutable destination facts from structural planning, not a PlannedCopy,
/// publication receipt, stable absence promise or writable capability.
pub struct DestinationInfo {
    native: PathBuf,
    route: PathBuf,
    mirror_owners: Vec<Identity>,
    name_comparison: crate::fs::NameComparison,
    unbound_parents: usize,
    limit: usize,
    existing_prefix: Vec<Identity>,
    observation: DestinationObservation,
}
impl DestinationInfo {
    /// Reportable native path; never reconstructed from display text.
    pub fn native_path(&self) -> &Path {
        &self.native
    }
    /// Native filename frozen under the observed/planned component limit.
    pub fn basename(&self) -> &OsStr {
        self.native
            .file_name()
            .expect("private construction supplies a basename")
    }
    /// Naming assumption; later binding must refuse if this becomes invalid.
    pub fn name_limit(&self) -> usize {
        self.limit
    }
    /// Actual metadata knowledge, independent of intended path and failure.
    pub fn observation(&self) -> DestinationObservation {
        self.observation
    }
    fn closest_parent(&self) -> Option<Identity> {
        self.existing_prefix.last().copied()
    }
    fn all_parents_observed(&self) -> bool {
        self.unbound_parents == 0
    }
}
enum Row {
    Unplanned,
    FolderRefused,
    Failed(OperationFailure),
    Known {
        info: Box<DestinationInfo>,
        failure: Option<OperationFailure>,
    },
}
/// One position aligned with the consumed collection's work list. Public views
/// expose metadata/errors only; indices derive from this row's position.
pub struct DestinationRecord(Row);
impl DestinationRecord {
    /// Known valid destination path, including when another planning check failed.
    pub fn destination(&self) -> Option<&DestinationInfo> {
        match &self.0 {
            Row::Known { info, .. } => Some(info),
            _ => None,
        }
    }
    /// Per-position failure without hiding its known reservation/path facts.
    pub fn failure(&self) -> Option<&OperationFailure> {
        match &self.0 {
            Row::Failed(error) => Some(error),
            Row::Known { failure, .. } => failure.as_ref(),
            Row::Unplanned | Row::FolderRefused => None,
        }
    }
    /// Whether this position has not reached destination planning.
    pub fn is_unplanned(&self) -> bool {
        matches!(self.0, Row::Unplanned)
    }
    pub(super) fn folder_refused(&self) -> bool {
        matches!(self.0, Row::FolderRefused)
    }
}
/// Owns the single inventory and bounded structural records. It cannot be
/// manufactured by frontends or turned into permission to publish.
pub struct DestinationPlan<'a> {
    sources: CollectedSources<'a>,
    records: Vec<DestinationRecord>,
    state: DestinationPlanState,
    path_bytes: usize,
    error: Option<OperationFailure>,
    labels: HashMap<usize, Option<OsString>>,
    residue: Vec<Residue>,
    pub(super) folder_refusals: Vec<FolderRefusal>,
    pub(super) interrupted_item: Option<usize>,
    mirrors_into_source_tree: bool,
    possible_copy_aliases: bool,
}
impl DestinationPlan<'_> {
    /// Original collection state/completeness/errors, preserved through planning.
    pub fn sources(&self) -> &CollectedSources<'_> {
        &self.sources
    }
    /// One structural record per known source position, including failures.
    pub fn records(&self) -> &[DestinationRecord] {
        &self.records
    }
    /// Derived original request display expression; no duplicate full path is retained.
    pub fn display_path(&self, index: usize) -> Option<PathBuf> {
        let info = self.records.get(index)?.destination()?;
        Some(display_destination(
            &self.sources,
            index,
            &info.route,
            info.basename(),
        ))
    }
    /// Temporary files found by the read-only scan of planned copy folders.
    pub fn residue(&self) -> &[Residue] {
        &self.residue
    }
    /// An ancestor save folder places some planned copies inside the selection.
    pub fn mirrors_into_source_tree(&self) -> bool {
        self.mirrors_into_source_tree
    }
    /// Distinct planned names share a portable case-folded NFC spelling.
    /// A preview notice, without authority over native publication.
    pub fn possible_copy_aliases(&self) -> bool {
        self.possible_copy_aliases
    }
    /// Authoritative structural outcome; Complete still is not MIME verification.
    pub fn state(&self) -> DestinationPlanState {
        self.state
    }
    /// Combined full logical source/known-destination charge retained so far.
    pub fn reported_path_bytes(&self) -> usize {
        self.path_bytes
    }
    /// Planning-level failure, independent of the preserved collection failure.
    pub fn run_error(&self) -> Option<&OperationFailure> {
        self.error.as_ref()
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Parent {
    Bound(Identity),
    Missing(usize),
    Unavailable,
}
#[derive(Default)]
struct Reservations {
    edges: HashMap<(Parent, OsString), usize>,
    claims: Vec<Claims>,
    notice_spellings: HashMap<(Parent, OsString), OsString>,
    possible_copy_aliases: bool,
}
#[derive(Default)]
struct Claims {
    files: Vec<usize>,
    mirrors: Vec<usize>,
    owner: Option<Identity>,
    merged: bool,
}
impl Reservations {
    // Intern each missing edge once. A mirror shared by many rows must not
    // cause repeated scans of that group for each descendant.
    fn reserve(&mut self, index: usize, info: &DestinationInfo, check: bool) {
        let mut parent = info
            .existing_prefix
            .first()
            .copied()
            .map_or(Parent::Unavailable, Parent::Bound);
        let comparison = info.name_comparison;
        for (depth, (name, owner)) in info.route.iter().zip(&info.mirror_owners).enumerate() {
            let next = info.existing_prefix.get(depth + 1).copied();
            // Existing mirrors are identified by the child itself, even via aliases.
            let edge = match next {
                Some(id) => self.edge((Parent::Bound(id), OsString::new())),
                None => self.edge((parent, comparison.key(name))),
            };
            let claims = &mut self.claims[edge];
            claims.mirrors.push(index);
            claims.merged |= claims.owner.get_or_insert(*owner) != owner;
            parent = next.map_or(Parent::Missing(edge), Parent::Bound);
        }
        if check && !self.possible_copy_aliases {
            let name = info.basename();
            let spellings = (parent, notice_key(name));
            let previous = self
                .notice_spellings
                .entry(spellings)
                .or_insert_with(|| name.to_owned());
            self.possible_copy_aliases = previous.as_os_str() != name;
        }
        // The folded edge only detects clashes between a file and an output
        // mirror. File-versus-file publication is decided by the native edge.
        let edge = match info.observation {
            DestinationObservation::Present(entry) => {
                self.edge((Parent::Bound(entry.identity), OsString::new()))
            }
            _ => self.edge((parent, comparison.key(info.basename()))),
        };
        self.claims[edge].files.push(index);
    }
    fn edge(&mut self, key: (Parent, OsString)) -> usize {
        *self.edges.entry(key).or_insert_with(|| {
            self.claims.push(Claims::default());
            self.claims.len() - 1
        })
    }
}
fn notice_key(name: &OsStr) -> OsString {
    name.to_str().map_or_else(
        || name.to_ascii_lowercase(),
        |name| {
            name.nfc()
                .map(|character| {
                    unicode_case_mapping::case_folded(character)
                        .and_then(|folded| char::from_u32(folded.get()))
                        .unwrap_or(character)
                })
                .nfc()
                .collect::<String>()
                .into()
        },
    )
}
struct PlanningFailure {
    error: Box<OperationFailure>,
    blocker: Option<Identity>,
}
impl From<OperationFailure> for PlanningFailure {
    fn from(error: OperationFailure) -> Self {
        Self {
            error: Box::new(error),
            blocker: None,
        }
    }
}
/// Freeze layout/names and reserve all known outputs without reading message
/// bodies, creating parents, probing writes or synchronizing. Consume rather than
/// duplicate inventory; later execution must revalidate every native binding,
/// naming assumption and actual no-replace outcome.
pub fn plan_destinations<'a>(
    sources: CollectedSources<'a>,
    control: &RunControl,
) -> DestinationPlan<'a> {
    plan_with_leaf_observation(sources, control, true)
}

pub(super) fn plan_with_leaf_observation<'a>(
    mut sources: CollectedSources<'a>,
    control: &RunControl,
    observe_leaf: bool,
) -> DestinationPlan<'a> {
    sources.order_for_run();
    plan_edits(sources, control, observe_leaf, None, |_, _| {
        EditObservation {
            editable: true,
            started: false,
        }
    })
}

pub(super) struct EditObservation {
    pub(super) editable: bool,
    pub(super) started: bool,
}

pub(super) fn plan_edits<'a>(
    sources: CollectedSources<'a>,
    control: &RunControl,
    observe_leaf: bool,
    unsupported_folder: Option<fn(&BoundDirectory) -> bool>,
    mut classify: impl FnMut(&CollectedSources<'_>, usize) -> EditObservation,
) -> DestinationPlan<'a> {
    let path_bytes = sources.source_path_bytes();
    let records = sources
        .items()
        .iter()
        .map(|item| {
            DestinationRecord(if let Some(error) = &item.version_failure {
                Row::Failed(error.clone())
            } else {
                match item.observation() {
                    CollectedObservation::Failed(error) => Row::Failed(error.clone()),
                    _ => Row::Unplanned,
                }
            })
        })
        .collect();
    let mut result = DestinationPlan {
        sources,
        records,
        state: DestinationPlanState::Complete,
        path_bytes,
        error: None,
        labels: HashMap::new(),
        residue: Vec::new(),
        folder_refusals: Vec::new(),
        interrupted_item: None,
        mirrors_into_source_tree: false,
        possible_copy_aliases: false,
    };
    if control.is_stopped() {
        result.state = DestinationPlanState::Interrupted;
        return result;
    }
    if result.sources.state() != CollectionState::Collected {
        result.state = DestinationPlanState::CollectionBlocked;
        return result;
    }
    let source_entries = SourceReservations::new(&result.sources);
    let mut reservations = Reservations::default();
    let mut residue_scan = ResidueScan::default();
    let mut blocked: HashMap<Identity, Vec<usize>> = HashMap::new();
    let mut folder_capability = HashMap::new();
    let mut folder_groups = HashMap::new();
    for index in 0..result.records.len() {
        if control.is_stopped() {
            result.state = DestinationPlanState::Interrupted;
            break;
        }
        if result.records[index].failure().is_some() {
            continue;
        }
        let parent = unsupported_folder
            .filter(|_| result.sources.output_failure.is_none())
            .map(|_| destination_folder(&result.sources, index, control, &mut result.labels));
        if control.is_stopped() {
            result.state = DestinationPlanState::Interrupted;
            break;
        }
        if let (Some(check), Some(Ok(parent))) = (unsupported_folder, &parent) {
            let directory = &parent.directory;
            let identity = directory.identity();
            let refused = *folder_capability
                .entry(identity)
                .or_insert_with(|| check(directory))
                && known_missing_destination(&result.sources, index, parent);
            if control.is_stopped() {
                result.state = DestinationPlanState::Interrupted;
                break;
            }
            if refused {
                let position = *folder_groups.entry(identity).or_insert_with(|| {
                    let directory = directory.requested_path().to_owned();
                    let error = OperationFailure::unsupported_save_folder(directory.clone());
                    result.folder_refusals.push(FolderRefusal {
                        directory,
                        error,
                        items: Vec::new(),
                    });
                    result.folder_refusals.len() - 1
                });
                result.folder_refusals[position].items.push(KnownSource {
                    index,
                    native: result.sources.items()[index].native_path().to_owned(),
                    display: result
                        .sources
                        .display_path(index)
                        .expect("known source")
                        .into_owned(),
                });
                result.records[index] = DestinationRecord(Row::FolderRefused);
                continue;
            }
        }
        let observation = classify(&result.sources, index);
        if control.is_stopped() {
            result.interrupted_item = observation.started.then_some(index);
            result.state = DestinationPlanState::Interrupted;
            break;
        }
        if !observation.editable {
            continue;
        }
        let planned = if result.sources.output_failure.is_some() {
            plan_unavailable(&result.sources, index, control, &mut result.labels)
                .map_err(PlanningFailure::from)
        } else {
            parent
                .unwrap_or_else(|| {
                    destination_folder(&result.sources, index, control, &mut result.labels)
                })
                .and_then(|parent| {
                    plan_one(
                        &result.sources,
                        index,
                        control,
                        parent,
                        observe_leaf,
                        &mut residue_scan,
                    )
                })
        };
        match planned {
            Ok(planned) => {
                if !result.admit_destination(
                    index,
                    planned,
                    &source_entries,
                    &mut reservations,
                    control,
                ) {
                    if control.is_stopped() {
                        result.interrupted_item = observation.started.then_some(index);
                    }
                    break;
                }
            }
            Err(error) => {
                if control.is_stopped() {
                    result.interrupted_item = observation.started.then_some(index);
                    result.state = DestinationPlanState::Interrupted;
                    break;
                }
                if let Some(identity) = error.blocker {
                    blocked.entry(identity).or_default().push(index);
                }
                result.records[index] = DestinationRecord(Row::Failed(*error.error));
            }
        }
    }
    // Reserve every known edge before execution, including existing hard links
    // and a final filename used as another contender's mirrored parent.
    let mut conflicts = HashSet::new();
    let mut existing: HashMap<Identity, Vec<usize>> = HashMap::new();
    for (index, record) in result.records.iter().enumerate() {
        if let Some(info) = record.destination()
            && let DestinationObservation::Present(entry) = info.observation
        {
            existing.entry(entry.identity).or_default().push(index);
        }
    }
    for (identity, members) in blocked {
        let others = existing.get(&identity).map_or(&[][..], Vec::as_slice);
        if members.len() + others.len() > 1 {
            conflicts.extend(members.into_iter().chain(others.iter().copied()));
        }
    }
    for contenders in existing.values().filter(|group| group.len() > 1) {
        conflicts.extend(contenders.iter().copied());
    }
    let mut shared_mirrors = HashSet::new();
    for claims in reservations.claims {
        if claims.merged || (!claims.files.is_empty() && !claims.mirrors.is_empty()) {
            conflicts.extend(claims.files);
            if claims.merged {
                shared_mirrors.extend(claims.mirrors.iter().copied());
            }
            conflicts.extend(claims.mirrors);
        }
    }
    for index in conflicts {
        let mut error = OperationFailure::new(
            ErrorCode::DestinationCollision,
            ErrorPhase::Admission,
            "Distinct sources may share a destination name, mirror or identity",
        );
        if shared_mirrors.contains(&index) {
            error = error.for_shared_mirror();
        }
        match &mut result.records[index].0 {
            Row::Known { failure, .. } => *failure = Some(error),
            Row::Failed(previous) => *previous = error,
            Row::Unplanned | Row::FolderRefused => {}
        }
    }
    if control.is_stopped() {
        result.state = DestinationPlanState::Interrupted;
    }
    result.residue = residue_scan.take_records();
    result.possible_copy_aliases = reservations.possible_copy_aliases;
    result
}
impl DestinationPlan<'_> {
    fn admit_destination(
        &mut self,
        index: usize,
        planned: (DestinationInfo, PathBuf, Option<OperationFailure>),
        source_entries: &SourceReservations,
        reservations: &mut Reservations,
        control: &RunControl,
    ) -> bool {
        let (info, display, mut failure) = planned;
        if control.is_stopped() {
            self.state = DestinationPlanState::Interrupted;
            return false;
        }
        let Some(total) = path_total(
            self.path_bytes,
            native_bytes(&display),
            native_bytes(&info.native),
        )
        .filter(|_| validate_native_path(&display).is_ok()) else {
            self.state = DestinationPlanState::InputLimitExceeded;
            self.error = Some(OperationFailure::new(
                ErrorCode::InputLimitExceeded,
                ErrorPhase::Admission,
                "Combined source and planned destination paths exceed run bounds",
            ));
            return false;
        };
        if source_entries.aliases(
            self.sources.context.as_ref().expect("collected context"),
            &info,
        ) {
            failure = Some(OperationFailure::new(
                ErrorCode::SourceDestinationAlias,
                ErrorPhase::Admission,
                "Planned output aliases a selected source reservation",
            ));
        }
        if control.is_stopped() {
            self.state = DestinationPlanState::Interrupted;
            return false;
        }
        // Keep valid keys even if inspection/binding rejected the item.
        // All contenders become collisions in a separate complete pass.
        if matches!(self.sources.request.output, OutputLocation::Directory(_)) {
            self.mirrors_into_source_tree |= info
                .existing_prefix
                .iter()
                .any(|id| self.sources.observed_directories.contains(id));
        }
        reservations.reserve(
            index,
            &info,
            self.sources.request.mode == crate::RunMode::Check,
        );
        // Presence is an observation, never inferred from failure=None.
        if let DestinationObservation::Present(observed) = info.observation
            && observed.kind != EntryKind::File
            && failure.is_none()
        {
            failure = Some(OperationFailure::new(
                ErrorCode::DestinationExists,
                ErrorPhase::Admission,
                "Existing output is not an ordinary regular file",
            ));
        }
        self.records[index] = DestinationRecord(Row::Known {
            info: Box::new(info),
            failure,
        });
        self.path_bytes = total;
        true
    }
}
fn native_failure(phase: ErrorPhase, detail: &'static str, error: io::Error) -> OperationFailure {
    OperationFailure::io(ErrorCode::BindFailed, phase, detail, error)
}
fn selected_failure(phase: ErrorPhase, error: SelectionError) -> OperationFailure {
    match error {
        SelectionError::Io(error) => {
            native_failure(phase, "Selected source parent could not be rebound", error)
        }
    }
}
fn changed(phase: ErrorPhase, detail: &'static str) -> OperationFailure {
    OperationFailure::new(ErrorCode::SourceChanged, phase, detail)
}
fn checkpoint(control: &RunControl) -> Result<(), OperationFailure> {
    if control.is_stopped() {
        Err(OperationFailure::new(
            ErrorCode::BindFailed,
            ErrorPhase::Admission,
            "Structural planning stopped",
        ))
    } else {
        Ok(())
    }
}
pub(super) enum ParentBindingError {
    Interrupted,
    Failure(OperationFailure),
}
impl From<OperationFailure> for ParentBindingError {
    fn from(error: OperationFailure) -> Self {
        Self::Failure(error)
    }
}
impl ParentBindingError {
    pub(super) fn during_execution(self, phase: ErrorPhase) -> OperationFailure {
        match self {
            Self::Interrupted => OperationFailure::new(
                ErrorCode::Interrupted,
                phase,
                "Source parent binding interrupted before publication",
            ),
            Self::Failure(error) => error,
        }
    }
    fn during_planning(self) -> OperationFailure {
        match self {
            Self::Interrupted => OperationFailure::new(
                ErrorCode::BindFailed,
                ErrorPhase::Admission,
                "Structural planning stopped",
            ),
            Self::Failure(error) => error,
        }
    }
}
/// Rebind a selected directory to its inventory identity before using its route.
pub(super) fn rebind_source_root(
    sources: &CollectedSources<'_>,
    index: usize,
    phase: ErrorPhase,
) -> Result<Option<BoundDirectory>, OperationFailure> {
    observe_source_root(sources, sources.items()[index].root, phase)
}

pub(super) fn observe_source_root(
    sources: &CollectedSources<'_>,
    root_index: usize,
    phase: ErrorPhase,
) -> Result<Option<BoundDirectory>, OperationFailure> {
    let root = &sources.roots[root_index];
    let RootKind::Directory(expected) = root.kind else {
        return Ok(None);
    };
    let path = &sources.request.paths[root.request_index];
    let observe = || {
        let directory = sources
            .context
            .as_ref()
            .expect("collected sources retain context")
            .directory(path)
            .map_err(|error| selected_failure(phase, error))?;
        if directory.identity() != expected {
            return Err(OperationFailure::new(
                if phase == ErrorPhase::Read {
                    ErrorCode::BindFailed
                } else {
                    ErrorCode::SourceChanged
                },
                phase,
                "Selected source directory differs from inventory",
            ));
        }
        Ok(Some(directory))
    };
    observe().map_err(|error| {
        if phase == ErrorPhase::Read {
            error.for_lost_source_folder(path.clone())
        } else {
            error
        }
    })
}

pub(super) fn source_parent(
    sources: &CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    phase: ErrorPhase,
) -> Result<BoundDirectory, ParentBindingError> {
    bind_source_parent(sources, index, control, phase, |_| {})
}

pub(super) fn source_route(
    sources: &CollectedSources<'_>,
    index: usize,
    control: &RunControl,
) -> Result<Vec<Identity>, OperationFailure> {
    let mut route = Vec::new();
    let parent = bind_source_parent(sources, index, control, ErrorPhase::Read, |identity| {
        route.push(identity);
    })
    .map_err(|error| error.during_execution(ErrorPhase::Read))?;
    if route.is_empty() {
        route.push(parent.identity());
    }
    Ok(route)
}

fn bind_source_parent(
    sources: &CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    phase: ErrorPhase,
    mut observed_directory: impl FnMut(Identity),
) -> Result<BoundDirectory, ParentBindingError> {
    if control.is_stopped() {
        return Err(ParentBindingError::Interrupted);
    }
    let item = &sources.items()[index];
    let CollectedObservation::File { parent, .. } = item.observation() else {
        unreachable!("caller skips collection failures")
    };
    let context = sources
        .context
        .as_ref()
        .expect("collected sources retain context");
    let directory = if item.origin() == SourceOrigin::Explicit {
        let parent_path = item
            .native_path()
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        context
            .directory(parent_path)
            .map_err(|error| selected_failure(phase, error))?
    } else {
        let mut current =
            rebind_source_root(sources, index, phase)?.expect("walked file has directory root");
        observed_directory(current.identity());
        if let Some(parent_suffix) = item.relative_path().parent() {
            for part in parent_suffix.components() {
                if control.is_stopped() {
                    return Err(ParentBindingError::Interrupted);
                }
                let Component::Normal(name) = part else {
                    return Err(native_failure(
                        phase,
                        "Invalid discovered source-parent suffix",
                        io::Error::from(io::ErrorKind::InvalidInput),
                    )
                    .into());
                };
                let observed = current.observe_child(name).map_err(|error| {
                    native_failure(
                        phase,
                        "Discovered source parent could not be inspected",
                        error,
                    )
                })?;
                if observed.kind != EntryKind::Directory {
                    return Err(changed(
                        phase,
                        "Discovered source parent is no longer an ordinary directory",
                    )
                    .into());
                }
                let opened = current.open_child(name).map_err(|error| {
                    native_failure(phase, "Discovered source parent could not be opened", error)
                })?;
                if opened.identity() != observed.identity {
                    return Err(changed(phase, "Discovered parent changed while reopening").into());
                }
                current = opened;
                observed_directory(current.identity());
            }
        }
        current
    };
    if directory.identity() != *parent {
        return Err(changed(phase, "Source parent differs from inventory").into());
    }
    Ok(directory)
}
fn mirror_owners(
    sources: &CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    route: &Path,
) -> Result<Vec<Identity>, OperationFailure> {
    let count = route.iter().count();
    let mut ids = Vec::new();
    if count > 0 {
        bind_source_parent(sources, index, control, ErrorPhase::Admission, |id| {
            ids.push(id)
        })
        .map_err(ParentBindingError::during_planning)?;
        if ids.len() > count {
            ids.remove(0); // A selected filesystem root has no mirror label.
        }
        assert_eq!(
            ids.len(),
            count,
            "one source directory owns each mirror edge"
        );
    }
    Ok(ids)
}

fn root_label(
    sources: &CollectedSources<'_>,
    root_index: usize,
) -> Result<Option<OsString>, OperationFailure> {
    let context = sources.context.as_ref().expect("collected context");
    let root = &sources.request.paths[sources.roots[root_index].request_index];
    let operand = context.operand(root, Path::new("")).map_err(|error| {
        native_failure(
            ErrorPhase::Admission,
            "Source root label could not be determined",
            error,
        )
    })?;
    if root.has_root()
        && root
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Prefix(_)))
    {
        return Ok(None);
    }
    let dot = root
        .components()
        .all(|part| matches!(part, Component::CurDir));
    let component = if dot {
        sources.request.working_directory.file_name()
    } else if root.file_name().is_none() {
        None
    } else {
        operand.file_name()
    };
    Ok(Some(
        component
            .filter(|name| !name.is_empty())
            .unwrap_or(OsStr::new("selected-folder"))
            .to_owned(),
    ))
}
fn mirrored_route(
    sources: &CollectedSources<'_>,
    index: usize,
    labels: &HashMap<usize, Option<OsString>>,
) -> Result<PathBuf, OperationFailure> {
    let item = &sources.items()[index];
    let mut route = PathBuf::new();
    if item.origin() == SourceOrigin::Walked {
        if let Some(label) = labels
            .get(&item.root)
            .expect("walked root label frozen before destination")
            .as_deref()
        {
            route.push(mirror_name(label)?);
        }
        if let Some(parent) = item.relative_path().parent() {
            for name in parent.iter() {
                route.push(mirror_name(name)?);
            }
        }
    }
    Ok(route)
}
fn mirror_name(name: &OsStr) -> Result<OsString, OperationFailure> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let units = name.encode_wide().collect::<Vec<_>>();
        let device = crate::fs::reserved(&units).map_err(|e| {
            native_failure(ErrorPhase::Admission, "Mirror name could not be checked", e)
        })?;
        let terminal = units.last().is_some_and(|unit| matches!(*unit, 32 | 46));
        if device || terminal {
            let mut escaped = if device {
                OsString::from("_")
            } else {
                OsString::new()
            };
            escaped.push(name);
            if terminal {
                escaped.push("_");
            }
            return Ok(escaped);
        }
    }
    Ok(name.to_owned())
}
fn display_destination(
    sources: &CollectedSources<'_>,
    index: usize,
    route: &Path,
    basename: &OsStr,
) -> PathBuf {
    match &sources.request.output {
        OutputLocation::BesideSource => {
            let display = sources.display_path(index).expect("known source index");
            append(
                display.parent().unwrap_or(Path::new("")),
                Path::new(basename),
            )
        }
        OutputLocation::Directory(root) => append(root, &append(route, Path::new(basename))),
    }
}
// A spelling-only prediction has no observed root and cannot be acquired for writing.
// It passes the same path budget, lexical reservations and collision checks as bound plans.
fn plan_unavailable(
    sources: &CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    labels: &mut HashMap<usize, Option<OsString>>,
) -> Result<(DestinationInfo, PathBuf, Option<OperationFailure>), OperationFailure> {
    let source = &sources.items()[index];
    if source.origin() == SourceOrigin::Walked && !labels.contains_key(&source.root) {
        labels.insert(source.root, root_label(sources, source.root)?);
    }
    let route = mirrored_route(sources, index, labels)?;
    validate_mirrors(&route, 255)?;
    let basename = copy_basename(
        sources.source_basename(index).expect("collected filename"),
        255,
    )
    .map_err(|e| {
        native_failure(
            ErrorPhase::Admission,
            "Copy name cannot be planned",
            io::Error::new(io::ErrorKind::InvalidInput, e),
        )
    })?;
    let native = native_destination_path(sources, index, &route, &basename)?;
    let display = display_destination(sources, index, &route, &basename);
    Ok((
        DestinationInfo {
            native,
            unbound_parents: route.components().count() + 1,
            mirror_owners: mirror_owners(sources, index, control, &route)?,
            route,
            name_comparison: crate::fs::NameComparison::Exact,
            limit: 255,
            existing_prefix: Vec::new(),
            observation: DestinationObservation::Unobserved,
        },
        display,
        None,
    ))
}
struct DestinationFolder {
    directory: BoundDirectory,
    route: PathBuf,
    prefix: Vec<Identity>,
    unbound_parents: usize,
}

fn destination_folder(
    sources: &CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    labels: &mut HashMap<usize, Option<OsString>>,
) -> Result<DestinationFolder, PlanningFailure> {
    checkpoint(control)?;
    let item = &sources.items()[index];
    let mut route = PathBuf::new();
    let beside;
    let base = match &sources.request.output {
        OutputLocation::BesideSource => {
            beside = source_parent(sources, index, control, ErrorPhase::Admission)
                .map_err(ParentBindingError::during_planning)?;
            &beside
        }
        OutputLocation::Directory(_) => {
            if item.origin() == SourceOrigin::Walked
                && let std::collections::hash_map::Entry::Vacant(entry) = labels.entry(item.root)
            {
                entry.insert(root_label(sources, item.root)?);
            }
            route = mirrored_route(sources, index, labels)?;
            sources
                .output
                .as_ref()
                .expect("explicit output retained after admission")
        }
    };
    let components: Vec<_> = route
        .components()
        .map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(native_failure(
                ErrorPhase::Admission,
                "Invalid mirrored component",
                io::Error::from(io::ErrorKind::InvalidInput),
            )),
        })
        .collect::<Result<_, _>>()?;
    let (current, prefix, _) =
        inspect_mirrored_route(base, &components, control, BoundDirectory::open_child)?;
    let unbound_parents = components.len() + 1 - prefix.len();
    Ok(DestinationFolder {
        directory: current.unwrap_or_else(|| base.clone()),
        route,
        prefix,
        unbound_parents,
    })
}

fn known_missing_destination(
    sources: &CollectedSources<'_>,
    index: usize,
    parent: &DestinationFolder,
) -> bool {
    let Ok((limit, basename)) = destination_name(sources, index, &parent.directory) else {
        return false;
    };
    if parent.unbound_parents != 0 {
        return validate_mirrors(&parent.route, limit).is_ok();
    }
    matches!(
        parent.directory.observe_child_if_present(&basename),
        Ok(None)
    )
}

fn plan_one(
    sources: &CollectedSources<'_>,
    index: usize,
    control: &RunControl,
    parent: DestinationFolder,
    observe_leaf: bool,
    residue: &mut ResidueScan,
) -> Result<(DestinationInfo, PathBuf, Option<OperationFailure>), PlanningFailure> {
    checkpoint(control)?;
    let DestinationFolder {
        directory,
        route,
        prefix,
        unbound_parents,
    } = parent;
    let missing = unbound_parents != 0;
    let mut failure = None;
    if !missing {
        residue.inspect(&directory, control);
    }
    let (limit, basename) = destination_name(sources, index, &directory)?;
    if missing {
        validate_mirrors(&route, limit)?;
    }
    let name_comparison = directory.name_comparison();
    let display = display_destination(sources, index, &route, &basename);
    let native = native_destination_path(sources, index, &route, &basename)?;
    let observation = if missing {
        DestinationObservation::MissingParent
    } else if observe_leaf {
        match directory.observe_child_if_present(&basename) {
            Ok(None) => DestinationObservation::Missing,
            Ok(Some(value)) => DestinationObservation::Present(value),
            Err(error) => {
                failure = Some(
                    native_failure(
                        ErrorPhase::Admission,
                        "Existing output metadata could not be inspected",
                        error,
                    )
                    .for_existing_copy(),
                );
                DestinationObservation::Unobserved
            }
        }
    } else {
        DestinationObservation::Unobserved
    };
    Ok((
        DestinationInfo {
            native,
            unbound_parents,
            mirror_owners: mirror_owners(sources, index, control, &route)?,
            route,
            name_comparison,
            limit,
            existing_prefix: prefix,
            observation,
        },
        display,
        failure,
    ))
}
fn destination_name(
    sources: &CollectedSources<'_>,
    index: usize,
    directory: &BoundDirectory,
) -> Result<(usize, OsString), OperationFailure> {
    let limit = directory.name_limit().map_err(|error| {
        native_failure(
            ErrorPhase::Admission,
            "Destination component limit could not be queried",
            error,
        )
    })?;
    let source = sources.source_basename(index).ok_or_else(|| {
        native_failure(
            ErrorPhase::Admission,
            "Source has no filename component",
            io::Error::from(io::ErrorKind::InvalidInput),
        )
    })?;
    let basename = copy_basename(source, limit).map_err(|error| {
        native_failure(
            ErrorPhase::Admission,
            "Copy name cannot fit the destination",
            io::Error::new(io::ErrorKind::InvalidInput, error),
        )
    })?;
    Ok((limit, basename))
}
fn validate_mirrors(_route: &Path, _limit: usize) -> Result<(), OperationFailure> {
    #[cfg(windows)]
    for name in _route.iter() {
        crate::fs::validate_component(name, _limit).map_err(|e| {
            native_failure(
                ErrorPhase::Admission,
                "Mirror name cannot fit the destination",
                e,
            )
        })?;
    }
    Ok(())
}
fn native_destination_path(
    sources: &CollectedSources<'_>,
    index: usize,
    route: &Path,
    basename: &OsStr,
) -> Result<PathBuf, OperationFailure> {
    let item = &sources.items()[index];
    let context = sources.context.as_ref().expect("collected context");
    Ok(match &sources.request.output {
        OutputLocation::BesideSource => {
            let parent = item.native_path().parent().unwrap_or(Path::new(""));
            let native = append(parent, Path::new(basename));
            #[cfg(windows)]
            let native = context.operand(&native, Path::new("")).map_err(|error| {
                native_failure(
                    ErrorPhase::Admission,
                    "Complete destination path is unsupported",
                    error,
                )
            })?;
            native
        }
        OutputLocation::Directory(root) => {
            let suffix = append(route, Path::new(basename));
            context.operand(root, &suffix).map_err(|error| {
                native_failure(
                    ErrorPhase::Admission,
                    "Complete destination path is unsupported",
                    error,
                )
            })?
        }
    })
}
fn inspect_mirrored_route(
    base: &BoundDirectory,
    components: &[&OsStr],
    control: &RunControl,
    mut open_child: impl FnMut(&BoundDirectory, &OsStr) -> io::Result<BoundDirectory>,
) -> Result<(Option<BoundDirectory>, Vec<Identity>, bool), PlanningFailure> {
    let mut current: Option<BoundDirectory> = None;
    let mut prefix = vec![base.identity()];
    let mut missing = false;
    let mut failure = None;
    for name in components {
        checkpoint(control)?;
        let directory = current.as_ref().unwrap_or(base);
        match directory.observe_child_if_present(name) {
            Ok(None) => {
                missing = true;
                break;
            }
            Ok(Some(observed)) if observed.kind == EntryKind::Directory => {
                match open_child(directory, name) {
                    Ok(child) if child.identity() == observed.identity => {
                        prefix.push(child.identity());
                        current = Some(child);
                    }
                    Ok(_) => {
                        failure = Some(
                            address_changed("Mirrored save folder changed while opening")
                                .for_save_folder(base.requested_path().to_owned()),
                        );
                        break;
                    }
                    Err(error) => {
                        failure = Some(native_failure(
                            ErrorPhase::Admission,
                            "Mirrored parent could not be opened",
                            error,
                        ));
                        break;
                    }
                }
            }
            Ok(Some(observed)) => {
                return Err(PlanningFailure {
                    blocker: Some(observed.identity),
                    error: Box::new(
                        OperationFailure::new(
                            ErrorCode::DestinationExists,
                            ErrorPhase::Admission,
                            "Mirrored parent is not an ordinary directory",
                        )
                        .for_blocked_mirror(
                            directory.requested_path().join(name),
                            matches!(observed.kind, EntryKind::Symlink | EntryKind::Reparse),
                        ),
                    ),
                });
            }
            Err(error) => {
                failure = Some(native_failure(
                    ErrorPhase::Admission,
                    "Mirrored parent could not be inspected",
                    error,
                ));
                break;
            }
        }
    }
    // Only a positively missing tail may use the closest existing parent's
    // limit as an assumption. An existing/unverified blocked component does not
    // establish the actual naming parent or a valid frozen basename/key.
    if let Some(error) = failure.take() {
        return Err(error.into());
    }
    Ok((current, prefix, missing))
}
struct SourceReservations {
    identities: HashSet<Identity>,
    paths: HashMap<bool, HashSet<OsString>>,
    parent_names: HashMap<Identity, HashSet<OsString>>,
}
impl SourceReservations {
    fn new(sources: &CollectedSources<'_>) -> Self {
        let context = sources.context.as_ref().expect("collected context");
        let mut paths: HashMap<bool, HashSet<OsString>> = HashMap::new();
        let mut parent_names: HashMap<Identity, HashSet<OsString>> = HashMap::new();
        for item in sources.items() {
            let path = item.native_path();
            paths
                .entry(path.is_absolute())
                .or_default()
                .insert(context.key(path).as_os_str().to_owned());
            if let CollectedObservation::File { parent, .. } = item.observation()
                && let Some(name) = path.file_name()
            {
                parent_names
                    .entry(*parent)
                    .or_default()
                    .insert(name.to_owned());
            }
        }
        Self {
            identities: source_identities(sources),
            paths,
            parent_names,
        }
    }

    fn aliases(&self, context: &WorkingContext, info: &DestinationInfo) -> bool {
        matches!(info.observation, DestinationObservation::Present(value) if self.identities.contains(&value.identity))
            || self
                .paths
                .get(&info.native.is_absolute())
                .is_some_and(|paths| paths.contains(context.key(&info.native).as_os_str()))
            || (info.all_parents_observed()
                && info
                    .closest_parent()
                    .and_then(|parent| self.parent_names.get(&parent))
                    .is_some_and(|names| names.contains(info.basename())))
    }
}

pub(super) fn source_identities(sources: &CollectedSources<'_>) -> HashSet<Identity> {
    // Collection records each file identity before resolving duplicate rows.
    let mut ids = sources.observed_identities.clone();
    for root in &sources.roots {
        if let RootKind::File(signature, _) = root.kind {
            ids.insert(signature.identity);
        }
    }
    ids
}

/// Current-item read-only facts, including mirrors first observed after planning.
pub(super) struct ReadOnlyParent {
    pub(super) directory: BoundDirectory,
    pub(super) prefix: Vec<Identity>,
    pub(super) complete: bool,
}
/// A complete route observed with precisely the expected native identities.
pub(super) struct QualifiedParent {
    directory: BoundDirectory,
    identities: Vec<Identity>,
}
impl QualifiedParent {
    pub(super) fn directory(&self) -> &BoundDirectory {
        &self.directory
    }
    pub(super) fn identities(&self) -> &[Identity] {
        &self.identities
    }
}

impl ReadOnlyParent {
    pub(super) fn qualify(
        self,
        expected: &[Identity],
        detail: &'static str,
    ) -> Result<QualifiedParent, OperationFailure> {
        if self.complete && self.prefix == expected {
            Ok(QualifiedParent {
                directory: self.directory,
                identities: self.prefix,
            })
        } else {
            Err(address_changed(detail))
        }
    }
}
impl DestinationInfo {
    pub(super) fn mirror_owners(&self) -> &[Identity] {
        &self.mirror_owners
    }

    pub(super) fn planned_prefix(&self) -> &[Identity] {
        &self.existing_prefix
    }
}
impl DestinationPlan<'_> {
    pub(super) fn mirror_route(&self, index: usize) -> &Path {
        &self.records[index]
            .destination()
            .expect("planned destination")
            .route
    }
    pub(super) fn rebind_root(
        &self,
        index: usize,
        control: &RunControl,
    ) -> Result<BoundDirectory, OperationFailure> {
        if control.is_stopped() {
            return Err(execution_interrupted());
        }
        let expected_root = self.records[index]
            .destination()
            .expect("known destination")
            .existing_prefix
            .first()
            .copied()
            .ok_or_else(|| {
                OperationFailure::new(
                    ErrorCode::AddressUnverified,
                    ErrorPhase::Address,
                    "The save folder had no bound root when it was checked",
                )
            })?;
        let directory = match self.sources.request.output {
            OutputLocation::BesideSource => {
                source_parent(&self.sources, index, control, ErrorPhase::Read)
                    .map_err(|error| error.during_execution(ErrorPhase::Existing))?
            }
            OutputLocation::Directory(_) => return self.rebind_output_root(),
        };
        if directory.identity() != expected_root {
            return Err(address_changed(
                "Destination root differs from its planned binding",
            ));
        }
        Ok(directory)
    }

    pub(super) fn rebind_output_root(&self) -> Result<BoundDirectory, OperationFailure> {
        let OutputLocation::Directory(root) = &self.sources.request.output else {
            unreachable!("only a mirrored run has an output root");
        };
        let expected = self
            .sources
            .output
            .as_ref()
            .expect("bound output root")
            .identity();
        let directory = self
            .sources
            .context
            .as_ref()
            .expect("complete context")
            .directory(root)
            .map_err(|error| {
                destination_native_failure(
                    "Destination root cannot be bound",
                    match error {
                        SelectionError::Io(error) => error,
                    },
                )
                .for_lost_save_folder(root.clone())
            })?;
        if directory.identity() != expected {
            return Err(OperationFailure::new(
                ErrorCode::BindFailed,
                ErrorPhase::Existing,
                "Destination root differs from its planned binding",
            )
            .for_lost_save_folder(root.clone()));
        }
        let ancestors = directory.ancestry(|| Ok(())).map_err(|error| {
            crate::collection::output_separation_error(&self.sources.request.output, error)
        })?;
        if ancestors
            .iter()
            .any(|id| self.sources.observed_directories.contains(id))
        {
            return Err(crate::collection::output_overlap(
                &self.sources.request.output,
            ));
        }
        Ok(directory)
    }

    /// Retain every observed identity for later acquisition; create nothing.
    pub(super) fn read_parent(
        &self,
        index: usize,
        control: &RunControl,
    ) -> Result<ReadOnlyParent, OperationFailure> {
        self.read_parent_from_root(index, self.rebind_root(index, control)?, control)
    }

    pub(super) fn read_parent_from_root(
        &self,
        index: usize,
        mut current: BoundDirectory,
        control: &RunControl,
    ) -> Result<ReadOnlyParent, OperationFailure> {
        let info = self.records[index]
            .destination()
            .expect("known destination");
        let mut prefix = vec![current.identity()];
        for (offset, part) in self.mirror_route(index).components().enumerate() {
            if control.is_stopped() {
                return Err(execution_interrupted());
            }
            let Component::Normal(name) = part else {
                unreachable!("frozen mirror route");
            };
            let observed = current.observe_child_if_present(name).map_err(|error| {
                destination_native_failure("Destination parent cannot be inspected", error)
            })?;
            let Some(observed) = observed else {
                if offset + 1 < info.existing_prefix.len() {
                    return Err(address_changed(
                        "Previously observed destination parent is missing",
                    ));
                }
                check_parent_assumption(&current, info)?;
                return Ok(ReadOnlyParent {
                    directory: current,
                    prefix,
                    complete: false,
                });
            };
            if observed.kind != EntryKind::Directory {
                return Err(OperationFailure::new(
                    ErrorCode::DestinationExists,
                    ErrorPhase::Existing,
                    "Destination parent is not an ordinary directory",
                ));
            }
            let opened = current.open_child(name).map_err(|error| {
                destination_native_failure("Destination parent cannot be opened", error)
            })?;
            if opened.identity() != observed.identity
                || info
                    .existing_prefix
                    .get(offset + 1)
                    .is_some_and(|expected| *expected != opened.identity())
            {
                return Err(address_changed(
                    "Destination parent differs from its planned binding",
                ));
            }
            prefix.push(opened.identity());
            current = opened;
        }
        check_parent_assumption(&current, info)?;
        Ok(ReadOnlyParent {
            directory: current,
            prefix,
            complete: true,
        })
    }
}

fn address_changed(detail: &'static str) -> OperationFailure {
    OperationFailure::new(ErrorCode::AddressChanged, ErrorPhase::Address, detail)
}
fn execution_interrupted() -> OperationFailure {
    OperationFailure::new(
        ErrorCode::Interrupted,
        ErrorPhase::Existing,
        "Destination binding interrupted before publication",
    )
}
fn check_parent_assumption(
    current: &BoundDirectory,
    info: &DestinationInfo,
) -> Result<(), OperationFailure> {
    if info.closest_parent() == Some(current.identity())
        && !info.route.as_os_str().is_empty()
        && current.name_comparison() != info.name_comparison
    {
        return Err(OperationFailure::new(
            ErrorCode::AddressUnverified,
            ErrorPhase::Address,
            "The destination name comparison changed after planning",
        ));
    }
    check_name_limit(current, info.limit)
}

fn check_name_limit(current: &BoundDirectory, limit: usize) -> Result<(), OperationFailure> {
    if current.name_limit().map_err(|error| {
        destination_native_failure("Destination name limit cannot be revalidated", error)
    })? != limit
    {
        return Err(OperationFailure::new(
            ErrorCode::BindFailed,
            ErrorPhase::Existing,
            "Destination name limit invalidates the frozen naming assumption",
        ));
    }
    Ok(())
}
fn destination_native_failure(detail: &'static str, error: io::Error) -> OperationFailure {
    OperationFailure::io(ErrorCode::BindFailed, ErrorPhase::Existing, detail, error)
}
#[cfg(test)]
mod execution_tests {
    use super::*;

    #[test]
    fn unavailable_destination_records_labels_only_for_walked_roots() {
        let root = tempfile::tempdir().unwrap();
        let inbox = root.path().join("inbox");
        let explicit = root.path().join("single.eml");
        std::fs::create_dir(&inbox).unwrap();
        for path in [inbox.join("a.eml"), inbox.join("b.eml"), explicit.clone()] {
            std::fs::write(path, b"source").unwrap();
        }
        let out = root.path().join("absent");
        let request = crate::RunRequest::from_absolute(
            vec![inbox, explicit],
            OutputLocation::Directory(out.clone()),
            crate::RunMode::Check,
        )
        .unwrap();
        let control = RunControl::default();
        let plan = plan_destinations(
            crate::collection::collect(&request, &control, true).unwrap(),
            &control,
        );
        assert_eq!(
            plan.labels,
            HashMap::from([(0, Some(OsString::from("inbox")))])
        );
        let mut paths: Vec<_> = (0..plan.records().len())
            .map(|index| plan.display_path(index).unwrap())
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                out.join("inbox/a.attachments-removed.eml"),
                out.join("inbox/b.attachments-removed.eml"),
                out.join("single.attachments-removed.eml"),
            ]
        );
        assert!(!out.exists());
    }

    #[test]
    fn planned_mirror_counts_unbound_parents_and_preserves_known_identities() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let out = root.path().join("out");
        std::fs::create_dir_all(source.join("nested")).unwrap();
        std::fs::write(source.join("nested/one.eml"), b"source").unwrap();
        std::fs::create_dir_all(out.join("source/nested")).unwrap();
        let control = RunControl::default();
        for (destination, unbound, names) in [
            (&out, 0, &["", "source", "source/nested"][..]),
            (&root.path().join("absent"), 3, &[][..]),
        ] {
            let request = crate::RunRequest::from_absolute(
                vec![source.clone()],
                OutputLocation::Directory(destination.clone()),
                crate::RunMode::Check,
            )
            .unwrap();
            let plan = plan_destinations(
                crate::collection::collect(&request, &control, true).unwrap(),
                &control,
            );
            let info = plan.records()[0].destination().unwrap();
            let expected: Vec<_> = names
                .iter()
                .map(|name| {
                    BoundDirectory::open(&destination.join(name))
                        .unwrap()
                        .identity()
                })
                .collect();
            assert_eq!(info.unbound_parents, unbound);
            assert_eq!(info.planned_prefix(), expected);
        }
    }

    #[test]
    fn planning_refuses_a_mirror_reopened_with_a_different_identity() {
        let root = tempfile::tempdir().unwrap();
        let planned_name = OsStr::new("observed");
        let other_name = OsStr::new("replacement");
        std::fs::create_dir(root.path().join(planned_name)).unwrap();
        std::fs::create_dir(root.path().join(other_name)).unwrap();
        let base = BoundDirectory::open(root.path()).unwrap();
        let observed = base.observe_child(planned_name).unwrap();
        let replacement = base.open_child(other_name).unwrap();
        assert_ne!(observed.identity, replacement.identity());
        let control = RunControl::default();
        let (opened, prefix, missing) =
            inspect_mirrored_route(&base, &[planned_name], &control, BoundDirectory::open_child)
                .ok()
                .unwrap();
        assert!(!missing);
        assert_eq!(opened.unwrap().identity(), observed.identity);
        assert_eq!(prefix, [base.identity(), observed.identity]);

        let failure =
            inspect_mirrored_route(&base, &[planned_name], &control, |directory, name| {
                assert_eq!(directory.identity(), base.identity());
                assert_eq!(name, planned_name);
                Ok(replacement.clone())
            })
            .err()
            .expect("The reopened directory cannot stand in for the observed one");
        assert_eq!(
            (failure.error.code(), failure.error.phase()),
            (ErrorCode::AddressChanged, ErrorPhase::Address)
        );
        assert_eq!(
            failure.error.detail(),
            "Mirrored save folder changed while opening"
        );
        assert_eq!(
            failure.error.explanation(),
            format!(
                "The save folder {} changed while it was being checked. Try again.",
                crate::display::DisplayPath::new(base.requested_path())
            )
        );
        assert_eq!(
            changed(
                ErrorPhase::Admission,
                "Selected source directory differs from inventory"
            )
            .code(),
            ErrorCode::SourceChanged
        );
        assert!(failure.blocker.is_none());
    }

    #[test]
    fn missing_unseen_mirror_is_distinct_from_a_missing_or_replaced_bound_mirror() {
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected");
        let output = root.path().join("copies");
        std::fs::create_dir_all(selected.join("nested")).unwrap();
        std::fs::create_dir(&output).unwrap();
        std::fs::write(
            selected.join("nested/mail.eml"),
            b"Subject: Test\r\n\r\nBody",
        )
        .unwrap();
        let control = RunControl::default();
        let request = crate::RunRequest::from_absolute(
            vec![selected],
            OutputLocation::Directory(output.clone()),
            crate::RunMode::Create,
        )
        .unwrap();
        let plan = || {
            plan_destinations(
                crate::collect_sources(&request, &control).unwrap(),
                &control,
            )
        };
        let initial = plan();
        let route = output.join("selected/nested");
        let destination = initial.records()[0].destination().unwrap();
        assert_eq!(
            destination.closest_parent(),
            Some(BoundDirectory::open(&output).unwrap().identity())
        );
        assert!(!destination.all_parents_observed());
        let missing = initial.read_parent(0, &control).unwrap();
        assert!(!missing.complete);
        assert_eq!(missing.prefix.len(), 1);
        assert!(!route.exists());
        drop(missing);

        std::fs::create_dir_all(&route).unwrap();
        let observed = plan();
        let destination = observed.records()[0].destination().unwrap();
        assert_eq!(
            destination.closest_parent(),
            Some(BoundDirectory::open(&route).unwrap().identity())
        );
        assert!(destination.all_parents_observed());
        let complete = observed.read_parent(0, &control).unwrap();
        assert!(complete.complete);
        assert_eq!(complete.prefix.len(), 3);
        drop(complete);
        std::fs::rename(&route, root.path().join("original-mirror")).unwrap();
        for replace in [false, true] {
            if replace {
                std::fs::create_dir(&route).unwrap();
            }
            let error = observed
                .read_parent(0, &control)
                .err()
                .expect("Bound mirror identity must remain current");
            assert_eq!(
                (error.code(), error.phase()),
                (ErrorCode::AddressChanged, ErrorPhase::Address)
            );
        }
    }

    #[test]
    fn acquisition_never_recreates_a_mirror_that_disappeared_after_inspection() {
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected");
        let output = root.path().join("copies");
        let mirror = output.join("selected");
        std::fs::create_dir_all(&mirror).unwrap();
        std::fs::create_dir(&selected).unwrap();
        std::fs::write(selected.join("mail.eml"), b"Subject: Test\r\n\r\nBody").unwrap();
        let request = crate::RunRequest::from_absolute(
            vec![selected],
            OutputLocation::Directory(output.clone()),
            crate::RunMode::Create,
        )
        .unwrap();
        let control = RunControl::default();
        let plan = plan_destinations(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
        );
        let inspected = plan.read_parent(0, &control).unwrap();
        assert!(inspected.complete);
        let moved = root.path().join("previous-mirror");
        std::fs::rename(&mirror, &moved).unwrap();
        let failure = crate::save_folder::DestinationBinding::acquire(
            &plan,
            0,
            &inspected,
            &control,
            &mut crate::save_folder::PublicationDirectories::default(),
        )
        .err()
        .expect("A frozen mirror cannot be recreated");
        assert_eq!(
            (failure.error.code(), failure.error.phase()),
            (ErrorCode::AddressChanged, ErrorPhase::Address)
        );
        assert_eq!(failure.namespace.required_edges, 1);
        assert_eq!(failure.namespace.completed_edges, 0);
        assert_eq!(failure.cleanup.state, crate::CleanupState::NotNeeded);
        assert!(!mirror.exists());
        assert!(moved.is_dir());
    }
    #[test]
    fn route_qualification_requires_completeness_and_exact_identity_order() {
        let roots = tempfile::tempdir().unwrap();
        let mirror = roots.path().join("mirror");
        std::fs::create_dir(&mirror).unwrap();
        let context = crate::selection::WorkingContext::capture(roots.path()).unwrap();
        let root = context.directory(Path::new(".")).ok().unwrap();
        let child = root.open_child(OsStr::new("mirror")).unwrap();
        let expected = [root.identity(), child.identity()];
        for (complete, prefix, allowed) in [
            (false, expected.to_vec(), false),
            (true, expected.iter().rev().copied().collect(), false),
            (true, expected[..1].to_vec(), false),
            (true, expected.to_vec(), true),
        ] {
            let directory = context.directory(Path::new("mirror")).ok().unwrap();
            let prompt = "Synthetic route mismatch";
            let result = (ReadOnlyParent {
                directory,
                prefix,
                complete,
            })
            .qualify(&expected, prompt);
            assert_eq!(result.is_ok(), allowed);
            match result {
                Ok(qualified) => {
                    assert_eq!(qualified.identities(), expected);
                    assert_eq!(qualified.directory().identity(), expected[1]);
                }
                Err(error) => {
                    assert_eq!(
                        (error.code(), error.phase()),
                        (ErrorCode::AddressChanged, ErrorPhase::Address)
                    );
                }
            }
        }
    }

    #[test]
    fn parent_stop_and_failed_observation_have_distinct_execution_results() {
        for phase in [ErrorPhase::Read, ErrorPhase::Existing] {
            let stopped = ParentBindingError::Interrupted.during_execution(phase);
            assert_eq!(
                (stopped.code(), stopped.phase()),
                (ErrorCode::Interrupted, phase)
            );
            let native = ParentBindingError::Failure(destination_native_failure(
                "Required parent observation failed",
                io::Error::from_raw_os_error(5),
            ))
            .during_execution(phase);
            assert_eq!(
                (native.code(), native.phase()),
                (ErrorCode::BindFailed, ErrorPhase::Existing)
            );
            assert_eq!(native.native_error().unwrap().raw_os_error(), Some(5));
        }
    }
    #[test]
    fn invalidated_name_limit_is_a_binding_refusal_without_address_change() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/destination-tests");
        std::fs::create_dir_all(&base).unwrap();
        let root = tempfile::tempdir_in(base).unwrap();
        let context = crate::selection::WorkingContext::capture(root.path()).unwrap();
        let directory = context
            .directory(Path::new("."))
            .unwrap_or_else(|_| panic!("Owned ordinary directory must bind"));
        let observed = directory.name_limit().unwrap();
        let error = check_name_limit(&directory, observed + 1).unwrap_err();
        assert_eq!(
            (error.code(), error.phase()),
            (ErrorCode::BindFailed, ErrorPhase::Existing)
        );
        assert_eq!(error.label(), "Save folder unavailable");
        assert!(error.explanation().contains("save folder"));
        drop(directory);
        drop(context);
        root.close().unwrap();
    }
}

#[cfg(test)]
mod reservation_tests {
    use super::*;

    #[test]
    fn destination_path_budget_accepts_exact_charge_and_refuses_one_over() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("edited.eml");
        std::fs::write(
            &source,
            include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
        )
        .unwrap();
        let request = crate::RunRequest::from_absolute(
            vec![source],
            OutputLocation::BesideSource,
            crate::RunMode::Check,
        )
        .unwrap();
        let control = RunControl::default();
        for extra in [0, 1] {
            let sources = crate::collect_sources(&request, &control).unwrap();
            let source_entries = SourceReservations::new(&sources);
            let mut plan = plan_with_leaf_observation(sources, &control, false);
            let parent = destination_folder(plan.sources(), 0, &control, &mut HashMap::new())
                .unwrap_or_else(|_| panic!("Expected a destination folder"));
            let proposed = plan_one(
                plan.sources(),
                0,
                &control,
                parent,
                false,
                &mut ResidueScan::default(),
            )
            .unwrap_or_else(|_| panic!("Expected a reserved destination"));
            let charge = native_bytes(&proposed.0.native).max(native_bytes(&proposed.1));
            let bound = crate::MAX_COLLECTED_PATH_BYTES;
            plan.path_bytes = bound - charge + extra;
            let admitted = plan.admit_destination(
                0,
                proposed,
                &source_entries,
                &mut Reservations::default(),
                &control,
            );
            if extra == 0 {
                assert!(admitted);
                assert_eq!(plan.reported_path_bytes(), bound);
            } else {
                assert!(!admitted);
                assert_eq!(plan.state(), DestinationPlanState::InputLimitExceeded);
                let error = plan.run_error().unwrap();
                assert_eq!(error.code(), ErrorCode::InputLimitExceeded);
                assert_eq!(error.phase(), ErrorPhase::Admission);
            }
        }
    }

    #[test]
    fn file_reserves_a_parent_and_name_and_missing_output_checks_each_source_key() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("mail.eml");
        let output = root.path().join("mail.attachments-removed.eml");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&output, b"existing").unwrap();
        let request = crate::RunRequest::from_absolute(
            vec![source],
            OutputLocation::BesideSource,
            crate::RunMode::Check,
        )
        .unwrap();
        let control = RunControl::default();
        let mut plan = plan_destinations(
            crate::collect_sources(&request, &control).unwrap(),
            &control,
        );
        let info = plan.records()[0].destination().unwrap();
        let parent = info.closest_parent().unwrap();
        let DestinationObservation::Present(entry) = info.observation() else {
            panic!("expected existing output");
        };
        let mut claims = Reservations::default();
        claims.reserve(0, info, false);
        assert!(
            claims
                .edges
                .contains_key(&(Parent::Bound(entry.identity), OsString::new()))
        );
        let Row::Known { info, .. } = &mut plan.records[0].0 else {
            panic!("Expected a planned destination");
        };
        info.observation = DestinationObservation::Missing;
        let selection = plan.sources.context.as_ref().unwrap();
        let without_alias = SourceReservations {
            identities: HashSet::new(),
            paths: HashMap::new(),
            parent_names: HashMap::new(),
        };
        assert!(!without_alias.aliases(selection, info));
        let with_path = SourceReservations {
            paths: HashMap::from([(
                info.native.is_absolute(),
                HashSet::from([selection.key(&info.native).as_os_str().to_owned()]),
            )]),
            ..without_alias
        };
        assert!(with_path.aliases(selection, info));
        let with_parent_name = SourceReservations {
            paths: HashMap::new(),
            parent_names: HashMap::from([(parent, HashSet::from([info.basename().to_owned()]))]),
            ..with_path
        };
        assert!(with_parent_name.aliases(selection, info));
    }
}
