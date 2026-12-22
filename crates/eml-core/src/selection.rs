//! Captured native selection operations. No source data or namespace writes.
use crate::fs::{BoundDirectory, EntryKind, EntryObservation};
use std::{
    borrow::Cow,
    io,
    path::{Path, PathBuf},
};

pub(super) enum SelectionError {
    Io(io::Error),
}
impl From<io::Error> for SelectionError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
pub(super) struct WorkingContext {
    cwd: BoundDirectory,
    #[cfg(target_os = "macos")]
    apfs_anchor: Option<PathBuf>,
    #[cfg(windows)]
    paths: crate::fs::PathContext,
}
impl WorkingContext {
    pub(super) fn capture(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let cwd = BoundDirectory::open(path)?;
            Ok(Self {
                #[cfg(target_os = "macos")]
                apfs_anchor: cwd.apfs_walk_key().map(|key| key.path),
                cwd,
            })
        }
        #[cfg(windows)]
        {
            let paths = crate::fs::PathContext::capture(path)?;
            let cwd = BoundDirectory::open(&paths.resolve(path)?)?;
            Ok(Self { cwd, paths })
        }
    }
    pub(super) fn operand(&self, root: &Path, suffix: &Path) -> io::Result<PathBuf> {
        if root.as_os_str().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Empty selection does not denote a native path",
            ));
        }
        #[cfg(unix)]
        {
            Ok(append(root, suffix))
        }
        #[cfg(windows)]
        {
            let complete = append(&self.paths.resolve(root)?, suffix);
            // The result is already extended: this branch validates/preserves
            // the complete literal operand, without ordinary Win32 renormalization.
            self.paths.resolve(&complete)
        }
    }
    pub(super) fn key<'a>(&self, native: &'a Path) -> Cow<'a, Path> {
        #[cfg(unix)]
        {
            if native.is_absolute() {
                Cow::Borrowed(native)
            } else {
                Cow::Owned(self.cwd.requested_path().join(native))
            }
        }
        #[cfg(windows)]
        {
            Cow::Borrowed(native)
        }
    }
    pub(super) fn traversal_key(&self, root: &Path, suffix: &Path) -> Option<PathBuf> {
        let operand = self.operand(root, suffix).ok()?;
        Some(self.traversal_key_for_operand(&operand))
    }

    pub(super) fn traversal_key_for_operand(&self, operand: &Path) -> PathBuf {
        // Keep a working-relative key without repeating the captured anchor
        // in every selected root. Do not simplify parent components.
        let route = operand
            .strip_prefix(self.cwd.requested_path())
            .unwrap_or(operand);
        route
            .components()
            .filter(|part| *part != std::path::Component::CurDir)
            .collect()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn apfs_traversal_key(
        &self,
        directory: &BoundDirectory,
    ) -> Option<crate::fs::ApfsWalkKey> {
        let mut key = directory.apfs_walk_key()?;
        if let Some(anchor) = &self.apfs_anchor
            && let Ok(suffix) = key.path.strip_prefix(anchor)
        {
            key.path = suffix.to_owned();
        }
        Some(key)
    }

    /// The absolute spelling of the working directory must still name the
    /// captured route. A Linux bind mount can share the inode and device while
    /// exposing a different subtree.
    pub(super) fn same_working_view(&self) -> bool {
        #[cfg(unix)]
        {
            BoundDirectory::open(self.cwd.requested_path())
                .is_ok_and(|current| self.cwd.same_traversal_view(&current))
        }
        #[cfg(windows)]
        {
            self.check_working_address().is_ok_and(|same| same)
        }
    }

    pub(super) fn same_spelling(&self, left: &Path, right: &Path) -> bool {
        self.key(left).as_os_str() == self.key(right).as_os_str()
    }
    pub(super) fn observe(&self, expression: &Path) -> Result<EntryObservation, SelectionError> {
        #[cfg(unix)]
        {
            Ok(self.cwd.observe_selected(expression)?)
        }
        #[cfg(windows)]
        {
            Ok(self
                .cwd
                .observe_selected(&self.paths.resolve(expression)?)?)
        }
    }
    pub(super) fn inspect_operand(
        &self,
        operand: &Path,
    ) -> Result<EntryObservation, crate::fs::InspectionFailure> {
        self.cwd.inspect_selected(operand)
    }
    pub(super) fn directory(&self, expression: &Path) -> Result<BoundDirectory, SelectionError> {
        #[cfg(unix)]
        {
            Ok(self.cwd.open_selected(expression)?)
        }
        #[cfg(windows)]
        {
            Ok(BoundDirectory::open(&self.paths.resolve(expression)?)?)
        }
    }
    pub(super) fn observe_unfollowed(
        &self,
        expression: &Path,
    ) -> Result<EntryObservation, SelectionError> {
        let operand = self.operand(expression, Path::new(""))?;
        let normalized: PathBuf = operand.components().collect();
        Ok(self.cwd.observe_entry(&normalized)?)
    }
    pub(super) fn parent_identity(
        &self,
        expression: &Path,
    ) -> Result<crate::fs::Identity, SelectionError> {
        let parent = expression
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let observed = self.observe(parent)?;
        if observed.kind != EntryKind::Directory {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Selected source parent is not an ordinary directory",
            )
            .into());
        }
        Ok(observed.identity)
    }
    /// Use a native leaf spelling only when it proves the same captured entry.
    /// Failure leaves spelling conservative: long/unreadable paths gain no new error.
    pub(super) fn entry_name(
        &self,
        expression: &Path,
        signature: crate::fs::FileSignature,
        parent: crate::fs::Identity,
    ) -> Option<std::ffi::OsString> {
        let operand = self.operand(expression, Path::new("")).ok()?;
        if self.cwd.observe_entry(&operand).ok()?.kind != EntryKind::File {
            return None;
        }
        let absolute = if operand.is_absolute() {
            operand
        } else {
            self.cwd.requested_path().join(operand)
        };
        let canonical = std::fs::canonicalize(absolute).ok()?;
        if self.parent_identity(&canonical).ok()? != parent
            || self.observe(&canonical).ok()?.file != Some(signature)
        {
            return None;
        }
        canonical.file_name().map(std::ffi::OsStr::to_owned)
    }
    pub(super) fn check_working_address(&self) -> io::Result<bool> {
        #[cfg(unix)]
        {
            Ok(true)
        } // Relative selection itself stays anchored to the held descriptor.
        #[cfg(windows)]
        {
            let current =
                BoundDirectory::open(&self.paths.resolve(self.paths.working_directory())?)?;
            Ok(current.identity() == self.cwd.identity())
        }
    }
}

/// Append discovered native names without changing the admitted root spelling.
pub(super) fn append(root: &Path, suffix: &Path) -> PathBuf {
    if suffix.as_os_str().is_empty() {
        return root.to_owned();
    }
    let bytes = root.as_os_str().as_encoded_bytes();
    let terminal_separator = bytes
        .last()
        .is_some_and(|byte| std::path::is_separator(char::from(*byte)));
    #[cfg(unix)]
    let bare_drive = false;
    #[cfg(windows)]
    let bare_drive = is_bare_windows_drive(bytes);
    let mut joined = root.as_os_str().to_owned();
    if !bytes.is_empty() && !terminal_separator && !bare_drive {
        joined.push(std::path::MAIN_SEPARATOR_STR);
    }
    joined.push(suffix);
    joined.into()
}

#[cfg(windows)]
fn is_bare_windows_drive(bytes: &[u8]) -> bool {
    matches!(bytes, [letter, b':'] if letter.is_ascii_alphabetic())
}

#[test]
fn append_preserves_existing_separators_and_platform_drive_spelling() {
    let child = Path::new("one.eml");
    let spelling = |root| append(Path::new(root), child).into_os_string();
    assert_eq!(spelling("selected//"), "selected//one.eml");
    #[cfg(unix)]
    {
        assert_eq!(spelling("selected\\"), "selected\\/one.eml");
        assert_eq!(spelling("Q:"), "Q:/one.eml");
    }
    #[cfg(windows)]
    {
        assert_eq!(spelling("selected\\"), "selected\\one.eml");
        assert_eq!(spelling("Q:"), "Q:one.eml");
    }
}

#[test]
fn native_leaf_spelling_requires_the_captured_parent_and_file() {
    let root = tempfile::tempdir().unwrap();
    let name = Path::new("mail.eml");
    std::fs::write(root.path().join(name), b"held mail").unwrap();
    std::fs::write(root.path().join("other.eml"), b"another file").unwrap();
    std::fs::create_dir(root.path().join("another-parent")).unwrap();
    let context = WorkingContext::capture(root.path()).unwrap();
    let parent = context.parent_identity(name).ok().unwrap();
    let signature = context.observe(name).ok().unwrap().file.unwrap();
    let other_parent = context
        .observe(Path::new("another-parent"))
        .ok()
        .unwrap()
        .identity;
    let other_file = context
        .observe(Path::new("other.eml"))
        .ok()
        .unwrap()
        .file
        .unwrap();
    assert_eq!(
        context.entry_name(name, signature, parent).as_deref(),
        name.file_name()
    );
    assert!(context.entry_name(name, signature, other_parent).is_none());
    assert!(context.entry_name(name, other_file, parent).is_none());
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    #[test]
    fn complete_literal_operand_uses_backend_limit_and_preserves_name_content() {
        let fixture = tempfile::tempdir().unwrap();
        let context = WorkingContext::capture(fixture.path()).unwrap();
        // Pure operational boundary, not an actual filesystem component claim.
        let base = format!(r"\\?\C:\{}", "x".repeat(32_757));
        let exact = context.operand(Path::new(&base), Path::new("x")).unwrap();
        assert_eq!(exact.as_os_str().encode_wide().count(), 32_766);
        assert!(context.operand(Path::new(&base), Path::new("xx")).is_err());
        let literal = context
            .operand(Path::new(r"\\?\C:\owned"), Path::new(r"folder. \a.eml"))
            .unwrap();
        assert_eq!(
            literal.as_os_str(),
            OsStr::new(r"\\?\C:\owned\folder. \a.eml")
        );
        assert!(
            context
                .operand(Path::new(r"\\?\C:\owned"), Path::new(r"sub\..\escape"))
                .is_err()
        );
        assert!(
            context
                .operand(Path::new(r"\\?\C:\owned"), Path::new("NUL.eml"))
                .is_ok()
        );
        drop(context);
        fixture.close().unwrap();
    }
}
