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
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::FileExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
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
    let info: FILE_ID_INFO = information(file, FileIdInfo)?;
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
fn current_address(directory: &Directory) -> io::Result<()> {
    let current = open(
        &directory.path,
        FILE_READ_ATTRIBUTES,
        OPEN_EXISTING,
        directory.follow,
    )?;
    if identity(&current)? != identity(&directory.file)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Directory address changed",
        ));
    }
    Ok(())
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

fn zone_path(file: &File) -> io::Result<PathBuf> {
    const FLAGS: u32 = FILE_NAME_OPENED | VOLUME_NAME_DOS;
    // SAFETY: the held file handle is valid. A zero-capacity query supplies no buffer.
    let needed =
        unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), std::ptr::null_mut(), 0, FLAGS) };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    if needed as usize > crate::MAX_PATH_UNITS + 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Download mark path is too long",
        ));
    }
    let mut name = vec![0; needed as usize];
    // SAFETY: name has storage for exactly needed UTF-16 units.
    let length = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), needed, FLAGS)
    };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= needed {
        return Err(io::Error::other("Download mark path changed"));
    }
    name.truncate(length as usize);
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
pub(super) fn observe(
    directory: &Directory,
    expression: &Path,
    follow: bool,
) -> Result<EntryObservation, super::InspectionFailure> {
    if !expression.is_absolute() {
        current_address(directory)?;
    }
    let file = open(
        &directory.path.join(expression),
        FILE_READ_ATTRIBUTES,
        OPEN_EXISTING,
        follow,
    )?;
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
        GENERIC_READ | GENERIC_WRITE,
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
pub(super) fn publish(directory: &Directory, from: &OsStr, to: &OsStr) -> io::Result<()> {
    current_address(directory)?;
    let from = path::openable(&directory.path.join(from))?;
    let to = path::openable(&directory.path.join(to))?;
    // SAFETY: two NUL-terminated native paths. Flags deliberately omit
    // MOVEFILE_REPLACE_EXISTING and MOVEFILE_COPY_ALLOWED: no overwrite/copy fallback.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
