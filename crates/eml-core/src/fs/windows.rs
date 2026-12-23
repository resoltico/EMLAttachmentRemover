//! Win32 handles and no-replace moves; hostile namespace races are outside the threat model.
pub(super) mod path;
use super::{
    BoundFileError, EntryKind, EntryObservation, FileSignature, Identity, PublicationCapability,
    SyncReceipt, SyncState, sync_receipt,
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    mem::{offset_of, size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::FileExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, GENERIC_READ,
        GENERIC_WRITE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::*,
};
pub(super) struct Directory {
    file: File,
    path: PathBuf,
    follow: bool,
}
pub(super) struct Entries(std::fs::ReadDir);
impl super::BoundDirectory {
    pub(crate) fn case_sensitive(&self) -> Option<bool> {
        use windows_sys::Win32::System::SystemServices::FILE_CS_FLAG_CASE_SENSITIVE_DIR;
        let info: FILE_CASE_SENSITIVE_INFO =
            information(&self.inner.file, FileCaseSensitiveInfo).ok()?;
        Some(info.Flags & FILE_CS_FLAG_CASE_SENSITIVE_DIR != 0)
    }
}

pub(super) fn name_key(name: &OsStr) -> OsString {
    use windows_sys::Wdk::System::SystemServices::RtlUpcaseUnicodeChar;

    // SAFETY: the routine takes and returns a single 16-bit value. It does
    // not dereference memory or require a valid Unicode scalar.
    let units: Vec<_> = name
        .encode_wide()
        .map(|unit| unsafe { RtlUpcaseUnicodeChar(unit) })
        .collect();
    OsString::from_wide(&units)
}

#[test]
fn insensitive_name_key_folds_native_units_without_normalizing() {
    for (left, right, aliases) in [
        ("abc", "ABC", true),
        ("ē", "Ē", true),
        ("ß", "ss", false),
        // Exclusive creation on NTFS kept dotless i distinct from I.
        ("ı", "I", false),
        ("e\u{301}", "é", false),
    ] {
        assert_eq!(
            name_key(OsStr::new(left)) == name_key(OsStr::new(right)),
            aliases,
            "{left:?} versus {right:?}"
        );
    }
    let name = OsString::from_wide(&[0xd800, b'a'.into()]);
    assert_eq!(
        name_key(&name).encode_wide().collect::<Vec<_>>(),
        [0xd800, b'A'.into()]
    );
}

fn open(path: &Path, access: u32, creation: u32, follow: bool) -> io::Result<File> {
    let path = path::openable(path)?;
    let flags = FILE_FLAG_BACKUP_SEMANTICS
        | if follow {
            0
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT
        };
    // SAFETY: NUL-terminated validated path; null optional security/template;
    // the returned valid handle is transferred once into File.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            creation,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateFileW returned a valid owned handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}
fn information<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
    // SAFETY: Win32 information structs used here admit an all-zero initialization.
    let mut info: T = unsafe { zeroed() };
    // SAFETY: writable struct covers the supplied size and class; the private
    // helper is called only with its corresponding documented Win32 struct.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            class,
            (&mut info as *mut T).cast(),
            size_of::<T>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}
fn identity(file: &File) -> io::Result<Identity> {
    let info: FILE_ID_INFO = match information(file, FileIdInfo) {
        Ok(info) => info,
        Err(error) if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => {
            if is_fat_volume(file)? {
                return fat_identity(file);
            }
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    if info.FileId.Identifier == [0; 16] {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Filesystem did not supply a usable file identity",
        ));
    }
    Ok(Identity::Windows {
        volume: info.VolumeSerialNumber,
        file: info.FileId.Identifier,
    })
}
fn is_fat_volume(file: &File) -> io::Result<bool> {
    use std::ptr::null_mut;

    let mut name = [0; 32];
    // SAFETY: the live file handle and filesystem-name output buffer are valid.
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let end = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    Ok(String::from_utf16(&name[..end])
        .is_ok_and(|name| matches!(name.as_str(), "FAT32" | "exFAT")))
}

fn fat_identity(file: &File) -> io::Result<Identity> {
    // SAFETY: this native information structure admits zero initialization.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    // SAFETY: live file handle and writable native information buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    // A legacy serial alone is not a unique volume identifier. Require a local
    // volume GUID for the same handle. This also excludes SMB filesystem labels.
    let name = final_path(file, VOLUME_NAME_GUID | FILE_NAME_OPENED)?;
    let (volume, root) = path::volume_guid(&name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "FAT volume GUID could not be established",
        )
    })?;
    // The local volume root has no directory entry and can report index zero.
    // Accept zero only when the held native directory is that exact volume root.
    if index == 0 && !(root && info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "FAT volume did not supply a usable file index",
        ));
    }
    Ok(Identity::WindowsFat { volume, index })
}

fn basic(file: &File) -> io::Result<FILE_BASIC_INFO> {
    information(file, FileBasicInfo)
}
pub(super) fn open_directory(
    parent: Option<&Directory>,
    expression: &Path,
    follow: bool,
) -> io::Result<Directory> {
    if !expression.is_absolute()
        && let Some(parent) = parent
    {
        current_address(parent)?;
    }
    let path = if expression.is_absolute() {
        expression.to_owned()
    } else {
        parent
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Relative directory needs a captured parent",
                )
            })?
            .path
            .join(expression)
    };
    let path = path::absolute(&path)?;
    let file = open(&path, FILE_READ_ATTRIBUTES, OPEN_EXISTING, follow)?;
    let attributes = basic(&file)?.FileAttributes;
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "Object is not a directory",
        ));
    }
    if !follow && attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Destination edge is not an ordinary directory",
        ));
    }
    Ok(Directory { file, path, follow })
}
// Path-based Win32 calls must still address the directory whose handle we hold.
fn current_address(directory: &Directory) -> io::Result<Identity> {
    let current = open(
        &directory.path,
        FILE_READ_ATTRIBUTES,
        OPEN_EXISTING,
        directory.follow,
    )?;
    let held = identity(&directory.file)?;
    if identity(&current)? != held {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Directory address changed",
        ));
    }
    Ok(held)
}
pub(super) fn directory_identity(directory: &Directory) -> io::Result<Identity> {
    if basic(&directory.file)?.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Held object is not a directory",
        ));
    }
    identity(&directory.file)
}
pub(super) fn name_limit(directory: &Directory) -> io::Result<usize> {
    let mut maximum = 0;
    // SAFETY: valid held directory handle, writable maximum, optional outputs null.
    if unsafe {
        GetVolumeInformationByHandleW(
            directory.file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut maximum,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if maximum == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Filesystem returned a zero component limit",
        ));
    }
    Ok(maximum as usize)
}
fn flush(file: &File) -> io::Result<()> {
    // SAFETY: valid owned file/directory handle with write access.
    if unsafe { FlushFileBuffers(file.as_raw_handle()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn volume_flags(file: &File) -> io::Result<u32> {
    use std::ptr::{from_mut, null_mut};

    let mut flags = 0;
    // SAFETY: flags points to writable u32 storage. All other outputs are optional.
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            from_mut(&mut flags),
            null_mut(),
            0,
        )
    } == 0
    {
        Err(io::Error::last_os_error())
    } else {
        Ok(flags)
    }
}

pub(super) fn publication_capability(directory: &Directory) -> io::Result<PublicationCapability> {
    use windows_sys::Win32::System::SystemServices::FILE_READ_ONLY_VOLUME;
    if volume_flags(&directory.file)? & FILE_READ_ONLY_VOLUME != 0 {
        Ok(PublicationCapability::ReadOnly)
    } else {
        Ok(PublicationCapability::from_rename_support(true))
    }
}

const ZONE_STREAM: &str = ":Zone.Identifier";
const MAX_ZONE_BYTES: usize = 64 * 1024;

fn final_path(file: &File, flags: u32) -> io::Result<Vec<u16>> {
    // SAFETY: the held file handle is valid. A zero-capacity query supplies no buffer.
    let needed =
        unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), std::ptr::null_mut(), 0, flags) };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    if needed as usize > crate::MAX_PATH_UNITS + 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Held file path is too long",
        ));
    }
    let mut name = vec![0; needed as usize];
    // SAFETY: name has storage for exactly needed UTF-16 units.
    let length = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), needed, flags)
    };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= needed {
        return Err(io::Error::other("Held file path changed"));
    }
    name.truncate(length as usize);
    Ok(name)
}

fn ancestry_path(file: &File) -> io::Result<PathBuf> {
    if let Ok(name) = final_path(file, VOLUME_NAME_GUID)
        && path::volume_guid(&name).is_some()
    {
        return Ok(PathBuf::from(OsString::from_wide(&name)));
    }
    // SMB shares have no local volume GUID. A normalized UNC path has a
    // share root we can reopen and compare without inventing a drive mapping.
    let unc = PathBuf::from(OsString::from_wide(&final_path(file, VOLUME_NAME_DOS)?));
    if matches!(unc.components().next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::VerbatimUNC(..)))
    {
        return Ok(unc);
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Held save folder has no verified volume or share path",
    ))
}

pub(super) fn parent_directory(directory: &Directory) -> io::Result<Option<Directory>> {
    let identity = current_address(directory)?;
    let address = ancestry_path(&directory.file)?;
    let mut addressable = address.clone();
    if addressable.file_name().is_none()
        && !addressable.as_os_str().as_encoded_bytes().ends_with(b"\\")
    {
        addressable.as_mut_os_string().push(r"\");
    }
    let confirmed = open_directory(None, &addressable, true)?;
    if directory_identity(&confirmed)? != identity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Held save-folder path changed",
        ));
    }
    if address.file_name().is_none() {
        return Ok(None);
    }
    let mut parent_path = address
        .parent()
        .ok_or(io::ErrorKind::InvalidData)?
        .to_owned();
    if parent_path.file_name().is_none()
        && !parent_path.as_os_str().as_encoded_bytes().ends_with(b"\\")
    {
        parent_path.as_mut_os_string().push(r"\");
    }
    let parent = open_directory(None, &parent_path, true)?;
    if ancestry_path(&directory.file)? != address || current_address(directory)? != identity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Held save-folder ancestry changed",
        ));
    }
    Ok(Some(parent))
}

pub(super) fn native_entry_name(file: &File) -> io::Result<OsString> {
    let path = PathBuf::from(OsString::from_wide(&final_path(file, VOLUME_NAME_DOS)?));
    path.file_name()
        .map(OsStr::to_owned)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn zone_path(file: &File) -> io::Result<PathBuf> {
    let mut name = final_path(file, FILE_NAME_OPENED | VOLUME_NAME_DOS)?;
    name.extend(ZONE_STREAM.encode_utf16());
    Ok(PathBuf::from(OsString::from_wide(&name)))
}

pub(super) fn preserve_download_mark(
    directory: &Directory,
    source: &File,
    stage: &File,
) -> io::Result<()> {
    use windows_sys::Win32::System::SystemServices::FILE_NAMED_STREAMS;
    if volume_flags(&directory.file)? & FILE_NAMED_STREAMS == 0 {
        return Ok(());
    }
    let mark = match File::open(zone_path(source)?) {
        Ok(mark) => mark,
        Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => return Ok(()),
        Err(error) => {
            if volume_flags(source).is_ok_and(|flags| flags & FILE_NAMED_STREAMS == 0) {
                return Ok(());
            }
            return Err(error);
        }
    };
    let mut bytes = Vec::new();
    mark.take((MAX_ZONE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ZONE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            super::DownloadMarkTooLarge,
        ));
    }
    current_address(directory)?;
    let mut output = File::options()
        .write(true)
        .create_new(true)
        .open(zone_path(stage)?)?;
    output.write_all(&bytes)?;
    output.sync_all()
}

pub(super) fn publication_mount_access(_: &Directory) -> io::Result<PublicationCapability> {
    // Windows reports read-only volumes through publication_capability.
    Ok(PublicationCapability::Supported)
}

pub(super) fn entry_creation_access(
    _: &Directory,
    _: super::EntryToCreate,
) -> io::Result<PublicationCapability> {
    // The creation probe and stage are responsible for evaluating Windows ACLs.
    PublicationCapability::from_access(Ok(()))
}

pub(super) fn sync_directory(directory: &Directory) -> SyncReceipt {
    match open_directory_for_sync(directory) {
        Ok(writer) => sync_receipt(&flush(&writer), true),
        Err(error) => SyncReceipt {
            state: SyncState::Failed,
            ..sync_receipt(&Err(error), false)
        },
    }
}
fn open_directory_for_sync(directory: &Directory) -> io::Result<File> {
    let writer = open(
        &directory.path,
        GENERIC_WRITE | FILE_READ_ATTRIBUTES,
        OPEN_EXISTING,
        directory.follow,
    )?;
    if identity(&writer)? != identity(&directory.file)?
        || basic(&writer)?.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Directory changed before synchronization",
        ));
    }
    Ok(writer)
}
pub(super) fn entries(directory: &Directory) -> io::Result<Entries> {
    current_address(directory)?;
    Ok(Entries(std::fs::read_dir(&directory.path)?))
}
pub(super) fn next_entry(entries: &mut Entries) -> Option<io::Result<OsString>> {
    entries
        .0
        .next()
        .map(|entry| entry.map(|entry| entry.file_name()))
}
pub(super) fn signature(file: &File) -> Result<FileSignature, BoundFileError> {
    let basic = basic(file)?;
    if basic.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(BoundFileError::NotRegular);
    }
    // SAFETY: live file handle; GetFileType has no pointer outputs.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(BoundFileError::NotRegular);
    }
    let standard: FILE_STANDARD_INFO = information(file, FileStandardInfo)?;
    if standard.EndOfFile < 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Negative file length").into());
    }
    Ok(FileSignature {
        identity: identity(file)?,
        size: standard.EndOfFile as u64,
        modified_native: [basic.LastWriteTime, 0],
        changed_native: [basic.ChangeTime, 0],
    })
}
fn parent_reports_non_directory(path: &Path) -> Option<bool> {
    let path = path::openable(path).ok()?;
    // SAFETY: this ABI structure permits zero initialization. The validated,
    // terminated native path and writable output live throughout the call.
    let mut entry: WIN32_FIND_DATAW = unsafe { zeroed() };
    let search = unsafe { FindFirstFileW(path.as_ptr(), &mut entry) };
    if search == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: FindFirstFileW returned a live search handle owned by this scope.
    unsafe { FindClose(search) };
    (entry.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == 0)
        .then_some(entry.dwFileAttributes & FILE_ATTRIBUTE_HIDDEN != 0)
}

pub(super) fn observe(
    directory: &Directory,
    expression: &Path,
    follow: bool,
) -> Result<EntryObservation, super::InspectionFailure> {
    if !expression.is_absolute() {
        current_address(directory)?;
    }
    let path = directory.path.join(expression);
    let file = match open(&path, FILE_READ_ATTRIBUTES, OPEN_EXISTING, follow) {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            return match parent_reports_non_directory(&path) {
                Some(hidden) => Err(super::InspectionFailure::Leaf { error, hidden }),
                None => Err(error.into()),
            };
        }
        result => result?,
    };
    let attributes = basic(&file)?.FileAttributes;
    let kind = if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        EntryKind::Reparse
    } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    let hidden = attributes & FILE_ATTRIBUTE_HIDDEN != 0;
    let signature = if kind == EntryKind::File {
        Some(
            signature(&file).map_err(|e| super::InspectionFailure::Leaf {
                error: e.into_io_error(),
                hidden,
            })?,
        )
    } else {
        None
    };
    Ok(EntryObservation {
        hidden,
        identity: match signature {
            Some(s) => s.identity,
            None => identity(&file)?,
        },
        kind,
        file: signature,
    })
}
pub(super) fn open_file(directory: &Directory, name: &OsStr, follow: bool) -> io::Result<File> {
    current_address(directory)?;
    open(
        &directory.path.join(name),
        GENERIC_READ,
        OPEN_EXISTING,
        follow,
    )
}
pub(super) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    file.seek_read(buffer, offset)
}
pub(super) fn create_directory(directory: &Directory, name: &OsStr) -> io::Result<()> {
    current_address(directory)?;
    std::fs::create_dir(directory.path.join(name))
}
pub(super) fn create_file(directory: &Directory, name: &OsStr) -> io::Result<File> {
    current_address(directory)?;
    open(
        &directory.path.join(name),
        GENERIC_READ | GENERIC_WRITE | DELETE,
        CREATE_NEW,
        false,
    )
}
pub(super) fn remove(directory: &Directory, name: &OsStr, is_directory: bool) -> io::Result<()> {
    current_address(directory)?;
    if is_directory {
        std::fs::remove_dir(directory.path.join(name))
    } else {
        std::fs::remove_file(directory.path.join(name))
    }
}
pub(super) fn publish(
    directory: &Directory,
    file: &File,
    _from: &OsStr,
    to: &OsStr,
) -> io::Result<()> {
    let identity = current_address(directory)?;
    let target = open(
        &directory.path,
        FILE_ADD_FILE | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        OPEN_EXISTING,
        directory.follow,
    )?;
    if identity != self::identity(&target)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Publication directory address changed",
        ));
    }
    let to: Vec<_> = to.encode_wide().collect();
    rename_held(file, &target, &to)
}

#[derive(Debug)]
struct NtRenameError {
    status: i32,
    win32: u32,
}
impl std::fmt::Display for NtRenameError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "NTSTATUS 0x{:08X}; Win32 {}",
            self.status as u32, self.win32
        )
    }
}
impl std::error::Error for NtRenameError {}

pub(super) fn rename_status(error: &io::Error) -> Option<(i32, u32)> {
    let native = error.get_ref()?.downcast_ref::<NtRenameError>()?;
    Some((native.status, native.win32))
}

fn rename_held(file: &File, directory: &File, to: &[u16]) -> io::Result<()> {
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_INFORMATION, FileRenameInformation, NtSetInformationFile,
    };
    use windows_sys::Win32::Foundation::{RtlNtStatusToDosError, STATUS_SUCCESS};
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    let offset = offset_of!(FILE_RENAME_INFORMATION, FileName);
    let name_bytes = size_of_val(to);
    let bytes = size_of::<FILE_RENAME_INFORMATION>() + name_bytes;
    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let request = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    // SAFETY: the aligned writable buffer holds the native header and the full
    // UTF-16 component. Zero initialization leaves ReplaceIfExists false. Both
    // handles are live and the staging file is opened for synchronous I/O.
    let status = unsafe {
        (*request).FileNameLength = name_bytes as u32;
        (*request).RootDirectory = directory.as_raw_handle();
        std::ptr::copy_nonoverlapping(
            to.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(offset).cast(),
            to.len(),
        );
        let mut io: IO_STATUS_BLOCK = zeroed();
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut io,
            request.cast(),
            bytes as u32,
            FileRenameInformation,
        )
    };
    if status == STATUS_SUCCESS {
        return Ok(());
    }
    // SAFETY: the translation accepts any returned native status code.
    let win32 = unsafe { RtlNtStatusToDosError(status) };
    let kind = io::Error::from_raw_os_error(win32 as i32).kind();
    Err(io::Error::new(kind, NtRenameError { status, win32 }))
}

#[test]
fn volume_guid_requires_a_local_guid_prefix_and_ignores_path_units() {
    let parse = |text: &str| path::volume_guid(&text.encode_utf16().collect::<Vec<_>>());
    assert_eq!(
        parse(r"\\?\Volume{04e07369-0000-0000-0000-010000000000}\file"),
        Some((0x04e07369_0000_0000_0000_010000000000, false)),
    );
    for root in [
        r"\\?\Volume{04e07369-0000-0000-0000-010000000000}",
        r"\\?\Volume{04e07369-0000-0000-0000-010000000000}\",
    ] {
        assert_eq!(
            parse(root),
            Some((0x04e07369_0000_0000_0000_010000000000, true))
        );
    }
    for path in [
        r"\\?\UNC\server\folder\file",
        r"\\?\Volume{00000000-0000-0000-0000-000000000000}\file",
        r"\\?\Volume{04e07369_0000-0000-0000-010000000000}\file",
    ] {
        assert_eq!(parse(path), None, "{path}");
    }
}
