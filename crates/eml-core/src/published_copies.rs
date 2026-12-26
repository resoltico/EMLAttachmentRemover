//! Batch-owned observations used only when counting skipped copy names.
use crate::fs::{BoundDirectory, FileSignature, Identity};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    sync::{Arc, Mutex},
};

pub(super) struct PublishedEntry {
    directory: Identity,
    name: OsString,
    signature: FileSignature,
}

impl PublishedEntry {
    pub(super) fn verified(
        directory: &BoundDirectory,
        name: &OsStr,
        signature: FileSignature,
    ) -> Self {
        Self {
            directory: directory.identity(),
            name: directory.name_comparison().key(name),
            signature,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct PublishedCopies(Arc<Mutex<HashMap<Identity, PublishedEntry>>>);

impl PublishedCopies {
    pub(super) fn same_batch(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(super) fn extend(&self, entries: Vec<PublishedEntry>) {
        if entries.is_empty() {
            return;
        }
        let mut saved = self.0.lock().expect("publication history lock poisoned");
        for entry in entries {
            if saved.len() < crate::MAX_COLLECTED_ITEMS
                || saved.contains_key(&entry.signature.identity)
            {
                saved.insert(entry.signature.identity, entry);
            }
        }
    }

    pub(super) fn contains(
        &self,
        directory: &BoundDirectory,
        name: &OsStr,
        signature: FileSignature,
    ) -> bool {
        let key = {
            let saved = self.0.lock().expect("publication history lock poisoned");
            let Some(entry) = saved.get(&signature.identity) else {
                return false;
            };
            if entry.directory != directory.identity() || entry.signature != signature {
                return false;
            }
            if name == entry.name {
                return true;
            }
            entry.name.clone()
        };
        directory.name_comparison().key(name) == key
    }
}
