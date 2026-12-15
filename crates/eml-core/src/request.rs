//! Native request values and resource admission before collection or delivery.
use std::path::{Path, PathBuf};

use crate::collection::MAX_COLLECTED_ITEMS;
/// Maximum combined native input bytes; output and working paths are separate.
pub const MAX_INPUT_PATH_BYTES: usize = 4 * 1024 * 1024;
/// Maximum bytes on Unix or UTF-16 code units on Windows in one explicit path.
pub const MAX_PATH_UNITS: usize = 32768;
#[cfg(windows)]
const NATIVE_PATH_UNIT_BYTES: usize = 2;
/// Maximum lexical components in one explicit path, excluding its root/prefix.
pub const MAX_PATH_COMPONENTS: usize = 256;

/// Requested placement; no missing destination is created during admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputLocation {
    /// Use each selected source's bound parent.
    BesideSource,
    /// Use an existing directory, with walked-source layout decided by core.
    Directory(PathBuf),
}

/// Whether execution may publish and synchronize copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode {
    /// Verify existing copies or publish complete prepared copies.
    Create,
    /// Inspect and plan without creating entries or attempting synchronization.
    DryRun,
}

/// Frontend-independent request; all paths retain their original native units.
///
/// The caller captures the absolute working directory once, without subsequently
/// changing it. Validation does not resolve paths or access the filesystem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRequest {
    /// Explicit selection order, before deduplication.
    pub paths: Vec<PathBuf>,
    /// Absolute base for relative expressions; never applied through `set_current_dir`.
    pub working_directory: PathBuf,
    /// Requested destination placement.
    pub output: OutputLocation,
    /// Creation or read-only planning.
    pub mode: RunMode,
}

/// Which request expression failed native resource admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestPath {
    /// Zero-based explicit argument index.
    Input(usize),
    /// Explicit output directory.
    OutputDirectory,
    /// Captured working directory.
    WorkingDirectory,
}
impl std::fmt::Display for RequestPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        crate::vocabulary::request_path(*self, f)
    }
}

/// A native path violates a resource or representation requirement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathViolation {
    /// A named request expression must not be empty.
    Empty,
    /// Native NUL cannot be passed to filesystem APIs.
    EmbeddedNul,
    /// The native path exceeds the per-expression unit bound.
    TooManyUnits,
    /// The raw expression exceeds the lexical component bound.
    TooManyComponents,
}

/// Pure request-path representation/resource failure, without filesystem I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestPathError {
    /// A request must contain at least one path.
    NoPaths,
    /// Absolute callers must supply at least one absolute input.
    AbsoluteSelectionRequired,
    /// Absolute callers must supply an absolute explicit destination.
    AbsoluteDestinationRequired,
    /// Argument count exceeds the request bound, even when arguments repeat.
    TooManyInputs,
    /// Combined native input bytes exceed the request bound.
    InputPathsTooLarge,
    /// An explicit path violates its native admission requirements.
    InvalidPath {
        /// Location in the request, without lossy path text.
        path: RequestPath,
        /// Specific rejected property.
        violation: PathViolation,
    },
    /// Relative expressions must have a captured absolute base.
    WorkingDirectoryNotAbsolute,
}
impl std::fmt::Display for RequestPathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        crate::vocabulary::request_path_error(*self, f)
    }
}
impl std::error::Error for RequestPathError {}

impl RunRequest {
    /// Capture all-absolute native operands without resolving or opening them.
    /// The first operand's root supplies a stable base; no process working
    /// directory is read or changed. Core still readmits filesystem state on run.
    pub fn from_absolute(
        paths: Vec<PathBuf>,
        output: OutputLocation,
        mode: RunMode,
    ) -> Result<Self, RequestPathError> {
        if paths.is_empty() {
            return Err(RequestPathError::NoPaths);
        }
        if paths
            .iter()
            .any(|p| !p.is_absolute() && !p.as_os_str().is_empty())
        {
            return Err(RequestPathError::AbsoluteSelectionRequired);
        }
        if matches!(&output, OutputLocation::Directory(p) if !p.is_absolute()) {
            return Err(RequestPathError::AbsoluteDestinationRequired);
        }
        let request = Self {
            working_directory: paths
                .iter()
                .find(|p| !p.as_os_str().is_empty())
                .ok_or(RequestPathError::InvalidPath {
                    path: RequestPath::Input(0),
                    violation: PathViolation::Empty,
                })?
                .ancestors()
                .last()
                .expect("absolute path has a root")
                .to_path_buf(),
            paths,
            output,
            mode,
        };
        request.validate_path_limits()?;
        Ok(request)
    }

    /// Check native representation and request resource limits without I/O.
    ///
    /// Equality at each bound is allowed. The selection and its paths must be nonempty.
    /// Output-directory
    /// existence and usable source bindings still need filesystem admission.
    /// Limits apply to raw spelling: dot/dot-dot components count and are not
    /// collapsed. Repeated separators do not create additional components.
    pub fn validate_path_limits(&self) -> Result<(), RequestPathError> {
        if self.paths.is_empty() {
            return Err(RequestPathError::NoPaths);
        }
        if self.paths.len() > MAX_COLLECTED_ITEMS {
            return Err(RequestPathError::TooManyInputs);
        }
        validate_path(&self.working_directory, RequestPath::WorkingDirectory)?;
        if !self.working_directory.is_absolute() {
            return Err(RequestPathError::WorkingDirectoryNotAbsolute);
        }
        if let OutputLocation::Directory(path) = &self.output {
            validate_path(path, RequestPath::OutputDirectory)?;
        }
        let mut total = 0usize;
        for (index, path) in self.paths.iter().enumerate() {
            let bytes = validate_path(path, RequestPath::Input(index))?;
            total = total
                .checked_add(bytes)
                .filter(|bytes| *bytes <= MAX_INPUT_PATH_BYTES)
                .ok_or(RequestPathError::InputPathsTooLarge)?;
        }
        Ok(())
    }
}

fn validate_path(path: &Path, location: RequestPath) -> Result<usize, RequestPathError> {
    let native = if path.as_os_str().is_empty() {
        Err(PathViolation::Empty)
    } else {
        validate_native_path(path)
    };
    native.map_err(|violation| RequestPathError::InvalidPath {
        path: location,
        violation,
    })
}
#[cfg(unix)]
pub(crate) fn native_bytes(path: &Path) -> usize {
    path.as_os_str().as_encoded_bytes().len()
}
#[cfg(windows)]
pub(crate) use native_path_bytes_windows as native_bytes;
#[cfg(windows)]
pub(crate) fn native_path_bytes_windows(path: &Path) -> usize {
    use std::os::windows::ffi::OsStrExt;
    path_units_to_windows_bytes(path.as_os_str().encode_wide().count())
}
#[cfg(windows)]
fn windows_prefix_units(path: &Path) -> usize {
    use std::os::windows::ffi::OsStrExt;
    match path.components().next() {
        Some(std::path::Component::Prefix(prefix)) => prefix.as_os_str().encode_wide().count(),
        _ => 0,
    }
}
/// Validate a native path's NUL, unit and raw-component bounds without I/O.
///
/// Returns its charged native byte count. Relative and empty paths are allowed;
/// callers enforce location-specific requirements such as absolute folders.
pub fn validate_native_path(path: &Path) -> Result<usize, PathViolation> {
    #[cfg(unix)]
    let (units, prefix_units) = {
        use std::os::unix::ffi::OsStrExt;
        (
            path.as_os_str().as_bytes().iter().copied().map(u16::from),
            0,
        )
    };
    #[cfg(windows)]
    let (units, prefix_units) = {
        use std::os::windows::ffi::OsStrExt;
        (path.as_os_str().encode_wide(), windows_prefix_units(path))
    };
    let mut length = 0usize;
    let mut components = 0usize;
    let mut in_component = false;
    for unit in units {
        length += 1;
        if length > MAX_PATH_UNITS {
            return Err(PathViolation::TooManyUnits);
        }
        if unit == 0 {
            return Err(PathViolation::EmbeddedNul);
        }
        if length <= prefix_units {
            continue;
        }
        let separator = char::from_u32(u32::from(unit)).is_some_and(std::path::is_separator);
        if separator {
            in_component = false;
        } else if !in_component {
            components += 1;
            if components > MAX_PATH_COMPONENTS {
                return Err(PathViolation::TooManyComponents);
            }
            in_component = true;
        }
    }
    // The unit limit above makes this multiplication bounded on every host.
    #[cfg(unix)]
    let bytes = length;
    #[cfg(windows)]
    let bytes = path_units_to_windows_bytes(length);
    Ok(bytes)
}

#[cfg(windows)]
pub(crate) fn path_units_to_windows_bytes(length: usize) -> usize {
    length * NATIVE_PATH_UNIT_BYTES
}

/// Admit a saved folder's native spelling without requiring it to be available.
/// Availability and create authority are established only by the run's current binding.
pub fn validate_save_folder_path(path: &Path) -> Result<(), RequestPathError> {
    if !path.is_absolute() {
        return Err(RequestPathError::AbsoluteDestinationRequired);
    }
    validate_native_path(path)
        .map(|_| ())
        .map_err(|violation| RequestPathError::InvalidPath {
            path: RequestPath::OutputDirectory,
            violation,
        })
}
