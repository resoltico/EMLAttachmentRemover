//! Ordered bounded read-only inventory and explicit-output separation.
use crate::fs::{BoundDirectory, EntryKind, FileSignature, Identity};
use crate::{
    COPY_SUFFIX, ErrorCode, ErrorPhase, OperationFailure, OutputLocation, RequestPathError,
    RunControl, RunRequest,
    request::{native_bytes, validate_native_path},
    selection::{SelectionError, WorkingContext, append},
};
use std::{
    borrow::Cow,
    collections::{HashMap, hash_map::RandomState},
    ffi::{OsStr, OsString},
    hash::BuildHasher,
    io,
    path::{Path, PathBuf},
};
mod names;
#[cfg(windows)]
mod wildcard;

/// Maximum complete reported source/destination path charge across a run.
pub const MAX_COLLECTED_PATH_BYTES: usize = 8 * 1024 * 1024;
/// Maximum explicit path arguments or retained file/failure work positions.
pub const MAX_COLLECTED_ITEMS: usize = 32_768;
/// Maximum names examined, including entries excluded from file work.
pub const MAX_DIRECTORY_ENTRIES: usize = 100_000;
/// Maximum directory nesting within a selected root, whose depth is one.
pub const MAX_WALK_DEPTH: usize = 64;

/// A request cannot enter collection; no event or write has started.
#[derive(Debug)]
pub enum InvalidRequest {
    /// The explicit read-only operation requires a read-only request.
    CheckModeRequired,
    /// Pure native representation/resource validation failed.
    Paths(RequestPathError),
    /// The supplied absolute working directory could not bind.
    WorkingDirectory {
        /// Supplied working folder, retained without lossy formatting.
        path: PathBuf,
        /// Actual native cause.
        error: io::Error,
    },
    /// The existing output directory could not bind as an ordinary directory.
    OutputDirectory {
        /// Intended save folder, retained without lossy formatting.
        path: PathBuf,
        /// Actual native cause.
        error: io::Error,
        /// Whether the named entry is a symbolic link or reparse point.
        link: bool,
    },
}
impl InvalidRequest {
    /// Interpret failed run admission with the core's diagnostic vocabulary.
    pub fn into_failure(self) -> OperationFailure {
        match self {
            Self::WorkingDirectory { path, error: e } => OperationFailure::io(
                ErrorCode::BindFailed,
                ErrorPhase::Admission,
                "The working folder could not be opened",
                e,
            )
            .for_working_folder(path),
            Self::OutputDirectory { path, error, link } => {
                #[cfg(windows)]
                if let Some(reason) = error
                    .get_ref()
                    .and_then(|cause| cause.downcast_ref::<crate::fs::PathRefusal>())
                {
                    return OperationFailure::windows_save_folder(*reason, path);
                }
                OperationFailure::io(
                    ErrorCode::BindFailed,
                    ErrorPhase::Admission,
                    "The save folder could not be opened",
                    error,
                )
                .for_output_binding(path, link)
            }
            Self::Paths(e) => OperationFailure::io(
                ErrorCode::InputAdmissionFailed,
                ErrorPhase::Admission,
                "Run request failed path admission",
                io::Error::new(io::ErrorKind::InvalidInput, e),
            ),
            Self::CheckModeRequired => OperationFailure::new(
                ErrorCode::InputAdmissionFailed,
                ErrorPhase::Admission,
                "The read-only operation requires a read-only request",
            ),
        }
    }
}
impl std::fmt::Display for InvalidRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CheckModeRequired => f.write_str("check requires RunMode::Check"),
            Self::Paths(error) => error.fmt(f),
            Self::WorkingDirectory { path, .. } => {
                f.write_str(&crate::catalog::working_folder_unavailable(path))
            }
            Self::OutputDirectory { path, error, link } => {
                #[cfg(windows)]
                if let Some(reason) = error
                    .get_ref()
                    .and_then(|cause| cause.downcast_ref::<crate::fs::PathRefusal>())
                {
                    return f.write_str(&crate::catalog::windows_save_folder_error(path, *reason));
                }
                f.write_str(&crate::catalog::output_binding_error(path, error, *link))
            }
        }
    }
}
impl std::error::Error for InvalidRequest {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::CheckModeRequired => return None,
            Self::Paths(error) => error,
            Self::WorkingDirectory { error, .. } | Self::OutputDirectory { error, .. } => error,
        })
    }
}

/// Actual inventory/separation outcome. Collected is not permission to publish:
/// naming, reservations, source preparation and final bindings remain required.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionState {
    /// Read-only inventory and required output separation completed.
    Collected,
    /// At least one explicit source root could not be ruled out or bound.
    InputAdmissionFailed,
    /// A shared discovery or retained-path resource bound stopped collection.
    InputLimitExceeded,
    /// Cooperative stop left a bounded known prefix; no file processing started.
    Interrupted,
    /// A selected ordinary-directory route reached the output's full identity.
    OutputOverlap,
    /// Required separation or captured-context observations could not complete.
    Unverified,
}
/// Which collection contract produced a retained row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceOrigin {
    /// Explicit file selection or failed explicit-root admission.
    Explicit,
    /// Work or discovery failure below a successfully bound selected directory.
    Walked,
}
/// Ordinary-file metadata or an actual failure retained in discovered order.
#[derive(Clone, Debug)]
pub enum CollectedObservation {
    /// Data remains unopened. Both facts must be revalidated before preparation.
    File {
        /// Inventory signature, excluding access time.
        signature: FileSignature,
        /// Physical parent of the selected entry, including selected file aliases.
        parent: Identity,
    },
    /// Failure provenance is separately retained in SourceOrigin.
    Failed(OperationFailure),
}
/// One immutable bounded work/failure position. Its index is not an emission ordinal.
pub struct CollectedSource<'a> {
    pub(super) root: usize,
    suffix: PathBuf,
    native: Cow<'a, Path>,
    origin: SourceOrigin,
    observation: CollectedObservation,
    pub(super) version_failure: Option<OperationFailure>,
}
impl CollectedSource<'_> {
    /// Explicit selection versus descendant discovery provenance.
    pub fn origin(&self) -> SourceOrigin {
        self.origin
    }
    /// Actual inventory metadata or typed collection failure.
    pub fn observation(&self) -> &CollectedObservation {
        &self.observation
    }
    /// A changed observation of this same entry; the initial signature is retained.
    pub fn version_failure(&self) -> Option<&OperationFailure> {
        self.version_failure.as_ref()
    }
    /// Admitted reported native expression, or intended failed-root input.
    pub fn native_path(&self) -> &Path {
        &self.native
    }
    /// Flat native suffix below its selected directory; empty for explicit roots.
    pub fn relative_path(&self) -> &Path {
        &self.suffix
    }
}
pub(super) enum RootKind {
    RefusedItem(OperationFailure),
    File(FileSignature, Identity),
    Directory(Identity),
    Failed(OperationFailure),
    #[cfg(windows)]
    Pattern,
}
impl RootKind {
    fn path_failure(message: &'static str, error: io::Error) -> Self {
        let refused = definite_path_refusal(&error);
        let failure =
            OperationFailure::io(ErrorCode::ReadFailed, ErrorPhase::Admission, message, error);
        if refused {
            Self::RefusedItem(failure)
        } else {
            Self::Failed(failure)
        }
    }
}

fn definite_path_refusal(error: &io::Error) -> bool {
    #[cfg(windows)]
    if let Some(code) = error.raw_os_error() {
        use windows_sys::Win32::Foundation::{
            ERROR_DIRECTORY, ERROR_FILE_NOT_FOUND, ERROR_INVALID_NAME, ERROR_PATH_NOT_FOUND,
        };
        // A network lookup failure can mean that the whole root is unreachable.
        return matches!(
            code as u32,
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_INVALID_NAME | ERROR_DIRECTORY
        );
    }
    #[cfg(unix)]
    if error.raw_os_error().is_some_and(|code| {
        code == rustix::io::Errno::NAMETOOLONG.raw_os_error()
            || code == rustix::io::Errno::LOOP.raw_os_error()
    }) {
        return true;
    }
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) || (error.raw_os_error().is_none() && error.kind() == io::ErrorKind::InvalidInput)
}
pub(super) struct Root {
    pub(super) request_index: usize,
    pub(super) kind: RootKind,
}
/// Counts of entries skipped while walking directory operands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkippedEntries {
    /// Hidden names excluded from work.
    pub hidden: usize,
    /// Symbolic links and reparse points encountered during the walk.
    pub link: usize,
    /// Observed ordinary walked files with reserved copy suffixes.
    pub reserved_name: usize,
    /// Other non-directory entries without an EML extension.
    pub other_extension: usize,
}
/// Read-only collection observations borrowing the immutable request. Captured
/// filesystem handles remain private and cannot become a frontend write capability.
pub struct CollectedSources<'a> {
    pub(super) request: &'a RunRequest,
    pub(super) context: Option<WorkingContext>,
    pub(super) output: Option<BoundDirectory>,
    pub(super) output_failure: Option<OperationFailure>,
    pub(super) roots: Vec<Root>,
    explicit_basenames: HashMap<usize, OsString>,
    pub(super) items: Vec<CollectedSource<'a>>,
    state: CollectionState,
    complete: bool,
    examined: usize,
    pub(super) skipped: SkippedEntries,
    path_bytes: usize,
    error: Option<OperationFailure>,
    pub(super) observed_identities: std::collections::HashSet<Identity>,
    pub(super) observed_directories: std::collections::HashSet<Identity>,
}
impl<'a> CollectedSources<'a> {
    fn empty(request: &'a RunRequest) -> Self {
        Self {
            request,
            context: None,
            output: None,
            output_failure: None,
            roots: Vec::new(),
            explicit_basenames: HashMap::new(),
            items: Vec::new(),
            state: CollectionState::Collected,
            complete: false,
            examined: 0,
            skipped: SkippedEntries::default(),
            path_bytes: 0,
            error: None,
            observed_identities: std::collections::HashSet::new(),
            observed_directories: std::collections::HashSet::new(),
        }
    }
    pub(super) fn order_for_run(&mut self) {
        self.items
            .sort_by_cached_key(|item| DiscoveryName::new(item.native_path().as_os_str()));
    }
    /// Authoritative outcome; Ok from collect_sources does not imply completion.
    pub fn state(&self) -> CollectionState {
        self.state
    }
    /// Whether the required discovery pass actually completed.
    pub fn collection_complete(&self) -> bool {
        self.complete
    }
    /// Known bounded work/failure positions only, never unexpanded folder contents.
    pub fn items(&self) -> &[CollectedSource<'_>] {
        &self.items
    }
    pub(super) fn source_basename(&self, index: usize) -> Option<&OsStr> {
        let item = &self.items[index];
        self.explicit_basenames
            .get(&item.root)
            .map(OsString::as_os_str)
            .or_else(|| item.native_path().file_name())
    }

    /// Raw explicit argument index for an existing retained work position.
    pub fn request_index(&self, index: usize) -> Option<usize> {
        self.items
            .get(index)
            .map(|item| self.roots[item.root].request_index)
    }
    /// Original request-derived display expression; never use it for native I/O.
    pub fn display_path(&self, index: usize) -> Option<Cow<'_, Path>> {
        let item = self.items.get(index)?;
        let root = &self.request.paths[self.roots[item.root].request_index];
        Some(if item.suffix.as_os_str().is_empty() {
            Cow::Borrowed(root)
        } else {
            Cow::Owned(append(self.suffix_base(item.root), &item.suffix))
        })
    }
    fn suffix_base(&self, root: usize) -> &'a Path {
        let expression = &self.request.paths[self.roots[root].request_index];
        #[cfg(windows)]
        if wildcard::pattern(expression).is_some() {
            return wildcard::parent(expression);
        }
        expression
    }

    pub(super) fn follows_source_leaf(&self, item: &CollectedSource<'_>) -> bool {
        #[cfg(windows)]
        if !item.suffix.as_os_str().is_empty()
            && wildcard::pattern(self.expression_for_item(item)).is_some()
        {
            return false;
        }
        item.origin == SourceOrigin::Explicit
    }

    #[cfg(windows)]
    fn expression_for_item(&self, item: &CollectedSource<'_>) -> &Path {
        &self.request.paths[self.roots[item.root].request_index]
    }
    /// Counts of entries skipped while walking directory operands.
    pub fn skipped(&self) -> SkippedEntries {
        self.skipped
    }
    /// Names actually examined, including skipped/qualification names.
    pub fn examined_entries(&self) -> usize {
        self.examined
    }
    /// Full logical source path charge so far; planning must also admit destinations.
    pub fn source_path_bytes(&self) -> usize {
        self.path_bytes
    }
    /// Aggregate failure, separate from per-position observations and stop.
    pub fn run_error(&self) -> Option<&OperationFailure> {
        self.error.as_ref()
    }
}

/// Collect in request-order/native-name DFS without reading message bodies or
/// creating/synchronizing entries. Explicit output also requires a complete
/// unfiltered ordinary-directory separation pass. Final planning and all write
/// capabilities remain separate; no CLI/JSON/signal/global-cwd state is consulted.
pub fn collect_sources<'a>(
    request: &'a RunRequest,
    control: &RunControl,
) -> Result<CollectedSources<'a>, InvalidRequest> {
    collect(request, control, false)
}

/// Strictly inspect whether the captured output is currently available.
/// A dry-run inventory may still proceed with an unavailable-folder fact.
/// This is an early diagnostic only: collection and publication must bind again.
/// It neither walks sources nor creates a destination. Call outside a UI thread.
pub fn check_output_location(request: &RunRequest) -> Result<(), InvalidRequest> {
    request
        .validate_path_limits()
        .map_err(InvalidRequest::Paths)?;
    if matches!(request.output, OutputLocation::BesideSource) {
        return Ok(());
    }
    let context = WorkingContext::capture(&request.working_directory).map_err(|error| {
        InvalidRequest::WorkingDirectory {
            path: request.working_directory.clone(),
            error,
        }
    })?;
    bind_output(request, &context).map(|_| ())
}

fn bind_output(
    request: &RunRequest,
    context: &WorkingContext,
) -> Result<Option<BoundDirectory>, InvalidRequest> {
    let OutputLocation::Directory(path) = &request.output else {
        return Ok(None);
    };
    let invalid = |error, link| InvalidRequest::OutputDirectory {
        path: path.clone(),
        error,
        link,
    };
    let entry = context
        .observe_unfollowed(path)
        .map_err(|error| invalid(selection_io(error), false))?;
    let link = matches!(entry.kind, EntryKind::Symlink | EntryKind::Reparse);
    let observed = if link {
        context
            .observe(path)
            .map_err(|error| invalid(selection_io(error), link))?
    } else {
        entry
    };
    if observed.kind != EntryKind::Directory {
        return Err(invalid(io::ErrorKind::NotADirectory.into(), link));
    }
    let directory = context
        .directory(path)
        .map_err(|error| invalid(selection_io(error), link))?;
    if directory.identity() != observed.identity {
        return Err(invalid(
            io::Error::new(io::ErrorKind::InvalidData, "Output root identity changed"),
            link,
        ));
    }
    Ok(Some(directory))
}
pub(super) fn collect<'a>(
    request: &'a RunRequest,
    control: &RunControl,
    preview_missing_output: bool,
) -> Result<CollectedSources<'a>, InvalidRequest> {
    let random = RandomState::new();
    collect_with_selection(
        request,
        control,
        preview_missing_output,
        false,
        None,
        move |path| random.hash_one(path),
    )
}

pub(super) fn collect_continuation<'a>(
    request: &'a RunRequest,
    control: &RunControl,
    published_copies: &crate::published_copies::PublishedCopies,
) -> Result<CollectedSources<'a>, InvalidRequest> {
    let random = RandomState::new();
    collect_with_selection(
        request,
        control,
        false,
        false,
        Some(published_copies),
        move |path| random.hash_one(path),
    )
}

#[cfg(windows)]
pub(super) fn collect_patterns<'a>(
    request: &'a RunRequest,
    control: &RunControl,
) -> Result<CollectedSources<'a>, InvalidRequest> {
    let random = RandomState::new();
    collect_with_selection(request, control, false, true, None, move |path| {
        random.hash_one(path)
    })
}

#[cfg(test)]
fn collect_with_hash<'a>(
    request: &'a RunRequest,
    control: &RunControl,
    preview_missing_output: bool,
    hash: impl Fn(&OsStr) -> u64,
) -> Result<CollectedSources<'a>, InvalidRequest> {
    collect_with_selection(request, control, preview_missing_output, false, None, hash)
}

fn collect_with_selection<'a>(
    request: &'a RunRequest,
    control: &RunControl,
    preview_missing_output: bool,
    expand_patterns: bool,
    published_copies: Option<&crate::published_copies::PublishedCopies>,
    hash: impl Fn(&OsStr) -> u64,
) -> Result<CollectedSources<'a>, InvalidRequest> {
    request
        .validate_path_limits()
        .map_err(InvalidRequest::Paths)?;
    let empty = CollectedSources::empty(request);
    let mut collector = Collector {
        result: empty,
        control,
        published_copies,
        hash,
        entries: HashMap::new(),
        unknown: false,
        selected_walks: HashMap::new(),
        #[cfg(target_os = "macos")]
        apfs_walks: HashMap::new(),
        separation: Separation::default(),
    };
    if !collector.checkpoint() {
        return Ok(collector.result);
    }
    let context = WorkingContext::capture(&request.working_directory).map_err(|error| {
        InvalidRequest::WorkingDirectory {
            path: request.working_directory.clone(),
            error,
        }
    })?;
    match bind_output(request, &context) {
        Ok(output) => collector.result.output = output,
        Err(error)
            if preview_missing_output
                && matches!(
                    &error,
                    InvalidRequest::OutputDirectory { error, link: false, .. }
                        if error.kind() == io::ErrorKind::NotFound
                ) =>
        {
            collector.result.output_failure = Some(error.into_failure());
        }
        Err(error) => return Err(error),
    }
    collector.result.context = Some(context);
    if !collector.bind_roots(expand_patterns) {
        return Ok(collector.result);
    }
    if !collector.root_failed() && collector.check_output_ancestry() {
        return Ok(collector.result);
    }
    collector.collect_explicit_names();
    let mut failed = collector.root_failed();
    for root in 0..collector.result.roots.len() {
        let RootKind::Directory(identity) = collector.result.roots[root].kind else {
            continue;
        };
        let expression = collector.expression(root);
        if let Some(key) = collector.context().traversal_key(expression, Path::new("")) {
            let slot = usize::from(expression.is_relative());
            let earlier = collector
                .selected_walks
                .get(&(key.clone(), identity))
                .and_then(|roots| roots[slot]);
            if earlier.is_none_or(|earlier| {
                expression.as_os_str() < collector.expression(earlier).as_os_str()
            }) {
                collector.selected_walks.entry((key, identity)).or_default()[slot] = Some(root);
            }
        }
    }
    for root in 0..collector.result.roots.len() {
        if !collector.checkpoint() {
            break;
        }
        match &collector.result.roots[root].kind {
            RootKind::File(signature, parent) => {
                let observation = CollectedObservation::File {
                    signature: *signature,
                    parent: *parent,
                };
                collector.push(root, PathBuf::new(), SourceOrigin::Explicit, observation);
            }
            RootKind::Failed(error) | RootKind::RefusedItem(error) => {
                let error = error.clone();
                collector.push(
                    root,
                    PathBuf::new(),
                    SourceOrigin::Explicit,
                    CollectedObservation::Failed(error),
                );
            }
            RootKind::Directory(expected) if !failed => {
                let expected = *expected;
                let expression = collector.expression(root);
                match collector.context().directory(expression) {
                    Ok(directory) if directory.identity() == expected => {
                        if collector.preferred_walk(root, &directory) == root {
                            collector.walk(root, directory, PathBuf::new(), true, 1);
                        }
                    }
                    Ok(_) => collector.fail_root(
                        root,
                        OperationFailure::new(
                            ErrorCode::SourceChanged,
                            ErrorPhase::Collection,
                            "Selected directory changed before walking",
                        ),
                    ),
                    Err(error) => {
                        collector.fail_root(root, selection_failure(ErrorPhase::Collection, error))
                    }
                }
                failed = matches!(collector.result.roots[root].kind, RootKind::Failed(_));
            }
            RootKind::Directory(_) => {}
            #[cfg(windows)]
            RootKind::Pattern => {}
        }
        if !collector.active() {
            break;
        }
    }
    collector.finish_admission();
    collector.qualify_hidden_routes();
    collector.checkpoint();
    Ok(collector.result)
}
pub(super) fn output_overlap(output: &OutputLocation) -> OperationFailure {
    let OutputLocation::Directory(path) = output else {
        unreachable!("explicit output")
    };
    OperationFailure::new(
        ErrorCode::OutputOverlap,
        ErrorPhase::Admission,
        "Output directory is reachable below a selected directory",
    )
    .for_save_folder(path.clone())
}

pub(super) fn output_separation_error(
    output: &OutputLocation,
    error: io::Error,
) -> OperationFailure {
    let OutputLocation::Directory(path) = output else {
        unreachable!("explicit output")
    };
    OperationFailure::io(
        ErrorCode::OutputSeparationUnverified,
        ErrorPhase::Admission,
        "Save-folder ancestry could not be verified",
        error,
    )
    .for_save_folder(path.clone())
}

fn selection_io(error: SelectionError) -> io::Error {
    match error {
        SelectionError::Io(error) => error,
    }
}
fn selection_failure(phase: ErrorPhase, error: SelectionError) -> OperationFailure {
    match error {
        SelectionError::Io(error) => OperationFailure::io(
            ErrorCode::ReadFailed,
            phase,
            "Selected path could not be inspected or opened",
            error,
        ),
    }
}
#[derive(PartialEq, Eq)]
struct SourceEntryKey {
    parent: Identity,
    basename: OsString,
}
struct EntryOccurrence {
    key: SourceEntryKey,
    index: usize,
    signature: FileSignature,
}
struct HiddenRoute {
    root: usize,
    suffix: PathBuf,
    depth: usize,
    identity: Identity,
}

#[derive(Default)]
struct Separation {
    ancestors: std::collections::HashSet<Identity>,
    pending: Vec<HiddenRoute>,
    path_bytes: usize,
    examined: usize,
    qualifying: bool,
}

struct Collector<'a, 'c, F> {
    result: CollectedSources<'a>,
    control: &'c RunControl,
    published_copies: Option<&'c crate::published_copies::PublishedCopies>,
    hash: F,
    entries: HashMap<u64, Vec<EntryOccurrence>>,
    unknown: bool,
    selected_walks: HashMap<(PathBuf, Identity), [Option<usize>; 2]>,
    #[cfg(target_os = "macos")]
    apfs_walks: HashMap<Identity, HashMap<crate::fs::ApfsWalkKey, usize>>,
    separation: Separation,
}
impl<'a, F: Fn(&OsStr) -> u64> Collector<'a, '_, F> {
    fn finish_admission(&mut self) {
        if self.active()
            && let Some(root) = self
                .result
                .roots
                .iter()
                .find(|r| matches!(r.kind, RootKind::Failed(_)))
        {
            let path = self.result.request.paths[root.request_index].clone();
            self.block(
                CollectionState::InputAdmissionFailed,
                OperationFailure::new(
                    ErrorCode::InputAdmissionFailed,
                    ErrorPhase::Admission,
                    "At least one explicit source root could not bind",
                )
                .at_discovery(path),
            );
        } else if self.active() {
            self.result.complete = !self.unknown;
            match self.context().check_working_address() {
                Ok(true) => {}
                Ok(false) => self.block(
                    CollectionState::Unverified,
                    OperationFailure::new(
                        ErrorCode::BindFailed,
                        ErrorPhase::Admission,
                        "Captured working-directory address changed",
                    ),
                ),
                Err(error) => self.unverified(
                    "Captured working-directory address could not be verified",
                    error,
                ),
            }
        }
    }
    fn context(&self) -> &WorkingContext {
        self.result
            .context
            .as_ref()
            .expect("context captured before native selection")
    }
    fn expression(&self, root: usize) -> &'a Path {
        &self.result.request.paths[self.result.roots[root].request_index]
    }
    fn active(&self) -> bool {
        self.result.state == CollectionState::Collected
    }
    fn checkpoint(&mut self) -> bool {
        if self.control.is_stopped() {
            self.result.state = CollectionState::Interrupted;
            return false;
        }
        self.active()
    }
    fn block(&mut self, state: CollectionState, error: OperationFailure) {
        self.result.state = state;
        self.result.error = Some(error);
        if matches!(
            state,
            CollectionState::InputAdmissionFailed | CollectionState::InputLimitExceeded
        ) {
            self.result.complete = false;
        }
    }
    fn limit(&mut self, detail: &'static str) {
        self.result.complete = false;
        self.block(
            CollectionState::InputLimitExceeded,
            OperationFailure::new(
                ErrorCode::InputLimitExceeded,
                ErrorPhase::Collection,
                detail,
            ),
        );
    }
    fn unverified(&mut self, detail: &'static str, error: io::Error) {
        let failure =
            OperationFailure::io(ErrorCode::BindFailed, ErrorPhase::Admission, detail, error);
        self.block(CollectionState::Unverified, failure);
    }
    fn block_observed_overlap(&mut self, identity: Identity) -> bool {
        if self.result.output.is_none() {
            return false;
        }
        self.result.observed_directories.insert(identity);
        if !self.separation.ancestors.contains(&identity) {
            return false;
        }
        self.block(
            CollectionState::OutputOverlap,
            output_overlap(&self.result.request.output),
        );
        true
    }

    fn check_output_ancestry(&mut self) -> bool {
        let Some(output) = self.result.output.as_ref() else {
            return false;
        };
        let ancestors = output.ancestry(|| {
            if self.control.is_stopped() {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(())
            }
        });
        if !self.checkpoint() {
            return true;
        }
        match ancestors {
            Ok(ancestors) => self.separation.ancestors.extend(ancestors),
            Err(error) => {
                self.block(
                    CollectionState::Unverified,
                    output_separation_error(&self.result.request.output, error),
                );
                return true;
            }
        }
        for index in 0..self.result.roots.len() {
            if let RootKind::Directory(identity) = self.result.roots[index].kind
                && self.block_observed_overlap(identity)
            {
                return true;
            }
        }
        false
    }

    fn root_failed(&self) -> bool {
        self.result
            .roots
            .iter()
            .any(|root| matches!(root.kind, RootKind::Failed(_)))
    }
    fn bind_roots(&mut self, expand_patterns: bool) -> bool {
        #[cfg(not(windows))]
        let _ = expand_patterns;
        let mut seen: HashMap<u64, Vec<usize>> = HashMap::new();
        #[cfg(windows)]
        let mut rejected = std::collections::HashSet::new();
        #[cfg(windows)]
        let mut patterns = wildcard::PatternSelections::default();
        'arguments: for request_index in 0..self.result.request.paths.len() {
            if !self.checkpoint() {
                return false;
            }
            let expression = &self.result.request.paths[request_index];
            #[cfg(windows)]
            if expand_patterns && let Some(pattern) = wildcard::pattern(expression) {
                self.bind_pattern(request_index, pattern, &mut patterns);
                continue;
            }
            let operand = self.context().operand(expression, Path::new(""));
            #[cfg(windows)]
            if repeated_rejected_operand(&operand, expression, &mut rejected) {
                continue;
            }
            let mut key_hash = None;
            if let Ok(native) = &operand {
                let key = self.context().key(native);
                let hash = (self.hash)(key.as_os_str());
                key_hash = Some(hash);
                for &old in seen.get(&hash).into_iter().flatten() {
                    if self.control.is_stopped() {
                        self.checkpoint();
                        return false;
                    }
                    // Equality is optional: inability to rebuild an older
                    // candidate means bind/traverse this root independently,
                    // not a fabricated failure of this usable selection.
                    if let Ok(previous) = self
                        .context()
                        .operand(&self.result.request.paths[old], Path::new(""))
                    {
                        // A cross-anchor route can expose a different mounted
                        // view even with the same directory identity. Bind
                        // and walk both; only observed leaf work may coalesce.
                        if previous.is_absolute() == native.is_absolute()
                            && self.context().same_spelling(&previous, native)
                        {
                            continue 'arguments;
                        }
                    }
                }
            }
            #[cfg(target_os = "macos")]
            let mut apfs_route = None;
            let kind = (|| -> Result<RootKind, OperationFailure> {
                let native = match operand {
                    Ok(path) => path,
                    Err(error) => {
                        #[cfg(windows)]
                        if let Some(reason) = error
                            .get_ref()
                            .and_then(|e| e.downcast_ref::<crate::fs::PathRefusal>())
                        {
                            return Ok(RootKind::RefusedItem(OperationFailure::windows_path(
                                *reason,
                            )));
                        }
                        return Ok(RootKind::path_failure(
                            "Selected expression could not be admitted",
                            error,
                        ));
                    }
                };
                let observed = match self.context().inspect_operand(&native) {
                    Ok(entry) => entry,
                    Err(crate::fs::InspectionFailure::Unknown(error)) => {
                        return Ok(RootKind::path_failure(
                            "Selected path could not be inspected or opened",
                            error,
                        ));
                    }
                    Err(crate::fs::InspectionFailure::Leaf { error, .. }) => {
                        return Ok(RootKind::RefusedItem(selection_failure(
                            ErrorPhase::Admission,
                            error.into(),
                        )));
                    }
                };
                match observed.kind {
                    EntryKind::File => {
                        let parent = match self.context().parent_identity(&native) {
                            Ok(parent) => parent,
                            Err(error) => {
                                return Ok(RootKind::RefusedItem(selection_failure(
                                    ErrorPhase::Admission,
                                    error,
                                )));
                            }
                        };
                        Ok(RootKind::File(
                            observed.file.expect("ordinary observation has signature"),
                            parent,
                        ))
                    }
                    EntryKind::Directory => {
                        let directory = self
                            .context()
                            .directory(expression)
                            .map_err(|error| selection_failure(ErrorPhase::Admission, error))?;
                        if directory.identity() != observed.identity {
                            return Err(OperationFailure::new(
                                ErrorCode::SourceChanged,
                                ErrorPhase::Admission,
                                "Selected root identity changed",
                            ));
                        }
                        #[cfg(target_os = "macos")]
                        {
                            apfs_route = self.context().apfs_traversal_key(&directory);
                        }
                        Ok(RootKind::Directory(observed.identity))
                    }
                    _ => Ok(RootKind::RefusedItem(OperationFailure::new(
                        ErrorCode::SourceNotRegular,
                        ErrorPhase::Admission,
                        "Explicit selection is not an ordinary file or directory",
                    ))),
                }
            })();
            if !self.checkpoint() {
                return false;
            }
            if let Some(hash) = key_hash {
                seen.entry(hash).or_default().push(request_index);
            }
            let kind = match kind {
                Ok(kind) => kind,
                Err(error) => RootKind::Failed(error),
            };
            #[cfg(target_os = "macos")]
            if let (RootKind::Directory(id), Some(route)) = (&kind, apfs_route) {
                let roots = self.apfs_walks.entry(*id).or_default();
                let existing = roots.get(&route).map(|&index| {
                    &self.result.request.paths[self.result.roots[index].request_index]
                });
                if existing.is_none_or(|old| {
                    (expression.is_relative(), expression.as_os_str())
                        < (old.is_relative(), old.as_os_str())
                }) {
                    roots.insert(route, self.result.roots.len());
                }
            }
            self.result.roots.push(Root {
                request_index,
                kind,
            });
        }
        true
    }
    fn fail_root(&mut self, root: usize, error: OperationFailure) {
        self.result.roots[root].kind = RootKind::Failed(error.clone());
        self.push(
            root,
            PathBuf::new(),
            SourceOrigin::Explicit,
            CollectedObservation::Failed(error),
        );
    }
    #[cfg(windows)]
    fn windows_reported_operand(
        &mut self,
        root: usize,
        suffix: &Path,
        origin: SourceOrigin,
        observation: &CollectedObservation,
    ) -> Option<(PathBuf, usize)> {
        let expression = if suffix.as_os_str().is_empty() {
            self.expression(root)
        } else {
            self.result.suffix_base(root)
        };
        let native = match self.context().operand(expression, suffix) {
            Ok(path) => path,
            Err(_)
                if origin == SourceOrigin::Explicit
                    && matches!(observation, CollectedObservation::Failed(_)) =>
            {
                expression.to_owned()
            }
            Err(error) => {
                self.unverified(
                    "Discovered native expression could not be represented",
                    error,
                );
                return None;
            }
        };
        let bytes = native_bytes(&native);
        if bytes > crate::request::path_units_to_windows_bytes(crate::MAX_PATH_UNITS) {
            self.limit("Reported native path exceeds the native unit bound");
            return None;
        }
        Some((native, bytes))
    }

    fn push(
        &mut self,
        root: usize,
        suffix: PathBuf,
        origin: SourceOrigin,
        observation: CollectedObservation,
    ) {
        if !self.checkpoint() {
            return;
        }
        let expression = if suffix.as_os_str().is_empty() {
            self.expression(root)
        } else {
            self.result.suffix_base(root)
        };
        let display = append(expression, &suffix);
        let Ok(display_size) = validate_native_path(&display) else {
            self.limit("Discovered path exceeds native spelling bounds");
            return;
        };
        #[cfg(unix)]
        let (native, native_size) = (display, display_size);
        #[cfg(windows)]
        let Some((native, native_size)) =
            self.windows_reported_operand(root, &suffix, origin, &observation)
        else {
            return;
        };
        let expression = self.expression(root);
        // Entry equivalence requires the actual parent and exact native basename;
        // file identity alone must not merge distinct hard-link names.
        let binding = match &observation {
            CollectedObservation::File { signature, parent } => {
                self.result.observed_identities.insert(signature.identity);
                native.file_name().map(|name| {
                    (
                        SourceEntryKey {
                            parent: *parent,
                            basename: entry_basename(origin, name, || {
                                self.result.explicit_basenames.get(&root).cloned()
                            }),
                        },
                        *signature,
                    )
                })
            }
            _ => None,
        };
        let hash = (self.hash)(
            binding
                .as_ref()
                .map(|(key, _)| key.basename.as_os_str())
                .unwrap_or_else(|| native.file_name().unwrap_or(native.as_os_str())),
        );
        if !self.checkpoint() {
            return;
        }
        let mut replace = None;
        if let Some((key, signature)) = &binding
            && let Some(previous) = self
                .entries
                .get(&hash)
                .into_iter()
                .flatten()
                .find(|previous| previous.key == *key)
        {
            let (old, previous_signature) = (previous.index, previous.signature);
            if *signature != previous_signature {
                self.result.items[old].version_failure = Some(OperationFailure::new(
                    ErrorCode::SourceChanged,
                    ErrorPhase::Collection,
                    "The same source entry changed between selection observations",
                ));
                return;
            }
            let previous = &self.result.items[old];
            if previous.version_failure.is_some()
                || matches!(previous.observation, CollectedObservation::Failed(_))
            {
                return;
            }
            let previous_root = self.expression(previous.root);
            let precedence = |origin, suffix: &Path, native: &Path, selected: &Path| {
                (
                    origin != SourceOrigin::Explicit,
                    if origin == SourceOrigin::Walked {
                        suffix.components().count()
                    } else {
                        0
                    },
                    native_order_key(
                        if native.is_absolute() {
                            native.to_path_buf()
                        } else {
                            append(&self.result.request.working_directory, native)
                        }
                        .as_os_str(),
                    ),
                    native_order_key(selected.as_os_str()),
                    native_order_key(suffix.as_os_str()),
                )
            };
            if precedence(origin, &suffix, &native, expression)
                >= precedence(
                    previous.origin,
                    &previous.suffix,
                    &previous.native,
                    previous_root,
                )
            {
                return;
            }
            replace = Some(old);
        }
        if replace.is_none() && self.result.items.len() == MAX_COLLECTED_ITEMS {
            self.block(
                CollectionState::InputLimitExceeded,
                OperationFailure::item_limit(),
            );
            return;
        }
        let prior_charge = replace.map_or(0, |old| {
            native_bytes(&self.result.items[old].native)
                .max(native_bytes(&self.result.display_path(old).unwrap()))
        });
        let Some(total) = path_total(
            self.result.path_bytes - prior_charge,
            display_size,
            native_size,
        ) else {
            self.limit("Collected source paths exceed the report budget");
            return;
        };
        if !self.checkpoint() {
            return;
        }
        #[cfg(unix)]
        let native = if suffix.as_os_str().is_empty() {
            Cow::Borrowed(expression)
        } else {
            Cow::Owned(native)
        };
        #[cfg(windows)]
        let native = borrow_original_windows_operand(expression, &suffix, native);
        let index = replace.unwrap_or(self.result.items.len());
        let item = CollectedSource {
            root,
            suffix,
            native,
            origin,
            observation,
            version_failure: None,
        };
        if replace.is_some() {
            self.result.items[index] = item;
        } else {
            self.result.items.push(item);
        }
        self.result.path_bytes = total;
        if let Some((key, signature)) = binding {
            let bucket = self.entries.entry(hash).or_default();
            if let Some(previous) = bucket.iter_mut().find(|previous| previous.key == key) {
                *previous = EntryOccurrence {
                    key,
                    index,
                    signature,
                };
            } else {
                bucket.push(EntryOccurrence {
                    key,
                    index,
                    signature,
                });
            }
        }
    }
}
#[cfg(windows)]
fn repeated_rejected_operand<'a>(
    operand: &io::Result<PathBuf>,
    expression: &'a Path,
    rejected: &mut std::collections::HashSet<&'a OsStr>,
) -> bool {
    operand.is_err() && !rejected.insert(expression.as_os_str())
}
#[cfg(windows)]
fn borrow_original_windows_operand<'a>(
    expression: &'a Path,
    suffix: &Path,
    native: PathBuf,
) -> Cow<'a, Path> {
    if suffix.as_os_str().is_empty() && native.as_os_str() == expression.as_os_str() {
        Cow::Borrowed(expression)
    } else {
        Cow::Owned(native)
    }
}
fn entry_basename(
    origin: SourceOrigin,
    name: &OsStr,
    observed_name: impl FnOnce() -> Option<OsString>,
) -> OsString {
    if origin == SourceOrigin::Explicit
        && let Some(observed_name) = observed_name()
    {
        return observed_name;
    }
    name.to_owned()
}
pub(super) fn path_total(current: usize, display: usize, native: usize) -> Option<usize> {
    current
        .checked_add(display.max(native))
        .filter(|total| *total <= MAX_COLLECTED_PATH_BYTES)
}
pub(super) fn native_order_key(name: &OsStr) -> Vec<u32> {
    #[cfg(unix)]
    {
        name.as_encoded_bytes()
            .iter()
            .map(|byte| u32::from(*byte))
            .collect()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        name.encode_wide().map(u32::from).collect()
    }
}
fn eml_name(name: &OsStr) -> bool {
    ascii_suffix(name, b".eml")
}
fn reserved_copy_name(name: &OsStr) -> bool {
    ascii_suffix(name, COPY_SUFFIX.as_bytes()) || ascii_suffix(name, b".no-attachments.eml")
}
fn ascii_suffix(name: &OsStr, suffix: &[u8]) -> bool {
    let bytes = name.as_encoded_bytes();
    bytes
        .get(bytes.len().saturating_sub(suffix.len())..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}
#[derive(Eq, PartialEq)]
pub(super) struct DiscoveryName {
    folded: Vec<u32>,
    native: Vec<u32>,
}

impl DiscoveryName {
    pub(super) fn new(name: &OsStr) -> Self {
        let mut folded = Vec::new();
        for chunk in name.as_encoded_bytes().utf8_chunks() {
            folded.extend(
                chunk
                    .valid()
                    .chars()
                    .flat_map(char::to_lowercase)
                    .map(u32::from),
            );
            // Preserve ill-formed native units without conflating them with Unicode.
            folded.extend(
                chunk
                    .invalid()
                    .iter()
                    .map(|&byte| 0x11_0000 + u32::from(byte)),
            );
        }
        Self {
            folded,
            native: native_order_key(name),
        }
    }
}
impl Ord for DiscoveryName {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        native_order(&self.folded, &other.folded).then_with(|| self.native.cmp(&other.native))
    }
}
impl PartialOrd for DiscoveryName {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn native_order(mut a: &[u32], mut b: &[u32]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn digit(unit: &u32) -> bool {
        (u32::from(b'0')..=u32::from(b'9')).contains(unit)
    }
    while let (Some(left), Some(right)) = (a.first(), b.first()) {
        if digit(left) && digit(right) {
            let (left_digits, right_digits) = (
                a.iter().take_while(|unit| digit(unit)).count(),
                b.iter().take_while(|unit| digit(unit)).count(),
            );
            let (left_run, right_run);
            (left_run, a) = a.split_at(left_digits);
            (right_run, b) = b.split_at(right_digits);
            let left_value = &left_run[left_run
                .iter()
                .take_while(|&&unit| unit == u32::from(b'0'))
                .count()..];
            let right_value = &right_run[right_run
                .iter()
                .take_while(|&&unit| unit == u32::from(b'0'))
                .count()..];
            let order = left_value
                .len()
                .cmp(&right_value.len())
                .then_with(|| left_value.cmp(right_value))
                .then_with(|| left_run.len().cmp(&right_run.len()));
            if order != Ordering::Equal {
                return order;
            }
        } else {
            let order = left.cmp(right);
            if order != Ordering::Equal {
                return order;
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests;
mod traversal;
