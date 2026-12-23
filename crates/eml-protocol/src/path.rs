//! Lossless native output transport; display text never becomes an operational path.
use crate::{
    records::{NativePathRecord, PathEncoding, ReportPathRecord},
    request::RequestDecodeError,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use eml_core::{MAX_PATH_UNITS, PathViolation, RequestPath, RequestPathError};
use serde::{Serialize, Serializer};
use std::path::{Path, PathBuf};

impl PathEncoding {
    const fn host() -> Self {
        #[cfg(unix)]
        {
            Self::UnixBytes
        }
        #[cfg(windows)]
        {
            Self::WindowsUtf16Le
        }
    }
    const fn max_encoded_bytes(&self) -> usize {
        let units_bytes = match self {
            Self::UnixBytes => MAX_PATH_UNITS,
            Self::WindowsUtf16Le => MAX_PATH_UNITS * 2,
        };
        units_bytes.div_ceil(3) * 4
    }
}

impl NativePathRecord {
    pub(super) fn encode(value: &Path) -> Self {
        #[cfg(unix)]
        let base64 = {
            use std::os::unix::ffi::OsStrExt;
            STANDARD.encode(value.as_os_str().as_bytes())
        };
        #[cfg(windows)]
        let base64 = {
            use std::os::windows::ffi::OsStrExt;
            let bytes: Vec<_> = value
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect();
            STANDARD.encode(bytes)
        };
        Self {
            encoding: PathEncoding::host(),
            base64,
        }
    }
    pub(super) fn decode(self, location: RequestPath) -> Result<PathBuf, RequestDecodeError> {
        let host = PathEncoding::host();
        if self.encoding != host {
            return Err(RequestDecodeError::WrongEncoding { path: location });
        }
        // Bound the allocation before Base64 decoding. Core remains authoritative
        // for the exact native unit count, NUL, component and aggregate bounds.
        if self.base64.len() > host.max_encoded_bytes() {
            return Err(RequestDecodeError::InvalidRequest(
                RequestPathError::InvalidPath {
                    path: location,
                    violation: PathViolation::TooManyUnits,
                },
            ));
        }
        let bytes = STANDARD
            .decode(self.base64)
            .map_err(|_| RequestDecodeError::InvalidBase64 { path: location })?;
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            Ok(std::ffi::OsString::from_vec(bytes).into())
        }
        #[cfg(windows)]
        decode_windows_request(&bytes, location)
    }
}

#[cfg(windows)]
fn decode_windows_request(
    bytes: &[u8],
    location: RequestPath,
) -> Result<PathBuf, RequestDecodeError> {
    use std::os::windows::ffi::OsStringExt;
    if !bytes.len().is_multiple_of(2) {
        return Err(RequestDecodeError::OddUtf16Bytes { path: location });
    }
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    Ok(std::ffi::OsString::from_wide(&units).into())
}

#[test]
fn base64_limits_cover_both_native_encodings() {
    assert_eq!(PathEncoding::UnixBytes.max_encoded_bytes(), 43_692);
    assert_eq!(PathEncoding::WindowsUtf16Le.max_encoded_bytes(), 87_384);
}

/// Borrowed native-path wire value without human display text.
pub struct NativePathValue<'a>(&'a Path);
impl<'a> NativePathValue<'a> {
    /// Borrow an operational path; the caller remains responsible for admission.
    pub fn new(path: &'a Path) -> Self {
        Self(path)
    }
}
impl Serialize for NativePathValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        NativePathRecord::encode(self.0).serialize(serializer)
    }
}

/// Borrowed protocol native and display-expression facts supplied by core.
/// Serialization preserves each spelling; it does not resolve, open or validate it.
pub struct PathValue<'a> {
    native: &'a Path,
    display: &'a Path,
}
impl<'a> PathValue<'a> {
    /// Borrow the operational/intended native value and human display expression.
    /// Core owns their admission, provenance and combined report-budget charge.
    /// Terminal escaping and whole-event framing are separate operations.
    pub fn new(native: &'a Path, display: &'a Path) -> Self {
        Self { native, display }
    }
}
impl Serialize for PathValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ReportPathRecord::encode(self.native, self.display).serialize(serializer)
    }
}

impl PathEncoding {
    /// Whether native units can be interpreted by the executing host.
    pub fn is_native(self) -> bool {
        self == if cfg!(windows) {
            Self::WindowsUtf16Le
        } else {
            Self::UnixBytes
        }
    }
}
impl NativePathRecord {
    /// Decode a bounded, canonical, NUL-free native value for this host.
    /// Relative values are permitted here for owned residual basenames.
    pub fn native_path(&self) -> Option<PathBuf> {
        let maximum = eml_core::MAX_COLLECTED_PATH_BYTES;
        if !self.encoding.is_native() || self.base64.len() > maximum.div_ceil(3) * 4 {
            return None;
        }
        let bytes = STANDARD.decode(&self.base64).ok()?;
        if bytes.len() > maximum || STANDARD.encode(&bytes) != self.base64 {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            if bytes.contains(&0) {
                return None;
            }
            Some(std::ffi::OsString::from_vec(bytes).into())
        }
        #[cfg(windows)]
        decode_windows_record(&bytes)
    }
}

#[cfg(windows)]
fn decode_windows_record(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    if units.contains(&0) {
        return None;
    }
    Some(std::ffi::OsString::from_wide(&units).into())
}
impl ReportPathRecord {
    pub(super) fn encode(native: &Path, display: &Path) -> Self {
        Self {
            display: display.to_string_lossy().into_owned(),
            native: NativePathRecord::encode(native),
        }
    }

    /// Native navigation remains absolute and host-matching; display is never authority.
    pub fn native_absolute_path(&self) -> Option<PathBuf> {
        self.native.native_path().filter(|path| path.is_absolute())
    }
}
