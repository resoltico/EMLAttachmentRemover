//! Read-only observations of temporary copies in planned output directories.
use crate::fs::{BoundDirectory, EntryKind, Identity, staging_name};
use crate::{MAX_COLLECTED_PATH_BYTES, MAX_DIRECTORY_ENTRIES, RunControl, request::native_bytes};
use std::{collections::HashSet, path::PathBuf};

/// One observed temporary file. Its path may also belong to a live copy run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResidualFile {
    /// Address reported during this run's read-only observation.
    pub path: PathBuf,
    /// Observed size at the time of inspection.
    pub bytes: u64,
}

/// Observed temporary files in one planned copy directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Residue {
    /// Directory whose entries were observed.
    pub directory: PathBuf,
    /// Number of matching ordinary files found within the scan bound.
    pub count: usize,
    /// Bounded sample of the matching files.
    pub paths: Vec<ResidualFile>,
}

#[derive(Default)]
pub(super) struct ResidueScan {
    seen: HashSet<Identity>,
    examined: usize,
    detail_bytes: usize,
    records: Vec<Residue>,
}
impl ResidueScan {
    pub(super) fn take_records(self) -> Vec<Residue> {
        self.records
    }

    pub(super) fn inspect(&mut self, directory: &BoundDirectory, control: &RunControl) {
        if self.examined == MAX_DIRECTORY_ENTRIES || !self.seen.insert(directory.identity()) {
            return;
        }
        let Ok(entries) = directory.read_entries() else {
            return;
        };
        let mut count = 0;
        let mut files = Vec::new();
        for entry in entries {
            if control.is_stopped() || self.examined == MAX_DIRECTORY_ENTRIES {
                break;
            }
            self.examined += 1;
            let Ok(name) = entry else { break };
            if !staging_name(&name) {
                continue;
            }
            let Ok(observed) = directory.observe_child(&name) else {
                continue;
            };
            if observed.kind != EntryKind::File {
                continue;
            }
            let Some(file) = observed.file else { continue };
            count += 1;
            if files.len() == 64 {
                continue;
            }
            let path = directory.requested_path().join(name);
            let Some(next) = self
                .detail_bytes
                .checked_add(native_bytes(&path))
                .filter(|&next| next <= MAX_COLLECTED_PATH_BYTES)
            else {
                continue;
            };
            self.detail_bytes = next;
            files.push(ResidualFile {
                path,
                bytes: file.size,
            });
        }
        if count != 0 {
            files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
            self.records.push(Residue {
                directory: directory.requested_path().to_owned(),
                count,
                paths: files,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_entries_are_reported_once_and_left_in_place() {
        let folder = tempfile::tempdir().unwrap();
        let staging = folder
            .path()
            .join(".emlattachmentremover-0123456789abcdef0123456789abcdef.tmp");
        std::fs::write(&staging, b"unfinished copy").unwrap();
        let other = folder.path().join(".emlattachmentremover-user-note.tmp");
        std::fs::write(&other, b"user file").unwrap();
        let directory = BoundDirectory::open(folder.path()).unwrap();
        let control = RunControl::default();
        let mut scan = ResidueScan::default();
        scan.inspect(&directory, &control);
        scan.inspect(&directory, &control);
        let records = scan.take_records();
        assert_eq!(
            records,
            [Residue {
                directory: folder.path().to_owned(),
                count: 1,
                paths: vec![ResidualFile {
                    path: staging.clone(),
                    bytes: 15
                }]
            }]
        );
        assert_eq!(std::fs::read(&staging).unwrap(), b"unfinished copy");
        assert_eq!(std::fs::read(&other).unwrap(), b"user file");
    }
}
