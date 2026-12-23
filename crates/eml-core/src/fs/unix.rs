//! Descriptor-relative Unix operations.
use super::{
    BoundFileError, EntryKind, EntryObservation, EntryToCreate, FileSignature, Identity,
    PublicationCapability, SyncReceipt, sync_receipt,
};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags, RenameFlags};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::{fd::OwnedFd, unix::ffi::OsStringExt},
    path::Path,
};
pub(super) struct Directory(OwnedFd);
pub(super) struct Entries(fs::Dir);
fn identity(stat: &fs::Stat) -> io::Result<Identity> {
    if stat.st_ino == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Filesystem did not supply a usable file identity",
        ));
    }
    #[cfg_attr(
        target_os = "linux",
        expect(
            clippy::unnecessary_cast,
            reason = "Linux already supplies a 64-bit device number"
        )
    )]
    Ok(Identity::Posix {
        device: stat.st_dev as u64,
        inode: stat.st_ino,
    })
}
pub(super) fn open_directory(
    parent: Option<&Directory>,
    path: &Path,
    follow: bool,
) -> io::Result<Directory> {
    let mut flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    if !follow {
        flags |= OFlags::NOFOLLOW;
    }
    Ok(Directory(match parent {
        Some(parent) => fs::openat(&parent.0, path, flags, Mode::empty())?,
        None => fs::open(path, flags, Mode::empty())?,
    }))
}
pub(super) fn directory_identity(directory: &Directory) -> io::Result<Identity> {
    let stat = fs::fstat(&directory.0)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Held object is not a directory",
        ));
    }
    identity(&stat)
}
pub(super) fn parent_directory(directory: &Directory) -> io::Result<Option<Directory>> {
    let parent = open_directory(Some(directory), Path::new(".."), false)?;
    if directory_identity(&parent)? == directory_identity(directory)?
        && same_mount_view(&parent, directory)
    {
        return Ok(None);
    }
    Ok(Some(parent))
}

#[cfg(target_os = "linux")]
pub(super) fn same_mount_view(left: &Directory, right: &Directory) -> bool {
    use rustix::fs::StatxFlags;
    let mount = |dir: &Directory| {
        let stat = fs::statx(&dir.0, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID).ok()?;
        StatxFlags::from_bits_truncate(stat.stx_mask)
            .contains(StatxFlags::MNT_ID)
            .then_some(stat.stx_mnt_id)
    };
    mount(left).is_some_and(|id| mount(right) == Some(id))
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Darwin represents the opaque fsid_t as two native integers"
)]
fn mount_id(stat: &fs::StatFs) -> [i32; 2] {
    // SAFETY: Darwin's repr(C) fsid_t contains exactly two i32 values.
    unsafe { std::mem::transmute(stat.f_fsid) }
}

#[cfg(target_os = "macos")]
pub(super) fn same_mount_view(left: &Directory, right: &Directory) -> bool {
    fs::fstatfs(&left.0)
        .ok()
        .zip(fs::fstatfs(&right.0).ok())
        .is_some_and(|(a, b)| {
            mount_id(&a) == mount_id(&b)
                && a.f_mntonname == b.f_mntonname
                && a.f_mntfromname == b.f_mntfromname
        })
}

pub(super) fn name_limit(directory: &Directory) -> io::Result<usize> {
    Ok(usable_name_limit(fs::fstatvfs(&directory.0)?.f_namemax))
}
fn usable_name_limit(observed: u64) -> usize {
    use std::num::NonZeroUsize;

    usize::try_from(observed)
        .ok()
        .and_then(NonZeroUsize::new)
        .map_or(255, NonZeroUsize::get)
}
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "macOS volume capability observation requires fgetattrlist"
)]
fn volume_capabilities(directory: &Directory) -> io::Result<libc::vol_capabilities_attr_t> {
    use std::{mem::size_of, os::fd::AsRawFd, ptr::from_mut};

    #[repr(C)]
    struct VolumeCapabilities {
        length: u32,
        capabilities: libc::vol_capabilities_attr_t,
    }
    let mut request = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_CAPABILITIES,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut result = VolumeCapabilities {
        length: 0,
        capabilities: libc::vol_capabilities_attr_t {
            capabilities: [0; 4],
            valid: [0; 4],
        },
    };
    // SAFETY: both ABI structures are writable and the output size is exact.
    if unsafe {
        libc::fgetattrlist(
            directory.0.as_raw_fd(),
            from_mut(&mut request).cast(),
            from_mut(&mut result).cast(),
            size_of::<VolumeCapabilities>(),
            0,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        return Err(error);
    }
    if result.length as usize != size_of::<VolumeCapabilities>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete volume capabilities",
        ));
    }
    Ok(result.capabilities)
}

#[cfg(target_os = "macos")]
fn exclusive_rename_supported(directory: &Directory) -> io::Result<bool> {
    let caps = match volume_capabilities(directory) {
        Ok(caps) => caps,
        Err(error) if error.kind() == io::ErrorKind::Unsupported => return Ok(true),
        Err(error) => return Err(error),
    };
    let index = libc::VOL_CAPABILITIES_INTERFACES;
    let exclusive = libc::VOL_CAP_INT_RENAME_EXCL;
    Ok(caps.valid[index] & exclusive == 0 || caps.capabilities[index] & exclusive != 0)
}

#[cfg(target_os = "macos")]
fn is_apfs(stat: &fs::StatFs) -> bool {
    stat.f_fstypename
        .iter()
        .take(5)
        .map(|&byte| byte as u8)
        .eq(b"apfs\0".iter().copied())
}

/// Kernel-reported spelling of a held local APFS directory.
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Darwin F_GETPATH writes into a fixed native path buffer"
)]
pub(super) fn local_apfs_key(directory: &Directory) -> Option<super::ApfsWalkKey> {
    use std::os::fd::AsRawFd;

    let stat = fs::fstatfs(&directory.0).ok()?;
    if !is_apfs(&stat) || stat.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return None;
    }
    let mut buffer = [0u8; libc::MAXPATHLEN as usize];
    // SAFETY: the live fd and the writable MAXPATHLEN buffer satisfy F_GETPATH.
    if unsafe {
        libc::fcntl(
            directory.0.as_raw_fd(),
            libc::F_GETPATH,
            buffer.as_mut_ptr(),
        )
    } != 0
    {
        return None;
    }
    let len = buffer.iter().position(|&byte| byte == 0)?;
    let path = std::path::PathBuf::from(OsString::from_vec(buffer[..len].to_vec()));
    path.is_absolute().then_some(super::ApfsWalkKey {
        path,
        mount: mount_id(&stat),
    })
}

#[cfg(target_os = "macos")]
pub(super) fn name_comparison(directory: &Directory) -> super::NameComparison {
    use super::NameComparison;
    if !fs::fstatfs(&directory.0).is_ok_and(|stat| is_apfs(&stat)) {
        return NameComparison::Exact;
    }
    let Ok(caps) = volume_capabilities(directory) else {
        return NameComparison::Exact;
    };
    let index = libc::VOL_CAPABILITIES_FORMAT;
    let bit = libc::VOL_CAP_FMT_CASE_SENSITIVE;
    if caps.valid[index] & bit == 0 {
        NameComparison::Exact
    } else {
        NameComparison::Apfs {
            case_sensitive: caps.capabilities[index] & bit != 0,
        }
    }
}

/// Case-insensitive grouping uses compatibility normalization and full
/// case folding and can group more names than APFS aliases.
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Core Foundation normalization requires a valid mutable string"
)]
pub(super) fn apfs_name_key(name: &OsStr, case_sensitive: bool) -> Option<OsString> {
    use objc2_core_foundation::{
        CFMutableString, CFString, CFStringCompareFlags, CFStringNormalizationForm as Form,
    };

    let text = name.to_str()?;
    if text.is_ascii() {
        return Some(if case_sensitive {
            name.to_owned()
        } else {
            name.to_ascii_lowercase()
        });
    }

    let text = CFString::from_str(text);
    let normalized = CFMutableString::new_copy(None, 0, Some(&text))?;
    // SAFETY: Core Foundation returned an owned mutable string, with no aliases.
    unsafe { CFMutableString::normalize(Some(&normalized), Form::D) };
    if case_sensitive {
        return Some(normalized.to_string().into());
    }

    // SAFETY: the string is still exclusively held and each form is defined.
    unsafe { CFMutableString::normalize(Some(&normalized), Form::KC) };
    CFMutableString::fold(
        Some(&normalized),
        CFStringCompareFlags::CompareCaseInsensitive,
        None,
    );
    unsafe { CFMutableString::normalize(Some(&normalized), Form::D) };
    Some(normalized.to_string().into())
}

#[cfg(target_os = "linux")]
pub(super) fn name_comparison(directory: &Directory) -> super::NameComparison {
    use super::NameComparison;
    // FS_IOC_GETFLAGS exposes this bit on filesystems that report case folding.
    const FS_CASEFOLD_FL: u32 = 0x4000_0000;
    if fs::ioctl_getflags(&directory.0).is_ok_and(|flags| flags.bits() & FS_CASEFOLD_FL != 0) {
        NameComparison::AsciiInsensitive
    } else {
        NameComparison::Exact
    }
}

pub(super) fn publication_capability(_directory: &Directory) -> io::Result<PublicationCapability> {
    #[cfg(target_os = "macos")]
    let rename_supported = exclusive_rename_supported(_directory)?;
    // Linux exposes no read-only query for RENAME_NOREPLACE support.
    #[cfg(not(target_os = "macos"))]
    let rename_supported = true;
    Ok(PublicationCapability::from_rename_support(rename_supported))
}

pub(super) fn publication_mount_access(directory: &Directory) -> io::Result<PublicationCapability> {
    #[cfg(target_os = "macos")]
    let read_only = fs::fstatfs(&directory.0)?.f_flags & libc::MNT_RDONLY as u32 != 0;
    #[cfg(not(target_os = "macos"))]
    let read_only = fs::fstatvfs(&directory.0)?
        .f_flag
        .contains(fs::StatVfsMountFlags::RDONLY);
    Ok(if read_only {
        PublicationCapability::ReadOnly
    } else {
        PublicationCapability::Supported
    })
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Rustix access flags do not expose Darwin's extended rights"
)]
pub(super) fn entry_creation_access_macos(
    directory: &Directory,
    entry: EntryToCreate,
) -> io::Result<PublicationCapability> {
    use std::os::fd::AsRawFd;

    // Darwin sys/unistd.h extended modes; ordinary W_OK asks for both add rights.
    const ADD_FILE: libc::c_int = 1 << 10;
    const SEARCH: libc::c_int = 1 << 11;
    const ADD_SUBDIRECTORY: libc::c_int = 1 << 13;
    let rights = SEARCH
        | match entry {
            EntryToCreate::File => ADD_FILE,
            EntryToCreate::Directory => ADD_SUBDIRECTORY,
        };
    // SAFETY: the held directory descriptor and NUL-terminated path are valid.
    let result = unsafe {
        libc::faccessat(
            directory.0.as_raw_fd(),
            c".".as_ptr(),
            rights,
            libc::AT_EACCESS,
        )
    };
    if result == 0 {
        return Ok(PublicationCapability::Supported);
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
    ) || error.kind() == io::ErrorKind::Unsupported
    {
        // A broad W_OK denial cannot establish denial of one add right.
        return Ok(PublicationCapability::Indeterminate);
    }
    PublicationCapability::from_access(Err(error))
}

#[cfg(target_os = "macos")]
pub(super) use entry_creation_access_macos as entry_creation_access;

#[cfg(not(target_os = "macos"))]
pub(super) fn entry_creation_access(
    directory: &Directory,
    _: EntryToCreate,
) -> io::Result<PublicationCapability> {
    PublicationCapability::from_access(
        fs::accessat(
            &directory.0,
            ".",
            fs::Access::WRITE_OK | fs::Access::EXEC_OK,
            AtFlags::EACCESS,
        )
        .map_err(Into::into),
    )
}

#[cfg(target_os = "linux")]
#[test]
fn entry_creation_requires_both_write_and_search_permissions() {
    use std::{fs as std_fs, os::unix::fs::PermissionsExt};
    if rustix::process::geteuid().is_root() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let directory = open_directory(None, root.path(), true).unwrap();
    for (mode, expected) in [
        (0o700, PublicationCapability::Supported),
        (0o500, PublicationCapability::Denied),
        (0o600, PublicationCapability::Denied),
    ] {
        std_fs::set_permissions(root.path(), std_fs::Permissions::from_mode(mode)).unwrap();
        let actual = entry_creation_access(&directory, EntryToCreate::File);
        std_fs::set_permissions(root.path(), std_fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(actual.unwrap(), expected, "permissions {mode:o}");
    }
}

/// Request the stronger Darwin flush after portable fsync has succeeded.
#[cfg(target_os = "macos")]
pub(super) fn strong_file_sync(file: &File) -> (SyncReceipt, io::Result<()>) {
    use super::{SyncMethod, SyncState};
    use rustix::io::Errno;

    let (method, state, native_code, result) = match fs::fcntl_fullfsync(file) {
        Ok(()) => (
            SyncMethod::FsyncFullfsync,
            SyncState::Succeeded,
            None,
            Ok(()),
        ),
        Err(error) if matches!(error, Errno::INVAL | Errno::NOTSUP | Errno::OPNOTSUPP) => (
            SyncMethod::FsyncFullfsyncUnsupported,
            SyncState::Succeeded,
            Some(i64::from(error.raw_os_error())),
            Ok(()),
        ),
        Err(error) => (
            SyncMethod::FsyncFullfsync,
            SyncState::Failed,
            Some(i64::from(error.raw_os_error())),
            Err(error.into()),
        ),
    };
    (
        SyncReceipt {
            method,
            state,
            native_code,
        },
        result,
    )
}

pub(super) fn sync_directory(directory: &Directory) -> SyncReceipt {
    sync_receipt(&fs::fsync(&directory.0).map_err(io::Error::from), true)
}
pub(super) fn entries(directory: &Directory) -> io::Result<Entries> {
    Ok(Entries(fs::Dir::read_from(&directory.0)?))
}
pub(super) fn next_entry(entries: &mut Entries) -> Option<io::Result<OsString>> {
    entries.0.next().map(|entry| {
        entry
            .map(|entry| OsString::from_vec(entry.file_name().to_bytes().to_vec()))
            .map_err(Into::into)
    })
}
fn file_signature(stat: &fs::Stat) -> Result<FileSignature, BoundFileError> {
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(BoundFileError::NotRegular);
    }
    if stat.st_size < 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Negative file length").into());
    }
    Ok(FileSignature {
        identity: identity(stat)?,
        size: stat.st_size as u64,
        modified_native: [stat.st_mtime, nanos(stat.st_mtime_nsec)?],
        changed_native: [stat.st_ctime, nanos(stat.st_ctime_nsec)?],
    })
}
fn nanos(value: impl TryInto<i64>) -> io::Result<i64> {
    value
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid native timestamp"))
}
pub(super) fn signature(file: &File) -> Result<FileSignature, BoundFileError> {
    file_signature(&fs::fstat(file)?)
}
pub(super) fn observe(
    directory: &Directory,
    path: &Path,
    follow: bool,
) -> Result<EntryObservation, super::InspectionFailure> {
    let flags = if follow {
        AtFlags::empty()
    } else {
        AtFlags::SYMLINK_NOFOLLOW
    };
    let stat = match fs::statat(&directory.0, path, flags) {
        Err(error)
            if follow
                && error == rustix::io::Errno::ACCESS
                && fs::statat(&directory.0, path, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(
                    |entry| {
                        !matches!(
                            FileType::from_raw_mode(entry.st_mode),
                            FileType::Directory | FileType::Symlink
                        )
                    },
                ) =>
        {
            return Err(super::InspectionFailure::Leaf {
                error: error.into(),
                hidden: false,
            });
        }
        result => result.map_err(io::Error::from)?,
    };
    let kind = match FileType::from_raw_mode(stat.st_mode) {
        FileType::RegularFile => EntryKind::File,
        FileType::Directory => EntryKind::Directory,
        FileType::Symlink => EntryKind::Symlink,
        _ => EntryKind::Special,
    };
    let signature = if kind == EntryKind::File {
        Some(
            file_signature(&stat).map_err(|e| super::InspectionFailure::Leaf {
                error: e.into_io_error(),
                hidden: false,
            })?,
        )
    } else {
        None
    };
    Ok(EntryObservation {
        hidden: false,
        identity: match signature {
            Some(s) => s.identity,
            None => identity(&stat)?,
        },
        kind,
        file: signature,
    })
}
pub(super) fn open_file(directory: &Directory, name: &OsStr, follow: bool) -> io::Result<File> {
    let mut flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    if !follow {
        flags |= OFlags::NOFOLLOW;
    }
    Ok(File::from(fs::openat(
        &directory.0,
        name,
        flags,
        Mode::empty(),
    )?))
}
pub(super) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    Ok(rustix::io::pread(file, buffer, offset)?)
}
pub(super) fn create_directory(directory: &Directory, name: &OsStr) -> io::Result<()> {
    Ok(fs::mkdirat(&directory.0, name, Mode::from_raw_mode(0o777))?)
}
pub(super) fn create_file(directory: &Directory, name: &OsStr) -> io::Result<File> {
    Ok(File::from(fs::openat(
        &directory.0,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?))
}
pub(super) fn remove(directory: &Directory, name: &OsStr, is_directory: bool) -> io::Result<()> {
    Ok(fs::unlinkat(
        &directory.0,
        name,
        if is_directory {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        },
    )?)
}
pub(super) fn publish(directory: &Directory, _: &File, from: &OsStr, to: &OsStr) -> io::Result<()> {
    let rename = || fs::renameat_with(&directory.0, from, &directory.0, to, RenameFlags::NOREPLACE);
    #[cfg(target_os = "linux")]
    {
        publish_with(directory, from, to, rename)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(rename()?)
    }
}
#[cfg(target_os = "linux")]
fn publish_with(
    directory: &Directory,
    from: &OsStr,
    to: &OsStr,
    rename: impl FnOnce() -> Result<(), rustix::io::Errno>,
) -> io::Result<()> {
    match rename() {
        Ok(()) => Ok(()),
        // Some Linux filesystems implement linkat but not RENAME_NOREPLACE.
        #[cfg(target_os = "linux")]
        Err(rustix::io::Errno::INVAL) => {
            fs::linkat(&directory.0, from, &directory.0, to, AtFlags::empty())?;
            Ok(fs::unlinkat(&directory.0, from, AtFlags::empty())?)
        }
        Err(error) => Err(error.into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn file_receipt_distinguishes_darwin_flush_from_namespace_fsync() {
        let root = tempfile::tempdir().unwrap();
        let dir = super::super::BoundDirectory::open(root.path()).unwrap();
        let staged = dir.stage_bytes(b"complete candidate", || Ok(())).unwrap();
        assert!(staged.file_sync().succeeded());
        assert!(matches!(
            staged.file_sync().method,
            super::super::SyncMethod::FsyncFullfsync
                | super::super::SyncMethod::FsyncFullfsyncUnsupported
        ));
        assert_eq!(dir.sync_namespace().method, super::super::SyncMethod::Fsync);
        assert!(staged.cleanup().succeeded());
    }

    #[test]
    fn name_limit_preserves_positive_values_and_defaults_when_absent() {
        for (observed, expected) in [(0, 255), (1, 1), (31, 31), (255, 255), (1024, 1024)] {
            assert_eq!(usable_name_limit(observed), expected);
        }
        #[cfg(target_pointer_width = "32")]
        assert_eq!(usable_name_limit(u64::from(u32::MAX) + 1), 255);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn directory_sync_reports_procfs_einval_as_unsupported() {
        let proc_self = open_directory(None, Path::new("/proc/self"), true).unwrap();
        assert_eq!(
            fs::fstatfs(&proc_self.0).unwrap().f_type,
            fs::PROC_SUPER_MAGIC
        );
        let receipt = sync_directory(&proc_self);
        assert!(receipt.namespace_unsupported());
        assert_eq!(
            receipt.native_code,
            Some(i64::from(rustix::io::Errno::INVAL.raw_os_error()))
        );

        let root = tempfile::tempdir().unwrap();
        let ordinary = open_directory(None, root.path(), true).unwrap();
        assert!(sync_directory(&ordinary).succeeded());
    }

    #[test]
    fn staging_creation_is_exclusive_and_close_on_exec() {
        use std::io::Write;

        let root = tempfile::tempdir().unwrap();
        let directory = open_directory(None, root.path(), true).unwrap();
        let name = OsStr::new("candidate");
        let mut file = create_file(&directory, name).unwrap();
        assert!(
            rustix::io::fcntl_getfd(&file)
                .unwrap()
                .contains(rustix::io::FdFlags::CLOEXEC)
        );
        file.write_all(b"owned staging bytes").unwrap();
        assert_eq!(
            create_file(&directory, name).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            std::fs::read(root.path().join(name)).unwrap(),
            b"owned staging bytes"
        );
    }

    #[test]
    fn directory_open_preserves_native_handle_flags_and_no_follow() {
        let root = tempfile::tempdir().unwrap();
        let directory = open_directory(None, root.path(), true).unwrap();
        assert!(
            fs::fcntl_getfl(&directory.0)
                .unwrap()
                .contains(OFlags::NONBLOCK)
        );
        assert!(
            rustix::io::fcntl_getfd(&directory.0)
                .unwrap()
                .contains(rustix::io::FdFlags::CLOEXEC)
        );

        let file = root.path().join("file");
        std::fs::write(&file, b"ordinary file").unwrap();
        assert_eq!(
            open_directory(None, &file, true).err().unwrap().kind(),
            io::ErrorKind::NotADirectory
        );
        std::os::unix::fs::symlink(".", root.path().join("alias")).unwrap();
        assert!(open_directory(Some(&directory), Path::new("alias"), true).is_ok());
        assert!(open_directory(Some(&directory), Path::new("alias"), false).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unsupported_rename_falls_back_without_replacing_an_existing_name() {
        let root = tempfile::tempdir().unwrap();
        let dir = open_directory(None, root.path(), false).unwrap();
        std::fs::write(root.path().join("staging"), b"complete").unwrap();
        let fallback = || Err(rustix::io::Errno::INVAL);
        publish_with(&dir, OsStr::new("staging"), OsStr::new("final"), fallback).unwrap();
        assert_eq!(
            std::fs::read(root.path().join("final")).unwrap(),
            b"complete"
        );
        assert!(!root.path().join("staging").exists());
        std::fs::write(root.path().join("staging"), b"loser").unwrap();
        assert_eq!(
            publish_with(&dir, OsStr::new("staging"), OsStr::new("final"), fallback)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            std::fs::read(root.path().join("final")).unwrap(),
            b"complete"
        );
        assert_eq!(
            std::fs::read(root.path().join("staging")).unwrap(),
            b"loser"
        );
    }
}
