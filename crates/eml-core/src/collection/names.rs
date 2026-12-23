//! Stored basenames for explicit files without changing their admitted paths.
use super::*;

impl<F: Fn(&OsStr) -> u64> Collector<'_, '_, F> {
    #[cfg(unix)]
    pub(super) fn collect_explicit_names(&mut self) {
        let mut parents: HashMap<Identity, Vec<(usize, Identity)>> = HashMap::new();
        for (root, item) in self.result.roots.iter().enumerate() {
            if let RootKind::File(signature, parent) = item.kind {
                parents
                    .entry(parent)
                    .or_default()
                    .push((root, signature.identity));
            }
        }
        let mut remaining = MAX_DIRECTORY_ENTRIES;
        let mut names = HashMap::new();
        // Request order determines which distinct parent gets the remaining
        // enumeration budget. Known entry spellings never change I/O authority.
        for root in 0..self.result.roots.len() {
            let RootKind::File(_, parent) = self.result.roots[root].kind else {
                continue;
            };
            let Some(selected) = parents.remove(&parent) else {
                continue;
            };
            if !self.checkpoint() || remaining == 0 {
                break;
            }
            let expression = self.expression(root);
            let parent_path = expression
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let Ok(directory) = self.context().directory(parent_path) else {
                continue;
            };
            if directory.identity() != parent {
                continue;
            }
            let selected_names = selected.iter().filter_map(|&(root, id)| {
                let expression = self.expression(root);
                let name = expression.file_name()?;
                let observed = self.context().observe_unfollowed(expression).ok()?;
                (observed.kind == EntryKind::File && observed.identity == id)
                    .then_some((root, id, name))
            });
            let Some(found) =
                directory_names(&directory, selected_names, &mut remaining, self.control)
            else {
                continue;
            };
            names.extend(found);
        }
        self.result.explicit_basenames = names;
    }

    #[cfg(windows)]
    pub(super) fn collect_explicit_names(&mut self) {
        let mut names = HashMap::new();
        for root in 0..self.result.roots.len() {
            if !self.checkpoint() {
                break;
            }
            if let RootKind::File(signature, parent) = self.result.roots[root].kind
                && let Some(name) =
                    self.context()
                        .entry_name(self.expression(root), signature, parent)
            {
                names.insert(root, name);
            }
        }
        self.result.explicit_basenames = names;
    }
}

#[cfg(unix)]
fn directory_names<'a>(
    directory: &BoundDirectory,
    selected: impl Iterator<Item = (usize, Identity, &'a OsStr)>,
    remaining: &mut usize,
    control: &RunControl,
) -> Option<impl Iterator<Item = (usize, OsString)>> {
    let rule = directory.name_comparison();
    let selections: Vec<_> = selected
        .map(|(root, id, name)| (root, (id, rule.key(name))))
        .collect();
    let mut matched: HashMap<_, Option<OsString>> = selections
        .iter()
        .map(|(_, key)| (key.clone(), None))
        .collect();
    let mut candidates: HashMap<_, Option<OsString>> =
        selections.iter().map(|(_, (id, _))| (*id, None)).collect();
    let mut ambiguous = std::collections::HashSet::new();
    for name in directory.read_entries().ok()? {
        if control.is_stopped() || *remaining == 0 {
            return None;
        }
        *remaining -= 1;
        let name = name.ok()?;
        let Ok(observed) = directory.observe_child(&name) else {
            continue;
        };
        if observed.kind != EntryKind::File {
            continue;
        }
        let Some(candidate) = candidates.get_mut(&observed.identity) else {
            continue;
        };
        if let Some(exact) = matched.get_mut(&(observed.identity, rule.key(&name))) {
            *exact = Some(name.clone());
        }
        if candidate.replace(name).is_some() {
            ambiguous.insert(observed.identity);
        }
    }
    Some(selections.into_iter().filter_map(move |(root, key)| {
        let name = matched.get(&key).and_then(Option::as_ref).or_else(|| {
            if ambiguous.contains(&key.0) {
                None
            } else {
                candidates.get(&key.0).and_then(Option::as_ref)
            }
        })?;
        Some((root, name.clone()))
    }))
}
