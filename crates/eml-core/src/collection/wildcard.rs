//! Windows command-line selection of ordinary email files in one directory.
use super::*;
use crate::fs::NameComparison;
use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;

pub(super) fn pattern(expression: &Path) -> Option<&OsStr> {
    let name = expression.file_name()?;
    (expression
        .as_os_str()
        .as_encoded_bytes()
        .ends_with(name.as_encoded_bytes())
        && name
            .as_encoded_bytes()
            .iter()
            .any(|byte| matches!(byte, b'*' | b'?')))
    .then_some(name)
}

pub(super) fn parent(expression: &Path) -> &Path {
    expression
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

const STAR: u16 = b'*' as u16;
const ANY: u16 = b'?' as u16;

#[derive(Default)]
pub(super) struct PatternSelections<'a> {
    bound: HashMap<PatternKey, Vec<usize>>,
    raw: HashSet<&'a OsStr>,
}

impl<'a> PatternSelections<'a> {
    fn bind_once(
        &mut self,
        expression: &'a Path,
        open: impl FnOnce(&Path) -> Result<BoundDirectory, SelectionError>,
        compare: impl FnOnce(&BoundDirectory) -> NameComparison,
    ) -> Option<Result<(BoundDirectory, NameComparison), SelectionError>> {
        self.raw.insert(expression.as_os_str()).then(|| {
            open(parent(expression)).map(|directory| {
                let comparison = compare(&directory);
                (directory, comparison)
            })
        })
    }
}

#[derive(PartialEq, Eq, Hash)]
struct PatternKey {
    route_hash: u64,
    identity: Identity,
    comparison: NameComparison,
    tokens: Vec<u16>,
}

fn matches_name(pattern: &[u16], name: &[u16]) -> bool {
    let (mut token, mut unit) = (0, 0);
    let mut star = None;
    while unit < name.len() {
        match pattern.get(token) {
            Some(&STAR) => {
                token += 1;
                star = Some((token, unit));
            }
            Some(&value) if value == ANY || value == name[unit] => {
                token += 1;
                unit += 1;
            }
            _ => {
                let Some((after_star, consumed)) = star.as_mut() else {
                    return false;
                };
                *consumed += 1;
                unit = *consumed;
                token = *after_star;
            }
        }
    }
    pattern[token..].iter().all(|&value| value == STAR)
}

impl<'a, F: Fn(&OsStr) -> u64> Collector<'a, '_, F> {
    pub(super) fn bind_pattern(
        &mut self,
        request_index: usize,
        pattern: &OsStr,
        selections: &mut PatternSelections<'a>,
    ) {
        let expression = &self.result.request.paths[request_index];
        let (directory, comparison) = match selections.bind_once(
            expression,
            |parent| self.context().directory(parent),
            BoundDirectory::name_comparison,
        ) {
            None => return,
            Some(Ok(bound)) => bound,
            Some(Err(SelectionError::Io(error))) => {
                self.result.roots.push(Root {
                    request_index,
                    kind: RootKind::path_failure("Wildcard folder could not be opened", error),
                });
                return;
            }
        };
        let mut tokens: Vec<_> = comparison.key(pattern).encode_wide().collect();
        tokens.dedup_by(|left, right| *left == STAR && *right == STAR);
        // The captured native route and held identity both matter. Another
        // route to the same directory may expose a different view. Rebuild
        // matching routes to compare them without retaining expanded paths.
        let route = self
            .context()
            .traversal_key_for_operand(directory.requested_path());
        let selection = PatternKey {
            route_hash: (self.hash)(route.as_os_str()),
            identity: directory.identity(),
            comparison,
            tokens: tokens.clone(),
        };
        let candidates = selections.bound.entry(selection).or_default();
        if candidates.iter().any(|&index| {
            let previous = &self.result.request.paths[index];
            self.context()
                .traversal_key(parent(previous), Path::new(""))
                .as_ref()
                == Some(&route)
        }) {
            return;
        }
        candidates.push(request_index);
        let root = self.result.roots.len();
        self.result.roots.push(Root {
            request_index,
            kind: RootKind::Pattern,
        });
        if let Err(error) = self.scan_pattern(root, &directory, comparison, &tokens) {
            self.result.roots[root].kind = RootKind::Failed(OperationFailure::io(
                ErrorCode::ReadFailed,
                ErrorPhase::Collection,
                "Wildcard discovery could not finish",
                error,
            ));
        }
    }

    fn scan_pattern(
        &mut self,
        root: usize,
        directory: &BoundDirectory,
        comparison: NameComparison,
        pattern: &[u16],
    ) -> io::Result<()> {
        let minimum_units = pattern.iter().filter(|&&unit| unit != STAR).count();
        let mut matched = false;
        for entry in directory.read_entries()? {
            if !self.checkpoint() {
                return Ok(());
            }
            if self.result.examined == MAX_DIRECTORY_ENTRIES {
                self.limit("Directory examination exceeds the entry bound");
                return Ok(());
            }
            self.result.examined += 1;
            let name = entry?;
            if name.as_encoded_bytes().starts_with(b".")
                || reserved_copy_name(&name)
                || !eml_name(&name)
            {
                continue;
            }
            let units: Vec<_> = comparison.key(&name).encode_wide().collect();
            if units.len() < minimum_units || !matches_name(pattern, &units) {
                continue;
            }
            let observation = match directory.inspect_child(&name) {
                Ok(entry) if entry.kind == EntryKind::File && !entry.hidden => {
                    CollectedObservation::File {
                        signature: entry.file.expect("ordinary observation has signature"),
                        parent: directory.identity(),
                    }
                }
                Err(crate::fs::InspectionFailure::Leaf {
                    error,
                    hidden: false,
                }) => CollectedObservation::Failed(OperationFailure::io(
                    ErrorCode::ReadFailed,
                    ErrorPhase::Collection,
                    "File metadata could not be read",
                    error,
                )),
                Err(crate::fs::InspectionFailure::Unknown(error)) => return Err(error),
                _ => continue,
            };
            matched = true;
            self.push(
                root,
                PathBuf::from(name),
                SourceOrigin::Explicit,
                observation,
            );
            if !self.active() {
                return Ok(());
            }
        }
        if !matched {
            self.result.roots[root].kind =
                RootKind::RefusedItem(OperationFailure::unmatched_pattern());
        }
        Ok(())
    }
}

#[test]
fn identical_patterns_skip_parent_binding_and_comparison_queries() {
    use std::cell::Cell;

    let root = tempfile::tempdir().unwrap();
    let context = WorkingContext::capture(root.path()).unwrap();
    let opens = Cell::new(0);
    let queries = Cell::new(0);
    let mut selections = PatternSelections::default();
    let mut bind = |expression| {
        selections
            .bind_once(
                Path::new(expression),
                |parent| {
                    opens.set(opens.get() + 1);
                    context.directory(parent)
                },
                |directory| {
                    queries.set(queries.get() + 1);
                    directory.name_comparison()
                },
            )
            .is_some_and(|result| result.is_ok())
    };
    assert!(bind("*.eml"));
    for _ in 0..2_000 {
        assert!(!bind("*.eml"));
    }
    assert_eq!((opens.get(), queries.get()), (1, 1));
    assert!(bind("**.eml"));
    assert!(bind("t*.eml"));
    assert_eq!((opens.get(), queries.get()), (3, 3));
}

#[test]
fn repeat_patterns_count_once_while_distinct_selectors_each_scan() {
    let root = tempfile::tempdir().unwrap();
    for leaf in ["one.eml", "two.eml", "note.txt"] {
        std::fs::write(root.path().join(leaf), []).unwrap();
    }
    let mut paths = vec![PathBuf::from("*.eml"); 200];
    paths.extend((1..=200).map(|count| PathBuf::from(format!("{}.eml", "*".repeat(count)))));
    paths.extend((0..200).map(|spelling| {
        let parent: String = (0..8)
            .map(|bit| {
                if spelling & (1 << bit) == 0 {
                    "./"
                } else {
                    ".\\"
                }
            })
            .collect();
        PathBuf::from(format!("{parent}*.eml"))
    }));
    paths.extend([
        PathBuf::from("t*.eml"),
        PathBuf::from("one.eml"),
        PathBuf::from(".\\miss**.eml"),
        PathBuf::from("./miss*.eml"),
    ]);
    let request = RunRequest {
        paths,
        working_directory: root.path().to_owned(),
        output: OutputLocation::BesideSource,
        mode: crate::RunMode::DryRun,
    };
    let selected = collect_patterns(&request, &RunControl::default()).unwrap();
    assert!(selected.collection_complete());
    assert_eq!(selected.examined_entries(), 9);
    assert_eq!(selected.items().len(), 3);
    let refusals: Vec<_> = (0..selected.items().len())
        .filter(|&index| {
            matches!(
                selected.items()[index].observation(),
                CollectedObservation::Failed(_)
            )
        })
        .collect();
    assert_eq!(refusals.len(), 1);
    assert_eq!(
        selected.display_path(refusals[0]).unwrap().as_os_str(),
        ".\\miss**.eml"
    );
}

#[test]
fn match_native_units_without_dos_short_name_rules() {
    assert_eq!(pattern(Path::new(r"\\?\C:\mail\a.eml")), None);
    assert_eq!(
        pattern(Path::new(r"\\?\C:\mail\?.eml")),
        Some(OsStr::new("?.eml"))
    );
    assert_eq!(pattern(Path::new(r"C:\ma?l\a.eml")), None);
    for (pattern, name, expected) in [
        ("*.eml", "ē.eml", true),
        ("?.eml", "ē.eml", true),
        ("?.eml", "ab.eml", false),
        ("?.eml", "🦀.eml", false),
        ("??.eml", "🦀.eml", true),
        ("a*b*c", "ab bxc", true),
        ("a*b*c", "ab bxd", false),
        ("*.eml", "photo.txt", false),
        ("*.*", "dotless", false),
        ("a*", "a", true),
        ("ē*", "Ē.eml", false),
    ] {
        assert_eq!(
            matches_name(
                &pattern.encode_utf16().collect::<Vec<_>>(),
                &name.encode_utf16().collect::<Vec<_>>()
            ),
            expected,
            "{pattern} versus {name}"
        );
    }
}
