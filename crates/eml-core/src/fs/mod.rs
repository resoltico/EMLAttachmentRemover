//! Held filesystem objects and no-replace publication under the documented threat model.
mod observation;
mod receipts;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Win32 handle APIs require a bounded native boundary"
)]
mod windows;
pub use observation::{BoundFileError, EntryKind, EntryObservation, FileSignature};
pub use receipts::{
    PublicationState, StageFailure, StageOperation, SyncMethod, SyncReceipt, SyncState,
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
#[cfg(unix)]
use unix as backend;
#[cfg(windows)]
use windows as backend;
#[cfg(windows)]
pub use windows::path::{PathContext, validate_component};
#[cfg(windows)]
pub(crate) use windows::path::{PathRefusal, reserved};

// Staging writes and verification use the same work bound between checkpoints.
const STAGING_BLOCK_BYTES: usize = 64 * 1024;

#[cfg(windows)]
pub(crate) fn rename_status(error: &io::Error) -> Option<(i32, u32)> {
    backend::rename_status(error)
}

/// A signature failure after qualification cannot hide a directory edge.
pub(crate) enum InspectionFailure {
    Unknown(io::Error),
    Leaf { error: io::Error, hidden: bool },
}
impl From<io::Error> for InspectionFailure {
    fn from(error: io::Error) -> Self {
        Self::Unknown(error)
    }
}
impl InspectionFailure {
    fn error(self) -> io::Error {
        match self {
            Self::Unknown(error) | Self::Leaf { error, .. } => error,
        }
    }
}

/// Native object identity, independent of its pathname.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Identity {
    /// POSIX device and inode.
    Posix {
        /// Device identifier.
        device: u64,
        /// Inode number.
        inode: u64,
    },
    /// Windows volume and full file identifier.
    Windows {
        /// Volume serial.
        volume: u64,
        /// File identifier.
        file: [u8; 16],
    },
    /// A native local FAT32 or exFAT directory-entry index.
    WindowsFat {
        /// Local volume GUID, as returned for the held handle.
        volume: u128,
        /// Native index at the time of observation.
        index: u64,
    },
}

/// Identity domain for per-filesystem capability observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FilesystemIdentity {
    Posix(u64),
    Windows(u64),
    WindowsFat(u128),
}
impl Identity {
    pub(crate) fn filesystem(self) -> FilesystemIdentity {
        match self {
            Self::Posix { device, .. } => FilesystemIdentity::Posix(device),
            Self::Windows { volume, .. } => FilesystemIdentity::Windows(volume),
            Self::WindowsFat { volume, .. } => FilesystemIdentity::WindowsFat(volume),
        }
    }
}

/// Equality evidence for names which had no directory entry to identify.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NameComparison {
    Exact,
    #[cfg(target_os = "linux")]
    AsciiInsensitive,
    #[cfg(windows)]
    WindowsInsensitive,
    #[cfg(target_os = "macos")]
    Apfs {
        case_sensitive: bool,
    },
}
impl NameComparison {
    /// Equal keys reserve the same name. When no folding rule is available,
    /// exact spelling is the only equivalence the planner can use.
    pub(crate) fn key(self, name: &OsStr) -> OsString {
        match self {
            Self::Exact => name.to_owned(),
            #[cfg(target_os = "linux")]
            Self::AsciiInsensitive => name.to_ascii_lowercase(),
            #[cfg(windows)]
            Self::WindowsInsensitive => backend::name_key(name),
            #[cfg(target_os = "macos")]
            Self::Apfs { case_sensitive } => {
                backend::apfs_name_key(name, case_sensitive).unwrap_or_else(|| name.to_owned())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublicationCapability {
    Supported,
    Unsupported,
    ReadOnly,
    Denied,
    #[cfg(target_os = "macos")]
    Indeterminate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryToCreate {
    File,
    Directory,
}

impl PublicationCapability {
    fn from_rename_support(supported: bool) -> Self {
        if supported {
            Self::Supported
        } else {
            Self::Unsupported
        }
    }
    fn from_access(result: io::Result<()>) -> io::Result<Self> {
        match result {
            Ok(()) => Ok(Self::Supported),
            Err(error) if error.kind() == io::ErrorKind::ReadOnlyFilesystem => Ok(Self::ReadOnly),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(Self::Denied),
            Err(error) => Err(error),
        }
    }
}
/// Result of removing resources created by this operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupReceipt {
    /// Observed cleanup state.
    pub state: CleanupState,
    /// Remaining owned basename, when known.
    pub residual_name: Option<OsString>,
    /// Native cleanup failure.
    pub native_code: Option<i64>,
}
impl CleanupReceipt {
    /// Cleanup is qualified only when no resource or native failure remains.
    pub fn succeeded(&self) -> bool {
        matches!(self.state, CleanupState::NotNeeded | CleanupState::Complete)
            && self.residual_name.is_none()
            && self.native_code.is_none()
    }
}
/// Cleanup is explicit; an unknown result is never success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupState {
    /// No resource needed cleanup.
    NotNeeded,
    /// Owned resource was removed.
    Complete,
    /// A known owned resource remains.
    Residual,
    /// Cleanup could not be confirmed.
    Unknown,
}
fn cleanup_state(state: CleanupState) -> CleanupReceipt {
    CleanupReceipt {
        state,
        residual_name: None,
        native_code: None,
    }
}
/// Failed creation with an independently observed cleanup result.
#[derive(Debug)]
pub struct CreationFailure {
    /// Primary failure.
    pub error: io::Error,
    /// Owned-resource cleanup.
    pub cleanup: CleanupReceipt,
}
impl CreationFailure {
    /// A definite occupied name without an unresolved owned resource.
    pub fn is_name_collision(&self) -> bool {
        self.error.kind() == io::ErrorKind::AlreadyExists
            && matches!(
                self.cleanup.state,
                CleanupState::NotNeeded | CleanupState::Complete
            )
    }
}
impl std::fmt::Display for CreationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}; cleanup {:?}", self.error, self.cleanup.state)
    }
}
impl std::error::Error for CreationFailure {}

#[cfg(target_os = "macos")]
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct ApfsWalkKey {
    pub(crate) path: PathBuf,
    pub(crate) mount: [i32; 2],
}

/// One held directory and the requested address used to reach it.
#[derive(Clone)]
pub struct BoundDirectory {
    inner: Arc<backend::Directory>,
    path: PathBuf,
    identity: Identity,
}
impl BoundDirectory {
    fn bind(path: PathBuf, parent: Option<&Self>, follow: bool) -> io::Result<Self> {
        let inner = backend::open_directory(parent.map(|p| &*p.inner), &path, follow)?;
        let identity = backend::directory_identity(&inner)?;
        let path = parent
            .filter(|_| !path.is_absolute())
            .map_or_else(|| path.clone(), |p| p.path.join(&path));
        Ok(Self {
            inner: Arc::new(inner),
            path,
            identity,
        })
    }
    /// Open an explicitly selected absolute directory.
    pub fn open(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Directory binding requires an absolute path",
            ));
        }
        Self::bind(path.to_owned(), None, true)
    }
    /// Resolve an explicit expression through this captured directory.
    pub fn open_selected(&self, expression: &Path) -> io::Result<Self> {
        Self::bind(expression.to_owned(), Some(self), true)
    }
    /// Open an ordinary child directory without following its final link.
    pub fn open_child(&self, name: &OsStr) -> io::Result<Self> {
        component(name)?;
        Self::bind(name.into(), Some(self), false)
    }
    /// Identity of the held directory.
    pub fn identity(&self) -> Identity {
        self.identity
    }
    /// Original requested address, without a current-address guarantee.
    pub fn requested_path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn ancestry(
        &self,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Vec<Identity>> {
        let mut identities = vec![self.identity];
        let mut current = None;
        for _ in 0..crate::MAX_PATH_UNITS {
            checkpoint()?;
            let Some(parent) = backend::parent_directory(current.as_ref().unwrap_or(&self.inner))?
            else {
                return Ok(identities);
            };
            identities.push(backend::directory_identity(&parent)?);
            current = Some(parent);
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Directory ancestry exceeds the native path bound",
        ))
    }
    /// Check the held object's type and identity before mutation.
    pub fn check_binding(&self) -> io::Result<()> {
        if backend::directory_identity(&self.inner)? == self.identity {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Held directory identity changed",
            ))
        }
    }
    #[cfg(unix)]
    pub(crate) fn same_traversal_view(&self, other: &Self) -> bool {
        self.identity == other.identity && backend::same_mount_view(&self.inner, &other.inner)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn apfs_walk_key(&self) -> Option<ApfsWalkKey> {
        let key = backend::local_apfs_key(&self.inner)?;
        // A kernel-reported path can be stale. Require the current ordinary
        // directory entry and mount view before using its spelling as a key.
        let current = Self::bind(key.path.clone(), None, false).ok()?;
        self.same_traversal_view(&current).then_some(key)
    }

    /// Compare the requested address with this held object.
    pub fn check_requested_address(&self) -> io::Result<bool> {
        Ok(Self::open(&self.path)?.identity == self.identity)
    }
    /// Filesystem component limit, in native units.
    pub fn name_limit(&self) -> io::Result<usize> {
        backend::name_limit(&self.inner)
    }
    #[cfg(unix)]
    pub(crate) fn name_comparison(&self) -> NameComparison {
        backend::name_comparison(&self.inner)
    }
    #[cfg(windows)]
    pub(crate) fn name_comparison(&self) -> NameComparison {
        if self.case_sensitive() == Some(true) {
            NameComparison::Exact
        } else {
            NameComparison::WindowsInsensitive
        }
    }
    /// Synchronize this directory's namespace.
    pub fn sync_namespace(&self) -> SyncReceipt {
        backend::sync_directory(&self.inner)
    }
    /// Stream native directory names; collection owns the entry bound.
    pub fn read_entries(&self) -> io::Result<DirectoryEntries> {
        Ok(DirectoryEntries(backend::entries(&self.inner)?))
    }
    /// Observe an explicitly selected entry, following its final link.
    pub fn observe_selected(&self, expression: &Path) -> io::Result<EntryObservation> {
        self.inspect_selected(expression)
            .map_err(InspectionFailure::error)
    }
    pub(crate) fn inspect_selected(
        &self,
        expression: &Path,
    ) -> Result<EntryObservation, InspectionFailure> {
        backend::observe(&self.inner, expression, true)
    }
    /// Observe an admitted expression without following its final link.
    pub(crate) fn observe_entry(&self, expression: &Path) -> io::Result<EntryObservation> {
        backend::observe(&self.inner, expression, false).map_err(InspectionFailure::error)
    }
    /// Observe one child without following links.
    pub fn observe_child(&self, name: &OsStr) -> io::Result<EntryObservation> {
        self.inspect_child(name).map_err(InspectionFailure::error)
    }
    pub(crate) fn inspect_child(
        &self,
        name: &OsStr,
    ) -> Result<EntryObservation, InspectionFailure> {
        component(name)?;
        backend::observe(&self.inner, Path::new(name), false)
    }
    /// Only a missing entry becomes `None`; other failures retain their cause.
    pub fn observe_child_if_present(&self, name: &OsStr) -> io::Result<Option<EntryObservation>> {
        match self.observe_child(name) {
            Ok(value) => Ok(Some(value)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// Open one read-only regular file; only explicit sources may follow links.
    pub fn open_file(&self, name: &OsStr, follow_final: bool) -> Result<BoundFile, BoundFileError> {
        component(name)?;
        let file = backend::open_file(&self.inner, name, follow_final)?;
        let initial = backend::signature(&file)?;
        let bound = BoundFile {
            file,
            parent: self.clone(),
            name: name.to_owned(),
            follow_final,
            initial,
        };
        bound.check_binding()?;
        Ok(bound)
    }
    /// Create one mirrored directory exclusively, retaining ownership for cleanup.
    pub fn create_child(&self, name: &OsStr) -> Result<CreatedDirectory, CreationFailure> {
        let uncreated = |error| CreationFailure {
            error,
            cleanup: cleanup_state(CleanupState::NotNeeded),
        };
        generated_component(name).map_err(uncreated)?;
        backend::create_directory(&self.inner, name).map_err(uncreated)?;
        match self.open_child(name) {
            Ok(directory) => Ok(CreatedDirectory {
                directory,
                parent: self.clone(),
                name: name.into(),
            }),
            Err(error) => Err(CreationFailure {
                error,
                cleanup: CleanupReceipt {
                    state: CleanupState::Residual,
                    residual_name: Some(name.into()),
                    native_code: None,
                },
            }),
        }
    }
    /// Write and synchronize an exclusive same-directory staging file.
    pub fn stage_bytes(
        &self,
        bytes: &[u8],
        checkpoint: impl FnMut() -> io::Result<()>,
    ) -> Result<ReadyCandidate, StageFailure> {
        self.stage_copy(bytes, None, checkpoint)
    }

    pub(crate) fn stage_copy(
        &self,
        bytes: &[u8],
        source: Option<&BoundFile>,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> Result<ReadyCandidate, StageFailure> {
        let uncreated = |error| StageFailure {
            operation: StageOperation::Create,
            error,
            file_sync: None,
            cleanup: cleanup_state(CleanupState::NotNeeded),
        };
        checkpoint().map_err(uncreated)?;
        self.check_binding().map_err(uncreated)?;
        let mut created = None;
        for _ in 0..16 {
            let name = random_name().map_err(uncreated)?;
            match backend::create_file(&self.inner, &name) {
                Ok(file) => {
                    created = Some((name, file));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(uncreated(e)),
            }
        }
        let (name, mut file) = created.ok_or_else(|| {
            uncreated(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Exclusive staging names exhausted",
            ))
        })?;
        let mut operation = StageOperation::Write;
        let mut sync = None;
        let result = (|| {
            for chunk in bytes.chunks(STAGING_BLOCK_BYTES) {
                checkpoint()?;
                file.write_all(chunk)?;
            }
            file.seek(SeekFrom::Start(0))?;
            let mut buffer = [0; STAGING_BLOCK_BYTES];
            for expected in bytes.chunks(buffer.len()) {
                checkpoint()?;
                file.read_exact(&mut buffer[..expected.len()])?;
                if &buffer[..expected.len()] != expected {
                    return Err(io::Error::other(
                        "Staging readback differs from verified bytes",
                    ));
                }
            }
            if file.read(&mut buffer[..1])? != 0 {
                return Err(io::Error::other("Unexpected staging bytes"));
            }
            #[cfg(unix)]
            if let Some(source) = source {
                use std::os::unix::fs::PermissionsExt;
                let mode = source.file.metadata()?.permissions().mode();
                file.set_permissions(std::fs::Permissions::from_mode(mode & 0o666))?;
            }
            #[cfg(windows)]
            if let Some(source) = source {
                operation = StageOperation::DownloadMark;
                checkpoint()?;
                backend::preserve_download_mark(&self.inner, &source.file, &file)?;
            }
            operation = StageOperation::Sync;
            checkpoint()?;
            let result = file.sync_all();
            sync = Some(sync_receipt(&result, false));
            result?;
            #[cfg(target_os = "macos")]
            {
                let (receipt, result) = backend::strong_file_sync(&file);
                sync = Some(receipt);
                result?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            return Err(StageFailure {
                operation,
                error,
                file_sync: sync,
                cleanup: remove_owned(
                    self,
                    &name,
                    backend::signature(&file).ok().map(|s| s.identity),
                    false,
                ),
            });
        }
        let initial = backend::signature(&file).map_err(|error| StageFailure {
            operation: StageOperation::Write,
            error: error.into_io_error(),
            file_sync: sync,
            cleanup: remove_owned(self, &name, None, false),
        })?;
        Ok(ReadyCandidate {
            directory: self.clone(),
            file,
            name,
            initial,
            sync: sync.expect("File was synchronized"),
        })
    }

    /// Inspect capabilities shared across directories on this filesystem.
    pub(crate) fn publication_capability(&self) -> io::Result<PublicationCapability> {
        backend::publication_capability(&self.inner)
    }

    /// Check mount access separately from the filesystem cache.
    pub(crate) fn publication_mount_access(&self) -> io::Result<PublicationCapability> {
        backend::publication_mount_access(&self.inner)
    }

    /// Check access to create the requested kind of entry in this directory.
    pub(crate) fn entry_creation_access(
        &self,
        entry: EntryToCreate,
    ) -> io::Result<PublicationCapability> {
        backend::entry_creation_access(&self.inner, entry)
    }

    /// Exercise the ordinary no-replace primitive with a private file and address.
    pub(crate) fn probe_publication(
        &self,
        checkpoint: impl FnMut() -> io::Result<()>,
    ) -> Result<(), (io::Error, CleanupReceipt)> {
        let name =
            random_name().map_err(|error| (error, cleanup_state(CleanupState::NotNeeded)))?;
        let ready = self
            .stage_bytes(&[], checkpoint)
            .map_err(|failure| (failure.error, failure.cleanup))?;
        let attempt = ready.publish(&name);
        let target = match attempt.state {
            PublicationState::Published | PublicationState::Unknown => {
                remove_owned(self, &name, attempt.candidate.identity(), false)
            }
            PublicationState::NotPublished => cleanup_state(CleanupState::NotNeeded),
        };
        settle_probe(
            attempt.error.or(attempt.identity_error),
            attempt.candidate.cleanup(),
            target,
        )
    }
}
// Both private names need cleanup. Keep a failure at the original name even
// when the target cleanup succeeded, and preserve the primary publish error.
fn settle_probe(
    error: Option<io::Error>,
    original: CleanupReceipt,
    target: CleanupReceipt,
) -> Result<(), (io::Error, CleanupReceipt)> {
    let cleanup = if !original.succeeded() || target.state == CleanupState::NotNeeded {
        original
    } else {
        target
    };
    match error {
        Some(error) => Err((error, cleanup)),
        None if !cleanup.succeeded() => Err((
            io::Error::other("Private publication probe cleanup failed"),
            cleanup,
        )),
        None => Ok(()),
    }
}
/// Streaming native directory names.
pub struct DirectoryEntries(backend::Entries);
impl Iterator for DirectoryEntries {
    type Item = io::Result<OsString>;
    fn next(&mut self) -> Option<Self::Item> {
        backend::next_entry(&mut self.0)
    }
}
#[cfg(windows)]
#[derive(Debug)]
pub(crate) struct DownloadMarkTooLarge;

#[cfg(windows)]
impl DownloadMarkTooLarge {
    pub(crate) const DETAIL: &'static str = "The source download mark exceeds 64 KiB";
}

#[cfg(windows)]
impl std::fmt::Display for DownloadMarkTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::DETAIL)
    }
}

#[cfg(windows)]
impl std::error::Error for DownloadMarkTooLarge {}

/// A read-only file with a captured signature and parent/name binding.
pub struct BoundFile {
    file: File,
    parent: BoundDirectory,
    name: OsString,
    follow_final: bool,
    initial: FileSignature,
}
impl BoundFile {
    /// Open an absolute explicitly supplied file.
    pub fn open(path: &Path, follow_final: bool) -> Result<Self, BoundFileError> {
        let parent =
            BoundDirectory::open(path.parent().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "File has no parent")
            })?)?;
        parent.open_file(
            path.file_name().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "File has no basename")
            })?,
            follow_final,
        )
    }
    /// Captured source/existing-file signature.
    pub fn initial_signature(&self) -> FileSignature {
        self.initial
    }
    #[cfg(windows)]
    pub(crate) fn native_entry_name(&self) -> io::Result<OsString> {
        backend::native_entry_name(&self.file)
    }
    /// Current held-file signature.
    pub fn current_signature(&self) -> Result<FileSignature, BoundFileError> {
        backend::signature(&self.file).map_err(BoundFileError::against_regular_baseline)
    }
    /// Parent identity captured with this file.
    pub fn parent_identity(&self) -> Identity {
        self.parent.identity
    }
    /// Read without changing a process-global or shared stream position.
    pub fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        backend::read_at(&self.file, buffer, offset)
    }
    /// Detect source changes through both the file handle and its admitted name.
    pub fn check_binding(&self) -> Result<(), BoundFileError> {
        let observed =
            backend::observe(&self.parent.inner, Path::new(&self.name), self.follow_final)
                .map_err(InspectionFailure::error)?;
        if observed.file != Some(self.initial) || self.current_signature()? != self.initial {
            return Err(BoundFileError::Changed);
        }
        Ok(())
    }
}
/// A directory created by this operation, never recursively removed.
pub struct CreatedDirectory {
    directory: BoundDirectory,
    parent: BoundDirectory,
    name: OsString,
}
impl CreatedDirectory {
    /// Borrow the held child directory.
    pub fn directory(&self) -> &BoundDirectory {
        &self.directory
    }
    /// Keep an intended output directory.
    pub fn persist(self) -> BoundDirectory {
        self.directory
    }
    /// Remove only the known owned empty entry.
    pub fn remove_empty(self) -> CleanupReceipt {
        remove_owned(
            &self.parent,
            &self.name,
            Some(self.directory.identity),
            true,
        )
    }
}
fn remove_owned(
    parent: &BoundDirectory,
    name: &OsStr,
    identity: Option<Identity>,
    directory: bool,
) -> CleanupReceipt {
    let Some(expected) = identity else {
        return cleanup_state(CleanupState::Unknown);
    };
    match parent.observe_child_if_present(name) {
        Ok(None) => return cleanup_state(CleanupState::Complete),
        Ok(Some(entry)) if entry.identity == expected => {}
        Ok(Some(_)) => return cleanup_state(CleanupState::Unknown),
        Err(error) => {
            return CleanupReceipt {
                state: CleanupState::Unknown,
                residual_name: None,
                native_code: error.raw_os_error().map(i64::from),
            };
        }
    }
    match backend::remove(&parent.inner, name, directory) {
        Ok(()) => cleanup_state(CleanupState::Complete),
        Err(error) => CleanupReceipt {
            state: CleanupState::Residual,
            residual_name: Some(name.into()),
            native_code: error.raw_os_error().map(i64::from),
        },
    }
}
/// Synchronized staging bytes, not yet published.
pub struct ReadyCandidate {
    directory: BoundDirectory,
    file: File,
    name: OsString,
    initial: FileSignature,
    sync: SyncReceipt,
}
impl ReadyCandidate {
    /// Exact staged object identity.
    pub fn identity(&self) -> Identity {
        self.initial.identity
    }
    /// File synchronization receipt from staging.
    pub fn file_sync(&self) -> SyncReceipt {
        self.sync
    }
    /// Revalidate the staged object before its publication edge.
    pub fn check_binding(&self) -> io::Result<()> {
        if backend::signature(&self.file).map_err(BoundFileError::into_io_error)? != self.initial
            || self.directory.observe_child(&self.name)?.file != Some(self.initial)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Staging file changed",
            ));
        }
        Ok(())
    }
    /// Attempt atomic publication exactly once, without replacing an existing name.
    pub fn publish(self, name: &OsStr) -> PublishAttempt {
        self.publish_with(name, backend::publish)
    }

    fn publish_with(
        self,
        name: &OsStr,
        publish: impl FnOnce(&backend::Directory, &File, &OsStr, &OsStr) -> io::Result<()>,
    ) -> PublishAttempt {
        let mut identity = Ok(self.identity());
        let result = generated_component(name)
            .and_then(|()| self.check_binding())
            .and_then(|()| {
                let result = publish(&self.directory.inner, &self.file, &self.name, name);
                // The held FAT entry can acquire another native index during rename.
                if matches!(self.identity(), Identity::WindowsFat { .. }) {
                    identity = backend::signature(&self.file)
                        .map_err(BoundFileError::into_io_error)
                        .and_then(|signature| {
                            if signature.identity.filesystem() != self.identity().filesystem() {
                                return Err(io::Error::other(
                                    "Held candidate changed identity domain",
                                ));
                            }
                            Ok(signature.identity)
                        });
                }
                result
            });
        let (identity, identity_error) = match identity {
            Ok(identity) => (Some(identity), None),
            Err(error) => (None, Some(error)),
        };
        let candidate = PublicationCandidate {
            staged: self,
            identity,
        };
        let error = result.err();
        let state = match error {
            None => PublicationState::Published,
            Some(_) => match candidate.check_final_identity(name) {
                Ok(true) => PublicationState::Published,
                Ok(false) => PublicationState::NotPublished,
                Err(_) => PublicationState::Unknown,
            },
        };
        PublishAttempt {
            candidate,
            state,
            error,
            identity_error,
        }
    }
    fn final_entry_matches(&self, name: &OsStr, identity: Identity) -> io::Result<bool> {
        Ok(self
            .directory
            .observe_child_if_present(name)?
            .is_some_and(|e| e.kind == EntryKind::File && e.identity == identity))
    }
    /// Remove only the still-owned staging name; a published final name is preserved.
    pub fn cleanup(self) -> CleanupReceipt {
        remove_owned(
            &self.directory,
            &self.name,
            Some(self.initial.identity),
            false,
        )
    }
}
/// Edge observation together with the still-held candidate.
pub struct PublishAttempt {
    /// Candidate retained for reconciliation and cleanup.
    pub candidate: PublicationCandidate,
    /// Observed publication state.
    pub state: PublicationState,
    /// Original native failure.
    pub error: Option<io::Error>,
    /// Failure to read the candidate identity after a native publication attempt.
    pub identity_error: Option<io::Error>,
}
impl PublishAttempt {
    pub(crate) fn can_reconcile_winner(&self) -> bool {
        self.state == PublicationState::NotPublished && self.is_name_collision()
    }

    /// A definite occupied destination name.
    pub fn is_name_collision(&self) -> bool {
        self.error
            .as_ref()
            .is_some_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
    }
    /// The filesystem does not implement a required publication primitive.
    pub fn is_unsupported(&self) -> bool {
        self.error.as_ref().is_some_and(|e| {
            matches!(
                e.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::CrossesDevices
            )
        })
    }
}
/// A candidate after its single publication attempt.
pub struct PublicationCandidate {
    staged: ReadyCandidate,
    identity: Option<Identity>,
}
impl PublicationCandidate {
    /// Identity of the still-held object after the attempt, if observed.
    pub fn identity(&self) -> Option<Identity> {
        self.identity
    }
    /// Pre-edge synchronization receipt.
    pub fn file_sync(&self) -> SyncReceipt {
        self.staged.file_sync()
    }
    /// Compare the requested final entry with the held file.
    pub fn check_final_identity(&self, name: &OsStr) -> io::Result<bool> {
        let identity = self.identity.ok_or_else(|| {
            io::Error::other("Candidate identity is unavailable after publication")
        })?;
        self.staged.final_entry_matches(name, identity)
    }
    /// Remove the remaining owned staging name only.
    pub fn cleanup(self) -> CleanupReceipt {
        self.staged.cleanup()
    }
}
fn generated_component(name: &OsStr) -> io::Result<()> {
    #[cfg(windows)]
    validate_component(name, 32_768)?;
    component(name)
}
fn component(name: &OsStr) -> io::Result<()> {
    #[cfg(unix)]
    if name.as_encoded_bytes().contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Filename component contains a separator",
        ));
    }
    #[cfg(windows)]
    windows::path::literal_component(name)?;

    if Path::new(name).components().count() != 1
        || !matches!(
            Path::new(name).components().next(),
            Some(std::path::Component::Normal(_))
        )
        || name.as_encoded_bytes().contains(&0)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected one native filename component",
        ));
    }
    Ok(())
}
#[test]
fn identity_gets_the_volume_from_both_platforms() {
    assert_eq!(
        Identity::Posix {
            device: 23,
            inode: 99
        }
        .filesystem(),
        FilesystemIdentity::Posix(23)
    );
    assert_eq!(
        Identity::Windows {
            volume: 74,
            file: [5; 16]
        }
        .filesystem(),
        FilesystemIdentity::Windows(74)
    );
}
const STAGING_PREFIX: &str = ".emlattachmentremover-";
const STAGING_SUFFIX: &str = ".tmp";
const STAGING_NONCE_BYTES: usize = 16;

pub(crate) fn staging_name(name: &OsStr) -> bool {
    name.as_encoded_bytes()
        .strip_prefix(STAGING_PREFIX.as_bytes())
        .and_then(|tail| tail.strip_suffix(STAGING_SUFFIX.as_bytes()))
        .is_some_and(|id| {
            id.len() == 2 * STAGING_NONCE_BYTES && id.iter().all(u8::is_ascii_hexdigit)
        })
}

fn random_name() -> io::Result<OsString> {
    use std::fmt::Write;
    let mut random = [0; STAGING_NONCE_BYTES];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let mut name = String::from(STAGING_PREFIX);
    for byte in random {
        write!(name, "{byte:02x}").expect("String write");
    }
    name.push_str(STAGING_SUFFIX);
    Ok(name.into())
}
fn sync_receipt(result: &io::Result<()>, namespace: bool) -> SyncReceipt {
    #[cfg(unix)]
    let method = SyncMethod::Fsync;
    #[cfg(windows)]
    let method = SyncMethod::FlushFileBuffers;
    #[cfg(unix)]
    let unavailable = |code| code == Some(rustix::io::Errno::INVAL.raw_os_error());
    #[cfg(windows)]
    let unavailable = |code| matches!(code, Some(1 | 50));
    match result {
        Ok(()) => SyncReceipt {
            method,
            state: SyncState::Succeeded,
            native_code: None,
        },
        Err(error) => SyncReceipt {
            method,
            state: if error.kind() == io::ErrorKind::Unsupported
                || (namespace && unavailable(error.raw_os_error()))
            {
                SyncState::Unsupported
            } else {
                SyncState::Failed
            },
            native_code: error.raw_os_error().map(i64::from),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_cleanup_must_account_for_both_names_even_on_publish_failure() {
        use CleanupState::*;
        for (original, target, expected) in [
            (Complete, Residual, Residual),
            (Unknown, Complete, Unknown),
            (Complete, NotNeeded, Complete),
        ] {
            let error = (target == NotNeeded).then(|| io::Error::from_raw_os_error(5));
            let (cause, cleanup) =
                settle_probe(error, cleanup_state(original), cleanup_state(target)).unwrap_err();
            assert_eq!(cleanup.state, expected);
            assert_eq!(cause.raw_os_error(), (target == NotNeeded).then_some(5));
        }
    }

    #[test]
    fn directory_access_denial_is_distinct_from_a_read_only_volume_and_unknown_errors() {
        use io::ErrorKind::*;
        let access = |kind: io::ErrorKind| PublicationCapability::from_access(Err(kind.into()));
        assert_eq!(
            access(PermissionDenied).unwrap(),
            PublicationCapability::Denied
        );
        assert_eq!(
            access(ReadOnlyFilesystem).unwrap(),
            PublicationCapability::ReadOnly
        );
        assert_eq!(access(NotFound).unwrap_err().kind(), NotFound);
    }

    #[test]
    fn native_refusal_is_definite_when_final_observation_succeeds() {
        let root = tempfile::tempdir().unwrap();
        let directory = BoundDirectory::open(root.path()).unwrap();
        for winner in [false, true] {
            let name = OsStr::new("copy.eml");
            if winner {
                std::fs::write(root.path().join(name), b"other").unwrap();
            }
            let stage = directory.stage_bytes(b"candidate", || Ok(())).unwrap();
            let attempt =
                stage.publish_with(name, |_, _, _, _| Err(io::ErrorKind::Unsupported.into()));
            assert_eq!(attempt.state, PublicationState::NotPublished);
            assert!(attempt.is_unsupported());
            assert!(attempt.candidate.cleanup().succeeded());
            assert_eq!(
                std::fs::read_dir(root.path()).unwrap().count(),
                usize::from(winner)
            );
        }
    }

    #[test]
    fn held_directory_must_match_its_recorded_identity() {
        let root = tempfile::tempdir().unwrap();
        let mut held = BoundDirectory::open(root.path()).unwrap();
        std::fs::create_dir(root.path().join("other")).unwrap();
        let other = held.open_child(OsStr::new("other")).unwrap();
        held.check_binding().unwrap();
        assert_ne!(held.identity(), other.identity());
        held.identity = other.identity();
        assert_eq!(
            held.check_binding().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    #[test]
    fn staging_does_not_retry_a_native_creation_failure_other_than_collision() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("detached");
        std::fs::create_dir(&path).unwrap();
        let directory = BoundDirectory::open(&path).unwrap();
        std::fs::remove_dir(&path).unwrap();
        directory.check_binding().unwrap();
        let native = backend::create_file(&directory.inner, OsStr::new("probe")).unwrap_err();
        assert_ne!(native.kind(), io::ErrorKind::AlreadyExists);
        let failure = directory.stage_bytes(b"complete", || Ok(())).err().unwrap();
        assert_eq!(failure.operation, StageOperation::Create);
        assert_eq!(failure.error.kind(), native.kind());
        assert_eq!(failure.error.raw_os_error(), native.raw_os_error());
        assert!(failure.file_sync.is_none());
        assert_eq!(failure.cleanup.state, CleanupState::NotNeeded);
        assert!(!path.exists());
    }

    #[test]
    fn namespace_sync_receipt_distinguishes_unsupported_and_failed_requests() {
        let method = if cfg!(unix) {
            SyncMethod::Fsync
        } else {
            SyncMethod::FlushFileBuffers
        };
        for (result, state, native_code) in [
            (Ok(()), SyncState::Succeeded, None),
            (
                Err(io::Error::from(io::ErrorKind::Unsupported)),
                SyncState::Unsupported,
                None,
            ),
            (
                Err(io::Error::from_raw_os_error(5)),
                SyncState::Failed,
                Some(5),
            ),
        ] {
            assert_eq!(
                sync_receipt(&result, true),
                SyncReceipt {
                    method,
                    state,
                    native_code
                }
            );
        }
        #[cfg(windows)]
        let unavailable = [1, 50];
        #[cfg(unix)]
        let unavailable = [rustix::io::Errno::INVAL.raw_os_error()];
        for code in unavailable {
            let result = Err(io::Error::from_raw_os_error(code));
            let receipt = sync_receipt(&result, true);
            assert_eq!(receipt.state, SyncState::Unsupported);
            assert_eq!(receipt.native_code, Some(i64::from(code)));
            assert!(receipt.namespace_unsupported());
            assert!(!sync_receipt(&result, false).succeeded());
        }
        #[cfg(unix)]
        assert_eq!(
            sync_receipt(
                &Err(io::Error::from_raw_os_error(
                    rustix::io::Errno::INVAL.raw_os_error()
                )),
                false
            )
            .state,
            SyncState::Failed
        );
    }

    #[cfg(unix)]
    #[test]
    fn observed_publication_keeps_native_error_and_final_copy_during_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let directory = BoundDirectory::open(root.path()).unwrap();
        let bytes = b"Complete synthetic candidate";
        let name = OsStr::new("copy.eml");
        let final_path = root.path().join(name);
        let mut staging = None;
        // Supply the installed identity before staging snapshots the signature.
        // The real no-replace call must report a native occupied-name error.
        let ready = directory
            .stage_bytes(bytes, || {
                if staging.is_none()
                    && let Some(entry) = std::fs::read_dir(root.path())?.next().transpose()?
                    && std::fs::read(entry.path())? == bytes
                {
                    std::fs::hard_link(entry.path(), &final_path)?;
                    staging = Some(entry.path());
                }
                Ok(())
            })
            .unwrap();
        let staging = staging.expect("The candidate was linked after writing its bytes");
        ready.check_binding().unwrap();
        let identity = ready.identity();
        assert_eq!(directory.observe_child(name).unwrap().identity, identity);
        let unrelated = OsStr::new("other.eml");
        std::fs::write(root.path().join(unrelated), bytes).unwrap();
        assert!(!ready.final_entry_matches(unrelated, identity).unwrap());

        let attempt = ready.publish(name);
        assert_eq!(
            attempt.error.as_ref().and_then(io::Error::raw_os_error),
            Some(rustix::io::Errno::EXIST.raw_os_error())
        );
        assert_eq!(attempt.state, PublicationState::Published);
        assert_eq!(attempt.candidate.identity(), Some(identity));
        assert!(attempt.candidate.file_sync().succeeded());
        assert!(attempt.candidate.cleanup().succeeded());
        assert!(!staging.exists());
        assert_eq!(directory.observe_child(name).unwrap().identity, identity);
        assert_eq!(std::fs::read(final_path).unwrap(), bytes);
    }

    #[test]
    fn observation_only_interprets_native_absence_as_missing() {
        let root = tempfile::tempdir().unwrap();
        let directory = BoundDirectory::open(root.path()).unwrap();
        assert!(
            directory
                .observe_child_if_present(OsStr::new("missing"))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            directory
                .observe_child_if_present(OsStr::new(""))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn occupied_name_does_not_hide_unresolved_owned_creation() {
        for (error, cleanup, expected) in [
            (io::ErrorKind::AlreadyExists, CleanupState::NotNeeded, true),
            (io::ErrorKind::AlreadyExists, CleanupState::Complete, true),
            (io::ErrorKind::AlreadyExists, CleanupState::Residual, false),
            (io::ErrorKind::AlreadyExists, CleanupState::Unknown, false),
            (
                io::ErrorKind::PermissionDenied,
                CleanupState::NotNeeded,
                false,
            ),
        ] {
            let failure = CreationFailure {
                error: io::Error::from(error),
                cleanup: cleanup_state(cleanup),
            };
            assert_eq!(failure.is_name_collision(), expected);
        }
    }

    #[test]
    fn stage_binding_refuses_a_different_named_entry_even_when_held_bytes_agree() {
        let root = tempfile::tempdir().unwrap();
        let directory = BoundDirectory::open(root.path()).unwrap();
        let mut candidate = directory.stage_bytes(b"held bytes", || Ok(())).unwrap();
        candidate.check_binding().unwrap();
        let replacement = root.path().join("unrelated");
        std::fs::write(&replacement, b"held bytes").unwrap();

        // Model a mismatching lookup without changing the original object's
        // timestamps as a rename of its actual staging name could.
        candidate.name = "unrelated".into();
        assert_eq!(
            backend::signature(&candidate.file).unwrap(),
            candidate.initial
        );
        assert_ne!(
            directory.observe_child(&candidate.name).unwrap().identity,
            candidate.identity()
        );
        assert_eq!(
            candidate.check_binding().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(candidate.cleanup().state, CleanupState::Unknown);
        assert_eq!(std::fs::read(replacement).unwrap(), b"held bytes");
    }

    #[test]
    fn unsupported_publish_is_distinct_from_collision_and_success() {
        let root = tempfile::tempdir().unwrap();
        let directory = BoundDirectory::open(root.path()).unwrap();
        let ready = directory.stage_bytes(b"held bytes", || Ok(())).unwrap();
        let mut attempt = PublishAttempt {
            candidate: PublicationCandidate {
                identity: Some(ready.identity()),
                staged: ready,
            },
            identity_error: None,
            state: PublicationState::Unknown,
            error: None,
        };
        assert!(!attempt.is_unsupported());
        assert!(!attempt.is_name_collision());
        for (error, unsupported, collision) in [
            (io::ErrorKind::Unsupported, true, false),
            (io::ErrorKind::AlreadyExists, false, true),
            (io::ErrorKind::PermissionDenied, false, false),
        ] {
            attempt.error = Some(io::Error::from(error));
            assert_eq!(attempt.is_unsupported(), unsupported);
            assert_eq!(attempt.is_name_collision(), collision);
            for state in [
                PublicationState::NotPublished,
                PublicationState::Published,
                PublicationState::Unknown,
            ] {
                attempt.state = state;
                assert_eq!(
                    attempt.can_reconcile_winner(),
                    matches!(
                        (state, error),
                        (PublicationState::NotPublished, io::ErrorKind::AlreadyExists)
                    )
                );
            }
        }
        assert!(attempt.candidate.cleanup().succeeded());
    }

    #[cfg(unix)]
    #[test]
    fn source_handle_is_nonblocking_and_closed_on_exec() {
        use rustix::{fs::OFlags, io::FdFlags};

        let root = tempfile::tempdir().unwrap();
        let name = OsStr::new("source.eml");
        std::fs::write(root.path().join(name), b"ordinary source").unwrap();
        let directory = BoundDirectory::open(root.path()).unwrap();
        let source = directory.open_file(name, false).unwrap();
        assert!(
            rustix::fs::fcntl_getfl(&source.file)
                .unwrap()
                .contains(OFlags::NONBLOCK)
        );
        assert!(
            rustix::io::fcntl_getfd(&source.file)
                .unwrap()
                .contains(FdFlags::CLOEXEC)
        );
    }

    #[cfg(unix)]
    #[test]
    fn requested_directory_can_change_while_the_held_object_remains_valid() {
        let root = tempfile::tempdir().unwrap();
        let requested = root.path().join("requested");
        std::fs::create_dir(&requested).unwrap();
        let root_directory = BoundDirectory::open(root.path()).unwrap();
        let directory = root_directory.open_child(OsStr::new("requested")).unwrap();
        assert_eq!(directory.requested_path(), requested);
        assert!(directory.check_requested_address().unwrap());
        std::fs::rename(&requested, root.path().join("moved")).unwrap();
        std::fs::create_dir(&requested).unwrap();
        directory.check_binding().unwrap();
        assert!(!directory.check_requested_address().unwrap());
    }
}
